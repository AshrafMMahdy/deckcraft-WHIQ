//! The serving loop of the WHIQ contract: nothing hangs, work is never lost.
//!
//! - The main thread reads requests. `ping`, `tools/list`, `server_status`, `job_status` and
//!   `cancel` are answered at once from shared state; everything else is queued for one worker
//!   thread that owns the session, in order.
//! - A watchdog answers `busy` (with `retry_after_ms`) for a queued call that waited longer than
//!   `--busy-after-ms`, adds files finished `open` jobs read, and evicts (auto-saves and closes)
//!   the open presentations when the server is idle too long or uses too much memory.
//! - SIGTERM / SIGINT / SIGHUP (Ctrl+C, Ctrl+Break, console close on Windows) and the end of input
//!   auto-save unsaved work to recovered files before the process ends.
//! - A call still running after `--job-after-ms` (or sent with `async: true`, or whose client
//!   gave up on it with `notifications/cancelled`) carries on as a job: its caller gets a
//!   `job_id` and the answer waits in `job_status`.
//!
//! The shapes (`job_status`, `server_status`, `cancel`, recovered files, error codes) are the
//! same in WordCraft, GridCraft and DeckCraft: CONTRACT-PARITY.md.

use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use deckcraft_engine::file_access::AutomationRoots;
use serde_json::{Value, json};

use crate::contract::{self, ToolError, code};
use crate::server::{Server, status_value};
use crate::state::{Shared, lock};

type Out = Arc<Mutex<Box<dyn Write + Send>>>;

struct Pending {
    msg: Value,
    id: Option<Value>,
    /// The tool of a `tools/call`, for `busy` answers.
    tool: Option<String>,
    at: Instant,
}

struct Queue {
    items: Mutex<VecDeque<Pending>>,
    cv: Condvar,
    closed: AtomicBool,
}

fn write_line(out: &Out, v: &Value) {
    let mut w = lock(out);
    let line = v.to_string();
    if w.write_all(line.as_bytes()).and_then(|()| w.write_all(b"\n")).and_then(|()| w.flush()).is_err() {
        // The client went away; the end of input will follow.
        log::debug!("could not write a reply");
    }
}

/// The folder a cut answer's whole copy is saved in: the write root (item 29.3 — it went to the system's temp folder, where neither
/// the platform, which reads a cut answer from the engine's write root, nor an agent could reach it).
fn answer_root() -> Option<std::path::PathBuf> {
    deckcraft_engine::file_access::current().and_then(|r| r.write_root().map(std::path::Path::to_path_buf))
}

/// A `CallToolResult` built outside the worker (status answers and `busy`).
fn tool_result(v: Value) -> Value {
    // (item 26 blind review: the fast path's answers — server_status — are held to the answer rule too, and their text is the compact
    // JSON; pretty, a status with 700 recovered files was 183,311 characters)
    let v = crate::answer_cap::cap(v, "server_status", answer_root().as_deref(), "");
    let text = serde_json::to_string(&v).unwrap_or_default();
    let sc = if v.is_object() { v } else { json!({"result": v}) };
    json!({"content": [{"type": "text", "text": text}], "structuredContent": sc, "isError": false})
}

fn tool_error(e: &ToolError) -> Value {
    let sc = crate::answer_cap::cap(json!({"error": e.to_value()}), "error", answer_root().as_deref(), "");
    let text = if sc.get("result_truncated").is_some() { serde_json::to_string(&sc).unwrap_or_default() } else { e.text() };
    json!({"content": [{"type": "text", "text": text}], "structuredContent": sc, "isError": true})
}

