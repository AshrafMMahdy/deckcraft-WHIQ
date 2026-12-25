//! WHIQ "no dead stops" contract, proven against the built `deckcraft-cli mcp` over stdio:
//! structured errors, busy with retry, jobs, trimmed results, eviction and recovery, `OLD_`
//! renames, path confinement, annotations, caller identity and bidi base direction.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::{Duration, Instant};

use common::{CODES, Mcp, files_with, native_deck, scratch, zip_text};
use serde_json::{Value, json};

fn roots(dir: &std::path::Path) -> Vec<String> {
    let d = dir.to_str().unwrap().to_string();
    vec!["--automation-read-root".into(), d.clone(), "--automation-write-root".into(), d]
}

fn start(dir: &std::path::Path, extra: &[&str], env: &[(&str, &str)]) -> Mcp {
    let mut args = roots(dir);
    args.extend(extra.iter().map(|s| s.to_string()));
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    Mcp::start(dir, &refs, env)
}

const HOOKS: &[(&str, &str)] = &[("DECKCRAFT_MCP_TEST_HOOKS", "1")];

// §1 ─ every error carries code, reason and next_step; not_found lists the closest matches.
#[test]
fn errors_have_a_code_a_reason_and_a_next_step() {
    let dir = scratch("errors");
    let mut m = start(&dir, &[], &[]);
    let e = m.err("rendr", json!({}));
    assert_eq!(e["code"], "not_found");
    // The text block: `[code] reason` and the next step (the same in every craft app).
    let r = m.call("rendr", json!({}));
    let text = r["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("[not_found] ") && text.contains("\nnext_step: "), "{text}");
    // A protocol error carries the same shape in `data`.
    let v = m.request("nope/nope", json!({}));
    assert!(v["error"]["data"]["next_step"].is_string(), "{v}");
    // A line that is not JSON too.
    let v = m.raw("{not json");
    assert_eq!((v["error"]["code"].as_i64(), v["error"]["data"]["code"].as_str()), (Some(-32700), Some("invalid_request")), "{v}");
    assert!(v["error"]["data"]["next_step"].is_string(), "{v}");
    assert!(e["closest"].as_array().unwrap().iter().any(|c| c == "render"), "{e}");

    m.ok("new", json!({}));
    let e = m.err("execute", json!({"command": "slide.go", "params": {"index": 9}}));
    assert_eq!(e["code"], "out_of_range", "{e}");
    assert!(e["next_step"].as_str().unwrap().contains("0..0"), "{e}");

    let e = m.err("execute", json!({"command": "text.set", "params": {"id": 999_999, "text": "x"}}));
    assert_eq!(e["code"], "not_found", "{e}");
    assert!(!e["closest"].as_array().unwrap().is_empty(), "the shapes that are there: {e}");

    let e = m.err("save", json!({"path": "/etc/deckcraft-should-not-write.pptx"}));
    assert_eq!(e["code"], "outside_root", "{e}");
    assert!(e["next_step"].as_str().unwrap().contains(dir.to_str().unwrap()), "names the write root: {e}");

    let e = m.err("execute", json!({"command": "slide.nwe"}));
    assert_eq!(e["code"], "not_found");
    assert!(e["closest"].to_string().contains("slide.new"), "{e}");
    // A batch's failed steps carry the error object too, stopped or kept going.
    let cmds = json!([{"command": "slide.new"}, {"command": "slide.go", "params": {"index": 99}}]);
    let e = m.err("batch", json!({"commands": cmds}));
    let step = &e["results"][1]["error"];
    assert!(step["code"].as_str().is_some_and(|c| CODES.contains(&c)) && step["next_step"].is_string(), "{e}");
    let r = m.ok("batch", json!({"commands": cmds, "keepGoing": true}));
    let steps = r["result"].as_array().unwrap();
    assert_eq!((steps[0]["ok"].as_bool(), steps[1]["ok"].as_bool()), (Some(true), Some(false)), "{r}");
    assert_eq!(steps[1]["error"]["code"], step["code"], "{r}");
    assert!(steps[1]["error"]["reason"].is_string() && steps[1]["error"]["next_step"].is_string(), "{r}");

    std::fs::write(dir.join("report-2026.pptx"), b"x").unwrap();
    let e = m.err("open", json!({"path": "report-2025.pptx"}));
    assert_eq!(e["code"], "not_found", "{e}");
    assert!(e["closest"].to_string().contains("report-2026.pptx"), "closest files: {e}");
}

// §5 ─ names and arguments as the tools list them (item 64, rule A): another spelling of a tool, a command or an argument, an
// alias or a name the tool does not take is refused in words with the closest names, and nothing is done.
#[test]
fn names_and_arguments_are_taken_as_listed_and_others_refused_in_words() {
    let dir = scratch("exact-names");
    let mut m = start(&dir, &[], &[]);
    let e = m.err("New", json!({}));
    assert!(e["reason"].as_str().unwrap().contains("unknown tool `New`") && e["closest"].to_string().contains("new"), "{e}");
    let e = m.err("new", json!({"Theme": "Harbor"}));
    assert!(e["reason"].as_str().unwrap().contains("`Theme` is not an argument") && e["next_step"].as_str().unwrap().contains("theme"), "{e}");
    m.ok("new", json!({"theme": "Harbor"}));
    let e = m.err("execute", json!({"command": "slide-new", "params": {"layout": "titleAndContent", "title": "Two"}}));
    assert!(e["reason"].as_str().unwrap().contains("unknown command `slide-new`") && e["closest"].to_string().contains("slide.new"), "{e}");
    let e = m.err("execute", json!({"cmd": "slide.new", "params": {"title": "Two"}}));
    assert!(e["reason"].as_str().unwrap().contains("`cmd` is not an argument"), "{e}");
    let e = m.err("execute", json!({"command": "slide.go", "params": {"index": 0, "junk": 1}}));
    assert!(e.to_string().contains("`junk` is not a param of this command (it takes: index"), "{e}");
    // (item 26, rule 1: a number sent as text is refused in words — it was read as the number)
    let e = m.err("execute", json!({"command": "slide.go", "params": {"index": "0"}}));
    assert!(
        e["reason"].as_str().unwrap().contains("`index` takes integer, and a string was sent")
            && e["reason"].as_str().unwrap().contains("without quotes"),
        "{e}"
    );
    let e = m.err("execute", json!({"command": "shape.sizePosition", "params": {"w": "100"}}));
    assert!(e["reason"].as_str().unwrap().contains("`w` takes number, and a string was sent"), "{e}");
    let e = m.err("execute", json!({"command": "shape.insert", "params": {"preset": "rect", "rect": [1, 2, "3", 4]}}));
    assert!(e["reason"].as_str().unwrap().contains("without quotes"), "{e}");
    m.ok("execute", json!({"command": "slide.new", "params": {"layout": "titleAndContent", "title": "Two"}}));
    let doc = m.ok("inspect", json!({}));
    assert_eq!(doc["slides"].as_array().unwrap().len(), 2, "nothing refused was done");
}

// §2 ─ nothing hangs: a call stuck behind a slow one answers busy with retry_after_ms, and
// server_status answers at once meanwhile.
#[test]
fn busy_comes_with_a_retry_time_and_status_answers_at_once() {
    let dir = scratch("busy");
    let mut m = start(&dir, &["--busy-after-ms", "300"], HOOKS);
    m.ok("new", json!({}));
    let slow = m.send_call("inspect", json!({"_delay_ms": 2500}));
    std::thread::sleep(Duration::from_millis(150));
    let t = Instant::now();
    let st = m.send_call("server_status", json!({}));
    let st = m.recv(st, Duration::from_secs(2));
    assert!(t.elapsed() < Duration::from_millis(1500), "status waited {:?}", t.elapsed());
    assert_eq!(st["result"]["structuredContent"]["current_call"]["tool"], "inspect", "{st}");
    let queued = m.send_call("execute", json!({"command": "slide.inspect", "params": {}}));
    let busy = m.recv(queued, Duration::from_secs(2));
    let e = &busy["result"]["structuredContent"]["error"];
    assert_eq!(e["code"], "busy", "{busy}");
    assert!(e["retry_after_ms"].as_u64().unwrap() >= 250, "{busy}");
    let done = m.recv(slow, Duration::from_secs(10));
    assert_eq!(done["result"]["isError"], false, "{done}");
    // After the retry time it is served.
    m.ok("execute", json!({"command": "slide.inspect", "params": {}}));
}

fn wait_job(m: &mut Mcp, id: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let j = m.ok("job_status", json!({"job_id": id}));
        match j["status"].as_str().unwrap() {
            "running" => {
                assert!(j["retry_after_ms"].as_u64().is_some(), "{j}");
                assert!(Instant::now() < deadline, "job {id} never finished: {j}");
                std::thread::sleep(Duration::from_millis(100));
            }
            _ => return j,
        }
    }
}

