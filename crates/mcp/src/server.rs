//! JSON-RPC 2.0 framing and the MCP lifecycle / tools / resources methods, with the WHIQ
//! "no dead stops" contract on every tool call: structured errors, forgiving names and
//! arguments, jobs for long work, auto-save of work that would be lost, trimmed results,
//! `OLD_` renames instead of silent overwrites, and the caller's name on what it changes.

use std::io::{BufRead, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use serde_json::{Value, json};

use crate::backend::Backend;
use crate::contract::{self, ErrorContext, ToolError, code};
use crate::state::{Config, DocSnapshot, Evicted, Shared};
use crate::tools::{ToolResult, call_tool, tool_definitions};

/// The MCP revision we implement.
pub const PROTOCOL_VERSION: &str = "2025-06-18";
const SUPPORTED_VERSIONS: &[&str] = &[PROTOCOL_VERSION, "2025-03-26", "2024-11-05"];

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INTERNAL_ERROR: i64 = -32603;
const RESOURCE_NOT_FOUND: i64 = -32002;

const INSTRUCTIONS: &str = "DeckCraft is a presentation app (a PowerPoint clone). Coordinates are points on the \
current slide (y down; the default 16:9 slide is 960×540). Tools: new, open, save (any \
format: PowerPoint and .deckcraft save the presentation, pictures, PDF, GIF and outline write a copy), close; inspect (the deck, or \
one slide's shapes with `slide`), export_markdown (its text), render (a slide as a picture); execute and batch run commands; \
server_status, job_status, cancel. Every other action is a command: list_commands finds the ids and their params, execute runs \
one (`slide` makes a slide current first), batch runs many in one call. Typical flow: new → batch [slide.new {layout: \
\"titleAndContent\", title, body}, shape.insert {preset, rect: [x, y, w, h], text, fill, line}, insert.textBox {rect, text, size, \
color, align}, insert.picture {path, x, y, w}, insert.table {rows, cols, data}, insert.chart {type, categories, series}] → inspect \
{slide} to read back ids, boxes and text → render to look at the result → save. Shape ids are looked up on the current slide. An \
inserted shape is selected; edit.select {ids: […]} selects others. format.* acts on the selected text or shapes; format.shape styles \
a shape's fill, outline and text in one step; shape.fill, shape.line and the other commands whose params list `ids` act on those \
shapes, else on the selected ones. Other common ones: text.find {text} (each match's shape and paragraph) · text.replace {text, \
with} (every match) · text.set {id, text} · slide.notes {text, index?} · slide.delete {indices} · edit.delete {ids} · \
shape.sizePosition {ids, x?, y?, w?, h?} (a picture keeps its aspect ratio unless lockAspect: false) · chart.type {id, type} · \
chart.data {id, categories?, series: [{name, values}]} · chart.options {id, title?, legend?} · shape.freeform {points, smooth?} · \
draw.ink {points, tool?} · design.adoptTemplate {path}. To mark up a picture, shape.insert, insert.textBox and shape.freeform take \
`percentOf: <picture id>`: the rect or points are then in percent of that picture's box — e.g. one batch: \
[{command:\"shape.insert\", params:{preset:\"rect\", percentOf:7, rect:[10,40,20,10], text:\"Laydown\"}}, {command:\"shape.fill\", \
params:{none:true}}, {command:\"shape.line\", params:{color:\"#C53030\"}}, {command:\"format.color\", params:{color:\"#C53030\"}}, \
{command:\"shape.insert\", params:{preset:\"line\", \
percentOf:7, rect:[5,60,90,30]}}, {command:\"shape.line\", params:{color:\"#C53030\", tail:\"triangle\"}}, {command:\"insert.textBox\", \
params:{percentOf:7, rect:[40,92,30,6], text:\"Delivery route\"}}] (a line runs from its rect's top-left to bottom-right, flip: \"v\" from \
bottom-left; it holds no text: its label is a text box; a shape's text keeps the theme's colour, white on an accent fill, so with \
fill none set its text colour with format.color). list_commands {query: \"chart.\"} gives a family's full \
params (query: the whole list is long). Every answer \
names in `documents_touched` the presentations the call opened, closed, saved or changed; open of a PowerPoint file says in \
`would_drop` what a save would lose, when anything.";

const CONTRACT: &str = "Contract: no call is a dead stop. Every error has `code`, `reason` and `next_step` \
(structuredContent.error). `busy` comes with `retry_after_ms`; long work (a very large open, a copy of many slides, \
any call past --job-after-ms) returns a `job_id`: poll job_status (status, progress, stage; the result \
is kept; cancel stops it). Unsaved work is auto-saved to `<name>.recovered-<stamp>.<ext>` in the write root \
when the server must close it (idle, memory, SIGTERM, a crash, evict) and the next answer names the file (`recovered_files`). \
One answer holds at most 131,072 characters: a reading tool's answer over it comes `truncated` with `continue_from` (pass it back for the rest); any other answer over it is cut by structure and saved whole to the file `result_truncated` names — a tool that changes the presentation is never called again for the rest. Saving never silently replaces a \
file: the old one becomes OLD_<name> unless `overwrite: true`. An argument a tool does not take is refused, naming the closest. \
`document` names the presentation a call acts on \
(the handle new and open return; default the active one).";

/// Resource URIs.
pub const DOC_URI: &str = "deckcraft://document";
pub const COMMANDS_URI: &str = "deckcraft://commands";

/// An MCP server bound to one backend.
/// The arguments of the test hooks (`--test-hooks`): read by the server, never a tool's.
const TEST_HOOK_ARGS: &[&str] = &["_panic", "_delay_ms"];

pub struct Server {
    backend: Box<dyn Backend>,
    initialized: bool,
    shared: Arc<Shared>,
}

fn response(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn error(id: Value, code: i64, message: impl Into<String>) -> Value {
    let message = message.into();
    // WHIQ: protocol errors carry the contract's code / reason / next step too (as in every craft app).
    let (kind, next) = match code {
        PARSE_ERROR | INVALID_REQUEST => (code::INVALID_REQUEST, "send one JSON-RPC 2.0 object per line"),
        METHOD_NOT_FOUND => (code::NOT_FOUND, "use initialize, tools/list, tools/call, resources/list, resources/read or ping"),
        RESOURCE_NOT_FOUND => (code::NOT_FOUND, "resources/list names the resources"),
        INVALID_PARAMS => (code::INVALID_ARGUMENT, "check the request's params"),
        _ => (code::INTERNAL, "send the request again"),
    };
    let data = ToolError::new(kind, message.clone(), next).to_value();
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message, "data": data}})
}

/// WHIQ: a batch's failed steps carry the contract's error object (`{code, reason, next_step}`), not
/// only the engine's message.
fn structured_steps(steps: &mut [Value], cx: &ErrorContext<'_>) {
    for step in steps.iter_mut() {
        if let Some(msg) = step.get("error").and_then(Value::as_str) {
            let cmd = step.get("command").and_then(Value::as_str).unwrap_or_default();
            step["error"] = contract::classify(&format!("{cmd}: {msg}"), cx).to_value();
        }
    }
}

/// WHIQ: the handle a presentation is named by (`document: "doc-<uid>"`), the same while it is open.
pub fn handle_of(uid: u64) -> String {
    format!("doc-{uid}")
}

/// WHIQ: tools that open or start a presentation (it becomes the active one; the answer names its
/// `document` handle).
pub const OPENS_DOCUMENT: &[&str] = &["open", "new"];

/// A successful tool answer before it is shaped into a `CallToolResult`.
struct Outcome {
    value: Value,
    /// A rendered PNG (base64) to return as an image block.
    image: Option<String>,
    warnings: Vec<String>,
}

impl Outcome {
    fn new(value: Value) -> Self {
        Outcome { value, image: None, warnings: vec![] }
    }
}

pub(crate) fn tool_names() -> Vec<&'static str> {
    static NAMES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    NAMES
        .get_or_init(|| tool_definitions().iter().filter_map(|t| t.get("name").and_then(Value::as_str).map(String::from)).collect())
        .iter()
        .map(String::as_str)
        .collect()
}

fn tool_def(name: &str) -> Option<Value> {
    static DEFS: std::sync::OnceLock<Vec<Value>> = std::sync::OnceLock::new();
    DEFS.get_or_init(tool_definitions).iter().find(|t| t.get("name").and_then(Value::as_str) == Some(name)).cloned()
}

/// Tools that act on an open presentation.
fn needs_document(name: &str, args: &Value) -> bool {
    match name {
        "list_commands" | "new" | "open" | "server_status" | "job_status" | "evict" | "cancel" | "select_tool" | "screenshot" | "call_app" => false,
        "execute" => !args.get("command").and_then(Value::as_str).is_some_and(command_needs_no_document),
        // WHIQ: a file named by `path` is read for the window, without an open presentation.
        "render_preview" | "export_markdown" => args.get("path").and_then(Value::as_str).is_none_or(|p| p.trim().is_empty()),
        "batch" => !args
            .get("commands")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
            .and_then(|c| c.get("command"))
            .and_then(Value::as_str)
            .is_some_and(command_needs_no_document),
        _ => true,
    }
}

fn command_needs_no_document(id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    id.starts_with("file.new")
        || id.starts_with("file.open")
        || id.starts_with("file.adopt")
        || id.starts_with("file.templates")
        || id.starts_with("file.recovery")
        || id.starts_with("app.")
}