/// What the signal handler needs: the server (if it can get it) and what to save otherwise.
struct Running {
    server: Weak<Mutex<Server>>,
    shared: Arc<Shared>,
    roots: Option<Arc<AutomationRoots>>,
    out: Out,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

fn install_signal_handler() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let r = ctrlc::set_handler(|| {
            let (server, shared, roots, out) = match lock(&RUNNING).as_ref() {
                Some(r) => (r.server.upgrade(), Arc::clone(&r.shared), r.roots.clone(), Arc::clone(&r.out)),
                None => std::process::exit(0),
            };
            eprintln!("deckcraft-cli: stopping on a signal; saving unsaved work");
            // The worker finishes its call first, for a few seconds at most; else save what it last saw.
            // AGREED LIMIT (owner, 2026-11-28): 5 s — on a stop signal the running call gets this long to finish before the unsaved work it last saw is saved — why: item 26 rule 5 — arbitrary by agreement.
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut saved = false;
            if let Some(server) = server {
                while Instant::now() < deadline {
                    if let Ok(mut s) = server.try_lock() {
                        s.shutdown_save("signal");
                        saved = true;
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            if !saved {
                crate::autosave::save_snapshots(&shared, roots.as_ref(), &shared.docs(), "signal");
            }
            let _ = lock(&out).flush();
            // WHIQ: exit skips destructors: this process's spill files go now.
            deckcraft_engine::model::spill::remove_own();
            std::process::exit(0);
        });
        if let Err(e) = r {
            eprintln!("deckcraft-cli: no signal handler ({e}); unsaved work is still saved at the end of input");
        }
    });
}

/// Answer the requests that never wait. `None`: queue it.
fn fast_answer(msg: &Value, shared: &Arc<Shared>, server: &Arc<Mutex<Server>>, has_ui: bool, queue: &Queue, out: &Out) -> Option<Value> {
    let id = msg.get("id")?.clone();
    if !(id.is_string() || id.is_number()) {
        return None;
    }
    let method = msg.get("method").and_then(Value::as_str)?;
    let result = match method {
        "ping" => json!({}),
        "tools/list" => json!({"tools": crate::tools::listed_tools(has_ui)}),
        "tools/call" => {
            let params = msg.get("params")?;
            let raw = params.get("name").and_then(Value::as_str)?;
            let names = crate::server::tool_names();
            let name = contract::resolve_tool(raw, &names).ok()?;
            let args = params.get("arguments").cloned().unwrap_or(Value::Null);
            match name {
                "server_status" => tool_result(status_value(shared)),
                "cancel" => {
                    let job = args.get("job_id").or_else(|| args.get("jobId")).map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string()));
                    let mut answer;
                    if let Some(id) = job {
                        let before = shared.job_value(&id).map(|v| v["status"].clone());
                        match shared.cancel_job(&id) {
                            Some(state) => {
                                let v = shared.job_value(&id).unwrap_or(Value::Null);
                                let was_running = before.as_ref().is_some_and(|s| s == "running");
                                let ended = state != "running";
                                answer = json!({
                                    "cancelled": was_running,
                                    "status": if ended { state } else { "cancelling" },
                                    "job_id": v["job_id"],
                                    "tool": v["tool"],
                                    "next_step": if ended { format!("the job had ended; job_status {{job_id: \"{id}\"}} has its result") } else { format!("it stops at its next safe point; job_status {{job_id: \"{id}\"}} then says cancelled") },
                                });
                                if !ended {
                                    // AGREED LIMIT (owner, 2026-11-28): 500 ms — the retry_after_ms of a job being cancelled — why: item 26 rule 5 — arbitrary by agreement.
                                    answer["retry_after_ms"] = json!(500);
                                }
                                // A call that became a job: stop the call itself.
                                if !ended
                                    && lock(&shared.current_request)
                                        .as_ref()
                                        .and_then(|(_, j)| j.as_deref())
                                        .is_some_and(|j| j.eq_ignore_ascii_case(v["job_id"].as_str().unwrap_or("")))
                                {
                                    shared.cancel_current();
                                }
                            }
                            None => {
                                let ids = shared.job_ids();
                                return Some(json!({"jsonrpc": "2.0", "id": id_of(msg), "result": tool_error(
                                    &ToolError::new(code::NOT_FOUND, format!("no job `{id}`"), "job_status without job_id lists the jobs of this server")
                                        .with("closest", json!(contract::closest(&id, ids.iter().map(String::as_str), contract::CLOSEST))),
                                )}));
                            }
                        }
                    } else {
                        let job = lock(&shared.current_request).as_ref().and_then(|(_, j)| j.clone());
                        match shared.cancel_current() {
                            Some((tool, ms)) => {
                                // AGREED LIMIT (owner, 2026-11-28): 500 ms — the retry_after_ms of a job being cancelled — why: item 26 rule 5 — arbitrary by agreement.
                                answer = json!({"cancelled": true, "status": "cancelling", "tool": tool, "job_id": job, "elapsed_ms": ms, "retry_after_ms": 500,
                                    "next_step": "it stops at its next safe point; its answer (or job_status) then says `cancelled`"})
                            }
                            None => answer = json!({"cancelled": false, "status": "not_running", "next_step": "no call is running: nothing to stop"}),
                        }
                    }
                    if args.get("queued").and_then(Value::as_bool) == Some(true) {
                        let dropped: Vec<Pending> = lock(&queue.items).drain(..).collect();
                        let n = dropped.len();
                        for p in dropped {
                            if let Some(pid) = p.id.clone() {
                                let e = ToolError::new(
                                    code::CANCELLED,
                                    "dropped from the queue by cancel {queued: true}",
                                    "send the call again if it is still wanted",
                                );
                                let reply = if p.tool.is_some() {
                                    json!({"jsonrpc": "2.0", "id": pid, "result": tool_error(&e)})
                                } else {
                                    json!({"jsonrpc": "2.0", "id": pid, "error": {"code": -32800, "message": e.reason, "data": e.to_value()}})
                                };
                                write_line(out, &reply);
                            }
                        }
                        answer["dropped_from_queue"] = json!(n);
                    }
                    tool_result(answer)
                }
                "job_status" => {
                    adopt_if_free(shared, server);
                    let jid = args
                        .get("job_id")
                        .or_else(|| args.get("jobId"))
                        .or_else(|| args.get("id"))
                        .map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string()));
                    match jid {
                        None => tool_result(json!({"jobs": shared.jobs_value()})),
                        Some(jid) => match shared.job_value(&jid) {
                            Some(v) => {
                                let mut r = tool_result(v);
                                if let Some(c) = r["content"].as_array_mut() {
                                    c.extend(shared.job_pictures(&jid));
                                }
                                r
                            }
                            None => {
                                let ids = shared.job_ids();
                                tool_error(
                                    &ToolError::new(
                                        code::NOT_FOUND,
                                        format!("no job `{jid}`"),
                                        "job_status without job_id lists the jobs of this server",
                                    )
                                    .with("closest", json!(contract::closest(&jid, ids.iter().map(String::as_str), contract::CLOSEST))),
                                )
                            }
                        },
                    }
                }
                _ => return None,
            }
        }
        _ => return None,
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

