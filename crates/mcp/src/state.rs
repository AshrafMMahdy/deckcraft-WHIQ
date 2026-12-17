//! State shared by the protocol loop, the worker, background jobs and the watchdog (WHIQ
//! contract): configuration, jobs, what is open, what was auto-saved, what was evicted.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use deckcraft_engine::model::Presentation;
use serde_json::{Value, json};

/// Server settings (CLI flags).
#[derive(Clone, Debug)]
pub struct Config {
    /// `--author NAME`: who edits, when a call names no `caller`.
    pub author: String,
    pub read_root: Option<PathBuf>,
    pub write_root: Option<PathBuf>,
    /// Rendered images above this many bytes are re-rendered smaller.
    pub max_image_bytes: usize,
    /// Opening a file at least this big runs as a job.
    pub open_job_bytes: u64,
    /// Exporting every slide of a deck with at least this many slides runs as a job.
    pub export_job_slides: usize,
    /// A queued call that waited this long is answered `busy` instead.
    pub busy_after_ms: u64,
    /// A call still running after this long answers with a `job_id` and carries on as a job.
    pub job_after_ms: u64,
    /// Evict (auto-save and close) open documents after this long without a call.
    pub idle_evict_secs: Option<u64>,
    /// Evict open documents when the process uses more memory than this.
    pub max_memory_mb: Option<u64>,
    /// Checkpoint (write the recovered file of) a presentation with unsaved work after this many
    /// edits since its last checkpoint; 0: never by count.
    pub checkpoint_edits: u64,
    /// … or once its oldest unsaved edit is this many seconds old; 0: never by time.
    pub checkpoint_secs: u64,
    /// A save over an existing file renames it `OLD_<name>` unless the call passes `overwrite:
    /// true`. Off (`--automation-no-old-copies`): saves replace files, a supervisor keeps backups.
    pub keep_old: bool,
    /// `DECKCRAFT_MCP_TEST_HOOKS=1`: honour `_delay_ms` on calls and jobs (contract tests only).
    pub test_hooks: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            author: String::new(),
            read_root: None,
            write_root: None,
            // AGREED LIMIT (owner, 2026-11-28): 6 MiB — a `render` picture larger is drawn again smaller (four tries; each step said in a warning) — why: item 26 rule 5, "Timers, memory, and safety - agreed" — arbitrary by agreement.
            max_image_bytes: 6 * 1024 * 1024,
            // AGREED LIMIT (owner, 2026-11-28): 20 MB — opening a file this large is a job from the start (job_id, retry_after_ms) — why: item 26 rule 5 — arbitrary by agreement (--open-job-mb sets it).
            open_job_bytes: 20 * 1024 * 1024,
            // AGREED LIMIT (owner, 2026-11-28): 24 slides — exporting every slide of a deck this large is a job — why: item 26 rule 5 — arbitrary by agreement (--export-job-slides sets it).
            export_job_slides: 24,
            // AGREED LIMIT (owner, 2026-11-28): 300 ms — a call arriving while another runs waits this long, then is answered busy with retry_after_ms — why: item 26 rule 5 — arbitrary by agreement (--busy-after-ms sets it; 0: at once).
            busy_after_ms: 300,
            // AGREED LIMIT (owner, 2026-11-28): 15 s — a call still running then answers with a job_id and goes on (job_status gives it) — why: item 26 rule 5, "Timers, memory, and safety - agreed" — arbitrary by agreement (--job-after-ms sets it; 0: never).
            job_after_ms: 15_000,
            idle_evict_secs: None,
            max_memory_mb: None,
            // AGREED LIMIT (owner, 2026-11-28): 20 edits / 60 s — unsaved work is checkpointed to the recovered file this often — why: item 26 rule 5 — arbitrary by agreement (--checkpoint-edits / --checkpoint-secs set them; 0: never).
            checkpoint_edits: 20,
            checkpoint_secs: 60,
            keep_old: true,
            test_hooks: std::env::var("DECKCRAFT_MCP_TEST_HOOKS").is_ok_and(|v| v == "1"),
        }
    }
}

