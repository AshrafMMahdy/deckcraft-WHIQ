//! WHIQ "no dead stops" contract helpers: structured errors (`code`, `reason`, `next_step`),
//! forgiving tool names and arguments, and trimming of oversized results.
//!
//! Every limit is a recoverable answer: an error always says what the agent can do next.

use serde_json::{Map, Value, json};

/// The error codes an agent can branch on: the same set in WordCraft, GridCraft and DeckCraft
/// (CONTRACT-PARITY.md). Every error a tool answers carries one of these.
pub mod code {
    pub const BUSY: &str = "busy";
    pub const CANCELLED: &str = "cancelled";
    pub const DISK_FULL: &str = "disk_full";
    pub const EVICTED: &str = "evicted";
    pub const FAILED: &str = "failed";
    pub const INTERNAL: &str = "internal";
    pub const INVALID_ARGUMENT: &str = "invalid_argument";
    pub const INVALID_REQUEST: &str = "invalid_request";
    pub const LOCKED: &str = "locked";
    pub const NO_DOCUMENT: &str = "no_document";
    pub const NOT_AVAILABLE: &str = "not_available";
    pub const NOT_FOUND: &str = "not_found";
    pub const OUT_OF_RANGE: &str = "out_of_range";
    pub const OUTSIDE_ROOT: &str = "outside_root";
    pub const PASSWORD_REQUIRED: &str = "password_required";
    pub const TOO_LARGE: &str = "too_large";
    pub const UNSUPPORTED: &str = "unsupported";
    pub const WRONG_PASSWORD: &str = "wrong_password";
    /// Every code, sorted.
    pub const ALL: &[&str] = &[
        BUSY,
        CANCELLED,
        DISK_FULL,
        EVICTED,
        FAILED,
        INTERNAL,
        INVALID_ARGUMENT,
        INVALID_REQUEST,
        LOCKED,
        NO_DOCUMENT,
        NOT_AVAILABLE,
        NOT_FOUND,
        OUT_OF_RANGE,
        OUTSIDE_ROOT,
        PASSWORD_REQUIRED,
        TOO_LARGE,
        UNSUPPORTED,
        WRONG_PASSWORD,
    ];
}

/// Arguments every tool takes besides its own: the same in every craft app (CONTRACT-PARITY.md).
// (item 26 blind review: continue_from is a reading tool's own argument — in its schema — never a common one: a tool that changes the
// presentation took it untyped and ran again)
pub const COMMON_ARGS: &[&str] = &["caller", "async"];

/// The types of the common arguments (they were accepted untyped: overwrite "yes" was read as false).
fn common_type(k: &str) -> Value {
    match k {
        "caller" => json!("string"),
        _ => json!("boolean"),
    }
}

/// A structured tool error.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolError {
    pub code: String,
    pub reason: String,
    pub next_step: String,
    /// Extra fields (`retry_after_ms`, `closest`, `job_id`, `recovered_path`…).
    pub extra: Map<String, Value>,
}

impl ToolError {
    pub fn new(code: &str, reason: impl Into<String>, next_step: impl Into<String>) -> Self {
        Self { code: code.to_string(), reason: one_line(&reason.into()), next_step: next_step.into(), extra: Map::new() }
    }
    pub fn with(mut self, key: &str, v: Value) -> Self {
        self.extra.insert(key.to_string(), v);
        self
    }
    /// `{"code", "reason", "next_step", ...extra}`.
    pub fn to_value(&self) -> Value {
        let mut o = Map::new();
        o.insert("code".into(), json!(self.code));
        o.insert("reason".into(), json!(self.reason));
        o.insert("next_step".into(), json!(self.next_step));
        for (k, v) in &self.extra {
            o.insert(k.clone(), v.clone());
        }
        Value::Object(o)
    }
    /// The one-line text form shown in `content`.
    pub fn text(&self) -> String {
        format!("[{}] {}\nnext_step: {}", self.code, self.reason, self.next_step)
    }
}