// §2 ─ long work runs as a job: the call returns a job_id at once; job_status reports progress and
// keeps the result.
#[test]
fn long_work_runs_as_a_job() {
    let dir = scratch("jobs");
    let mut m = start(&dir, &["--export-job-slides", "10"], HOOKS);
    m.ok("new", json!({}));
    let cmds: Vec<Value> = (0..12)
        .map(|i| json!({"command": "slide.new", "params": {"layout": "titleAndContent", "title": format!("Slide {i}"), "body": "a\nb"}}))
        .collect();
    m.ok("batch", json!({"commands": cmds}));
    m.ok("save", json!({"path": "big.pptx"}));
    let t = Instant::now();
    let r = m.ok("save", json!({"path": "big.pdf"}));
    let id = r["job_id"].as_str().unwrap().to_string();
    assert!(t.elapsed() < Duration::from_secs(5), "returned at once");
    let j = wait_job(&mut m, &id);
    assert_eq!(j["status"], "done", "{j}");
    assert_eq!(j["tool"], "save", "{j}");
    assert!(std::fs::read(dir.join("big.pdf")).unwrap().starts_with(b"%PDF"));
    // Every job reports its stages and progress (WHIQ round 2).
    assert_eq!(j["progress"], 1.0, "{j}");
    assert_eq!(j["stages"], json!(["writing PDF pages", "writing the file"]), "{j}");
    // Every slide as PNG, with progress per slide.
    let r = m.ok("save", json!({"path": "slide.png", "all": true, "scale": 0.25}));
    let j = wait_job(&mut m, r["job_id"].as_str().unwrap());
    assert_eq!(j["result"]["files"].as_array().unwrap().len(), 13, "{j}");
    assert_eq!(j["stages"], json!(["rendering slides"]), "{j}");
    assert_eq!(j["steps"], json!({"done": 13, "total": 13}), "{j}");
    // Any save can be asked to run as a job, and a copy as .pptx (the command file.export) too; the job's result says what was saved.
    let r = m.ok("save", json!({"path": "saved.pptx", "async": true}));
    let j = wait_job(&mut m, r["job_id"].as_str().unwrap());
    assert_eq!(j["result"]["documents_touched"]["saved"][0]["path"], json!(dir.join("saved.pptx").to_str().unwrap()), "{j}");
    let r = m.ok("execute", json!({"command": "file.export", "params": {"path": "copy.pptx"}, "async": true}));
    let j = wait_job(&mut m, r["job_id"].as_str().unwrap());
    assert_eq!(j["status"], "done", "{j}");
    assert!(dir.join("copy.pptx").exists() && j["result"].get("documents_touched").is_none(), "a copy: the presentation stays on its file: {j}");
    assert_eq!(j["progress"], 1.0, "{j}");
    // The result survives: asking again later still gives it.
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(m.ok("job_status", json!({"job_id": id}))["status"], "done");
    let all = m.ok("job_status", json!({}));
    assert!(all["jobs"].as_array().unwrap().len() >= 2, "{all}");
    assert_eq!(m.ok("job_status", json!({}))["jobs"], all["jobs"]);
    drop(m);

    // A (pretend) very large open: a job, the document tools answer busy until it is in.
    let mut m = start(&dir, &[], HOOKS);
    let r = m.ok("open", json!({"path": "big.pptx", "async": true, "_delay_ms": 1500}));
    let id = r["job_id"].as_str().unwrap().to_string();
    let e = m.err("inspect", json!({}));
    assert_eq!(e["code"], "busy", "{e}");
    assert_eq!(e["job_id"], json!(id));
    // The job's worker names its first stage once it starts (a slow runner may answer before that: the tool's own name).
    let running = loop {
        let r = m.ok("job_status", json!({"job_id": id}));
        if r["stage"] != "open" || r["status"] != "running" {
            break r;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(running["stage"], "reading the file", "{running}");
    let j = wait_job(&mut m, &id);
    assert_eq!(j["status"], "done", "{j}");
    assert_eq!(j["progress"], 1.0, "{j}");
    let stages: Vec<&str> = j["stages"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert_eq!(stages.first(), Some(&"reading the file"), "{j}");
    assert!(stages.contains(&"reading slides") && stages.last() == Some(&"adding it to the session"), "{j}");
    assert_eq!(m.ok("inspect", json!({}))["slides"].as_array().unwrap().len(), 13);
    let e = m.err("job_status", json!({"job_id": "job-99"}));
    assert_eq!(e["code"], "not_found");
}

// §2 ─ a call still running after --job-after-ms carries on as a job (its result kept), and so does
// one sent with async: true, or one the client gave up on (notifications/cancelled).
#[test]
fn a_long_call_becomes_a_job_whose_result_survives() {
    let dir = scratch("call-jobs");
    let mut m = start(&dir, &["--job-after-ms", "300"], HOOKS);
    m.ok("new", json!({}));
    let t = Instant::now();
    let r = m.ok("inspect", json!({"_delay_ms": 1500}));
    assert!(t.elapsed() < Duration::from_millis(1200), "the job id came before the work finished");
    assert_eq!(r["status"], "running", "{r}");
    let id = r["job_id"].as_str().unwrap().to_string();
    let running = m.ok("job_status", json!({"job_id": id}));
    for k in ["job_id", "tool", "status", "elapsed_ms", "progress", "stage", "steps", "stages", "retry_after_ms", "next_step"] {
        assert!(running.get(k).is_some(), "job_status lacks {k}: {running}");
    }
    assert_eq!(m.ok("server_status", json!({}))["current_call"]["job_id"], json!(id));
    let j = wait_job(&mut m, &id);
    assert_eq!(j["status"], "done", "{j}");
    assert_eq!(j["tool"], "inspect");
    assert_eq!(j["result"]["slides"].as_array().unwrap().len(), 1, "{j}");
    // async: true on any tool.
    let r = m.ok("render", json!({"scale": 0.1, "async": true}));
    let j = wait_job(&mut m, r["job_id"].as_str().unwrap());
    assert_eq!(j["status"], "done", "{j}");
    let pic = m.call("job_status", json!({"job_id": r["job_id"]}));
    assert!(pic["content"].as_array().unwrap().iter().any(|c| c["type"] == "image"), "the picture comes with the job: {pic}");
    // The client giving up (clients also send this on their own timeouts): kept as a job.
    let slow = m.send_call("inspect", json!({"slide": 0, "_delay_ms": 800}));
    std::thread::sleep(Duration::from_millis(100));
    m.notify_with("notifications/cancelled", json!({"requestId": slow, "reason": "client timeout"}));
    let st = m.ok("server_status", json!({}));
    let id = st["current_call"]["job_id"].as_str().expect("the call became a job").to_string();
    let j = wait_job(&mut m, &id);
    assert_eq!(j["status"], "done", "{j}");
}

// §4 ─ item 26, rule 2: one answer size, the platform's (131,072 characters). A reading tool pages by size with continue_from; a
// tool that changes the presentation shows 25 of each list with its total and the file holding all of it, and is never called again
// for the rest. The old size flag and argument are gone.
#[test]
fn one_answer_size_reading_tools_page_and_editing_tools_list_25() {
    let dir = scratch("trim");
    let mut m = start(&dir, &[], &[]);
    // 1,500 slides with a long paragraph each: their outline is larger than one answer
    let slides: Vec<Value> = (0..1500).map(|i| json!({"title": format!("Slide {i}"), "bullets": [format!("{i} {}", "word ".repeat(40))]})).collect();
    native_deck(&mut m, None, &slides, None);
    m.ok("execute", json!({"command": "slide.go", "params": {"index": 1499}}));
    // a changing tool's list (a batch's results, one a command) shows 25, with the total and the file holding all of them
    let cmds: Vec<Value> = (0..30).map(|i| json!({"command": "slide.go", "params": {"index": i}})).collect();
    let r = m.ok("batch", json!({"commands": cmds}));
    assert_eq!(r["result"].as_array().unwrap().len(), 25, "{}", r.to_string().chars().take(300).collect::<String>());
    assert_eq!(r["result_total"], 30);
    let note = r["result_note"].as_str().unwrap();
    let file = note.rsplit_once(" in ").unwrap().1.trim_end_matches('.');
    let whole: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    assert_eq!(whole["result"].as_array().unwrap().len(), 30);
    assert!(r.get("continue_from").is_none(), "a changing tool is never called again for the rest");
    // a reading tool: every slide, page after page, each answer within the size
    let (mut from, mut seen) = (0u64, std::collections::BTreeSet::new());
    loop {
        let r = m.call("inspect", json!({"continue_from": from}));
        assert!(r["structuredContent"].to_string().encode_utf16().count() <= 131_072, "an answer within the rule");
        let sc = &r["structuredContent"];
        for s in sc["slides"].as_array().unwrap() {
            let t = s.to_string();
            let k = t.split("Slide ").nth(1).and_then(|x| x.split('"').next()).unwrap_or_default().to_string();
            assert!(seen.insert(k.clone()), "slide {k} came twice");
        }
        if sc["truncated"] != true {
            break;
        }
        assert!(sc["next_step"].as_str().unwrap().contains("continue_from"), "{}", sc["next_step"]);
        from = sc["continue_from"].as_u64().unwrap();
    }
    assert_eq!(seen.len(), 1500, "every slide once");
    // a changing tool takes no continue_from: it is not an argument there, refused and nothing done
    let e =
        m.err("batch", json!({"commands": [{"command": "slide.new", "params": {"layout": "titleAndContent", "title": "x"}}], "continue_from": 5}));
    assert!(e["reason"].as_str().unwrap().contains("`continue_from` is not an argument"), "{e}");
    // rule 1: a negative index, a value outside an enum, a flag as text — refused in words, nothing done
    let e = m.err("render", json!({"slide": -1}));
    assert!(e["reason"].as_str().unwrap().contains("must be 0 or more"), "{e}");
    let e = m.err("save", json!({"path": "h.pdf", "layout": "handouts", "perPage": 7}));
    assert!(e["reason"].as_str().unwrap().contains("must be one of"), "{e}");
    let e = m.err("render_preview", json!({"out": "p.html", "overwrite": "yes"}));
    assert!(e["reason"].as_str().unwrap().contains("takes boolean"), "{e}");
    let e = m.err("save", json!({"path": "x.bmp"}));
    assert!(e.to_string().contains("names no format DeckCraft writes"), "{e}");
    // a command's params against its own doc: an unknown one refused, a typed one sent as another type refused
    let e = m.err("execute", json!({"command": "slide.go", "params": {"index": 0, "junk": 1}}));
    assert!(e.to_string().contains("`junk` is not a param of this command"), "{e}");
    let e = m.err("execute", json!({"command": "transition.set", "params": {"kind": "fade", "duration": 90000}}));
    assert!(e.to_string().contains("0 to 59000"), "{e}");
    // one item larger than a page is answered (cut by structure, whole in a file) and the pages move on
    native_deck(&mut m, None, &[json!({"title": "x".repeat(200_000), "bullets": ["a"]}), json!({"title": "after", "bullets": ["a"]})], None);
    let r = m.call("inspect", json!({}));
    assert!(r["structuredContent"].to_string().encode_utf16().count() <= 131_072, "within the rule");
    assert!(
        r["structuredContent"].to_string().contains("result_truncated") || r["structuredContent"]["continue_from"].as_u64() != Some(0),
        "{}",
        r.to_string().chars().take(400).collect::<String>()
    );
    let next = m.ok("list_commands", json!({"offset": 3, "limit": 5}));
    assert!(next["items"].as_array().unwrap().len() == 5 && next["offset"] == 3 && next["total"].as_u64().unwrap() > 5, "{next}");
    // the old size argument is not one this tool takes
    let r = m.ok("server_status", json!({}));
    assert_eq!(r["limits"]["max_answer_chars"], 131_072);
    for k in ["version", "memory", "documents", "jobs", "roots", "limits"] {
        assert!(r.get(k).is_some(), "server_status has {k}: {r}");
    }
    assert_eq!(r["roots"]["write"], json!(dir.to_str().unwrap()));
    // item 26, rule 1: a render scale outside 0.05–8 is refused in words (it was clamped); item 76: the schema states the range, so the
    // contract refuses it before the call, in its words
    let e = m.err("render", json!({"slide": 0, "scale": 20}));
    assert!(e["reason"].as_str().unwrap().contains("`scale` must be 8 or less (20 was sent)"), "{e}");
    drop(m);
    // the old flag is not one the server takes
    let out = std::process::Command::new(common::bin()).args(["mcp", "--max-result-bytes", "8192"]).output().unwrap();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("--max-result-bytes"), "{}", String::from_utf8_lossy(&out.stderr));
}

// §3 ─ an idle eviction auto-saves the work; the next call names the file; it reopens.
#[test]
fn eviction_auto_saves_and_the_next_call_names_the_file() {
    let dir = scratch("evict");
    let mut m = start(&dir, &["--idle-evict-secs", "1"], &[]);
    m.ok("new", json!({}));
    m.ok("execute", json!({"command": "slide.new", "params": {"layout": "titleAndContent", "title": "Unsaved work"}}));
    std::thread::sleep(Duration::from_millis(2500));
    let e = m.err("inspect", json!({}));
    assert_eq!(e["code"], "evicted", "{e}");
    let path = e["recovered_path"].as_str().unwrap().to_string();
    assert!(path.contains(".recovered-") && std::path::Path::new(&path).exists(), "{e}");
    assert!(e["next_step"].as_str().unwrap().contains(&path));
    let r = m.ok("open", json!({"path": path}));
    assert_eq!(r["slides"], 2, "the work is back: {r}");

    // `evict` (for a supervisor) does the same on demand.
    m.ok("execute", json!({"command": "slide.new", "params": {"title": "More"}}));
    let r = m.ok("evict", json!({}));
    let rec = r["evicted"][0]["recovered_path"].as_str().unwrap().to_string();
    assert!(std::path::Path::new(&rec).exists());
    let e = m.err("execute", json!({"command": "slide.new", "params": {}}));
    assert_eq!(e["code"], "evicted");
}

// WHIQ §3 ─ memory pressure never costs a save: the presentation closed over --max-memory-mb is
// auto-saved, and the save that comes next writes that work where it was asked.
#[test]
fn a_save_after_a_memory_eviction_writes_the_auto_saved_work() {
    let dir = scratch("evict-save");
    let mut m = start(&dir, &["--max-memory-mb", "1"], &[]);
    // A new deck and a slide on it (the unsaved work). The watchdog may close the new deck, still clean, between the two calls; it
    // waits 10 s between two evictions, so the second try holds.
    let mut built = Value::Null;
    for _ in 0..2 {
        m.ok("new", json!({}));
        let r = m.call(
            "execute",
            json!({"command": "slide.new", "params": {"layout": "titleAndContent", "title": "Saved after the eviction", "body": "a"}}),
        );
        if r["isError"] == false {
            built = r;
            break;
        }
    }
    assert!(!built.is_null(), "the slide was added");
    let slides = json!(2);
    // The watchdog closes it once no call runs (every resident byte is over a 1 MB limit), within 10 s of an earlier eviction.
    let until = Instant::now() + Duration::from_secs(15);
    let st = loop {
        let st = m.ok("server_status", json!({}));
        if st["evicted"][0]["recovered_path"].is_string() || Instant::now() > until {
            break st;
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    let rec = st["evicted"][0]["recovered_path"].as_str().unwrap_or_else(|| panic!("evicted: {st}")).to_string();
    assert!(st["evicted"][0]["reason"].as_str().unwrap().contains("MB limit"), "{st}");
    let target = dir.join("after-eviction.pptx");
    let r = m.ok("save", json!({"path": target.to_str().unwrap()}));
    assert!(r["saved_from"].as_str().unwrap().ends_with(std::path::Path::new(&rec).file_name().unwrap().to_str().unwrap()), "{r}");
    assert_eq!(std::fs::read(&target).unwrap(), std::fs::read(&rec).unwrap(), "the save is the auto-saved work, byte for byte");
    let o = m.ok("open", json!({"path": target.to_str().unwrap()}));
    assert_eq!(o["slides"], slides, "{o} {built}");
}

// WHIQ ─ a save after an eviction saves the presentation the call NAMES, not another one's work.
#[test]
fn a_save_after_an_eviction_saves_the_presentation_it_names() {
    let dir = scratch("evict-names");
    let mut m = start(&dir, &[], &[]);
    let a = m.ok("new", json!({}))["document"].as_str().unwrap().to_string();
    m.ok("execute", json!({"command": "slide.new", "params": {"title": "A1"}, "document": a}));
    let b = m.ok("new", json!({}))["document"].as_str().unwrap().to_string();
    for t in ["B1", "B2", "B3"] {
        m.ok("execute", json!({"command": "slide.new", "params": {"title": t}, "document": b}));
    }
    assert_ne!(a, b);
    m.ok("evict", json!({}));
    let (out_a, out_b) = (dir.join("a-saved.pptx"), dir.join("b-saved.pptx"));
    m.ok("save", json!({"path": out_b.to_str().unwrap(), "document": b}));
    m.ok("save", json!({"path": out_a.to_str().unwrap(), "document": a}));
    let mut m2 = start(&dir, &[], &[]);
    assert_eq!(m2.ok("open", json!({"path": out_b.to_str().unwrap()}))["slides"], 4, "B has its own slides");
    assert_eq!(m2.ok("open", json!({"path": out_a.to_str().unwrap()}))["slides"], 2, "A has its own");
    // A handle the eviction did not close is an error, not another presentation's work.
    let e = m.err("save", json!({"path": dir.join("c.pptx").to_str().unwrap(), "document": "doc-999"}));
    assert_eq!(e["code"], "failed", "{e}");
}

// §3 ─ SIGTERM saves unsaved work; the next run names the recovered file.
#[cfg(unix)]
#[test]
fn sigterm_saves_unsaved_work_and_the_next_run_names_it() {
    let dir = scratch("sigterm");
    let mut m = start(&dir, &[], &[]);
    m.ok("new", json!({}));
    m.ok("execute", json!({"command": "slide.new", "params": {"title": "Before the signal"}}));
    let (_, stderr) = m.terminate();
    let found = files_with(&dir, ".recovered-");
    assert_eq!(found.len(), 1, "{stderr}");
    let mut m = start(&dir, &[], &[]);
    let st = m.ok("server_status", json!({}));
    assert!(st["recovered_files"].to_string().contains(found[0].file_name().unwrap().to_str().unwrap()), "{st}");
    let r = m.ok("open", json!({"path": found[0].to_str().unwrap()}));
    assert_eq!(r["slides"], 2);
}

// §3 ─ an internal failure is an error that names the auto-saved file; the server keeps serving.
#[test]
fn an_internal_failure_saves_the_work_and_the_server_goes_on() {
    let dir = scratch("panic");
    let mut m = start(&dir, &[], HOOKS);
    m.ok("new", json!({}));
    m.ok("execute", json!({"command": "slide.new", "params": {"title": "Keep me"}}));
    let e = m.err("inspect", json!({"_panic": true}));
    assert_eq!(e["code"], "internal", "{e}");
    let saved = e["recovered_path"].as_str().unwrap();
    assert!(std::path::Path::new(saved).exists() && saved.contains(".recovered-"), "{e}");
    assert_eq!(m.ok("inspect", json!({}))["slides"].as_array().unwrap().len(), 2);
}

// §3 ─ the end of input never discards unsaved work.
#[test]
fn end_of_input_keeps_unsaved_work() {
    let dir = scratch("eof");
    let mut m = start(&dir, &[], &[]);
    m.ok("new", json!({}));
    m.ok("save", json!({"path": "saved.pptx"}));
    m.ok("execute", json!({"command": "slide.new", "params": {"title": "after the save"}}));
    let (ok, stderr) = m.close();
    assert!(ok, "{stderr}");
    let rec = files_with(&dir, "saved.recovered-");
    assert_eq!(rec.len(), 1, "{stderr}");
}

// §6 ─ saving never overwrites silently: OLD_<name> first, unless overwrite: true.
#[test]
fn saves_keep_the_previous_file_as_old() {
    let dir = scratch("old");
    let mut m = start(&dir, &[], &[]);
    m.ok("new", json!({}));
    m.ok("save", json!({"path": "deck.pptx"}));
    let first = std::fs::read(dir.join("deck.pptx")).unwrap();
    m.ok("execute", json!({"command": "slide.new", "params": {"title": "v2"}}));
    let r = m.ok("save", json!({"path": "deck.pptx"}));
    assert_eq!(r["previous_files_renamed"][0]["previous"], json!(dir.join("OLD_deck.pptx").to_str().unwrap()), "{r}");
    assert!(r["notice"].as_str().unwrap().contains("OLD_deck.pptx"));
    assert_eq!(std::fs::read(dir.join("OLD_deck.pptx")).unwrap(), first, "the old file is kept as it was");
    m.ok("execute", json!({"command": "slide.new", "params": {"title": "v3"}}));
    m.ok("save", json!({"path": "deck.pptx"}));
    assert!(dir.join("OLD_2_deck.pptx").exists(), "a second save keeps the first OLD_ too");
    let r = m.ok("save", json!({"path": "deck.pptx", "overwrite": true}));
    assert!(r.get("previous_files_renamed").is_none(), "{r}");
    assert!(!dir.join("OLD_3_deck.pptx").exists());
    // Exports too.
    m.ok("save", json!({"path": "s.png", "scale": 0.2}));
    let r = m.ok("save", json!({"path": "s.png", "scale": 0.2}));
    assert!(dir.join("OLD_s.png").exists(), "{r}");
    // No temporary files are left behind (atomic temp + rename).
    assert!(files_with(&dir, ".saving").is_empty());
}

// Document handles: an export built beside the user's presentation never touches it.
#[test]
fn document_handles_keep_an_export_apart_from_the_open_presentation() {
    let dir = scratch("handles");
    let mut m = start(&dir, &[], &[]);
    let user = m.ok("new", json!({}))["document"].as_str().unwrap().to_string();
    m.ok("execute", json!({"command": "slide.new", "params": {"title": "User slide"}}));
    let r = m.ok("new", json!({}));
    m.ok("execute", json!({"command": "slide.new", "params": {"title": "Export slide"}}));
    let export = r["document"].as_str().unwrap().to_string();
    assert!(user.starts_with("doc-") && export.starts_with("doc-") && user != export, "{r}");
    m.ok("save", json!({"path": "export.pptx", "document": export}));
    // A call naming the user's presentation acts on it; the active one comes back after.
    assert!(m.ok("inspect", json!({"document": user})).to_string().contains("User slide"));
    assert!(m.ok("inspect", json!({})).to_string().contains("Export slide"));
    let st = m.ok("server_status", json!({}));
    let docs = st["documents"].as_array().unwrap();
    assert!(docs.iter().any(|d| d["document"] == user.as_str() && d["dirty"] == true && d["active"] == false), "{st}");
    assert!(docs.iter().any(|d| d["document"] == export.as_str() && d["dirty"] == false && d["active"] == true), "{st}");
    // close_presentation: refused with unsaved changes; the saved export closes, the handle of the other stays.
    assert_eq!(m.err("close", json!({"document": user}))["code"], "failed");
    let r = m.ok("close", json!({"document": export}));
    assert_eq!(r["active_document"], user.as_str(), "{r}");
    assert!(m.ok("inspect", json!({})).to_string().contains("User slide"));
    let e = m.err("inspect", json!({"document": export}));
    assert_eq!((e["code"].as_str(), e["open_documents"].clone()), (Some("not_found"), json!([user])), "{e}");
    m.ok("close", json!({"document": user, "discard": true}));
    assert!(m.ok("server_status", json!({}))["documents"].as_array().unwrap().is_empty());
}

// §6 ─ for a supervisor that keeps the backups itself: --automation-no-old-copies, no OLD_ files.
#[test]
fn old_copies_can_be_turned_off_for_a_supervisor() {
    let dir = scratch("no-old");
    let mut m = start(&dir, &["--automation-no-old-copies"], &[]);
    assert_eq!(m.ok("server_status", json!({}))["limits"]["old_copies"], false);
    m.ok("new", json!({}));
    m.ok("save", json!({"path": "deck.pptx"}));
    m.ok("save", json!({"path": "s.png", "scale": 0.2}));
    m.ok("execute", json!({"command": "slide.new", "params": {"title": "v2"}}));
    for (tool, args) in [("save", json!({"path": "deck.pptx"})), ("save", json!({"path": "s.png", "scale": 0.2}))] {
        let r = m.ok(tool, args);
        assert!(r.get("previous_files_renamed").is_none() && r.get("notice").is_none(), "{r}");
    }
    assert!(files_with(&dir, "OLD_").is_empty(), "replaced in place, no OLD_ copies");
    m.ok("new", json!({}));
    m.ok("execute", json!({"command": "slide.new", "params": {"title": "T"}}));
    let r = m.ok("save", json!({"path": "deck.pptx"}));
    assert!(r.get("previous_files_renamed").is_none(), "{r}");
    assert!(files_with(&dir, "OLD_").is_empty());
    let mut m2 = start(&dir, &[], &[]);
    assert_eq!(m2.ok("server_status", json!({}))["limits"]["old_copies"], true, "on by default");
    m2.ok("open", json!({"path": "deck.pptx"}));
    assert!(m2.ok("inspect", json!({})).to_string().contains("\"T\""), "the last save is the file");
}

// §6 ─ paths are confined; relative paths land in the write root; links cannot escape.
#[test]
fn paths_are_confined_to_the_roots() {
    let base = scratch("confine");
    let (work, outside) = (base.join("work"), base.join("outside"));
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let mut m = start(&work, &[], &[]);
    m.ok("new", json!({}));
    let r = m.ok("save", json!({"path": "rel.pptx"}));
    assert!(work.join("rel.pptx").exists(), "{r}");
    let e = m.err("save", json!({"path": outside.join("x.pptx").to_str().unwrap()}));
    assert_eq!(e["code"], "outside_root");
    let e = m.err("save", json!({"path": "../outside/y.pptx"}));
    assert_eq!(e["code"], "outside_root");
    assert!(!outside.join("y.pptx").exists());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, work.join("link")).unwrap();
        let e = m.err("save", json!({"path": "link/z.pptx"}));
        assert_eq!(e["code"], "outside_root", "a link out of the root is refused: {e}");
        assert!(!outside.join("z.pptx").exists());
        std::fs::write(outside.join("secret.txt"), "secret").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), work.join("secret.txt")).unwrap();
        let e = m.err("open", json!({"path": "secret.txt"}));
        assert_eq!(e["code"], "outside_root", "{e}");
    }
}