/// A file written to keep work that would otherwise be lost.
#[derive(Clone, Debug)]
pub struct Recovered {
    pub path: String,
    pub title: String,
    /// Where the presentation came from (its own file), if anywhere.
    pub original: Option<String>,
    /// `idle`, `memory`, `evict`, `panic`, `shutdown`, `signal`, `close`, or `found` (a previous run's).
    pub reason: String,
    pub at: String,
}

impl Recovered {
    /// The shape every craft app reports: `{path, reason, original, at}`.
    pub fn to_value(&self) -> Value {
        json!({"path": self.path, "reason": self.reason, "original": self.original, "at": if self.at.is_empty() { Value::Null } else { json!(self.at) }})
    }
}

/// A presentation closed by the server (idle, memory) rather than by the agent.
#[derive(Clone, Debug)]
pub struct Evicted {
    /// The document handle the presentation had (`doc-<n>`): a save names it.
    pub handle: String,
    pub title: String,
    pub original: Option<String>,
    /// The auto-saved copy, when it had unsaved work; else reopen `original`.
    pub recovered: Option<String>,
    pub reason: String,
}

impl Evicted {
    pub fn reopen_path(&self) -> Option<&str> {
        self.recovered.as_deref().or(self.original.as_deref())
    }
    /// The shape every craft app reports: `{name, reason, recovered_path, original_path}`.
    pub fn to_value(&self) -> Value {
        json!({"document": self.handle, "name": self.title, "reason": self.reason, "recovered_path": self.recovered, "original_path": self.original})
    }
}

/// One open presentation as last seen by the worker.
#[derive(Clone, Debug)]
pub struct DocSnapshot {
    /// The document's id (stable while it is open) and its edit counter.
    pub uid: u64,
    pub revision: u64,
    pub title: String,
    pub path: Option<String>,
    pub dirty: bool,
    pub active: bool,
    pub slides: usize,
    pub doc: Arc<Presentation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobState {
    Running,
    Done,
    Failed,
    Cancelled,
}

impl JobState {
    pub fn name(self) -> &'static str {
        match self {
            JobState::Running => "running",
            JobState::Done => "done",
            JobState::Failed => "failed",
            JobState::Cancelled => "cancelled",
        }
    }
}

/// Long work running off the protocol loop.
pub struct Job {
    pub id: String,
    /// The tool the job runs (`open`, `save` for a copy, or any tool a call ran as a job).
    pub tool: String,
    pub kind: String,
    pub detail: String,
    pub state: JobState,
    pub progress: f64,
    pub started: Instant,
    pub finished: Option<Instant>,
    pub result: Option<Value>,
    pub error: Option<Value>,
    /// A call job's content blocks other than text (pictures), returned by job_status.
    pub pictures: Vec<Value>,
    /// An `open` job's parsed file, waiting for the worker to add it to the session.
    pub pending_open: Option<deckcraft_engine::cmd::file::LoadedFile>,
    /// (item 29.8) what the open job found a save would drop (`would_drop` / `save_check`), added to its result.
    pub open_check: Option<Value>,
    /// Progress and cancellation shared with the job's thread.
    pub task: std::sync::Arc<deckcraft_engine::task::Task>,
}

impl Job {
    /// Progress 0..1: what the job's thread reports at its safe points, at least what was set.
    pub fn effective_progress(&self) -> f64 {
        match self.state {
            JobState::Done => 1.0,
            // Running: the task's stages and steps (never past 0.99 until it is done).
            JobState::Running => self.progress.max(self.task.overall()).min(0.99),
            _ => self.progress.max(self.task.overall()),
        }
    }