/// The reason on one line (an agent reads the first line), whole (item 26: past 600 characters it was cut, with no way to the
/// rest; the answer rule bounds the answer as a whole).
fn one_line(s: &str) -> String {
    s.trim().split('\n').map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" | ")
}

/// What the classifier knows about the call that failed.
#[derive(Default)]
pub struct ErrorContext<'a> {
    pub tool: &'a str,
    pub read_root: Option<String>,
    pub write_root: Option<String>,
    pub slide_count: Option<usize>,
}

/// Turn an error message from the engine or a backend into a [`ToolError`].
pub fn classify(msg: &str, cx: &ErrorContext<'_>) -> ToolError {
    let l = msg.to_ascii_lowercase();
    let tool = cx.tool;
    if l.contains("outside the read root") || l.contains("read authority is absent") {
        let root = cx.read_root.clone().unwrap_or_else(|| "(none: reading files is not granted)".into());
        return ToolError::new(
            code::OUTSIDE_ROOT,
            msg,
            format!("use a path inside the read root {root}; relative paths are resolved inside the write root"),
        )
        .with("read_root", json!(cx.read_root))
        .with("write_root", json!(cx.write_root));
    }
    if l.contains("outside the write root") || l.contains("write authority is absent") || l.contains("automation path rejected") {
        let root = cx.write_root.clone().unwrap_or_else(|| "(none: writing files is not granted)".into());
        return ToolError::new(
            code::OUTSIDE_ROOT,
            msg,
            format!("save inside the write root {root}; a bare file name such as `deck.pptx` lands there"),
        )
        .with("read_root", json!(cx.read_root))
        .with("write_root", json!(cx.write_root));
    }
    if l.contains("os error 32")
        || l.contains("os error 33")
        || l.contains("being used by another process")
        || l.contains("permission denied")
        || l.contains("access is denied")
    {
        return ToolError::new(
            code::LOCKED,
            msg,
            "the file is open in another program or read-only: close it there and retry, or save under another name",
        )
        .with("retry_after_ms", json!(5000));
    }
    if l.contains("no space left") || l.contains("os error 28") || l.contains("os error 112") || l.contains("disk full") {
        return ToolError::new(code::DISK_FULL, msg, "free space on the disk and save again; the presentation is still open");
    }
    if l.contains("password") && (l.contains("wrong") || l.contains("incorrect")) {
        return ToolError::new(code::WRONG_PASSWORD, msg, "call open again with the right `password`");
    }
    if l.contains("password-protected") || l.contains("password protected") || l.contains("encrypted") {
        return ToolError::new(
            code::PASSWORD_REQUIRED,
            msg,
            "the file is password-protected: open it with its password, or ask the owner for an unprotected copy",
        );
    }
    if l.contains("cancelled") {
        return ToolError::new(code::CANCELLED, msg, "the call stopped at a safe point and changed nothing past it; call it again to do the work");
    }
    if l.contains("no presentation open") || l.contains("no document") || l.contains("no active") || l.contains("nothing is open") {
        return ToolError::new(code::NO_DOCUMENT, msg, "call new or open first");
    }
    if l.contains("unknown command") {
        return ToolError::new(code::NOT_FOUND, msg, "call list_commands with a filter to find the command id");
    }
    if l.contains("not available") || l.contains("is disabled") {
        return ToolError::new(
            code::NOT_AVAILABLE,
            msg,
            "the command can't run in the current state (selection, slide): change that first, or use another command",
        );
    }
    if l.contains("needs the desktop app") || l.contains("is a ui command") || l.contains("unsupported") {
        return ToolError::new(code::UNSUPPORTED, msg, "this cannot be done headless; use render / save / execute instead");
    }
    if l.contains("no such file") || l.contains("os error 2") || l.contains("cannot find") || l.contains("not found") {
        return ToolError::new(code::NOT_FOUND, msg, "check the path; the closest matches are listed in `closest` when there are any");
    }
    if let Some(n) = slide_number_in(&l) {
        let range = cx
            .slide_count
            .map(|c| if c == 0 { "the presentation has no slides".to_string() } else { format!("valid slide indices are 0..{}", c - 1) });
        return ToolError::new(
            code::OUT_OF_RANGE,
            msg,
            format!("{}; inspect lists the slides", range.unwrap_or_else(|| "use an existing slide index".into())),
        )
        .with("index", json!(n));
    }
    if l.contains("no shape") || l.contains("no such shape") || l.contains("unknown shape") || l.contains("is not a shape id") {
        return ToolError::new(code::NOT_FOUND, msg, "call inspect with `slide` to list a slide's shape ids (see `closest`: the current slide's)");
    }
    if l.contains("too large") || l.contains("exceeds") || l.contains("too many") || l.contains("too big") {
        return ToolError::new(code::TOO_LARGE, msg, "ask for less at once: a slide range (slides: \"1-10\"), a smaller scale, or offset/limit");
    }
    if l.contains("missing")
        || l.contains("invalid")
        // (item 29.8: a command's parameter of the wrong type — "`bold` takes boolean, and a string was sent")
        || (l.contains(" takes ") && l.contains(" was sent"))
        || l.contains("must be")
        || l.contains("needs ")
        || l.contains("isn't")
        || l.contains("is not")
        || l.contains("unknown")
        || l.contains("expected")
        || l.contains("bad ")
    {
        return ToolError::new(code::INVALID_ARGUMENT, msg, format!("fix the argument named in the reason; tools/list has the schema of `{tool}`"));
    }
    ToolError::new(code::FAILED, msg, format!("check the arguments of `{tool}`; inspect shows the current state, server_status the server's"))
}