// §8 ─ annotations: readOnlyHint only on reads, destructiveHint on what can delete or overwrite,
// idempotentHint where true; structuredContent on every result (checked by the client).
#[test]
fn annotations_tell_reads_from_writes() {
    let dir = scratch("annotations");
    let mut m = start(&dir, &[], &[]);
    let tools = m.request("tools/list", json!({}))["result"]["tools"].as_array().unwrap().clone();
    // (point 144: open is a reader, with no continue_from — called again it opens the file again)
    let reads = ["list_commands", "inspect", "render", "server_status", "job_status", "open"];
    let open = tools.iter().find(|t| t["name"] == "open").unwrap();
    assert!(open["inputSchema"]["properties"].get("continue_from").is_none(), "{open}");
    let destructive = ["execute", "batch", "save", "close"];
    let idempotent = ["cancel", "evict", "render_preview", "export_markdown"];
    assert_eq!(tools.len(), 15, "the thirteen tools and the platform's two (headless)");
    for t in &tools {
        let name = t["name"].as_str().unwrap();
        let a = &t["annotations"];
        for k in ["readOnlyHint", "destructiveHint", "idempotentHint", "openWorldHint"] {
            assert!(a[k].is_boolean(), "{name}: {k}");
        }
        assert_eq!(a["readOnlyHint"], reads.contains(&name), "{name}");
        if reads.contains(&name) {
            assert_eq!(a["destructiveHint"], false, "{name}");
            assert_eq!(a["idempotentHint"], true, "{name}");
        }
        if destructive.contains(&name) {
            assert_eq!(a["destructiveHint"], true, "{name}");
        }
        if idempotent.contains(&name) {
            assert_eq!(a["idempotentHint"], true, "{name}");
        }
        assert!(t["inputSchema"]["properties"]["caller"].is_object(), "{name} takes caller");
    }
    // `_meta["whiq/files"]`: the arguments naming files a call reads, and whether it opens a presentation.
    let files = |n: &str| tools.iter().find(|t| t["name"] == n).unwrap()["_meta"]["whiq/files"].clone();
    assert_eq!(files("open"), json!({"read": ["path"], "opens": true}));
    assert_eq!(files("new"), json!({"read": [], "opens": true}));
    for n in ["render_preview", "export_markdown"] {
        assert_eq!(files(n), json!({"read": ["path"], "opens": false}), "{n}");
    }
    assert!(files("save").is_null(), "a save's path is written, not read");
    // (item 29.8) the commands execute and batch run that read a file the call names, and the params naming it (a supervisor
    // stages those files; `pictures[].path`: each picture's); each is a command
    let cmds = json!({"read": [], "opens": false, "commands": {
        "insert.picture": ["path"], "insert.audio": ["path"], "insert.video": ["path"], "picture.change": ["path"], "slide.reuse": ["path"],
        "review.compare": ["path"], "design.adoptTemplate": ["path"], "design.browseTheme": ["path"], "insert.photoAlbum": ["pictures[].path"],
        "insert.photoAlbumEdit": ["pictures[].path"], "smartArt.picture": ["path"], "transition.sound": ["path"], "file.renderPreview": ["path"], "file.exportMarkdown": ["path"],
        // (item 68) a web page or text file holding what to paste
        "edit.paste": ["path"], "edit.pasteSpecial": ["path"]}});
    assert_eq!(files("execute"), cmds);
    assert_eq!(files("batch"), cmds);
    for id in cmds["commands"].as_object().unwrap().keys() {
        let l = m.ok("list_commands", json!({"query": id}));
        assert!(l.to_string().contains(&format!("\"{id}\"")), "{id} is a command: {l}");
    }
    // a command shows the parameters its route reads (the tool it replaced read them): an agent finds them with the command
    let l = m.ok("list_commands", json!({"query": "shape.insert"}));
    assert!(l.to_string().contains("fill?: #RRGGBB|accent1..6|none"), "{l}");
    for t in &tools {
        for k in t["_meta"]["whiq/files"]["read"].as_array().into_iter().flatten() {
            assert!(t["inputSchema"]["properties"][k.as_str().unwrap()].is_object(), "{}: `{k}` is in its schema", t["name"]);
        }
    }
    // Every answer so far had structuredContent (Mcp::check); one of each kind.
    m.ok("new", json!({}));
    let r = m.call("render", json!({"scale": 0.1}));
    assert_eq!(r["content"][0]["type"], "image");
    assert!(r["structuredContent"]["width"].as_u64().is_some(), "{}", r["structuredContent"]);
}