    /// The job in the shape every craft app reports (`job_status`, `server_status`):
    /// `{job_id, tool, status, elapsed_ms, progress, stage, steps, stages}`, `retry_after_ms`
    /// while it runs, then `result` or `error`.
    pub fn to_value(&self) -> Value {
        let elapsed = self.finished.unwrap_or_else(Instant::now).duration_since(self.started).as_millis() as u64;
        let progress = self.effective_progress();
        let (done, total) = self.task.progress();
        let stage = self.task.stage();
        let mut stages = self.task.stages();
        let stage = if stage.is_empty() { self.tool.clone() } else { stage };
        if stages.is_empty() {
            stages.push(stage.clone());
        }
        let mut v = json!({
            "job_id": self.id,
            "tool": self.tool,
            "status": self.state.name(),
            "elapsed_ms": elapsed,
            "progress": (progress * 1000.0).round() / 1000.0,
            "stage": stage,
            "steps": {"done": done, "total": total},
            "stages": stages,
            "detail": self.detail,
        });
        match self.state {
            JobState::Cancelled => {
                if let Some(r) = &self.result {
                    v["result"] = r.clone();
                }
                v["error"] = self
                    .error
                    .clone()
                    .unwrap_or_else(|| json!({"code": "cancelled", "reason": "the job was cancelled", "next_step": "run it again when you need it"}));
                v["next_step"] = json!("the job was cancelled at a safe point; nothing past it was changed");
            }
            JobState::Running => {
                let retry = retry_hint(elapsed, progress);
                v["retry_after_ms"] = json!(retry);
                v["next_step"] = json!(format!("call job_status {{job_id: \"{}\"}} again in about {retry} ms", self.id));
            }
            JobState::Done => {
                v["result"] = self.result.clone().unwrap_or(Value::Null);
                v["next_step"] = json!("the job is finished; its result is in `result`");
            }
            JobState::Failed => {
                v["error"] = self.error.clone().unwrap_or(Value::Null);
                v["next_step"] = json!("the job failed; see `error.next_step`");
            }
        }
        v
    }
}

// AGREED LIMIT (owner, 2026-11-28): 250 ms to 5 s, half the time a job is still expected to take — the retry_after_ms a running job gives — why: item 26 rule 5, "Timers, memory, and safety - agreed" — arbitrary by agreement.
/// How long to wait before asking again: a fraction of the time still expected.
pub fn retry_hint(elapsed_ms: u64, progress: f64) -> u64 {
    let left = if progress > 0.02 && progress < 1.0 { (elapsed_ms as f64 * (1.0 - progress) / progress) as u64 } else { elapsed_ms };
    (left / 2).clamp(250, 5_000)
}

/// Everything the threads share.
pub struct Shared {
    pub config: Config,
    pub started: Instant,
    jobs: Mutex<BTreeMap<String, Job>>,
    next_job: AtomicU64,
    docs: Mutex<Vec<DocSnapshot>>,
    recovered: Mutex<Vec<Recovered>>,
    evicted: Mutex<Vec<Evicted>>,
    /// Recovered files not yet named to the agent.
    unannounced: Mutex<Vec<Recovered>>,
    last_activity: Mutex<Instant>,
    /// The call the worker is running: tool and start.
    current: Mutex<Option<(String, Instant)>>,
    pub calls: AtomicU64,
    pub busy_replies: AtomicU64,
    pub backend_description: Mutex<String>,
    /// The task of the call the worker is running (`cancel` stops it at its next safe point).
    current_task: Mutex<Option<std::sync::Arc<deckcraft_engine::task::Task>>>,
    /// The running call's request id, and the job it became (past `job_after_ms`, `async`, or a
    /// client that gave up on it): its answer then goes to the job.
    pub current_request: Mutex<Option<(Value, Option<String>)>>,
    /// The running call's `_meta.progressToken`, with the progress last notified and when
    /// (`notifications/progress`, as WordCraft and GridCraft send).
    pub current_token: Mutex<Option<(Value, f64, Option<Instant>)>>,
    /// Checkpoints of the open presentations, by document id (see `checkpoint.rs`).
    pub checkpoints: Mutex<BTreeMap<u64, crate::checkpoint::Checkpoint>>,
}