fn slide_number_in(l: &str) -> Option<u64> {
    let i = l.find("no slide ")?;
    let rest = l.get(i + "no slide ".len()..)?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// A key squashed for loose matching: lowercase, no `_`, `-`, spaces.
pub fn squash(k: &str) -> String {
    k.chars().filter(|c| !matches!(c, '_' | '-' | ' ' | '.')).flat_map(char::to_lowercase).collect()
}

// AGREED LIMIT (owner, 2026-12-15): 5 names — the closest to a name that is not known, ranked (a prefix or substring first, then edit
// distance); the list of all is named beside it (tools/list, list_commands, the tool's arguments, the open handles, job_status, the
// folder) — why: item 84 F2, "a ranked suggestion keeps its default and says the rest" (classified in item 76; it was 3 for tools and
// handles, 2 for arguments, 5 elsewhere) — arbitrary by agreement.
pub const CLOSEST: usize = 5;

/// Levenshtein distance (bounded inputs: names and ids).
// AGREED LIMIT (owner, 2026-11-28): the first 128 characters of each name are compared — for the `closest` suggestions only — why: item
// 26 rule 5, "Timers, memory, and safety - agreed" (classified in item 76) — arbitrary by agreement (the work of comparing many names).
pub fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().take(128).collect();
    let b: Vec<char> = b.chars().take(128).collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let sub = prev.get(j).copied().unwrap_or(0) + usize::from(ca != cb);
            let del = prev.get(j + 1).copied().unwrap_or(0) + 1;
            let ins = cur.get(j).copied().unwrap_or(0) + 1;
            cur.push(sub.min(del).min(ins));
        }
        prev = cur;
    }
    prev.last().copied().unwrap_or(0)
}

/// The `n` names closest to `want` (substring matches first).
pub fn closest<'a>(want: &str, names: impl IntoIterator<Item = &'a str>, n: usize) -> Vec<String> {
    let w = squash(want);
    let mut scored: Vec<(usize, &str)> = names
        .into_iter()
        .map(|name| {
            let s = squash(name);
            let d = if !w.is_empty() && (s.contains(&w) || w.contains(&s)) { 0 } else { distance(&w, &s) };
            (d, name)
        })
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(b.1)));
    scored.into_iter().take(n).map(|(_, s)| s.to_string()).collect()
}