// §7 ─ the caller's name: --author at start, `caller` per call; comments and the saved file carry it.
#[test]
fn the_caller_is_named_on_comments_and_files() {
    let dir = scratch("caller");
    let mut m = start(&dir, &["--author", "Server Bot"], &[]);
    m.ok("new", json!({}));
    m.ok("execute", json!({"command": "comment.add", "params": {"text": "Check the figures"}, "caller": "Ashraf Mahdy"}));
    m.ok("execute", json!({"command": "comment.add", "params": {"text": "Default author"}}));
    let c = m.ok("execute", json!({"command": "comment.list"}));
    let s = c.to_string();
    assert!(s.contains("Ashraf Mahdy") && s.contains("Server Bot"), "{s}");
    m.ok("save", json!({"path": "by-caller.pptx", "caller": "Ashraf Mahdy"}));
    let core = zip_text(&dir.join("by-caller.pptx"), "docProps/core.xml");
    assert!(core.contains("<cp:lastModifiedBy>Ashraf Mahdy</cp:lastModifiedBy>"), "{core}");
    m.ok("save", json!({"path": "by-server.pptx"}));
    let core = zip_text(&dir.join("by-server.pptx"), "docProps/core.xml");
    assert!(core.contains("<cp:lastModifiedBy>Server Bot</cp:lastModifiedBy>"), "{core}");
}