/// Lock, recovering from a poisoned lock (a panicking thread must not stop the server).
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Shared {
    pub fn new(config: Config) -> Arc<Self> {
        Arc::new(Shared {
            config,
            started: Instant::now(),
            jobs: Mutex::new(BTreeMap::new()),
            next_job: AtomicU64::new(1),
            docs: Mutex::new(vec![]),
            recovered: Mutex::new(vec![]),
            evicted: Mutex::new(vec![]),
            unannounced: Mutex::new(vec![]),
            last_activity: Mutex::new(Instant::now()),
            current: Mutex::new(None),
            calls: AtomicU64::new(0),
            busy_replies: AtomicU64::new(0),
            backend_description: Mutex::new(String::new()),
            current_task: Mutex::new(None),
            current_request: Mutex::new(None),
            current_token: Mutex::new(None),
            checkpoints: Mutex::new(BTreeMap::new()),
        })
    }

    // Jobs.
    pub fn new_job(&self, kind: &str, detail: &str) -> String {
        let tool = match kind {
            "open" => "open",
            "export" => "save",
            other => other,
        };
        self.new_job_for(tool, kind, detail, deckcraft_engine::task::Task::new())
    }
    /// A job for `tool` whose progress is `task` (a call that became a job shares its task).
    pub fn new_job_for(&self, tool: &str, kind: &str, detail: &str, task: std::sync::Arc<deckcraft_engine::task::Task>) -> String {
        let n = self.next_job.fetch_add(1, Ordering::Relaxed);
        let id = format!("job-{n}");
        let job = Job {
            id: id.clone(),
            tool: tool.into(),
            pictures: vec![],
            kind: kind.into(),
            detail: detail.into(),
            state: JobState::Running,
            progress: 0.0,
            started: Instant::now(),
            finished: None,
            result: None,
            error: None,
            pending_open: None,
            open_check: None,
            task,
        };
        let mut jobs = lock(&self.jobs);
        // Keep the table bounded: the oldest finished job goes first, by its number (item 26: the first in key order went, and
        // job-10 sorts before job-2)
        // AGREED LIMIT (owner, 2026-11-28): 200 jobs — once 200 are kept, the oldest finished one is let go to make room — why: item 26 rule 5, "Timers, memory, and safety - agreed" — arbitrary by agreement (a bound on the server's memory).
        while jobs.len() >= 200 {
            let number = |k: &str| k.rsplit('-').next().and_then(|n| n.parse::<u64>().ok()).unwrap_or(u64::MAX);
            let Some(old) = jobs.iter().filter(|(_, j)| j.state != JobState::Running).min_by_key(|(k, _)| number(k)).map(|(k, _)| k.clone()) else {
                break;
            };
            jobs.remove(&old);
        }
        jobs.insert(id.clone(), job);
        id
    }
    pub fn with_job<T>(&self, id: &str, f: impl FnOnce(&mut Job) -> T) -> Option<T> {
        lock(&self.jobs).get_mut(id).map(f)
    }
    pub fn job_done(&self, id: &str, result: Value) {
        // (item 26 blind review: a job's result is held to the list rule and the answer rule like any answer — an export of 30
        // slides as a job listed all 30 files)
        let dir = self.config.write_root.clone();
        let result = crate::answer_cap::cap(crate::answer_cap::listed(result, "job", dir.as_deref()), "job", dir.as_deref(), "");
        self.with_job(id, |j| {
            j.state = JobState::Done;
            j.progress = 1.0;
            j.finished = Some(Instant::now());
            j.result = Some(result);
        });
    }
    pub fn job_cancelled(&self, id: &str, partial: Value) {
        self.with_job(id, |j| {
            j.state = JobState::Cancelled;
            j.finished = Some(Instant::now());
            j.result = Some(partial);
            j.pending_open = None;
        });
    }
    /// A call that ran as a job ended with this tool result.
    pub fn job_answered(&self, id: &str, result: &Value) {
        let sc = result.get("structuredContent").cloned().unwrap_or(Value::Null);
        let pictures: Vec<Value> =
            result.get("content").and_then(Value::as_array).map(|c| c.iter().filter(|b| b["type"] != "text").cloned().collect()).unwrap_or_default();
        self.with_job(id, |j| {
            j.finished = Some(Instant::now());
            j.pictures = pictures;
            if result["isError"] == true {
                let e = sc.get("error").cloned().unwrap_or(Value::Null);
                j.state = if e["code"] == "cancelled" { JobState::Cancelled } else { JobState::Failed };
                j.error = Some(e);
            } else {
                j.state = JobState::Done;
                j.progress = 1.0;
                j.result = Some(sc);
            }
        });
    }
    /// A finished call job's pictures (job_status returns them as content).
    pub fn job_pictures(&self, id: &str) -> Vec<Value> {
        let want = id.trim().to_ascii_lowercase();
        let want = if want.chars().all(|c| c.is_ascii_digit()) { format!("job-{want}") } else { want };
        lock(&self.jobs).get(&want).map(|j| j.pictures.clone()).unwrap_or_default()
    }
    /// The task of job `id` (its thread runs inside it).
    pub fn job_task(&self, id: &str) -> Option<std::sync::Arc<deckcraft_engine::task::Task>> {
        self.with_job(id, |j| j.task.clone())
    }
    /// Ask job `id` to stop at its next safe point. `Some(state)` with its state now.
    pub fn cancel_job(&self, id: &str) -> Option<&'static str> {
        let want = id.trim().to_ascii_lowercase();
        let want = if want.chars().all(|c| c.is_ascii_digit()) { format!("job-{want}") } else { want };
        let mut jobs = lock(&self.jobs);
        let j = jobs.get_mut(&want)?;
        if j.state == JobState::Running {
            j.task.cancel();
            if j.pending_open.take().is_some() {
                // Read but not yet added: dropping it changes nothing.
                j.state = JobState::Cancelled;
                j.finished = Some(Instant::now());
            }
        }
        Some(j.state.name())
    }
    pub fn job_failed(&self, id: &str, error: Value) {
        self.with_job(id, |j| {
            j.state = JobState::Failed;
            j.finished = Some(Instant::now());
            j.error = Some(error);
        });
    }
    /// Look a job up by id (case-insensitively, `7` meaning `job-7`).
    pub fn job_value(&self, id: &str) -> Option<Value> {
        let jobs = lock(&self.jobs);
        let want = id.trim().to_ascii_lowercase();
        let want = if want.chars().all(|c| c.is_ascii_digit()) { format!("job-{want}") } else { want };
        jobs.get(&want).map(Job::to_value)
    }
    pub fn job_ids(&self) -> Vec<String> {
        lock(&self.jobs).keys().cloned().collect()
    }
    pub fn jobs_value(&self) -> Vec<Value> {
        lock(&self.jobs).values().map(Job::to_value).collect()
    }
    pub fn running_jobs(&self) -> usize {
        lock(&self.jobs).values().filter(|j| j.state == JobState::Running).count()
    }
    /// The running `open` job, if any: (id, progress, elapsed ms).
    pub fn running_open(&self) -> Option<(String, f64, u64)> {
        lock(&self.jobs)
            .values()
            .find(|j| j.kind == "open" && j.state == JobState::Running)
            .map(|j| (j.id.clone(), j.effective_progress(), j.started.elapsed().as_millis() as u64))
    }
    /// Parsed files waiting to be added to the session.
    pub fn take_pending_opens(&self) -> Vec<(String, deckcraft_engine::cmd::file::LoadedFile, Option<Value>)> {
        let mut jobs = lock(&self.jobs);
        jobs.values_mut().filter_map(|j| j.pending_open.take().map(|f| (j.id.clone(), f, j.open_check.take()))).collect()
    }
    pub fn set_pending_open(&self, id: &str, f: deckcraft_engine::cmd::file::LoadedFile, check: Value) {
        self.with_job(id, |j| {
            j.progress = 0.95;
            j.pending_open = Some(f);
            j.open_check = Some(check);
        });
    }
    pub fn has_pending_opens(&self) -> bool {
        lock(&self.jobs).values().any(|j| j.pending_open.is_some())
    }

    // Documents.
    pub fn set_docs(&self, docs: Vec<DocSnapshot>) {
        *lock(&self.docs) = docs;
    }
    pub fn docs(&self) -> Vec<DocSnapshot> {
        lock(&self.docs).clone()
    }

    // Recovery and eviction.
    pub fn add_recovered(&self, r: Recovered) {
        lock(&self.unannounced).push(r.clone());
        // (item 26: every one is kept and listed — past 500 the first were left out of server_status)
        lock(&self.recovered).push(r);
    }
    pub fn recovered(&self) -> Vec<Recovered> {
        lock(&self.recovered).clone()
    }
    /// Recovered files the agent has not been told about yet (each is named once, then stays in
    /// `server_status`).
    pub fn take_unannounced(&self) -> Vec<Recovered> {
        std::mem::take(&mut *lock(&self.unannounced))
    }
    pub fn add_evicted(&self, e: Evicted) {
        lock(&self.evicted).push(e);
    }
    pub fn evicted(&self) -> Vec<Evicted> {
        lock(&self.evicted).clone()
    }
    pub fn clear_evicted(&self) {
        lock(&self.evicted).clear();
    }

    // Activity.
    pub fn touch(&self) {
        *lock(&self.last_activity) = Instant::now();
    }
    pub fn idle_for(&self) -> Duration {
        lock(&self.last_activity).elapsed()
    }
    pub fn set_current(&self, tool: Option<&str>) {
        *lock(&self.current) = tool.map(|t| (t.to_string(), Instant::now()));
    }
    pub fn set_current_task(&self, t: Option<std::sync::Arc<deckcraft_engine::task::Task>>) {
        *lock(&self.current_task) = t;
    }
    /// Cancel the running call; `Some((tool, elapsed ms))` when one was running.
    pub fn cancel_current(&self) -> Option<(String, u64)> {
        let running = self.current()?;
        if let Some(t) = lock(&self.current_task).as_ref() {
            t.cancel();
        }
        Some(running)
    }
    /// Progress of the running call, when it reports any.
    pub fn current_progress(&self) -> Option<Value> {
        lock(&self.current_task).as_ref().map(|t| {
            let (d, n) = t.progress();
            let mut stages = t.stages();
            let stage = t.stage();
            if stages.is_empty() && !stage.is_empty() {
                stages.push(stage.clone());
            }
            json!({"progress": (t.overall().min(0.99) * 1000.0).round() / 1000.0, "steps": {"done": d, "total": n}, "stage": stage, "stages": stages, "cancelling": t.is_cancelled()})
        })
    }
    /// The running call's task (a call that becomes a job reports through it).
    pub fn current_task(&self) -> Option<std::sync::Arc<deckcraft_engine::task::Task>> {
        lock(&self.current_task).clone()
    }
    pub fn current(&self) -> Option<(String, u64)> {
        lock(&self.current).as_ref().map(|(t, at)| (t.clone(), at.elapsed().as_millis() as u64))
    }
}