/// The array a tool's `offset` / `limit` page through.
fn page_pointer(name: &str, args: &Value) -> Option<&'static str> {
    match name {
        "list_commands" => Some("/items"),
        "inspect" if args.get("slide").is_some_and(|v| !v.is_null()) => Some("/shapes"),
        "inspect" => Some("/slides"),
        _ => None,
    }
}

/// WHIQ (item 29.8): an open presentation as a call's answer compares it before and after the call.
struct DocMark {
    uid: u64,
    path: Option<String>,
    doc: Arc<deckcraft_engine::model::Presentation>,
    saves: u64,
}

/// (item 29.8) What a call did to the open presentations, from their marks before and after it: `{opened: [{document, path}], closed, saved: [{document,
/// path}], changed}`, each only when not empty; None when nothing. A presentation's content is replaced, never edited in place, while a
/// mark holds it, so a changed one is a different `doc`.
fn touched(before: &[DocMark], after: &[DocMark]) -> Option<Value> {
    let (mut opened, mut closed, mut saved, mut changed) = (vec![], vec![], vec![], vec![]);
    for d in after {
        match before.iter().find(|o| o.uid == d.uid) {
            Some(o) => {
                if d.saves > o.saves {
                    saved.push(json!({"document": handle_of(d.uid), "path": d.path.as_deref().map(absolute)}));
                }
                if !Arc::ptr_eq(&o.doc, &d.doc) {
                    changed.push(json!(handle_of(d.uid)));
                }
            }
            None => opened.push(json!({"document": handle_of(d.uid), "path": d.path.as_deref().map(absolute)})),
        }
    }
    for o in before {
        if !after.iter().any(|d| d.uid == o.uid) {
            closed.push(json!(handle_of(o.uid)));
        }
    }
    let mut v = serde_json::Map::new();
    for (k, l) in [("opened", opened), ("closed", closed), ("saved", saved), ("changed", changed)] {
        if !l.is_empty() {
            v.insert(k.into(), Value::Array(l));
        }
    }
    (!v.is_empty()).then_some(Value::Object(v))
}

/// The formats `save` saves the presentation in (it is on that file after); any other is a copy.
const SAVES: &[&str] = &["pptx", "potx", "ppsx", "pptm", "potm", "ppsm", "deckcraft"];

/// The format a `save` writes: `format`, else the path's extension (a path without one is a .deckcraft, as a save always took it;
/// an extension DeckCraft does not write goes to the copy, which refuses it in words); None without either (a save where it is).
fn save_format(args: &Value) -> Option<String> {
    if let Some(f) = args.get("format").and_then(Value::as_str).filter(|f| !f.trim().is_empty()) {
        return Some(f.to_ascii_lowercase());
    }
    let path = args.get("path").and_then(Value::as_str).filter(|p| !p.trim().is_empty())?;
    let ext = std::path::Path::new(path).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if ext.is_empty() || SAVES.contains(&ext.as_str()) {
        return Some(deckcraft_engine::cmd::file::format_for_path(path).to_string());
    }
    Some(ext)
}

/// Whether a `save` with these arguments writes a copy (a picture, PDF, GIF or outline: the export, a job of its own when large)
/// rather than saving the presentation.
pub(crate) fn save_is_copy(args: &Value) -> bool {
    save_format(args).is_some_and(|f| !SAVES.contains(&f.as_str()))
}

/// The `save` arguments only a copy reads.
const COPY_ONLY: &[&str] = &[
    "slide",
    "all",
    "scale",
    "layout",
    "perPage",
    "dpi",
    "raster",
    "slides",
    "includeHidden",
    "textLayer",
    "frame",
    "paper",
    "orientation",
    "width",
    "secondsPerSlide",
    "loop",
];

/// (item 29.8, owner D2 A) What a save would drop from the PowerPoint file at `path`, measured on `doc` (the presentation read from it,
/// saved to a scratch file in the spill folder and compared part by part; the file and the open presentations are untouched): None
/// when nothing would. Only PowerPoint packages are checked.
fn would_drop(path: &str, doc: &deckcraft_engine::model::Presentation) -> Result<Option<Value>, String> {
    let fmt = deckcraft_engine::cmd::file::format_for_path(path);
    if !deckcraft_engine::pptx::is_package(fmt) {
        return Ok(None);
    }
    let mut before = deckcraft_engine::io::open_file(path)?;
    // a file that is not a package has no parts to keep
    let mut magic = [0u8; 4];
    if std::io::Read::read_exact(&mut before, &mut magic).is_err() || &magic != b"PK\x03\x04" {
        return Ok(None);
    }
    let before = deckcraft_engine::io::open_file(path)?;
    let dir = deckcraft_engine::model::spill::spill_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let scratch = dir.join(format!(
        "roundtrip-{}-{}.{fmt}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
    ));
    let r = (|| {
        let mut f = std::fs::File::create(&scratch).map_err(|e| format!("{}: {e}", scratch.display()))?;
        {
            let mut w = std::io::BufWriter::with_capacity(1 << 20, &mut f);
            deckcraft_engine::pptx::export_into(doc, fmt, &mut w, &mut |_, _, _| deckcraft_engine::task::check().is_ok())
                .map_err(|e| e.to_string())?;
            std::io::Write::flush(&mut w).map_err(|e| e.to_string())?;
        }
        let after = std::fs::File::open(&scratch).map_err(|e| format!("{}: {e}", scratch.display()))?;
        crate::roundtrip::compare_readers(std::io::BufReader::new(before), std::io::BufReader::new(after))
    })();
    let _ = std::fs::remove_file(&scratch);
    let v = r.map_err(|e| format!("{path}: {e}"))?;
    Ok((v["lossless"] != true).then(|| v["problems"].clone()))
}

/// `would_drop` (or `save_check`, when the check could not be made) on an open's answer.
pub(crate) fn add_save_check(v: &mut Value, path: &str, doc: &deckcraft_engine::model::Presentation) {
    if !v.is_object() {
        return;
    }
    match would_drop(path, doc) {
        Ok(None) => {}
        Ok(Some(problems)) => {
            v["would_drop"] = problems;
            v["next_step"] = json!("a save would drop what would_drop lists: tell the user before editing, or keep the original file");
        }
        Err(e) => v["save_check"] = json!(format!("what a save would drop could not be checked: {e}")),
    }
}

/// `path` made absolute against the working folder (the write root under the automation roots).
fn absolute(path: &str) -> String {
    std::path::absolute(path).map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|_| path.to_string())
}

/// `server_status` from the shared state alone, so it answers while the worker is busy.
pub fn status_value(shared: &Shared) -> Value {
    let c = &shared.config;
    let docs: Vec<Value> = shared
        .docs()
        .iter()
        .enumerate()
        .map(
            |(i, d)| json!({"document": handle_of(d.uid), "index": i, "name": d.title, "title": d.title, "path": d.path, "slides": d.slides, "dirty": d.dirty, "active": d.active}),
        )
        .collect();
    let current = shared.current().map(|(t, ms)| {
        let job = crate::state::lock(&shared.current_request).as_ref().and_then(|(_, j)| j.clone());
        let mut v = json!({"tool": t, "job_id": job, "elapsed_ms": ms});
        let p = shared
            .current_progress()
            .unwrap_or_else(|| json!({"progress": 0.0, "stage": t, "steps": {"done": 0, "total": 0}, "stages": [t], "cancelling": false}));
        if let (Some(o), Value::Object(p)) = (v.as_object_mut(), p) {
            o.extend(p);
        }
        v
    });
    json!({
        "server": "deckcraft",
        "version": env!("CARGO_PKG_VERSION"),
        "protocol": PROTOCOL_VERSION,
        "backend": crate::state::lock(&shared.backend_description).clone(),
        "pid": std::process::id(),
        "uptime_ms": shared.started.elapsed().as_millis() as u64,
        "author": c.author,
        "memory": crate::state::memory_value(c.max_memory_mb),
        "fonts": fonts_value(),
        "checkpoints": crate::checkpoint::status(shared),
        "roots": {"read": c.read_root.as_ref().map(|p| p.display().to_string()), "write": c.write_root.as_ref().map(|p| p.display().to_string())},
        "documents": docs,
        "jobs": shared.jobs_value(),
        "current_call": current,
        "idle_ms": shared.idle_for().as_millis() as u64,
        "calls": shared.calls.load(std::sync::atomic::Ordering::Relaxed),
        "busy_replies": shared.busy_replies.load(std::sync::atomic::Ordering::Relaxed),
        "recovered_files": shared.recovered().iter().map(crate::state::Recovered::to_value).collect::<Vec<_>>(),
        "evicted": shared.evicted().iter().map(Evicted::to_value).collect::<Vec<_>>(),
        "limits": {
            "max_answer_chars": crate::answer_cap::MAX_ANSWER_CHARS,
            "max_image_bytes": c.max_image_bytes,
            "max_memory_mb": c.max_memory_mb,
            "busy_after_ms": c.busy_after_ms,
            "job_after_ms": c.job_after_ms,
            "open_job_bytes": c.open_job_bytes,
            "export_job_slides": c.export_job_slides,
            "idle_evict_secs": c.idle_evict_secs,
            "old_copies": c.keep_old,
        },
    })
}