/// Finished `open` jobs join the session when the worker is free.
fn adopt_if_free(shared: &Shared, server: &Arc<Mutex<Server>>) {
    if shared.has_pending_opens()
        && let Ok(mut s) = server.try_lock()
    {
        s.adopt_pending();
    }
}

fn id_of(msg: &Value) -> Value {
    msg.get("id").cloned().unwrap_or(Value::Null)
}

fn busy_reply(p: &Pending, shared: &Shared) -> Option<Value> {
    let id = p.id.clone()?;
    let (running, elapsed) = shared.current().unwrap_or_else(|| ("a previous call".into(), 0));
    // AGREED LIMIT (owner, 2026-11-28): 250 ms to 5 s, a quarter of the time the call has run — the retry_after_ms a busy answer gives — why: item 26 rule 5, "Timers, memory, and safety - agreed" — arbitrary by agreement.
    let retry = (elapsed / 4).clamp(250, 5_000);
    shared.busy_replies.fetch_add(1, Ordering::Relaxed);
    let mut e = ToolError::new(
        code::BUSY,
        format!("the server is still working on `{running}` ({elapsed} ms so far); this call was not run"),
        format!("retry this call in {retry} ms; server_status answers at once and shows progress"),
    )
    .with("retry_after_ms", json!(retry))
    .with("running", json!(running));
    if let Some(j) = lock(&shared.current_request).as_ref().and_then(|(_, j)| j.clone()) {
        e = e.with("job_id", json!(j));
    }
    if p.tool.is_some() {
        Some(json!({"jsonrpc": "2.0", "id": id, "result": tool_error(&e)}))
    } else {
        Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": e.reason, "data": e.to_value()}}))
    }
}