/// Dark pixels per half of a region of an RGBA image.
fn ink(png: &[u8], x0: u32, y0: u32, x1: u32, y1: u32) -> (usize, usize) {
    let img = image::load_from_memory(png).unwrap().to_rgba8();
    let mid = (x0 + x1) / 2;
    let (mut l, mut r) = (0, 0);
    for y in y0..y1.min(img.height()) {
        for x in x0..x1.min(img.width()) {
            let p = img.get_pixel(x, y);
            if u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]) < 300 {
                if x < mid { l += 1 } else { r += 1 }
            }
        }
    }
    (l, r)
}

// §10 ─ a paragraph with no direction set takes it from its first strong character: Arabic is
// right-to-left and right-aligned, in the file and in the rendered slide (shaped with the bundled
// Arabic fallback font when the build has craft-fonts).
#[test]
fn arabic_paragraphs_are_right_to_left_by_default() {
    let dir = scratch("bidi");
    let mut m = start(&dir, &[], &[]);
    m.ok("new", json!({}));
    m.ok("execute", json!({"command": "slide.new", "params": {"layout": "titleAndContent", "title": "مراجعة المشروع", "body": "هذا نص عربي قصير"}}));
    m.ok("execute", json!({"command": "slide.new", "params": {"layout": "titleAndContent", "title": "English", "body": "A short English line"}}));
    m.ok("save", json!({"path": "bidi.pptx"}));
    let xml = zip_text(&dir.join("bidi.pptx"), "ppt/slides/slide2.xml");
    assert!(xml.contains("rtl=\"1\"") && xml.contains("algn=\"r\""), "{xml}");
    let en = zip_text(&dir.join("bidi.pptx"), "ppt/slides/slide3.xml");
    assert!(!en.contains("rtl=\"1\""));
    // A text box added by hand, no direction given: right-to-left in the file too.
    m.ok("execute", json!({"command": "slide.go", "params": {"index": 2}}));
    m.ok("execute", json!({"command": "insert.textBox", "params": {"rect": [60, 460, 840, 30.0], "text": "سطر مضاف"}}));
    m.ok("save", json!({"path": "bidi2.pptx"}));
    assert!(zip_text(&dir.join("bidi2.pptx"), "ppt/slides/slide3.xml").contains("rtl=\"1\""));
    // Rendered: the Arabic body sits on the right of its box, the English one on the left.
    for (index, arabic) in [(1, true), (2, false)] {
        let sl = m.ok("inspect", json!({"slide": index}));
        let body = sl["shapes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["text"].as_str().is_some_and(|t| t.contains("نص") || t.contains("short")))
            .unwrap()
            .clone();
        let b: Vec<f64> = body["box"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
        let png = dir.join(format!("s{index}.png"));
        m.ok("render", json!({"slide": index, "path": png.to_str().unwrap()}));
        let (l, r) = ink(&std::fs::read(&png).unwrap(), b[0] as u32, b[1] as u32, (b[0] + b[2]) as u32, (b[1] + 60.0) as u32);
        if arabic {
            assert!(r > 30 && r > l * 3, "Arabic ink should be on the right: left {l}, right {r}");
        } else {
            assert!(l > 30 && l > r * 3, "English ink should be on the left: left {l}, right {r}");
        }
    }
}

// Round 2 ─ a running call can be cancelled: it stops at its next safe point and the document is
// as it was before it; cancel answers at once; queued calls can be dropped; jobs can be cancelled.
#[test]
fn a_running_call_stops_at_a_safe_point_when_cancelled() {
    let dir = scratch("cancel");
    let mut m = start(&dir, &["--busy-after-ms", "30000"], HOOKS);
    m.ok("new", json!({}));
    let slow = m.send_call("inspect", json!({"_delay_ms": 20000}));
    let queued1 = m.send_call("execute", json!({"command": "slide.new", "params": {"title": "never"}}));
    let queued2 = m.send_call("execute", json!({"command": "slide.inspect", "params": {}}));
    std::thread::sleep(Duration::from_millis(200));
    let t = Instant::now();
    let c = m.send_call("cancel", json!({"queued": true}));
    let c = m.recv(c, Duration::from_secs(2));
    assert!(t.elapsed() < Duration::from_secs(1), "cancel answers at once");
    let sc = &c["result"]["structuredContent"];
    assert_eq!(sc["cancelled"], true, "{c}");
    assert_eq!(sc["status"], "cancelling", "{c}");
    assert_eq!(sc["tool"], "inspect");
    assert_eq!(sc["dropped_from_queue"], 2);
    for q in [queued1, queued2] {
        let r = m.recv(q, Duration::from_secs(2));
        assert_eq!(r["result"]["structuredContent"]["error"]["code"], "cancelled", "{r}");
    }
    let r = m.recv(slow, Duration::from_secs(3));
    assert_eq!(r["result"]["structuredContent"]["error"]["code"], "cancelled", "{r}");
    assert!(t.elapsed() < Duration::from_secs(3), "stopped long before its 20 s");
    // Nothing else changed, and the server goes on.
    assert_eq!(m.ok("inspect", json!({}))["slides"].as_array().unwrap().len(), 1);
    let c = m.ok("cancel", json!({}));
    assert_eq!((c["cancelled"].as_bool(), c["status"].as_str()), (Some(false), Some("not_running")), "nothing is running: {c}");
    // A batch stopped part way is undone as a whole.
    let cmds: Vec<Value> = (0..30_000).map(|i| json!({"command": "slide.new", "params": {"title": format!("S{i}")}})).collect();
    let b = m.send_call("batch", json!({"commands": cmds}));
    std::thread::sleep(Duration::from_millis(300));
    m.ok("cancel", json!({}));
    let r = m.recv(b, Duration::from_secs(30));
    assert_eq!(r["result"]["structuredContent"]["error"]["code"], "cancelled", "{r}");
    assert_eq!(m.ok("inspect", json!({}))["slides"].as_array().unwrap().len(), 1, "nothing of the batch stays");

    // (Real commands stopping between slides, pages and frames: crates/engine/src/tests_task.rs.)

    // A job: the file it was reading is never added.
    m.ok("save", json!({"path": "c.pptx"}));
    m.ok("close", json!({}));
    let r = m.ok("open", json!({"path": "c.pptx", "async": true, "_delay_ms": 1500}));
    let id = r["job_id"].as_str().unwrap().to_string();
    let c = m.ok("cancel", json!({"job_id": id}));
    assert_eq!(c["cancelled"], true, "{c}");
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let j = m.ok("job_status", json!({"job_id": id}));
        if j["status"] != "running" {
            assert_eq!(j["status"], "cancelled", "{j}");
            assert_eq!(j["error"]["code"], "cancelled", "{j}");
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(m.err("inspect", json!({}))["code"], "no_document");
}

/// Wait (up to 10 s) for a file in `dir` whose name contains `needle`.
fn wait_for_file(dir: &std::path::Path, needle: &str) -> Vec<std::path::PathBuf> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        // Whole files only (an atomic write's temporary file shares the name's start).
        let f: Vec<_> = files_with(dir, needle).into_iter().filter(|p| p.extension().is_some_and(|e| e == "pptx")).collect();
        if !f.is_empty() || Instant::now() > deadline {
            return f;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

// §3 (WHIQ round 2) ─ periodic checkpoints: a hard kill (SIGKILL / TerminateProcess) loses at most
// the last few edits, and the next run names the checkpoint.
#[test]
fn a_hard_kill_loses_little_thanks_to_checkpoints() {
    let dir = scratch("checkpoint-edits");
    let mut m = start(&dir, &["--checkpoint-edits", "3", "--checkpoint-secs", "0"], &[]);
    m.ok("new", json!({}));
    m.ok("execute", json!({"command": "slide.new", "params": {"title": "one"}}));
    m.ok("execute", json!({"command": "slide.new", "params": {"title": "two"}}));
    std::thread::sleep(Duration::from_millis(600));
    assert!(files_with(&dir, ".recovered-").is_empty(), "2 edits: not yet due");
    m.ok("execute", json!({"command": "slide.new", "params": {"title": "three"}}));
    let found = wait_for_file(&dir, ".recovered-");
    assert_eq!(found.len(), 1, "{}", m.stderr());
    // The file is in place a moment before the checkpointer records it.
    let name = found[0].file_name().unwrap().to_str().unwrap().to_string();
    let mut st = m.ok("server_status", json!({}));
    for _ in 0..100 {
        if st["checkpoints"]["files"].to_string().contains(&name) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
        st = m.ok("server_status", json!({}));
    }
    assert_eq!(st["checkpoints"]["every_edits"], 3, "{st}");
    assert!(st["checkpoints"]["files"].to_string().contains(&name), "{st}");
    assert_eq!(st["checkpoints"]["writes"], 1, "{st}");
    assert!(st["recovered_files"].as_array().unwrap().is_empty(), "a live checkpoint is not a recovered file yet: {st}");
    assert!(st["memory"]["rss_bytes"].as_u64().unwrap() > 1024 * 1024, "measured by the OS: {st}");
    assert_eq!(st["memory"]["measured"], true);
    // More edits replace the same checkpoint in place (no pile of files, no OLD_ copies).
    for t in ["four", "five", "six"] {
        m.ok("execute", json!({"command": "slide.new", "params": {"title": t}}));
    }
    // the second checkpoint is written in the background: wait for it as for the first (a fixed 800 ms raced it on a busy runner)
    let mut st = m.ok("server_status", json!({}));
    for _ in 0..250 {
        if st["checkpoints"]["writes"].as_u64().unwrap_or(0) >= 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
        st = m.ok("server_status", json!({}));
    }
    assert_eq!(st["checkpoints"]["writes"], 2, "{st}");
    assert_eq!(files_with(&dir, ".recovered-").len(), 1);
    assert!(files_with(&dir, "OLD_").is_empty());
    let stderr = m.kill();
    let found = files_with(&dir, ".recovered-");
    assert_eq!(found.len(), 1, "{stderr}");
    // The next run names it; it opens with every checkpointed slide.
    let mut m = start(&dir, &[], &[]);
    let st = m.ok("server_status", json!({}));
    let name = found[0].file_name().unwrap().to_str().unwrap().to_string();
    assert!(st["recovered_files"].to_string().contains(&name), "{st}");
    let r = m.ok("open", json!({"path": found[0].to_str().unwrap()}));
    assert_eq!(r["slides"], 7, "{r}");
}

// The time trigger, and a save supersedes the checkpoint.
#[test]
fn checkpoints_follow_time_and_go_once_the_work_is_saved() {
    let dir = scratch("checkpoint-secs");
    let mut m = start(&dir, &["--checkpoint-edits", "0", "--checkpoint-secs", "1"], &[]);
    m.ok("new", json!({}));
    m.ok("execute", json!({"command": "slide.new", "params": {"title": "one edit"}}));
    let t = Instant::now();
    let found = wait_for_file(&dir, ".recovered-");
    assert_eq!(found.len(), 1, "{}", m.stderr());
    assert!(t.elapsed() >= Duration::from_millis(700), "not before the interval");
    m.ok("save", json!({"path": "kept.pptx"}));
    let deadline = Instant::now() + Duration::from_secs(10);
    while found[0].exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!found[0].exists(), "saved: the checkpoint is superseded");
    // Unsaved again: a new checkpoint, named after the file; closing brings that same file up to
    // date (one recovered file for the stretch of work, as in every craft app).
    m.ok("execute", json!({"command": "slide.new", "params": {"title": "after the save"}}));
    let found = wait_for_file(&dir, "kept.recovered-");
    assert_eq!(found.len(), 1, "{}", m.stderr());
    let (ok, stderr) = m.close();
    assert!(ok, "{stderr}");
    assert_eq!(files_with(&dir, "kept.recovered-"), found, "{stderr}");
}

// The round-trip check (item 29.8, owner D2 A): open of a PowerPoint file says what a save would drop, nothing when nothing would.
#[test]
fn open_says_what_a_save_would_drop() {
    let dir = scratch("roundtrip");
    let mut m = start(&dir, &[], &[]);
    m.ok("new", json!({}));
    m.ok("execute", json!({"command": "slide.new", "params": {"layout": "titleAndContent", "title": "Kept", "body": "a"}}));
    m.ok("save", json!({"path": "deck.pptx"}));
    let r = m.ok("open", json!({"path": "deck.pptx"}));
    assert!(r.get("would_drop").is_none() && r.get("save_check").is_none(), "{r}");
    let e = m.err("open", json!({"path": "missing.pptx"}));
    assert_eq!(e["code"], "not_found", "{e}");
    // a large file opens as a job: the job's result says it too
    let r = m.ok("open", json!({"path": "deck.pptx", "async": true}));
    let j = wait_job(&mut m, r["job_id"].as_str().unwrap());
    assert_eq!(j["status"], "done", "{j}");
    assert!(j["result"].get("would_drop").is_none() && j["result"]["documents_touched"]["opened"].is_array(), "{j}");
}

// server_status in the shape every craft app reports.
#[test]
fn server_status_has_the_shared_shape() {
    let dir = scratch("status");
    let mut m = start(&dir, &["--author", "Status Bot"], &[]);
    m.ok("new", json!({}));
    let st = m.ok("server_status", json!({}));
    for k in [
        "server",
        "version",
        "protocol",
        "pid",
        "uptime_ms",
        "author",
        "memory",
        "fonts",
        "roots",
        "documents",
        "current_call",
        "jobs",
        "recovered_files",
        "evicted",
        "checkpoints",
        "limits",
    ] {
        assert!(st.get(k).is_some(), "server_status lacks {k}: {st}");
    }
    for k in ["rss_bytes", "committed_bytes", "limit_bytes", "measured", "source"] {
        assert!(st["memory"].get(k).is_some(), "memory lacks {k}: {st}");
    }
    for k in ["every_edits", "every_secs", "pending_edits", "writes", "files"] {
        assert!(st["checkpoints"].get(k).is_some(), "checkpoints lacks {k}: {st}");
    }
    assert_eq!(st["documents"][0]["active"], true, "{st}");
    assert!(st["fonts"]["faces"].is_number(), "{st}");
}

// Progress notifications for a call that asks for them (`_meta.progressToken`), as in every craft
// app: the value only grows; the message names the stage.
#[test]
fn a_call_with_a_progress_token_gets_progress_notifications() {
    let dir = scratch("progress");
    let mut m = start(&dir, &[], HOOKS);
    m.ok("new", json!({}));
    let id = m.send("tools/call", json!({"name": "inspect", "arguments": {"_delay_ms": 2500}, "_meta": {"progressToken": "tok-1"}}));
    let r = m.recv(id, Duration::from_secs(10));
    assert_eq!(r["result"]["isError"], false, "{r}");
    let notes: Vec<&Value> = m.seen.iter().filter(|n| n["method"] == "notifications/progress" && n["params"]["progressToken"] == "tok-1").collect();
    assert!(notes.len() >= 2, "{:?}", m.seen);
    let values: Vec<f64> = notes.iter().map(|n| n["params"]["progress"].as_f64().unwrap()).collect();
    assert!(values.windows(2).all(|w| w[1] > w[0]), "progress only grows: {values:?}");
    assert!(notes[0]["params"]["message"].as_str().unwrap().contains(" s)"), "{:?}", notes[0]);
}

// (item 29.3) A cut answer is saved whole in the write root, where the platform reads it — not in the system's temp folder.
#[test]
fn a_cut_answer_is_saved_whole_in_the_write_root() {
    let dir = scratch("cut-root");
    let mut m = start(&dir, &[], &[]);
    let root = dir.to_string_lossy().to_string();
    // a tool's error (answered by the worker) and a server error (answered at once: an unknown job)
    for (tool, args) in [("open", json!({"path": format!("{}.pptx", "x".repeat(300_000))})), ("job_status", json!({"job_id": "x".repeat(300_000)}))] {
        let r = m.call(tool, args);
        let path = r["structuredContent"]["result_truncated"]["full_result_path"].as_str().unwrap_or("").to_string();
        assert!(
            path.starts_with(&root) && std::path::Path::new(&path).is_file(),
            "{tool}: the cut error is saved whole in the write root: {}",
            r.to_string().chars().take(400).collect::<String>()
        );
    }
}

// (item 29.3) A call answered at once gets no progress note sent with its answer: the client reads notes after the answer, and
// took each for a call it no longer knew ("Received a progress notification for an unknown token").
#[test]
fn a_quick_call_gets_no_progress_with_its_answer() {
    let dir = scratch("quick-progress");
    let mut m = start(&dir, &[], &[]);
    m.ok("new", json!({}));
    // (a call that runs over a second — the first on a cold machine — is told progress while it runs: that is right; what must
    // not happen is a note after the answer: in the order received, each call's notes come before its answer, a later call
    // reading any late)
    let mut ids = Vec::new();
    for i in 0..5 {
        let id = m.send("tools/call", json!({"name": "inspect", "arguments": {}, "_meta": {"progressToken": format!("quick-{i}")}}));
        let r = m.recv(id, Duration::from_secs(10));
        assert_eq!(r["result"]["isError"], false, "{r}");
        ids.push(id);
    }
    m.ok("server_status", json!({}));
    let answered_at = |id: u64| m.seen.iter().position(|v| v["id"] == json!(id)).unwrap();
    for (at, n) in m.seen.iter().enumerate() {
        if n["method"] != "notifications/progress" {
            continue;
        }
        if let Some(k) = n["params"]["progressToken"].as_str().and_then(|t| t.strip_prefix("quick-")).and_then(|k| k.parse::<usize>().ok()) {
            assert!(at < answered_at(ids[k]), "a progress note for call {k} came after its answer: {n}");
        }
    }
}