/// A tool by its exact name (WHIQ item 64, rule A: another spelling or a short name was read as a tool). `Err` carries the
/// closest names.
pub fn resolve_tool<'a>(name: &str, names: &[&'a str]) -> Result<&'a str, Vec<String>> {
    names.iter().find(|n| **n == name).copied().ok_or_else(|| closest(name, names.iter().copied(), CLOSEST))
}

/// A command by its exact id (WHIQ item 64, rule A: `Slide.New`, `slide_new` or `slideNew` was read as `slide.new`). `Err`
/// carries the closest ids.
pub fn resolve_command<'a>(id: &str, ids: &[&'a str]) -> Result<&'a str, Vec<String>> {
    ids.iter().find(|i| **i == id).copied().ok_or_else(|| closest(id, ids.iter().copied(), CLOSEST))
}

/// Normalised arguments plus warnings about what was renamed or dropped; `error`: the call is refused (an argument of another
/// type, a required one missing — item 26, rule 1).
pub struct Normalized {
    pub args: Value,
    pub warnings: Vec<String>,
    pub error: Option<ToolError>,
}

/// Map `args` onto the tool's schema: each argument by its exact name (WHIQ item 64, rule A: another spelling, an alias or a name
/// the tool does not take is refused with the closest names — it was read as another argument, or dropped with a warning).
pub fn normalize_args(tool: &str, schema: &Value, args: &Value) -> Normalized {
    let mut warnings = vec![];
    let props = schema.get("properties").and_then(Value::as_object).cloned().unwrap_or_default();
    let Some(obj) = args.as_object() else {
        if args.is_null() {
            return Normalized { args: json!({}), warnings, error: None };
        }
        let e = ToolError::new(
            code::INVALID_ARGUMENT,
            format!("{tool}: arguments must be an object, and {} was sent; nothing was done", short(args)),
            "send the arguments as a JSON object, e.g. {\"path\": \"deck.pptx\"}",
        );
        return Normalized { args: json!({}), warnings, error: Some(e) };
    };
    let mut out = Map::new();
    for (k, v) in obj {
        // (item 26: `continue_from` is every reading tool's continuation; one that pages with `offset` reads it as its offset)
        let canonical = if props.contains_key(k) || (COMMON_ARGS.contains(&k.as_str()) && !props.contains_key("offset")) {
            Some(k.clone())
        } else if k == "continue_from" && props.contains_key("offset") && !obj.contains_key("offset") {
            Some("offset".to_string())
        } else {
            None
        };
        match canonical {
            Some(c) => {
                let v = coerce(&c, v, props.get(&c), tool, &mut warnings);
                // (item 26, rule 1: a value of another type is refused, saying what was sent — "2" was read as a number, "yes" /
                // "on" / 1 as true, "a, b" as a list, "12pt" as 12; null is a value left out)
                if v.is_null() {
                    continue;
                }
                let ty = props
                    .get(&c)
                    .and_then(|p| p.get("type"))
                    .cloned()
                    .unwrap_or_else(|| if COMMON_ARGS.contains(&c.as_str()) { common_type(&c) } else { Value::Null });
                if !type_fits(&v, &ty) {
                    return Normalized { args: Value::Object(out), warnings, error: Some(type_error(&c, &v, &ty)) };
                }
                // (item 26 blind review, rule 1: an enum value that is not one, and a number outside the schema's minimum / maximum —
                // a slide of -1 was read as the default, perPage 7 drawn as 9 — are refused in words)
                if let Some(e) = props.get(&c).and_then(|p| bound_error(&c, &v, p)) {
                    return Normalized { args: Value::Object(out), warnings, error: Some(e) };
                }
                out.insert(c, v);
            }
            None => {
                let mut names: Vec<&str> = props.keys().map(String::as_str).collect();
                names.sort_unstable();
                let near = closest(k, names.iter().copied(), CLOSEST);
                let e = ToolError::new(
                    code::INVALID_ARGUMENT,
                    format!("{tool}: `{k}` is not an argument of this tool; nothing was done"),
                    if k == "overwrite" {
                        "leave it out: this tool writes no file (save, execute, batch, export_markdown, render and render_preview write one)".to_string()
                    } else if near.is_empty() {
                        format!("the tool takes: {}", names.join(", "))
                    } else {
                        format!("send it as {} (the tool takes: {})", near.join(" or "), names.join(", "))
                    },
                );
                return Normalized { args: Value::Object(out), warnings, error: Some(e) };
            }
        }
    }
    // (item 26, rule 1: a required argument left out is refused here — it reached the tool, which read it as absent)
    let required: Vec<String> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|r| r.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    let missing: Vec<String> = required.iter().filter(|r| !out.contains_key(*r)).map(|m| format!("`{m}`")).collect();
    if !missing.is_empty() {
        let doc: Vec<String> = props
            .iter()
            .filter(|(k, _)| required.contains(k))
            .map(|(k, p)| {
                format!("{k}: {}", p.get("description").and_then(Value::as_str).or_else(|| p.get("type").and_then(Value::as_str)).unwrap_or(""))
            })
            .collect();
        let e = ToolError::new(
            code::INVALID_ARGUMENT,
            format!("{tool}: missing required argument {}", missing.join(", ")),
            format!("call again with {} ({})", missing.join(" and "), doc.join("; ")),
        );
        return Normalized { args: Value::Object(out), warnings, error: Some(e) };
    }
    Normalized { args: Value::Object(out), warnings, error: None }
}