/// A `notifications/progress` for the running call when its request carries a progress token and
/// there is news (a step done, or a second gone by): the progress value only ever grows, `total`
/// when the steps are counted, a message with the stage and the time (as in every craft app).
fn progress_notification(shared: &Shared) -> Option<Value> {
    let mut slot = lock(&shared.current_token);
    let (token, sent, sent_at) = slot.as_mut()?;
    let task = shared.current_task()?;
    let (done, total) = task.progress();
    let now = Instant::now();
    let counted = total > 0 && (done as f64) > *sent;
    // AGREED LIMIT (owner, 2026-11-28): 1 s — a call with a progressToken gets a progress notification at least this often — why: item 26 rule 5 — arbitrary by agreement.
    let beat = sent_at.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(1));
    if !counted && !beat {
        return None;
    }
    let value = if counted { done as f64 } else { *sent + 0.001 };
    *sent = value;
    *sent_at = Some(now);
    let (tool, ms) = shared.current().unwrap_or_default();
    let stage = task.stage();
    let stage = if stage.is_empty() { tool } else { stage };
    let secs = ms / 1000;
    let mut params = json!({"progressToken": token.clone(), "progress": value, "message": if total > 0 {
        format!("{stage}: {done} of {total} ({secs} s)")
    } else {
        format!("{stage} ({secs} s)")
    }});
    if total > 0 {
        params["total"] = json!(total);
    }
    Some(json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": params}))
}

/// The running call becomes a job (once): its caller is told the `job_id` at once (unless the
/// client gave up on it: `quiet`), and the worker hands the answer to the job.
fn hand_off(shared: &Arc<Shared>, out: &Out, quiet: Option<()>) {
    let mut cur = lock(&shared.current_request);
    let Some((id, job)) = cur.as_mut() else { return };
    if job.is_some() {
        return;
    }
    let tool = shared.current().map(|(t, _)| t).unwrap_or_default();
    let task = shared.current_task().unwrap_or_default();
    let jid = shared.new_job_for(&tool, "call", "", task);
    *job = Some(jid.clone());
    if quiet.is_none() {
        let v = json!({
            "job_id": jid,
            "status": "running",
            "tool": tool,
            // AGREED LIMIT (owner, 2026-11-28): 1 s — the retry_after_ms of a call that has become a job (it ran past --job-after-ms) — why: item 26 rule 5 — arbitrary by agreement.
            "retry_after_ms": 1000,
            "next_step": format!("poll job_status {{job_id: \"{jid}\"}} until status is not \"running\"; the result is kept for you"),
        });
        write_line(out, &json!({"jsonrpc": "2.0", "id": id.clone(), "result": tool_result(v)}));
    }
}