/// Resident memory of this process in bytes, measured by the OS (not an estimate): the working
/// set on Windows (`GetProcessMemoryInfo`), the resident size on macOS (`task_info`), the RSS from
/// `/proc/self/smaps` on Linux.
pub fn rss_bytes() -> Option<u64> {
    memory_stats::memory_stats().map(|m| m.physical_mem as u64)
}

/// The process's memory as the OS reports it, for `server_status` (the shape and words every
/// craft app uses).
pub fn memory_value(limit_mb: Option<u64>) -> Value {
    let m = memory_stats::memory_stats();
    let rss = m.map(|m| m.physical_mem as u64);
    let committed = m.map(|m| m.virtual_mem as u64);
    let source = if cfg!(windows) {
        "GetProcessMemoryInfo: WorkingSetSize (rss), PagefileUsage (committed)"
    } else if cfg!(target_os = "macos") {
        "task_info(MACH_TASK_BASIC_INFO): resident_size (rss), virtual_size (committed)"
    } else if cfg!(target_os = "linux") {
        "/proc/self: resident set size (rss), virtual size (committed)"
    } else {
        "memory-stats"
    };
    json!({
        "rss_bytes": rss,
        "committed_bytes": committed,
        "limit_bytes": limit_mb.map(|mb| mb * 1024 * 1024),
        // (item 76: the budget every reader and picture holds to — half the machine without --max-memory-mb — said here as the mark on
        // memory_budget promised; limit_bytes was null without the flag)
        "budget_bytes": deckcraft_engine::model::spill::memory_budget(),
        "budget_from": if limit_mb.is_some() { "--max-memory-mb" } else { "half the machine's memory (4 GiB where it cannot be read, at least 256 MiB)" },
        "measured": rss.is_some(),
        "source": source,
    })
}

/// `20261017-142530` (UTC) for recovered file names: `<name>.recovered-<stamp>.<ext>`, the same
/// form in every craft app.
pub fn stamp() -> String {
    chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string()
}

/// RFC 3339 time for reports.
pub fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}