/// The fonts this build embeds (craft-fonts), in the shape every craft app reports.
fn fonts_value() -> Value {
    let all = deckcraft_fonts::CRAFT_FONTS;
    let mut families: Vec<&str> = Vec::new();
    for f in all {
        if !families.contains(&f.family) {
            families.push(f.family);
        }
    }
    let arabic = all.iter().find(|f| f.scripts.contains(&"Arab")).map(|f| f.family);
    // (point 154: a new deck's font is Calibri, drawn with Carlito)
    let default = ["Carlito", "Inter"]
        .iter()
        .find_map(|d| families.iter().find(|f| *f == d).copied())
        .or_else(|| all.iter().find(|f| f.scripts == ["Latn"]).map(|f| f.family));
    json!({"source": "craft-fonts", "faces": all.len(), "families": families, "default": default, "arabic": arabic})
}

impl Server {
    pub fn new(backend: Box<dyn Backend>) -> Self {
        Self::with_config(backend, Config::default())
    }

    pub fn with_config(backend: Box<dyn Backend>, config: Config) -> Self {
        let shared = Shared::new(config);
        *crate::state::lock(&shared.backend_description) = backend.describe();
        let mut s = Self { backend, initialized: false, shared };
        s.update_status();
        s
    }

    pub fn backend(&mut self) -> &mut dyn Backend {
        self.backend.as_mut()
    }

    /// The state shared with the runtime's threads.
    pub fn shared(&self) -> Arc<Shared> {
        Arc::clone(&self.shared)
    }

    /// Whether the client has sent `notifications/initialized`.
    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    /// Serve newline-delimited JSON-RPC until `input` closes, with the contract's runtime: calls run
    /// on a worker, waiting calls are answered `busy`, `server_status` / `job_status` answer at once,
    /// idle or memory eviction, auto-save on SIGTERM and at the end of input. Logs go to stderr only.
    pub fn serve(self, input: impl BufRead + Send + 'static, output: impl Write + Send + 'static) -> std::io::Result<()> {
        crate::runtime::serve(self, input, output)
    }

    /// Handle one line; returns the reply line (None for notifications and blank lines).
    pub fn handle_line(&mut self, line: &str) -> Option<String> {
        let line = line.trim();
        if line.is_empty() {
            return None;
        }
        let reply = match serde_json::from_str::<Value>(line) {
            Ok(Value::Array(batch)) => {
                // Batches were removed in 2025-06-18; still answer older clients sensibly.
                if batch.is_empty() {
                    Some(error(Value::Null, INVALID_REQUEST, "empty batch"))
                } else {
                    let replies: Vec<Value> = batch.into_iter().filter_map(|m| self.handle(m)).collect();
                    (!replies.is_empty()).then_some(Value::Array(replies))
                }
            }
            Ok(msg) => self.handle(msg),
            Err(e) => Some(error(Value::Null, PARSE_ERROR, format!("parse error: {e}"))),
        };
        reply.map(|r| r.to_string())
    }

    /// Handle one JSON-RPC message; `None` for notifications and responses.
    pub fn handle(&mut self, msg: Value) -> Option<Value> {
        let Value::Object(o) = &msg else { return Some(error(Value::Null, INVALID_REQUEST, "message must be an object")) };
        let id = o.get("id").cloned();
        let Some(method) = o.get("method").and_then(Value::as_str) else {
            // A response to a server→client request (we send none): ignore. Anything else is invalid.
            if o.contains_key("result") || o.contains_key("error") {
                return None;
            }
            return Some(error(id.unwrap_or(Value::Null), INVALID_REQUEST, "missing `method`"));
        };
        let params = o.get("params").cloned().unwrap_or(Value::Null);
        let Some(id) = id else {
            self.notification(method);
            return None;
        };
        if !(id.is_string() || id.is_number()) {
            return Some(error(Value::Null, INVALID_REQUEST, "`id` must be a string or number"));
        }
        Some(match self.request(method, &params) {
            Ok(r) => response(id, r),
            Err((code, m)) => error(id, code, m),
        })
    }

    fn notification(&mut self, method: &str) {
        match method {
            "notifications/initialized" => self.initialized = true,
            "notifications/cancelled" | "notifications/progress" | "notifications/roots/list_changed" => {}
            other => log::debug!("ignoring notification {other}"),
        }
    }