/// `v` outside what the schema `p` allows (its enum, its minimum / maximum; an array's items the same), in words.
fn bound_error(key: &str, v: &Value, p: &Value) -> Option<ToolError> {
    let bad = |why: String| Some(ToolError::new(code::INVALID_ARGUMENT, format!("`{key}` {why}"), "tools/list has the tool's schema"));
    if let Some(allowed) = p.get("enum").and_then(Value::as_array)
        && !allowed.iter().any(|a| a == v || (a.as_f64().is_some() && a.as_f64() == v.as_f64()))
    {
        return bad(format!("must be one of {} ({} was sent)", Value::Array(allowed.clone()), short(v)));
    }
    if let Some(n) = v.as_f64() {
        if let Some(m) = p.get("minimum").and_then(Value::as_f64)
            && n < m
        {
            return bad(format!("must be {m} or more ({} was sent)", short(v)));
        }
        if let Some(m) = p.get("maximum").and_then(Value::as_f64)
            && n > m
        {
            return bad(format!("must be {m} or less ({} was sent)", short(v)));
        }
    }
    if let (Some(items), Some(each)) = (v.as_array(), p.get("items").filter(|i| i.is_object())) {
        for (i, x) in items.iter().enumerate() {
            if let Some(e) = bound_error(&format!("{key}[{i}]"), x, each) {
                return Some(e);
            }
        }
    }
    None
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

/// Whether `v` is of the schema type `ty` (a type name, or a list of them; no type: anything).
fn type_fits(v: &Value, ty: &Value) -> bool {
    let one = |t: &str| match t {
        "string" => v.is_string(),
        "number" => v.is_number(),
        "integer" => v.is_i64() || v.is_u64(),
        "boolean" => v.is_boolean(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        "null" => v.is_null(),
        _ => true,
    };
    match ty {
        Value::String(t) => one(t),
        Value::Array(ts) => ts.iter().filter_map(Value::as_str).any(one),
        _ => true,
    }
}

/// The refusal of an argument of the wrong type: what was sent, what is taken (item 26, rule 1).
fn type_error(key: &str, v: &Value, ty: &Value) -> ToolError {
    let want = match ty {
        Value::Array(ts) => ts.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" or "),
        t => t.as_str().unwrap_or("").to_string(),
    };
    let quoted = v.as_str().is_some_and(|s| {
        let t = s.trim();
        t.parse::<f64>().is_ok() || matches!(t.to_ascii_lowercase().as_str(), "true" | "false")
    });
    ToolError::new(
        code::INVALID_ARGUMENT,
        format!("`{key}` takes {want}, and {} was sent ({})", kind(v), short(v)),
        if quoted { format!("send `{key}` as {want}, without quotes") } else { format!("send `{key}` as {want} (tools/list has the tool's schema)") },
    )
}

// AGREED LIMIT (owner, 2026-11-28): 80 characters — the value sent, quoted in an argument's refusal; a longer one is quoted to 80 and its
// length said — why: item 26 rule 3, a message's list (classified in item 76; only an ellipsis said it) — arbitrary by agreement.
fn short(v: &Value) -> String {
    let s = v.to_string();
    let n = s.chars().count();
    if n > 80 { format!("{}… ({n} characters)", s.chars().take(80).collect::<String>()) } else { s }
}

/// An enumerated value in any case or spelling; a whole number written 2.0 for an integer. Anything else is taken as sent
/// and checked against the type (item 26: strings were read as numbers and booleans).
fn coerce(key: &str, v: &Value, schema: Option<&Value>, tool: &str, warnings: &mut Vec<String>) -> Value {
    // Enumerated values in any case or spelling.
    if let (Some(allowed), Some(given)) = (schema.and_then(|s| s.get("enum")).and_then(Value::as_array), v.as_str())
        && !allowed.iter().any(|a| a.as_str() == Some(given))
        && let Some(hit) = allowed.iter().filter_map(Value::as_str).find(|a| squash(a) == squash(given))
    {
        warnings.push(format!("{tool}: `{key}`: `{given}` read as `{hit}`"));
        return json!(hit);
    }
    // a whole number written 2.0 for an integer is the only reading kept: nothing can be misread there
    match (schema.and_then(|s| s.get("type")).and_then(Value::as_str), v) {
        (Some("integer"), Value::Number(n)) if n.as_i64().is_none() && n.as_u64().is_none() => match n.as_f64() {
            Some(f) if f.is_finite() && f.fract() == 0.0 && f.abs() < 9.0e15 => json!(f as i64),
            _ => v.clone(),
        },
        _ => v.clone(),
    }
}

/// What [`trim`] cut.
#[derive(Clone, Debug, PartialEq)]
pub struct Trimmed {
    /// JSON pointer of the array that was cut (`""` = the top level).
    pub path: String,
    pub kept: usize,
    pub total: usize,
}

/// Cut `v` so its JSON is at most `cap` bytes: the largest array loses its tail (the caller adds
/// `truncated` / `continue_from`). What still does not fit (one item larger than the answer) is cut by the answer rule
/// (answer_cap: by structure, the whole answer in a file) — WHIQ item 26: long strings were shortened here with no way to the rest.
pub fn trim(v: &mut Value, cap: usize) -> Option<Trimmed> {
    trim_list(v, cap, None)
}

/// [`trim`] cutting the list at `prefer` (a JSON pointer) first: a list other lists refer into is the one paged (find_text's
/// matches, never the paragraphs they name).
pub fn trim_list(v: &mut Value, cap: usize, prefer: Option<&str>) -> Option<Trimmed> {
    let len = |v: &Value| serde_json::to_string(v).map(|s| s.len()).unwrap_or(0);
    if len(v) <= cap {
        return None;
    }
    let mut first: Option<Trimmed> = None;
    // (item 76: until it fits — every pass cuts a list, so it ends; it was 4 passes, then the answer rule's cut)
    loop {
        let total_len = len(v);
        if total_len <= cap {
            break;
        }
        let preferred = prefer.and_then(|p| v.pointer(p).filter(|a| a.as_array().is_some_and(|a| !a.is_empty())).map(|a| (p.to_string(), len(a))));
        let Some((path, arr_len)) = preferred.or_else(|| largest_array(v, "")) else { break };
        // One list is paged (`continue_from` names one): when another would have to be cut too, the answer rule's cut takes the answer
        // as it is, the whole answer saved to a file and said (item 76 review: a second list was cut and never said).
        if first.as_ref().is_some_and(|f| f.path != path) {
            break;
        }
        let Some(arr) = v.pointer_mut(&path).and_then(Value::as_array_mut) else { break };
        let total = arr.len();
        // Bytes the rest of the document takes, then keep as many items as fit.
        // AGREED LIMIT (owner, 2026-11-28): 90 % of the room left — a page's list keeps a tenth of the room for the `truncated` /
        // `continue_from` keys added after it; an inner list is the one paged when it holds 80 % of its parent's bytes — why: item 26
        // rule 2, "Answer Size - Agreed, unify it", and item 64.3's one way to page (classified in item 76) — arbitrary by agreement.
        let rest = total_len.saturating_sub(arr_len);
        let budget = (cap.saturating_sub(rest)).saturating_mul(9) / 10;
        let mut used = 2usize;
        let mut kept = 0usize;
        for item in arr.iter() {
            let l = serde_json::to_string(item).map(|s| s.len()).unwrap_or(0) + 1;
            if used + l > budget {
                break;
            }
            used += l;
            kept += 1;
        }
        if kept >= total {
            break;
        }
        // (item 26 blind review: one item larger than the page is kept, so continue_from moves on; the answer rule then cuts it by
        // structure and saves it whole — with 0 kept, continue_from named the same offset for ever and the file held no item)
        let kept = kept.max(1);
        if kept >= total {
            break;
        }
        arr.truncate(kept);
        match first.as_mut() {
            Some(f) => f.kept = kept,
            None => first = Some(Trimmed { path: path.clone(), kept, total }),
        }
    }
    first
}

// (item 76: every level and every item is looked at — the list paged is the one that holds the bytes, however deep; it was 6 levels and
// the first 64 items)
fn largest_array(v: &Value, path: &str) -> Option<(String, usize)> {
    let here = match v {
        Value::Array(a) if a.len() > 1 => Some((path.to_string(), serde_json::to_string(v).map(|s| s.len()).unwrap_or(0), a.len())),
        _ => None,
    };
    let mut best = here.map(|(p, l, _)| (p, l));
    let children: Vec<(String, &Value)> = match v {
        Value::Object(o) => o.iter().map(|(k, c)| (format!("{path}/{}", k.replace('~', "~0").replace('/', "~1")), c)).collect(),
        Value::Array(a) => a.iter().enumerate().map(|(i, c)| (format!("{path}/{i}"), c)).collect(),
        _ => vec![],
    };
    for (p, c) in children {
        if let Some((cp, cl)) = largest_array(c, &p) {
            // Prefer the inner array only when it holds most of the bytes.
            let replace = match &best {
                None => true,
                Some((_, bl)) => cl * 10 > *bl * 8 && v.is_object(),
            };
            if replace {
                best = Some((cp, cl));
            }
        }
    }
    best
}

/// The largest array of `v` (where [`trim`] would cut): its JSON pointer.
pub fn bulk_pointer(v: &Value) -> Option<String> {
    largest_array(v, "").map(|(p, _)| p)
}

/// `offset` / `limit` applied to the array at `pointer` of `v`; returns the total length.
pub fn page(v: &mut Value, pointer: &str, offset: usize, limit: Option<usize>) -> Option<usize> {
    let arr = v.pointer_mut(pointer)?.as_array_mut()?;
    let total = arr.len();
    let start = offset.min(total);
    let end = limit.map_or(total, |l| start.saturating_add(l).min(total));
    let kept: Vec<Value> = arr.drain(..).skip(start).take(end - start).collect();
    *arr = kept;
    Some(total)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;


    /// Review of item 64: `overwrite` is an argument of the tools that write a file (in their schemas), refused on any other.
    #[test]
    fn overwrite_only_where_a_tool_writes() {
        let reads = json!({"type": "object", "properties": {"slide": {"type": "integer"}}});
        let n = normalize_args("inspect", &reads, &json!({"overwrite": true}));
        let e = n.error.expect("refused");
        assert!(e.reason.contains("`overwrite` is not an argument") && e.next_step.contains("writes no file"), "{e:?}");
        let writes = json!({"type": "object", "properties": {"path": {"type": "string"}, "overwrite": {"type": "boolean"}}});
        assert!(normalize_args("save", &writes, &json!({"overwrite": true})).error.is_none());
    }
    #[test]
    fn names_are_taken_exactly() {
        let names = ["render", "open", "server_status", "list_commands"];
        assert_eq!(resolve_tool("render", &names), Ok("render"));
        for other in ["Render", "listCommands", "load", "STATUS"] {
            assert!(resolve_tool(other, &names).is_err(), "{other}");
        }
        let e = resolve_tool("rendr", &names).unwrap_err();
        assert_eq!(e.first().map(String::as_str), Some("render"));
        let ids = ["slide.new", "slide.notes", "shape.fill"];
        assert_eq!(resolve_command("slide.new", &ids), Ok("slide.new"));
        for other in ["Slide.New", "slide_new"] {
            assert!(resolve_command(other, &ids).unwrap_err().contains(&"slide.new".to_string()), "{other}");
        }
        assert!(resolve_command("slide.nwe", &ids).unwrap_err().contains(&"slide.new".to_string()));
    }

    #[test]
    fn args_are_taken_by_their_names_and_others_refused() {
        let schema = json!({"properties": {"path": {"type": "string"}, "keepGoing": {"type": "boolean"}, "slide": {"type": "integer"}}});
        let n = normalize_args("t", &schema, &json!({"path": "a.pptx", "keepGoing": true, "slide": 3.0}));
        assert_eq!(n.args, json!({"path": "a.pptx", "keepGoing": true, "slide": 3}));
        assert!(n.error.is_none());
        for (sent, near) in [("File", "path"), ("keep_going", "keepGoing"), ("bogus", "")] {
            let e = normalize_args("t", &schema, &json!({sent: 1})).error.unwrap();
            assert!(e.reason.contains(&format!("`{sent}` is not an argument")) && e.next_step.contains(near), "{e:?}");
        }
        assert!(normalize_args("t", &schema, &json!([1])).error.is_some(), "arguments that are not an object");
        // item 26, rule 1: another type is refused in words (it was read: "3" as 3, "true" as true)
        let e = normalize_args("t", &schema, &json!({"slide": "3"})).error.unwrap();
        assert!(e.reason.contains("`slide` takes integer, and a string was sent") && e.next_step.contains("without quotes"), "{e:?}");
        assert!(normalize_args("t", &schema, &json!({"keepGoing": "yes"})).error.is_some());
        let req = json!({"properties": {"path": {"type": "string", "description": "the file"}}, "required": ["path"]});
        let e = normalize_args("t", &req, &json!({})).error.unwrap();
        assert!(e.reason.contains("missing required argument `path`"), "{e:?}");
    }

    #[test]
    fn oversized_values_are_trimmed_with_a_marker() {
        let mut v = json!({"slides": (0..5000).map(|i| json!({"index": i, "title": "x".repeat(40)})).collect::<Vec<_>>(), "theme": "T"});
        let t = trim(&mut v, 20_000).unwrap();
        assert_eq!(t.path, "/slides");
        assert_eq!(t.total, 5000);
        assert!(t.kept > 10 && t.kept < 5000);
        assert!(serde_json::to_string(&v).unwrap().len() <= 20_000);
        let mut small = json!({"a": 1});
        assert!(trim(&mut small, 100).is_none());
    }

    #[test]
    fn errors_are_classified() {
        let cx = ErrorContext { tool: "save", write_root: Some("/w".into()), ..Default::default() };
        let e = classify("automation path rejected: outside the write root /w: /etc/x", &cx);
        assert_eq!(e.code, code::OUTSIDE_ROOT);
        assert!(e.next_step.contains("/w"));
        let cx = ErrorContext { tool: "go_to_slide", slide_count: Some(3), ..Default::default() };
        let e = classify("slide.go: no slide 7", &cx);
        assert_eq!(e.code, code::OUT_OF_RANGE);
        assert!(e.next_step.contains("0..2"), "{}", e.next_step);
        let e = classify("deck.pptx: No space left on device (os error 28)", &cx);
        assert_eq!(e.code, code::DISK_FULL);
        assert!(code::ALL.contains(&e.code.as_str()));
    }
}