pub fn serve(server: Server, input: impl BufRead + Send + 'static, output: impl Write + Send + 'static) -> std::io::Result<()> {
    let shared = server.shared();
    let roots = {
        let mut s = server;
        let r = s.backend().automation_roots();
        // WHIQ: whether the desktop app is attached, read once here: the quick `tools/list` never waits on the server's lock.
        let has_ui = s.backend().has_ui();
        (Arc::new(Mutex::new(s)), (r, has_ui))
    };
    let (server, (roots, has_ui)) = roots;
    let out: Out = Arc::new(Mutex::new(Box::new(output)));
    *lock(&RUNNING) = Some(Running { server: Arc::downgrade(&server), shared: Arc::clone(&shared), roots: roots.clone(), out: Arc::clone(&out) });
    install_signal_handler();

    let queue = Arc::new(Queue { items: Mutex::new(VecDeque::new()), cv: Condvar::new(), closed: AtomicBool::new(false) });

    // The worker: one call at a time, in order.
    let worker = {
        let (queue, server, out, shared) = (Arc::clone(&queue), Arc::clone(&server), Arc::clone(&out), Arc::clone(&shared));
        std::thread::Builder::new().name("deckcraft-mcp-worker".into()).spawn(move || {
            loop {
                let next = {
                    let mut items = lock(&queue.items);
                    loop {
                        if let Some(p) = items.pop_front() {
                            break Some(p);
                        }
                        if queue.closed.load(Ordering::SeqCst) {
                            break None;
                        }
                        items = queue.cv.wait_timeout(items, Duration::from_millis(200)).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
                    }
                };
                let Some(p) = next else { break };
                let tool_name = p
                    .tool
                    .as_deref()
                    .map(|t| contract::resolve_tool(t, &crate::server::tool_names()).map(str::to_string).unwrap_or_else(|_| t.to_string()));
                shared.set_current(Some(tool_name.as_deref().unwrap_or_else(|| p.msg.get("method").and_then(Value::as_str).unwrap_or("request"))));
                *lock(&shared.current_request) = p.id.clone().filter(|_| p.tool.is_some()).map(|id| (id, None));
                // (item 29.3: the first beat a second after the call began, not at once — a note at 0 s could go out with a quick
                // call's answer, and the client, reading notes after answers, took it for a call it no longer knew)
                *lock(&shared.current_token) = p
                    .msg
                    .pointer("/params/_meta/progressToken")
                    .filter(|t| t.is_string() || t.is_number())
                    .map(|t| (t.clone(), 0.0, Some(Instant::now())));
                // `async: true` on a tool with no job of its own: a job from the start.
                // (open and a copy-writing save make their own jobs, with their stages)
                let wants_job = p.msg.pointer("/params/arguments/async").is_some_and(|a| a == true || a == "true")
                    && !(tool_name.as_deref() == Some("open")
                        || (tool_name.as_deref() == Some("save") && p.msg.pointer("/params/arguments").is_some_and(crate::server::save_is_copy)));
                if wants_job {
                    hand_off(&shared, &out, None);
                }
                let reply = {
                    let mut s = lock(&server);
                    s.handle(p.msg)
                };
                shared.set_current(None);
                *lock(&shared.current_token) = None;
                // The answer goes to its caller, or to the job the call became.
                let job = lock(&shared.current_request).take().and_then(|(_, j)| j);
                match (job, reply) {
                    (Some(j), Some(r)) => shared.job_answered(&j, r.get("result").unwrap_or(&Value::Null)),
                    (None, Some(r)) => write_line(&out, &r),
                    _ => {}
                }
            }
        })?
    };

    // The watchdog.
    let stop = Arc::new(AtomicBool::new(false));
    let dog = {
        let (queue, server, out, shared, stop) = (Arc::clone(&queue), Arc::clone(&server), Arc::clone(&out), Arc::clone(&shared), Arc::clone(&stop));
        std::thread::Builder::new().name("deckcraft-mcp-watchdog".into()).spawn(move || {
            let busy_after = Duration::from_millis(shared.config.busy_after_ms);
            let job_after = shared.config.job_after_ms;
            let mut last_memory_evict: Option<Instant> = None;
            while !stop.load(Ordering::SeqCst) {
                // AGREED LIMIT (owner, 2026-11-28): 50 ms — the watchdog's tick: a busy answer, a job hand-off and a progress note come at
                // most this late — why: item 26 rule 5, "Timers, memory, and safety - agreed" (classified in item 76) — arbitrary by agreement.
                std::thread::sleep(Duration::from_millis(50));
                // The running call's progress, to a client that asked for it.
                if let Some(n) = progress_notification(&shared) {
                    write_line(&out, &n);
                }
                // A call past its time carries on as a job.
                if job_after > 0
                    && let Some((_, ms)) = shared.current()
                    && ms >= job_after
                {
                    hand_off(&shared, &out, None);
                }
                // Calls that waited too long: answer busy now.
                let timed_out: Vec<Pending> = {
                    let mut items = lock(&queue.items);
                    let mut keep = VecDeque::with_capacity(items.len());
                    let mut gone = vec![];
                    for p in items.drain(..) {
                        if p.id.is_some() && p.at.elapsed() > busy_after { gone.push(p) } else { keep.push_back(p) }
                    }
                    *items = keep;
                    gone
                };
                for p in &timed_out {
                    if let Some(r) = busy_reply(p, &shared) {
                        write_line(&out, &r);
                    }
                }
                adopt_if_free(&shared, &server);
                let quiet = shared.current().is_none() && lock(&queue.items).is_empty();
                let has_docs = !shared.docs().is_empty();
                if let Some(secs) = shared.config.idle_evict_secs
                    && quiet
                    && has_docs
                    && shared.idle_for() >= Duration::from_secs(secs)
                    && let Ok(mut s) = server.try_lock()
                {
                    let ev = s.evict_all("idle");
                    if !ev.is_empty() {
                        eprintln!("deckcraft-cli: evicted {} idle presentation(s)", ev.len());
                    }
                }
                // WHIQ: memory pressure never interrupts a write. Nothing is closed while a call or a
                // job (an export, a save, an open) runs; caches are shed first; a presentation
                // closed with unsaved work is auto-saved, and its next save is written from that
                // copy (`Server::save_evicted`).
                if let (Some(limit), Some(rss)) = (shared.config.max_memory_mb, crate::state::rss_bytes())
                    && rss / (1024 * 1024) > limit
                    && has_docs
                    && quiet
                    && shared.running_jobs() == 0
                    // AGREED LIMIT (owner, 2026-11-28): 10 s between two memory evictions (--max-memory-mb) — why: item 26 rule 5 — arbitrary by agreement (caches released and re-measured first).
                    && last_memory_evict.is_none_or(|t| t.elapsed() > Duration::from_secs(10))
                    && let Ok(mut s) = server.try_lock()
                {
                    last_memory_evict = Some(Instant::now());
                    let shed = deckcraft_render::release_caches();
                    // WHIQ: and the presentation kept for preview / markdown windows read by path.
                    deckcraft_engine::preview::release_cache();
                    let after = crate::state::rss_bytes().unwrap_or(rss);
                    if after / (1024 * 1024) > limit {
                        let ev = s
                            .evict_all(&format!("memory: the server used {} MB, over its {limit} MB limit (--max-memory-mb)", after / (1024 * 1024)));
                        eprintln!(
                            "deckcraft-cli: memory {} MB over {limit} MB (after releasing {} MB of caches): evicted {} presentation(s)",
                            after / (1024 * 1024),
                            shed >> 20,
                            ev.len()
                        );
                    } else {
                        eprintln!("deckcraft-cli: memory back under {limit} MB after releasing {} MB of caches", shed >> 20);
                    }
                }
            }
        })?
    };

    // The checkpointer (WHIQ): unsaved work goes to its checkpoint every N edits or seconds, so a
    // hard kill loses little. It works from the worker's snapshots and never waits for a call.
    let checkpointer = {
        let (shared, stop, roots) = (Arc::clone(&shared), Arc::clone(&stop), roots.clone());
        std::thread::Builder::new().name("deckcraft-mcp-checkpoint".into()).spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                // AGREED LIMIT (owner, 2026-11-28): 200 ms — the checkpointer's tick: a checkpoint is written at most this late — why: item 26
                // rule 5, "Timers, memory, and safety - agreed" (classified in item 76) — arbitrary by agreement.
                std::thread::sleep(Duration::from_millis(200));
                for path in crate::checkpoint::tick(&shared, roots.as_ref(), Instant::now()) {
                    eprintln!("deckcraft-cli: checkpoint written to {path}");
                }
            }
        })?
    };

    // The reader.
    let mut read_error = None;
    for line in input.lines() {
        let line = match line {
            Ok(l) => l,
            Err(e) => {
                read_error = Some(e);
                break;
            }
        };
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let msg = match serde_json::from_str::<Value>(t) {
            Ok(m) => m,
            Err(e) => {
                // WHIQ: with the contract's code / reason / next step in `data`, as every protocol error.
                let err = ToolError::new(code::INVALID_REQUEST, format!("parse error: {e}"), "send one JSON-RPC 2.0 object per line");
                write_line(&out, &json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": err.reason, "data": err.to_value()}}));
                continue;
            }
        };
        if let Some(r) = fast_answer(&msg, &shared, &server, has_ui, &queue, &out) {
            write_line(&out, &r);
            continue;
        }
        // The client gave up on the running request (clients also send this on their own
        // timeouts): it carries on as a job, its answer kept for job_status (`cancel` stops work).
        if msg.get("method").and_then(Value::as_str) == Some("notifications/cancelled")
            && let Some(rid) = msg.pointer("/params/requestId")
            && lock(&shared.current_request).as_ref().is_some_and(|(id, _)| id == rid)
        {
            hand_off(&shared, &out, Some(()));
            continue;
        }
        let id = msg.get("id").cloned().filter(|i| i.is_string() || i.is_number());
        let tool = (msg.get("method").and_then(Value::as_str) == Some("tools/call"))
            .then(|| msg.pointer("/params/name").and_then(Value::as_str).map(String::from))
            .flatten();
        let mut items = lock(&queue.items);
        items.push_back(Pending { msg, id, tool, at: Instant::now() });
        queue.cv.notify_one();
    }
    queue.closed.store(true, Ordering::SeqCst);
    queue.cv.notify_all();
    let _ = worker.join();
    stop.store(true, Ordering::SeqCst);
    let _ = dog.join();
    let _ = checkpointer.join();
    // The end of input: unsaved work goes to recovered files, never away.
    {
        let mut s = lock(&server);
        s.shutdown_save("shutdown");
    }
    *lock(&RUNNING) = None;
    let _ = lock(&out).flush();
    match read_error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

#[cfg(test)]
mod whiq_tests {
    use super::*;

    /// WHIQ (2026-11-27): the stdio loop's quick `tools/list` (never waiting on the server) hides the desktop-only tools
    /// headless and lists them with an app; `serve` reads `has_ui` from the backend once, before the loop. Called directly,
    /// not through `serve`, which would leave its process-wide signal handler behind in the test binary.
    #[test]
    fn the_quick_tools_list_hides_desktop_only_tools_headless() {
        let server = Server::new(Box::new(crate::Headless::new()));
        let shared = server.shared();
        let server = Arc::new(Mutex::new(server));
        let queue = Queue { items: Mutex::new(VecDeque::new()), cv: Condvar::new(), closed: AtomicBool::new(false) };
        let out: Out = Arc::new(Mutex::new(Box::new(std::io::sink())));
        let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}});
        let listed = |has_ui: bool| -> Vec<String> {
            let r = fast_answer(&msg, &shared, &server, has_ui, &queue, &out).expect("answered at once");
            r["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
        };
        let headless = listed(false);
        assert!(!headless.iter().any(|n| crate::tools::DESKTOP_ONLY.contains(&n.as_str())) && headless.iter().any(|n| n == "render"), "{headless:?}");
        let app = listed(true);
        assert!(crate::tools::DESKTOP_ONLY.iter().all(|n| app.iter().any(|t| t == n)), "{app:?}");
    }
}