    fn request(&mut self, method: &str, params: &Value) -> Result<Value, (i64, String)> {
        match method {
            "initialize" => {
                let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL_VERSION);
                let version = if SUPPORTED_VERSIONS.contains(&asked) { asked } else { PROTOCOL_VERSION };
                let recovered = self.shared.recovered();
                let found = if recovered.is_empty() {
                    String::new()
                } else {
                    // (item 26, rule 3: the first 25 and how many there are — it showed 5 with no word of the rest)
                    format!(
                        " {} recovered file(s) are waiting: {}{} (open on one to continue that work).",
                        recovered.len(),
                        recovered.iter().take(crate::answer_cap::LISTED).map(|r| r.path.as_str()).collect::<Vec<_>>().join(", "),
                        if recovered.len() > crate::answer_cap::LISTED { "; server_status lists every one" } else { "" }
                    )
                };
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {}, "resources": {}},
                    "serverInfo": {"name": "deckcraft", "title": "DeckCraft", "version": env!("CARGO_PKG_VERSION"), "websiteUrl": deckcraft_engine::links::APP_PAGE},
                    "instructions": format!(
                        "{INSTRUCTIONS} {CONTRACT}{found} Backend: {}. Community: {} (Discord), {} (app page), {} (source). The `app.links` command returns these links.",
                        self.backend.describe(),
                        deckcraft_engine::links::DISCORD,
                        deckcraft_engine::links::APP_PAGE,
                        deckcraft_engine::links::GITHUB
                    ),
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": crate::tools::listed_tools(self.backend.has_ui())})),
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).ok_or((INVALID_PARAMS, "missing tool `name`".to_string()))?;
                let args = params.get("arguments").cloned().unwrap_or(Value::Null);
                Ok(self.call(name, &args))
            }
            "resources/list" => Ok(json!({"resources": [
                {"uri": DOC_URI, "name": "document", "title": "Active document", "description": "Slides (titles, layouts, shapes), sections, theme, media and selection of the active presentation (document.inspect)", "mimeType": "application/json"},
                {"uri": COMMANDS_URI, "name": "commands", "title": "Commands", "description": "Every command: id, label, menu path, shortcut, params, enabled (engine.commands)", "mimeType": "application/json"},
            ]})),
            "resources/templates/list" => Ok(json!({"resourceTemplates": []})),
            "resources/read" => {
                let uri = params.get("uri").and_then(Value::as_str).ok_or((INVALID_PARAMS, "missing `uri`".to_string()))?;
                let v = match uri {
                    DOC_URI => self.backend.call("document.inspect", json!({})),
                    COMMANDS_URI => self.backend.call("engine.commands", json!({})),
                    _ => return Err((RESOURCE_NOT_FOUND, format!("resource not found: {uri}"))),
                }
                .map_err(|e| (INTERNAL_ERROR, e))?;
                Ok(json!({"contents": [{"uri": uri, "mimeType": "application/json", "text": serde_json::to_string_pretty(&v).unwrap_or_default()}]}))
            }
            other => Err((METHOD_NOT_FOUND, format!("method not found: {other}"))),
        }
    }

    // ── the contract's tool call ─────────────────────────────────────────────────────────────

    fn error_context<'a>(&mut self, tool: &'a str) -> ErrorContext<'a> {
        let c = &self.shared.config;
        ErrorContext {
            tool,
            read_root: c.read_root.as_ref().map(|p| p.display().to_string()),
            write_root: c.write_root.as_ref().map(|p| p.display().to_string()),
            slide_count: self.backend.session().and_then(|s| s.active().map(|d| d.doc.slides.len())),
        }
    }

    fn has_document(&mut self) -> bool {
        match self.backend.session() {
            Some(s) => s.active().is_some(),
            None => true,
        }
    }

    /// One `tools/call`: never panics, never hangs on purpose, always says what to do next.
    pub fn call(&mut self, raw_name: &str, raw_args: &Value) -> Value {
        self.shared.touch();
        self.shared.calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.adopt_pending();
        let names = tool_names();
        let name: &'static str = match contract::resolve_tool(raw_name, &names) {
            Ok(n) => n,
            Err(close) => {
                let e = ToolError::new(
                    code::NOT_FOUND,
                    format!("unknown tool `{raw_name}`"),
                    format!("call tools/list for the tool names; closest: {}", close.join(", ")),
                )
                .with("closest", json!(close));
                return self.finish(raw_name, &json!({}), Err(e), vec![], vec![]);
            }
        };
        let mut warnings = vec![];
        // Arguments that are not an object can't be understood (as in every craft app).
        if !raw_args.is_object() && !raw_args.is_null() {
            let e = ToolError::new(
                code::INVALID_ARGUMENT,
                format!("arguments must be a JSON object, got {}", if raw_args.is_array() { "an array" } else { "a single value" }),
                format!("send the arguments of `{name}` as an object, e.g. {{\"path\": \"deck.pptx\"}} (tools/list has its schema)"),
            );
            return self.finish(name, &json!({}), Err(e), warnings, vec![]);
        }
        let schema = tool_def(name).and_then(|d| d.get("inputSchema").cloned()).unwrap_or(json!({}));
        // (`_panic` and `_delay_ms` are test hooks, read below when the hooks are on; they are not the tool's arguments)
        let hooked;
        let checked = match raw_args.as_object() {
            Some(o) if self.shared.config.test_hooks && TEST_HOOK_ARGS.iter().any(|k| o.contains_key(*k)) => {
                let mut o = o.clone();
                for k in TEST_HOOK_ARGS {
                    o.remove(*k);
                }
                hooked = Value::Object(o);
                &hooked
            }
            _ => raw_args,
        };
        let norm = contract::normalize_args(name, &schema, checked);
        warnings.extend(norm.warnings);
        if let Some(e) = norm.error {
            return self.finish(name, &json!({}), Err(e), warnings, vec![]);
        }
        let mut args = norm.args;
        let caller =
            args.as_object_mut().and_then(|o| o.remove("caller")).and_then(|v| v.as_str().map(str::to_string)).filter(|c| !c.trim().is_empty());
        let overwrite = !self.shared.config.keep_old || args.get("overwrite").and_then(Value::as_bool).unwrap_or(false);
        // (a job of its own — an open, a save that writes a copy — takes the delay on the job's thread)
        let own_job = name == "open" || (name == "save" && save_is_copy(raw_args));
        let delay_ms =
            if self.shared.config.test_hooks && !own_job { raw_args.get("_delay_ms").and_then(Value::as_u64).unwrap_or(0).min(60_000) } else { 0 };
        // Contract tests only: jobs (open, export) take their delay on the job thread.
        if self.shared.config.test_hooks
            && own_job
            && let (Some(d), Some(o)) = (raw_args.get("_delay_ms").cloned(), args.as_object_mut())
        {
            o.insert("_delay_ms".into(), d);
        }

        // Gates: a document the server closed, a document still opening.
        if needs_document(name, &args) && !self.has_document() {
            // WHIQ: a save is never lost to an eviction. The work the server auto-saved when it
            // closed the presentation (or the unchanged original) is written where the save asks,
            // byte for byte, without opening it again.
            // The presentation the call names (the last closed, when it names none).
            let want = args.get("document").and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_u64().map(handle_of)));
            let all = self.shared.evicted();
            let chosen = match &want {
                Some(h) => all.iter().find(|e| &e.handle == h).cloned(),
                None => all.last().cloned(),
            };
            if let (Some(h), None) = (&want, &chosen)
                && name == "save"
            {
                let had: Vec<&str> = all.iter().map(|e| e.handle.as_str()).collect();
                let e = ToolError::new(
                    code::FAILED,
                    format!("no presentation closed by the eviction has the handle `{h}` (they were: {})", had.join(", ")),
                    "use one of those handles, or open the recovered file",
                );
                return self.finish(name, &args, Err(e), warnings, vec![]);
            }
            if let Some(ev) = chosen.clone()
                && let Some(r) = self.save_evicted(name, &args, &ev)
            {
                return self.finish(name, &args, r, warnings, vec![]);
            }
            if let Some(ev) = chosen.as_ref().or(all.last()) {
                let reopen = ev.reopen_path().unwrap_or_default().to_string();
                let e = ToolError::new(
                    code::EVICTED,
                    format!("the presentation `{}` was closed by the server ({}) to free resources", ev.title, ev.reason),
                    match &ev.recovered {
                        Some(_) => format!("your work is auto-saved at {reopen}; call open {{path: \"{reopen}\"}} again on it"),
                        None => format!("it had no unsaved changes; call open {{path: \"{reopen}\"}} to carry on"),
                    },
                )
                .with("recovered_path", json!(ev.recovered))
                .with("original_path", json!(ev.original));
                return self.finish(name, &args, Err(e), warnings, vec![]);
            }
            if let Some((job, progress, elapsed)) = self.shared.running_open() {
                let retry = crate::state::retry_hint(elapsed, progress);
                let e = ToolError::new(
                    code::BUSY,
                    format!("a presentation is still opening ({job}, {}%)", (progress * 100.0).round()),
                    format!("retry in {retry} ms, or poll job_status {{job_id: \"{job}\"}}"),
                )
                .with("retry_after_ms", json!(retry))
                .with("job_id", json!(job));
                return self.finish(name, &args, Err(e), warnings, vec![]);
            }
        }

        // WHIQ: `document` names the presentation a call acts on; the active one comes back after it.
        let target = args.get("document").and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_u64().map(handle_of)));
        // (item 29.8) the active presentation before the call, for the answer's `active` when the call leaves another active
        let active_before = self.active_handle();
        let mut restore = None;
        if let Some(h) = target.filter(|_| !OPENS_DOCUMENT.contains(&name)) {
            let before = self.active_handle();
            match self.select_handle(&h) {
                Ok(()) => restore = before,
                Err(_) if self.backend.session().is_none() => {
                    let e = ToolError::new(
                        code::NOT_AVAILABLE,
                        "document handles exist in the in-process server only",
                        "leave out `document`: the call acts on the app's active presentation",
                    );
                    return self.finish(name, &args, Err(e), warnings, vec![]);
                }
                Err(open) => {
                    let e = ToolError::new(
                        code::NOT_FOUND,
                        format!("no open presentation has the handle `{h}` (closed, evicted or never opened)"),
                        "use a handle from server_status `documents`, or open the file again with open",
                    )
                    .with("closest", json!(contract::closest(&h, open.iter().map(String::as_str), contract::CLOSEST)))
                    .with("open_documents", json!(open));
                    return self.finish(name, &args, Err(e), warnings, vec![]);
                }
            }
        }

        // Who is calling: comments and the saved file carry the name.
        // (item 26: a call without `caller` and no --author kept the previous call's caller as the author; it is the default now,
        // "Presenter", as the tool's description says)
        let author = caller.clone().or_else(|| Some(self.shared.config.author.clone()).filter(|a| !a.is_empty()));
        if let Some(s) = self.backend.session() {
            s.prefs.author = author.clone().unwrap_or_else(|| deckcraft_engine::Prefs::default().author);
        }

        let crash = self.shared.config.test_hooks && raw_args.get("_panic").and_then(Value::as_bool) == Some(true);
        let run = |me: &mut Self| -> Result<Outcome, ToolError> {
            // Contract tests only: slow work with a safe point every 20 ms.
            let steps = delay_ms / 20;
            for k in 0..steps {
                std::thread::sleep(std::time::Duration::from_millis(20));
                if let Err(e) = deckcraft_engine::task::step(k as usize, steps as usize) {
                    let cx = me.error_context(name);
                    return Err(contract::classify(&e.to_string(), &cx));
                }
            }
            let r = me.dispatch(name, &args, author.as_deref(), overwrite);
            if crash {
                // Contract tests only (DECKCRAFT_MCP_TEST_HOOKS=1): an internal failure after the
                // call did its work.
                std::panic::resume_unwind(Box::new(String::from("test hook: _panic")));
            }
            r
        };
        // WHIQ (owner, 2026-11-05): the presentations as the call found them, put back if it panics.
        let before = self.backend.session().map(|s| crate::rollback::Before::take(s));
        // (item 29.8) and as marks, for the answer's documents_touched
        let marks_before = self.doc_marks();
        // The call's task: `cancel` (answered by the reader) stops it at its next safe point.
        let task = deckcraft_engine::task::Task::new();
        self.shared.set_current_task(Some(task.clone()));
        let caught = catch_unwind(AssertUnwindSafe(|| {
            deckcraft_engine::task::scope(task.clone(), || {
                if overwrite || matches!(name, "server_status" | "job_status" | "cancel") {
                    (run(self), vec![])
                } else {
                    deckcraft_engine::io::keep_previous(|| run(self))
                }
            })
        }));
        self.shared.set_current_task(None);
        let (outcome, renamed) = match caught {
            Ok(r) => r,
            Err(payload) => {
                let msg = deckcraft_engine::guard::panic_message(payload.as_ref());
                let roots = self.backend.automation_roots();
                // Nothing of the call stays: the presentations go back as it found them, then the
                // active one is auto-saved.
                // Undone only when there was a snapshot to put back (a connected app has no in-process session).
                let (undone, saved) = match (before, self.backend.session()) {
                    (Some(before), Some(s)) => {
                        before.restore(s);
                        (true, crate::autosave::save_session(s, &self.shared, roots.as_ref(), "panic", true, true))
                    }
                    _ => (false, vec![]),
                };
                let at = saved.first().map(|r| r.path.clone());
                let state = if undone {
                    "nothing of this call was applied (the presentation is as it was before it)"
                } else {
                    // A connected app (no in-process session): nothing could be put back.
                    "the presentation may hold part of it: inspect it before going on"
                };
                let e = ToolError::new(
                    code::INTERNAL,
                    format!("internal error while running `{name}`: {state}. Cause: {msg}"),
                    match &at {
                        Some(p) => format!("your work is auto-saved at {p}; send the call again, or open that file if the server restarts"),
                        None => "send the call again; server_status shows the server's state".into(),
                    },
                )
                .with("recovered_path", json!(at))
                .with("rolled_back", json!(undone));
                (Err(e), vec![])
            }
        };
        let renamed: Vec<Value> = renamed.iter().map(|r| json!({"path": absolute(&r.path), "previous": absolute(&r.previous)})).collect();
        // Paths in answers are absolute, so the agent knows where a relative name landed.
        let outcome = outcome.map(|mut o| {
            if matches!(name, "save" | "render" | "execute")
                && let Some(p) = o.value.get("path").and_then(Value::as_str).map(absolute)
            {
                o.value["path"] = json!(p);
            }
            // WHIQ: a presentation opened or started is named by its handle (the window index stays as `index`).
            if OPENS_DOCUMENT.contains(&name)
                && o.value.get("job_id").is_none()
                && let (Some(h), Some(v)) = (self.active_handle(), o.value.as_object_mut())
            {
                if let Some(i) = v.remove("document") {
                    v.insert("index".into(), i);
                }
                v.insert("document".into(), json!(h));
            }
            if let Some(files) = o.value.get_mut("files").and_then(Value::as_array_mut) {
                for f in files.iter_mut() {
                    if let Some(p) = f.as_str().map(absolute) {
                        *f = json!(p);
                    }
                }
            }
            o
        });
        if let Some(prev) = restore.filter(|_| name != "close") {
            // The presentation active before comes back (when it is still open).
            let _ = self.select_handle(&prev);
        }
        // (item 29.8) which presentations the call opened, closed, saved or changed: a supervisor tracks them from this, not from a
        // tool's name
        let marks_after = self.doc_marks();
        // `active`: the presentation active after the call when it is another than before (a call without `document` acts on it next)
        // (a presentation opened in the place of the one before it under the same handle is a change of it too)
        let touched_raw = touched(&marks_before, &marks_after);
        let opened = |a: &str| touched_raw.as_ref().and_then(|t| t["opened"].as_array()).is_some_and(|o| o.iter().any(|d| d["document"] == a));
        let active_after = self.active_handle().filter(|a| active_before.as_deref() != Some(a.as_str()) || opened(a));
        let touched_now = touched_raw.clone().or_else(|| active_after.as_ref().map(|_| json!({}))).map(|mut t| {
            if let Some(a) = &active_after {
                t["active"] = json!(a);
            }
            t
        });
        // a failed call names what it did all the same: a batch stopped at a failure keeps the commands before it
        let outcome = match (outcome, touched_now.clone()) {
            (Err(e), Some(t)) => Err(e.with("documents_touched", t)),
            (o, _) => o,
        };
        let outcome = outcome.map(|mut o| {
            if let Some(t) = touched_now {
                if !o.value.is_object() {
                    o.value = json!({"result": o.value.take()});
                }
                o.value["documents_touched"] = t;
            }
            o
        });
        let out = self.finish(name, &args, outcome, warnings, renamed);
        self.update_status();
        out
    }

    /// (item 29.8) The open presentations as marks (none for a connected app: it keeps its own).
    fn doc_marks(&mut self) -> Vec<DocMark> {
        match self.backend.session() {
            Some(s) => s.documents().iter().map(|d| DocMark { uid: d.uid, path: d.path.clone(), doc: Arc::clone(&d.doc), saves: d.saves }).collect(),
            None => vec![],
        }
    }

    /// WHIQ: the active presentation's handle.
    fn active_handle(&mut self) -> Option<String> {
        self.backend.session().and_then(|s| s.active().map(|d| handle_of(d.uid)))
    }

    /// WHIQ: make the presentation with this handle (`doc-<uid>`, or the uid) the active one; `Err`
    /// lists the open handles.
    fn select_handle(&mut self, handle: &str) -> Result<(), Vec<String>> {
        let Some(s) = self.backend.session() else { return Err(vec![]) };
        let want = handle.trim().to_ascii_lowercase();
        let uid = want.trim_start_matches("doc").trim_start_matches(['-', '_', ' ']).to_string();
        match s.documents().iter().position(|d| d.uid.to_string() == uid) {
            Some(i) => {
                s.set_active(i);
                Ok(())
            }
            None => Err(s.documents().iter().map(|d| handle_of(d.uid)).collect()),
        }
    }

    fn dispatch(&mut self, name: &'static str, args: &Value, author: Option<&str>, overwrite: bool) -> Result<Outcome, ToolError> {
        match name {
            "server_status" => Ok(Outcome::new(status_value(&self.shared))),
            "job_status" => {
                let Some(id) = args.get("job_id").map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())) else {
                    return Ok(Outcome::new(json!({"jobs": self.shared.jobs_value()})));
                };
                self.shared.job_value(&id).map(Outcome::new).ok_or_else(|| {
                    let ids = self.shared.job_ids();
                    ToolError::new(code::NOT_FOUND, format!("no job `{id}`"), "job_status without job_id lists the jobs of this server")
                        .with("closest", json!(contract::closest(&id, ids.iter().map(String::as_str), contract::CLOSEST)))
                })
            }
            "cancel" => {
                // In-process (the reader answers this while a call runs): only jobs can be running.
                match args.get("job_id").map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())) {
                    Some(id) => {
                        let before = self.shared.job_value(&id).map(|v| v["status"].clone());
                        match self.shared.cancel_job(&id) {
                            Some(state) => Ok(Outcome::new(json!({
                                "cancelled": before.is_some_and(|s| s == "running"),
                                "status": if state == "running" { "cancelling" } else { state },
                                "job_id": id,
                                "next_step": "job_status gives the job's result",
                            }))),
                            None => Err(ToolError::new(
                                code::NOT_FOUND,
                                format!("no job `{id}`"),
                                "job_status without job_id lists the jobs of this server",
                            )),
                        }
                    }
                    None => {
                        Ok(Outcome::new(json!({"cancelled": false, "status": "not_running", "next_step": "no call is running: nothing to stop"})))
                    }
                }
            }
            "evict" => {
                let ev = self.evict_all("evict");
                Ok(Outcome::new(json!({"evicted": ev.iter().map(Evicted::to_value).collect::<Vec<_>>()})))
            }
            "close" => self.close_active(args.get("discard").and_then(Value::as_bool).unwrap_or(false)),
            "open" => self.open(args),
            "save" => {
                let fmt = save_format(args);
                if !save_is_copy(args) {
                    // the presentation is saved to the file (Save As)
                    let mut o = self.save(args, author)?;
                    let copy_only: Vec<&str> = COPY_ONLY.iter().copied().filter(|k| args.get(*k).is_some_and(|v| !v.is_null())).collect();
                    if !copy_only.is_empty() {
                        o.warnings.push(format!(
                            "{} read only by a copy (png, jpeg, pdf, gif, outline): ignored by a save as {}",
                            copy_only.iter().map(|k| format!("`{k}`")).collect::<Vec<_>>().join(", "),
                            fmt.as_deref().unwrap_or("its own format")
                        ));
                    }
                    Ok(o)
                } else {
                    // a copy: the presentation stays on its file
                    self.export(args, author, overwrite)
                }
            }
            "execute" => {
                let mut a = args.clone();
                let mut warnings = vec![];
                let id = a.get("command").and_then(Value::as_str).unwrap_or_default().to_string();
                let canonical = self.command_id(&id)?;
                if canonical != id {
                    warnings.push(format!("command `{id}` read as `{canonical}`"));
                    a["command"] = json!(canonical);
                }
                if let Some((reason, next)) = crate::commands::lifecycle_refusal(&canonical) {
                    return Err(ToolError::new(code::INVALID_ARGUMENT, reason, next));
                }
                if canonical == "file.export" {
                    self.stamp_author(author);
                }
                let mut o = self.tool(name, &a)?;
                o.warnings.extend(warnings);
                Ok(o)
            }
            "batch" => {
                let mut a = args.clone();
                let mut warnings = vec![];
                if let Some(cmds) = a.get_mut("commands").and_then(Value::as_array_mut) {
                    // every step's command is known, and none is a tool's, before any runs
                    for (k, c) in cmds.iter_mut().enumerate() {
                        let id = c.get("command").and_then(Value::as_str).unwrap_or_default().to_string();
                        let canonical = self.command_id(&id).map_err(|e| {
                            let reason = format!("step {k}: {}", e.reason);
                            ToolError { reason, ..e }
                        })?;
                        if let Some((reason, next)) = crate::commands::lifecycle_refusal(&canonical) {
                            return Err(ToolError::new(code::INVALID_ARGUMENT, format!("step {k}: {reason} (nothing of the batch was run)"), next));
                        }
                        if canonical != id {
                            warnings.push(format!("command `{id}` read as `{canonical}`"));
                            c["command"] = json!(canonical);
                        }
                    }
                }
                let mut o = self.tool(name, &a)?;
                o.warnings.extend(warnings);
                Ok(o)
            }
            "render" => self.render(args),
            "render_preview" | "export_markdown" => {
                // WHIQ: an answer that is returned stops at the answer size (the page or text as JSON string bytes, with 12 KiB for the
                // rest of the answer: its stats, its next_step), never trimmed; with `out` it is written whole.
                let mut a = args.clone();
                // AGREED LIMIT (owner, 2026-11-28): a preview page is sized to the answer rule less 12 KiB for the fields around it — why: item 26 rule 2, "Answer Size - Agreed, unify it" — necessary because the page rides inside one answer.
                a["max_bytes"] = json!(crate::answer_cap::MAX_ANSWER_CHARS - (12 << 10));
                self.tool(name, &a)
            }
            "new" => {
                let o = self.tool(name, args)?;
                self.shared.clear_evicted();
                Ok(o)
            }
            _ => self.tool(name, args),
        }
    }

    /// A command id, forgivingly; `Err` when nothing is close.
    fn command_id(&self, id: &str) -> Result<String, ToolError> {
        if id.is_empty() {
            return Err(ToolError::new(
                code::INVALID_ARGUMENT,
                "missing `command`",
                "pass `command`: a command id from list_commands, e.g. slide.new",
            ));
        }
        let ids: Vec<&str> =
            deckcraft_engine::command_specs().iter().map(|c| c.id).chain([crate::commands::FORMAT_SHAPE, crate::commands::DRAW_INK]).collect();
        // A connected app may know commands this build does not: pass unknown ids through then.
        if self.backend.has_ui() && !ids.contains(&id) {
            return Ok(id.to_string());
        }
        contract::resolve_command(id, &ids).map(str::to_string).map_err(|close| {
            ToolError::new(
                code::NOT_FOUND,
                format!("unknown command `{id}`"),
                format!("call list_commands with a query; closest: {}", close.join(", ")),
            )
            .with("closest", json!(close))
        })
    }

    /// Run a tool on the backend and turn its result into an outcome or a classified error.
    fn tool(&mut self, name: &'static str, args: &Value) -> Result<Outcome, ToolError> {
        let r = call_tool(self.backend.as_mut(), name, args);
        self.outcome(name, r)
    }

    fn outcome(&mut self, name: &'static str, r: ToolResult) -> Result<Outcome, ToolError> {
        let text = r
            .content
            .iter()
            .find(|c| c.get("type").and_then(Value::as_str) == Some("text"))
            .and_then(|c| c.get("text"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if r.is_error {
            // A batch reports every step; classify the one that failed.
            if name == "batch"
                && let Ok(Value::Array(mut steps)) = serde_json::from_str::<Value>(&text)
            {
                let failed = steps.iter().rev().find(|s| s.get("ok") == Some(&json!(false))).cloned().unwrap_or(Value::Null);
                let msg = failed.get("error").and_then(Value::as_str).unwrap_or("a command failed").to_string();
                let cmd = failed.get("command").and_then(Value::as_str).unwrap_or_default().to_string();
                let cx = self.error_context(name);
                structured_steps(&mut steps, &cx);
                let mut e = contract::classify(&format!("{cmd}: {msg}"), &cx);
                e.next_step = if msg.contains(crate::tools::BATCH_UNDONE) {
                    format!("{} (the whole batch was undone: send it again)", e.next_step)
                } else {
                    format!(
                        "{} (the steps before it were kept and nothing of this step was applied: send this step and the ones after it again, fixed — or pass keepGoing: true to run the rest anyway)",
                        e.next_step
                    )
                };
                return Err(e.with("results", Value::Array(steps)).with("failed_command", json!(cmd)));
            }
            let cx = self.error_context(name);
            let mut e = contract::classify(&text, &cx);
            self.add_candidates(&mut e, &text);
            return Err(e);
        }
        let image = r
            .content
            .iter()
            .find(|c| c.get("type").and_then(Value::as_str) == Some("image"))
            .and_then(|c| c.get("data"))
            .and_then(Value::as_str)
            .map(String::from);
        let mut value = serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text));
        // A batch run with keepGoing: its failed steps too.
        if name == "batch"
            && let Some(steps) = value.as_array_mut()
        {
            let cx = self.error_context(name);
            structured_steps(steps, &cx);
        }
        Ok(Outcome { value, image, warnings: vec![] })
    }

    /// `not_found` answers list what is there.
    fn add_candidates(&mut self, e: &mut ToolError, msg: &str) {
        if e.code != code::NOT_FOUND || e.extra.contains_key("closest") {
            return;
        }
        let l = msg.to_ascii_lowercase();
        if l.contains("shape") {
            if let Ok(v) = self.backend.call("engine.execute", json!({"command": "slide.inspect", "params": {}})) {
                // (the list rule: 25 of the slide's shapes, how many there are, and where every one is: item 76, 30 were listed unsaid)
                let all = v.get("shapes").and_then(Value::as_array).cloned().unwrap_or_default();
                let list: Vec<Value> = all
                    .iter()
                    .take(crate::answer_cap::LISTED)
                    .map(|s| json!({"id": s.get("id"), "name": s.get("name"), "kind": s.get("kind")}))
                    .collect();
                e.extra.insert("closest".into(), Value::Array(list));
                if all.len() > crate::answer_cap::LISTED {
                    e.extra.insert("shapes_total".into(), json!(all.len()));
                    e.extra.insert("shapes_note".into(), json!("execute {command: \"slide.inspect\"} lists every shape of the slide"));
                }
            }
            return;
        }
        // A missing file: similar names in its folder (when that folder may be read).
        let path =
            msg.split_whitespace().find(|w| w.contains('/') || w.contains('\\') || w.contains('.')).map(|w| w.trim_end_matches(':').to_string());
        if let Some(p) = path {
            let pth = std::path::Path::new(&p);
            let dir =
                pth.parent().filter(|d| !d.as_os_str().is_empty()).map(std::path::Path::to_path_buf).unwrap_or_else(|| std::path::PathBuf::from("."));
            let want = pth.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
            let roots = self.backend.automation_roots();
            let allowed =
                deckcraft_engine::file_access::confine(roots.as_ref(), || deckcraft_engine::file_access::check_read(&dir.to_string_lossy()).is_ok());
            if allowed && let Ok(rd) = std::fs::read_dir(&dir) {
                // AGREED LIMIT (owner, 2026-11-28): 2,000 file names looked at for `closest` suggestions — the suggestions only — why: item 26
                // rule 5, "Timers, memory, and safety - agreed" (classified in item 76, as PdfCraft's B39) — arbitrary by agreement.
                let names: Vec<String> = rd.flatten().take(2000).map(|e| e.file_name().to_string_lossy().to_string()).collect();
                let near = contract::closest(&want, names.iter().map(String::as_str), contract::CLOSEST);
                let full: Vec<String> = near.iter().map(|n| dir.join(n).to_string_lossy().to_string()).collect();
                e.extra.insert("closest".into(), json!(full));
            }
        }
    }

    /// The caller's name on the file being saved.
    fn stamp_author(&mut self, author: Option<&str>) {
        let Some(a) = author.filter(|a| !a.trim().is_empty()) else { return };
        if let Some(st) = self.backend.session().and_then(|s| s.active_mut()) {
            let doc = Arc::make_mut(&mut st.doc);
            doc.props.last_modified_by = a.to_string();
            if doc.props.author.is_empty() {
                doc.props.author = a.to_string();
            }
        }
    }

    /// `save` in the presentation's own formats: the caller's name on the file, then the save.
    fn save(&mut self, args: &Value, author: Option<&str>) -> Result<Outcome, ToolError> {
        self.stamp_author(author);
        self.tool("save", args)
    }

    fn open(&mut self, args: &Value) -> Result<Outcome, ToolError> {
        let path = args.get("path").and_then(Value::as_str).unwrap_or_default().to_string();
        let want_job = args.get("async").and_then(Value::as_bool).unwrap_or(false);
        let roots = self.backend.automation_roots();
        let headless = self.backend.session().is_some();
        if headless && !path.is_empty() {
            let size = deckcraft_engine::file_access::confine(roots.as_ref(), || {
                deckcraft_engine::file_access::check_read(&path).ok().and_then(|()| std::fs::metadata(&path).ok()).map(|m| m.len())
            });
            if let Some(size) = size
                && (want_job || size >= self.shared.config.open_job_bytes)
            {
                let id = crate::jobs::spawn_open(&self.shared, roots, path.clone(), args.clone());
                self.shared.clear_evicted();
                return Ok(Outcome::new(json!({
                    "job_id": id,
                    "status": "running",
                    "tool": "open",
                    "bytes": size,
                    // AGREED LIMIT (owner, 2026-11-28): 500 ms — the retry_after_ms of an open or export started as a job — why: item 26 rule 5 — arbitrary by agreement.
                    "retry_after_ms": 500,
                    "next_step": format!("the file opens in the background; poll job_status {{job_id: \"{id}\"}} until status is not \"running\""),
                })));
            }
        }
        let mut o = self.tool("open", args)?;
        self.shared.clear_evicted();
        // (item 29.8, owner D2 A) the open of a PowerPoint file says what a save would drop, before anything is edited
        let doc = self.backend.session().and_then(|s| s.active().map(|d| Arc::clone(&d.doc)));
        deckcraft_engine::file_access::confine(roots.as_ref(), || match doc {
            Some(doc) => add_save_check(&mut o.value, &path, &doc),
            // a connected app keeps the presentation: the file is read here to check it
            None => match deckcraft_engine::cmd::file::read_presentation_file(&path) {
                Ok(loaded) => add_save_check(&mut o.value, &path, &loaded.doc),
                Err(e) => o.value["save_check"] = json!(format!("what a save would drop could not be checked: {e}")),
            },
        });
        Ok(o)
    }

    fn export(&mut self, args: &Value, author: Option<&str>, overwrite: bool) -> Result<Outcome, ToolError> {
        let path = args.get("path").and_then(Value::as_str).unwrap_or_default().to_string();
        let format = args
            .get("format")
            .and_then(Value::as_str)
            .map(String::from)
            .unwrap_or_else(|| deckcraft_engine::cmd::file::format_for_path(&path).to_string());
        if deckcraft_engine::pptx::is_package(&format) {
            self.stamp_author(author);
        }
        let want_job = args.get("async").and_then(Value::as_bool).unwrap_or(false);
        let threshold = self.shared.config.export_job_slides;
        let roots = self.backend.automation_roots();
        let snapshot = self.backend.session().and_then(|s| s.active().map(|d| (Arc::clone(&d.doc), d.selection.slide)));
        if let Some((doc, current)) = snapshot
            && !path.is_empty()
        {
            let all_images = matches!(format.as_str(), "png" | "jpeg" | "jpg") && args.get("all").and_then(Value::as_bool).unwrap_or(false);
            let bulk = all_images || matches!(format.as_str(), "pdf" | "gif");
            if want_job || (bulk && doc.slides.len() >= threshold) {
                let n = doc.slides.len();
                let id = crate::jobs::spawn_export(&self.shared, roots, doc, current, args.clone(), overwrite);
                return Ok(Outcome::new(json!({
                    "job_id": id,
                    "status": "running",
                    "tool": "save",
                    "slides": n,
                    // AGREED LIMIT (owner, 2026-11-28): 500 ms — the retry_after_ms of an open or export started as a job — why: item 26 rule 5 — arbitrary by agreement.
                    "retry_after_ms": 500,
                    "next_step": format!("the export runs in the background; poll job_status {{job_id: \"{id}\"}} until status is not \"running\""),
                })));
            }
        }
        self.tool("export", args)
    }

    /// `render`, re-rendered smaller when the picture would flood the caller.
    fn render(&mut self, args: &Value) -> Result<Outcome, ToolError> {
        let cap = self.shared.config.max_image_bytes;
        let mut a = args.clone();
        let mut o = self.tool("render", &a)?;
        let mut tries = 0;
        while let Some(img) = &o.image {
            // AGREED LIMIT (owner, 2026-11-28): 4 tries — a `render` picture over 6 MiB is drawn smaller up to four times, then returned as it is; each step is said; each try's scale is 0.1–0.95 of the last (0.9 of the size ratio's root) — why: item 26 rule 5 — arbitrary by agreement.
            if img.len() <= cap || tries >= 4 {
                break;
            }
            let scale = a.get("scale").and_then(Value::as_f64).unwrap_or(1.0);
            let next = scale * ((cap as f64 / img.len() as f64).sqrt() * 0.9).clamp(0.1, 0.95);
            a["scale"] = json!(next);
            let w = format!(
                "the picture at scale {scale:.3} was {} bytes (limit {cap}); returned at scale {next:.3}; pass `path` to write a full-size PNG",
                img.len()
            );
            o = self.tool("render", &a)?;
            o.warnings.push(w);
            tries += 1;
        }
        Ok(o)
    }

    /// Close the active presentation (the one `document` named): refused with unsaved changes
    /// unless `discard`; the other open presentations are untouched.
    fn close_active(&mut self, discard: bool) -> Result<Outcome, ToolError> {
        let Some(s) = self.backend.session() else {
            return match self.backend.call("engine.execute", json!({"command": "file.close", "params": {}})) {
                Ok(_) => Ok(Outcome::new(json!({"closed": true}))),
                Err(e) => Err(contract::classify(&e, &self.error_context("close"))),
            };
        };
        let Some(st) = s.active() else {
            return Err(ToolError::new(code::NO_DOCUMENT, "no presentation is open", "nothing to close"));
        };
        let (title, handle) = (st.title(), handle_of(st.uid));
        if st.is_dirty() && !discard {
            return Err(ToolError::new(
                code::FAILED,
                format!("`{title}` has unsaved changes"),
                "save it first (or pass discard: true to lose the changes); server_status lists the open presentations",
            ));
        }
        if let Some(i) = s.active_index() {
            s.close_document(i);
        }
        let active = s.active().map(|d| handle_of(d.uid));
        Ok(Outcome::new(json!({"closed": true, "name": title, "document": handle, "active_document": active})))
    }

    /// WHIQ: a `save` (or a copy in the same format) of a presentation the server closed: the
    /// auto-saved copy (or the unchanged original) is copied to the path asked, which is the save. `None` when the call is not such a save, or the format differs (that needs the
    /// presentation open again, and the `evicted` answer says so).
    fn save_evicted(&mut self, name: &str, args: &Value, ev: &Evicted) -> Option<Result<Outcome, ToolError>> {
        if name != "save" {
            return None;
        }
        let params = args.clone();
        let source = ev.reopen_path()?.to_string();
        let target = params.get("path").and_then(Value::as_str).map(String::from).or_else(|| ev.original.clone())?;
        let fmt = |p: &str| deckcraft_engine::cmd::file::format_for_path(p).to_string();
        let target_fmt = params.get("format").and_then(Value::as_str).map(String::from).unwrap_or_else(|| fmt(&target));
        if target_fmt != fmt(&source) || !(deckcraft_engine::pptx::is_package(&target_fmt) || target_fmt == "deckcraft") {
            return None;
        }
        let roots = self.backend.automation_roots();
        let keep_old = self.shared.config.keep_old && !params.get("overwrite").and_then(Value::as_bool).unwrap_or(false);
        let same = std::fs::canonicalize(&source).ok().zip(std::fs::canonicalize(&target).ok()).is_some_and(|(a, b)| a == b);
        let copy = || -> Result<u64, String> {
            if same {
                return std::fs::metadata(&source).map(|m| m.len()).map_err(|e| format!("{source}: {e}"));
            }
            let mut src = std::fs::File::open(&source).map_err(|e| format!("{source}: {e}"))?;
            let mut n = 0;
            deckcraft_engine::io::write_file_streamed(&target, &mut |f| {
                n = std::io::copy(&mut src, f).map_err(|e| format!("{source}: {e}"))?;
                Ok(())
            })?;
            Ok(n)
        };
        let (r, renamed) = deckcraft_engine::file_access::confine(roots.as_ref(), || {
            if keep_old { deckcraft_engine::io::keep_previous(copy) } else { (copy(), vec![]) }
        });
        Some(match r {
            Ok(bytes) => {
                let mut v = json!({
                    "path": absolute(&target),
                    "bytes": bytes,
                    "saved_from": absolute(&source),
                    "evicted": ev.to_value(),
                    "next_step": format!(
                        "saved. The presentation had been closed by the server ({}); the save wrote its work from {}. Call open {{path: \"{}\"}} to edit it further",
                        ev.reason, source, absolute(&target)
                    ),
                });
                if !renamed.is_empty() {
                    v["previous_files_renamed"] =
                        json!(renamed.iter().map(|r| json!({"path": absolute(&r.path), "previous": absolute(&r.previous)})).collect::<Vec<_>>());
                }
                Ok(Outcome::new(v))
            }
            Err(e) => Err(contract::classify(&e, &self.error_context(name))),
        })
    }

    /// Auto-save every open presentation with unsaved work, then close them all.
    pub fn evict_all(&mut self, reason: &str) -> Vec<Evicted> {
        let roots = self.backend.automation_roots();
        let shared = Arc::clone(&self.shared);
        let Some(s) = self.backend.session() else { return vec![] };
        let mut out = vec![];
        let n = s.documents().len();
        for i in (0..n).rev() {
            let Some(st) = s.documents().get(i) else { continue };
            let (title, original, uid) = (st.title(), st.path.clone(), st.uid);
            let unsaved = st.is_dirty() || st.path.is_none();
            let recovered = if unsaved {
                match crate::autosave::write_recovered(
                    &shared,
                    roots.as_ref(),
                    &st.doc,
                    &title,
                    original.as_deref(),
                    reason,
                    Some((st.uid, st.revision)),
                ) {
                    Ok(r) => Some(r.path),
                    Err(e) => {
                        // Never discard: a document that cannot be saved stays open.
                        eprintln!("deckcraft-cli: not evicting {title}: auto-save failed: {e}");
                        continue;
                    }
                }
            } else {
                None
            };
            s.close_document(i);
            let ev = Evicted { handle: handle_of(uid), title, original, recovered, reason: reason.to_string() };
            shared.add_evicted(ev.clone());
            out.push(ev);
        }
        self.update_status();
        out
    }

    /// Save unsaved work before the process ends (end of input, SIGTERM).
    pub fn shutdown_save(&mut self, reason: &str) -> Vec<crate::state::Recovered> {
        let roots = self.backend.automation_roots();
        let shared = Arc::clone(&self.shared);
        match self.backend.session() {
            Some(s) => crate::autosave::save_session(s, &shared, roots.as_ref(), reason, false, false),
            None => vec![],
        }
    }

    /// Add the files `open` jobs finished reading to the session.
    pub fn adopt_pending(&mut self) {
        if !self.shared.has_pending_opens() {
            return;
        }
        let roots = self.backend.automation_roots();
        let pending = self.shared.take_pending_opens();
        for (jid, loaded, check) in pending {
            let path = loaded.path.clone();
            let Some(s) = self.backend.session() else { continue };
            let token = s.stage_loaded(loaded);
            let r = deckcraft_engine::file_access::confine(roots.as_ref(), || s.execute("file.adopt", &json!({"path": path, "token": token})));
            s.ui_requests.clear();
            match r {
                Ok(mut v) => {
                    // WHIQ: the job's result names the presentation by its handle, the presentation it opened (item 29.8) and
                    // what a save would drop (checked on the job's thread).
                    if !v.is_object() {
                        v = json!({"result": v});
                    }
                    if let (Some(d), Some(o)) = (s.active(), v.as_object_mut()) {
                        if let Some(i) = o.remove("document") {
                            o.insert("index".into(), i);
                        }
                        o.insert("document".into(), json!(handle_of(d.uid)));
                        o.insert(
                            "documents_touched".into(),
                            json!({"opened": [{"document": handle_of(d.uid), "path": d.path.as_deref().map(absolute)}], "active": handle_of(d.uid)}),
                        );
                    }
                    if let (Some(Value::Object(mut extra)), Some(o)) = (check, v.as_object_mut()) {
                        // (the job's own bounds join any warnings the adoption gave)
                        if let Some(mine) = extra.remove("warnings") {
                            match (o.get_mut("warnings"), mine) {
                                (Some(Value::Array(had)), Value::Array(mine)) => had.extend(mine),
                                (_, mine) => {
                                    o.insert("warnings".into(), mine);
                                }
                            }
                        }
                        o.extend(extra);
                    }
                    self.shared.job_done(&jid, v)
                }
                Err(e) => {
                    let cx = self.error_context("open");
                    self.shared.job_failed(&jid, contract::classify(&e.to_string(), &cx).to_value());
                }
            }
        }
        self.update_status();
    }

    /// Tell the shared state what is open (for server_status, eviction and SIGTERM).
    pub fn update_status(&mut self) {
        let docs = match self.backend.session() {
            Some(s) => {
                let active = s.active_index();
                s.documents()
                    .iter()
                    .enumerate()
                    .map(|(i, d)| DocSnapshot {
                        uid: d.uid,
                        revision: d.revision,
                        title: d.title(),
                        path: d.path.clone(),
                        dirty: d.is_dirty(),
                        active: Some(i) == active,
                        slides: d.doc.slides.len(),
                        doc: Arc::clone(&d.doc),
                    })
                    .collect()
            }
            None => vec![],
        };
        self.shared.set_docs(docs);
    }

    /// The `CallToolResult`: content blocks, `structuredContent`, `isError`.
    fn finish(&mut self, name: &str, args: &Value, outcome: Result<Outcome, ToolError>, mut warnings: Vec<String>, renamed: Vec<Value>) -> Value {
        // (item 76: the bounds this call hit — against damaged files or runaway work — are said with its warnings, on an error too)
        warnings.extend(deckcraft_geom::limits::take());
        let recovered: Vec<Value> = self.shared.take_unannounced().iter().map(crate::state::Recovered::to_value).collect();
        // WHIQ (item 26, rule 2 — "Answer Size - Agreed, unify it"): one answer size, the platform's (answer_cap). A reading tool
        // pages by size (`continue_from`, or `offset` / `limit` on the list tools); any other tool's lists over 25 are cut with
        // their count (rule 3) and, over the size, its answer is cut by structure, the whole answer in a file. A tool that changes
        // the presentation is never called again for the rest of its answer: that would repeat its changes.
        let max = crate::answer_cap::MAX_ANSWER_CHARS;
        // (item 29.8) a command that only reads (text.find, slide.inspect…) pages like a reading tool: calling it again is safe
        let command = (name == "execute").then(|| args.get("command").and_then(Value::as_str)).flatten().unwrap_or_default();
        // (open, a reader since point 144, is answered as before: its answer is not paged by size — calling it again reopens)
        let read_only = (crate::tools::read_only(name) && name != "open")
            || crate::commands::reads_only(command, args.get("params").unwrap_or(&Value::Null));
        let dir = self.shared.config.write_root.clone();
        match outcome {
            Ok(o) => {
                warnings.extend(o.warnings);
                let mut v = o.value;
                let (mut trimmed, mut total, mut offset) = (None, None, 0usize);
                // WHIQ (ledger point 122, owner 2026-12-23): a query's matches the page leaves out are named by id, so no command sits
                // behind a page
                let queried = name == "list_commands" && args.get("query").and_then(Value::as_str).is_some_and(|q| !q.is_empty());
                let ids: Vec<Value> = if queried {
                    v.pointer("/items").and_then(Value::as_array).into_iter().flatten().filter_map(|c| c.get("id").cloned()).collect()
                } else {
                    Vec::new()
                };
                if read_only {
                    let from = args.get("continue_from").and_then(Value::as_u64).unwrap_or(0) as usize;
                    offset = args.get("offset").and_then(Value::as_u64).map_or(from, |o| o as usize);
                    let limit = args.get("limit").and_then(Value::as_u64).map(|l| l as usize);
                    if let Some(ptr) =
                        page_pointer(name, args).map(str::to_string).or_else(|| (offset > 0).then(|| contract::bulk_pointer(&v)).flatten())
                        && (offset > 0 || limit.is_some())
                    {
                        total = contract::page(&mut v, &ptr, offset, limit);
                    }
                    // (bytes of JSON, which are never fewer than the characters the rule counts; 4 KiB for the paging words)
                    // AGREED LIMIT (owner, 2026-11-28): a page is sized to the answer rule less 4,096 characters for the paging words — why: item 26 rule 2 — necessary because they ride in the same answer.
                    trimmed = contract::trim_list(&mut v, max - 4096, command.eq_ignore_ascii_case("text.find").then_some("/matches"));
                }
                let shown = v.pointer("/items").and_then(Value::as_array).map_or(0, Vec::len);
                let not_shown: Vec<Value> =
                    ids.into_iter().enumerate().filter(|(i, _)| *i < offset || *i >= offset.saturating_add(shown)).map(|(_, id)| id).collect();
                let mut sc = if v.is_object() { v } else { json!({"result": v}) };
                if !not_shown.is_empty() {
                    sc["not_shown"] = Value::Array(not_shown);
                }
                if let Some(t) = &trimmed {
                    let from = offset + t.kept;
                    sc["truncated"] = json!(true);
                    sc["continue_from"] = json!(from);
                    sc["total"] = json!(total.unwrap_or(offset + t.total));
                    sc["truncated_path"] = json!(t.path);
                    sc["next_step"] = json!(format!("the answer holds {} items; call {name} again with continue_from: {from} for the rest", t.kept));
                } else if let Some(t) = total {
                    sc["total"] = json!(t);
                    sc["offset"] = json!(offset);
                }
                // (item 26 blind review: the warnings, the renamed files and the recovered files go in BEFORE the list rule and the answer
                // rule — added after them, a batch's 4,000 warnings or 700 recovered files took the answer past the rule)
                if !warnings.is_empty() {
                    let mut all: Vec<Value> = sc.get("warnings").and_then(Value::as_array).cloned().unwrap_or_default();
                    all.extend(warnings.iter().map(|w| json!(w)));
                    sc["warnings"] = Value::Array(all);
                }
                // WHIQ (item 78): the rename is said once, in `notice`, with the list beside it (a warning said it a third time)
                if !renamed.is_empty() {
                    sc["previous_files_renamed"] = Value::Array(renamed.clone());
                    sc["notice"] = json!(format!(
                        "an existing file was kept: {} (pass overwrite: true to replace instead)",
                        renamed
                            .iter()
                            .filter_map(|r| r.get("previous").and_then(Value::as_str))
                            .take(crate::answer_cap::LISTED)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                if !recovered.is_empty() {
                    sc["recovered_files"] = Value::Array(recovered);
                }
                // the list rule for a tool that changes the deck, and for every answer the lists the server adds (25 with the total and
                // the file); then the answer rule (a page that still does not fit — one item larger than the answer — is cut by
                // structure too, the whole in a file)
                if !read_only {
                    sc = crate::answer_cap::listed(sc, name, dir.as_deref());
                } else {
                    for k in ["warnings", "previous_files_renamed", "recovered_files"] {
                        if sc.get(k).and_then(Value::as_array).is_some_and(|a| a.len() > crate::answer_cap::LISTED) {
                            let mut extra = serde_json::Map::new();
                            extra.insert(k.to_string(), sc[k].take());
                            let cut = crate::answer_cap::listed(Value::Object(extra), name, dir.as_deref());
                            if let Value::Object(o) = cut {
                                for (kk, vv) in o {
                                    sc[kk] = vv;
                                }
                            }
                        }
                    }
                }
                sc = crate::answer_cap::cap(sc, name, dir.as_deref(), "");
                // the text block is the compact JSON (pretty, it was larger than what the rule measures)
                let shown = match sc.as_object() {
                    Some(o) if o.len() == 1 && o.contains_key("result") => &sc["result"],
                    _ => &sc,
                };
                let text = serde_json::to_string(shown).unwrap_or_default();
                let mut content = vec![];
                if let Some(img) = o.image {
                    content.push(json!({"type": "image", "data": img, "mimeType": "image/png"}));
                }
                content.push(json!({"type": "text", "text": text}));
                json!({"content": content, "structuredContent": sc, "isError": false})
            }
            Err(e) => {
                // documents_touched beside the error, as on an answer
                let mut ev = e.to_value();
                let touched = ev.as_object_mut().and_then(|o| o.remove("documents_touched"));
                let mut sc = json!({"error": ev});
                if let Some(t) = touched {
                    sc["documents_touched"] = t;
                }
                if !warnings.is_empty() {
                    sc["warnings"] = json!(warnings);
                }
                if !recovered.is_empty() {
                    sc["recovered_files"] = Value::Array(recovered);
                }
                // (item 26 blind review: an error is held to the rules too — a message can echo what the caller sent)
                let sc = crate::answer_cap::cap(crate::answer_cap::listed(sc, name, dir.as_deref()), name, dir.as_deref(), "");
                let text = if serde_json::to_string(&sc).is_ok_and(|t| t.contains("result_truncated") || t.contains("_note")) {
                    serde_json::to_string(&sc).unwrap_or_default()
                } else {
                    let mut text = e.text();
                    if !warnings.is_empty() {
                        text.push_str(&format!("\nwarnings: {}", warnings.join("; ")));
                    }
                    text
                };
                json!({"content": [{"type": "text", "text": text}], "structuredContent": sc, "isError": true})
            }
        }
    }
}
