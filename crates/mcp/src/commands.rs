//! WHIQ item 29.8 (owner, 2026-11-30): the commands that took over the tools they were. A tool that was a command under a second name
//! is gone as a tool; where it did more than its command, that runs when the command is called by `execute` or in a `batch`, so
//! nothing it did is lost: `text.find` names each match's shape and lists each paragraph once (was find_text), `edit.delete` refuses
//! an empty `ids` (delete_shapes), `slide.delete` takes `indices` (delete_slides), `shape.sizePosition` keeps a picture's aspect
//! ratio and says so (set_bounds), `shape.insert` takes `fill` and `line` (add_shape), `insert.textBox` takes `size`, `color` and
//! `align` (add_text_box), `insert.picture` takes `x`, `y`, `w`, `h` and keeps the aspect ratio (insert_picture), and `format.shape`
//! styles a shape's fill, outline and text in one step (format_shape). A step made of several commands is whole: one that fails
//! leaves the presentation as it was. The commands that open, make, save or close a presentation are the tools new / open / save /
//! close, and are refused here naming the tool.

use serde_json::{Map, Value, json};

use crate::backend::Backend;
use crate::rollback::Before;

/// Commands that open, make, save or close a presentation: each is a tool of its own (it gives or checks the `document` handle).
const LIFECYCLE: &[(&str, &str)] = &[
    ("file.new", "new"),
    ("file.open", "open"),
    ("file.adopt", "open"),
    ("file.openBytes", "open"),
    ("file.save", "save"),
    ("file.saveAs", "save"),
    ("file.saveTemplate", "save"),
    ("file.close", "close"),
];

/// The tool a lifecycle command is, with why: `(reason, next_step)`; None for any other command.
pub fn lifecycle_refusal(id: &str) -> Option<(String, String)> {
    let (cmd, tool) = LIFECYCLE.iter().find(|(c, _)| c.eq_ignore_ascii_case(id))?;
    let why = match *tool {
        "open" => "it gives the presentation's `document` handle and says what a save would drop",
        "save" => "the PowerPoint formats and .deckcraft save the presentation (a .potx is a template), any other format writes a copy",
        "close" => "it closes a presentation by its `document` handle",
        _ => "it gives the new presentation's `document` handle",
    };
    Some((format!("`{cmd}` is the tool `{tool}`"), format!("call {tool}: {why}")))
}

/// The command this MCP adds: a shape's fill, outline and text in one step.
pub const FORMAT_SHAPE: &str = "format.shape";
const FORMAT_SHAPE_PARAMS: &str = "{ids?: [id] (or id; default: the selected shapes), fill?: #RRGGBB|accent1..6|none, line?: \
#RRGGBB|accent1..6|none (outline), lineWidth?: pt, dash?: solid|dot|dash|lgDash|dashDot|sysDot|sysDash, head?: \
none|triangle|stealth|diamond|oval|arrow (start of a line), tail? (its end), bold?: bool, italic?: bool, size?: pt, color?: text \
colour, align?: left|center|right|justify} — a shape's fill, outline and text in one step";
const FORMAT_SHAPE_KEYS: &[&str] = &["ids", "id", "fill", "line", "lineWidth", "dash", "head", "tail", "bold", "italic", "size", "color", "align"];

/// The command this MCP adds for the Draw tab's pens (item 29.8): a stroke of ink through points, as the pen tool draws one with the
/// mouse (the tools `select_tool` and `pointer` did it headless; they are the desktop app's now).
pub const DRAW_INK: &str = "draw.ink";
const DRAW_INK_PARAMS: &str = "{points: [[x, y], …] slide pt (≥ 2: the stroke, in order), tool?: pen|highlighter|eraser (default pen: \
black 2 pt; highlighter: yellow 10 pt; eraser: removes the strokes it passes over)} → {ink: id} — one ink layer per slide, as \
PowerPoint's Draw tab; draw.inkToShape turns strokes into shapes";

/// The parameters a command reads beyond the engine's own (the tool it replaced read them), and how list_commands shows them.
const EXTRAS: &[(&str, &[&str], &str)] = &[
    ("shape.insert", &["fill", "line"], "fill?: #RRGGBB|accent1..6|none, line?: outline colour|none"),
    ("insert.textBox", &["size", "color", "align"], "size?: pt, color?: text colour, align?: left|center|right|justify"),
    (
        "insert.picture",
        &["x", "y", "w", "h", "lockAspect"],
        "x?, y?, w?, h?: pt (instead of rect; give one side and the other follows), lockAspect?: bool (default true: the picture \
         keeps its aspect ratio, as in PowerPoint — given both sides the width is used and the answer says so; false sets both freely)",
    ),
    ("slide.delete", &["indices"], "indices?: [index] (several slides at once)"),
];

/// The command list with the parameters each route adds, and `format.shape`.
pub fn listed(mut list: Vec<Value>) -> Vec<Value> {
    for c in list.iter_mut() {
        let Some((_, _, more)) = EXTRAS.iter().find(|(id, _, _)| c.get("id").and_then(Value::as_str) == Some(*id)) else { continue };
        let p = c.get("params").and_then(Value::as_str).unwrap_or_default().to_string();
        c["params"] = json!(with_extra(&p, more));
    }
    let pos = list.iter().position(|c| c.get("id").and_then(Value::as_str).is_some_and(|i| i.starts_with("format."))).unwrap_or(list.len());
    list.insert(
        pos,
        json!({"id": FORMAT_SHAPE, "label": "Format Shape", "menu": ["Shape Format"], "shortcut": null, "params": FORMAT_SHAPE_PARAMS, "enabled": true}),
    );
    let pos = list.iter().position(|c| c.get("id").and_then(Value::as_str).is_some_and(|i| i.starts_with("draw."))).unwrap_or(list.len());
    list.insert(
        pos,
        json!({"id": DRAW_INK, "label": "Draw (pen, highlighter, eraser)", "menu": ["Draw"], "shortcut": null, "params": DRAW_INK_PARAMS, "enabled": true}),
    );
    list
}

/// `more` inside the first `{…}` of a parameter summary (before its closing brace).
fn with_extra(params: &str, more: &str) -> String {
    let mut depth = 0i32;
    for (i, ch) in params.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return format!("{}, {more}{}", &params[..i], &params[i..]);
                }
            }
            _ => {}
        }
    }
    format!("{params} — also {more}")
}

fn exec(b: &mut dyn Backend, cmd: &str, params: Value) -> Result<Value, String> {
    b.call("engine.execute", json!({"command": cmd, "params": params}))
}

fn f(a: &Value, k: &str) -> Option<f64> {
    a.get(k).and_then(Value::as_f64)
}

fn given(a: &Value, k: &str) -> bool {
    a.get(k).is_some_and(|v| !v.is_null())
}

/// `params` without the keys in `drop`.
fn without(params: &Value, drop: &[&str]) -> Value {
    let mut p = params.as_object().cloned().unwrap_or_default();
    for k in drop {
        p.remove(*k);
    }
    Value::Object(p)
}

/// A step of several commands, whole: one that fails puts the presentations back as they were (in process; a connected app keeps
/// its own undo) and its error says nothing of it was applied.
fn whole(b: &mut dyn Backend, run: impl FnOnce(&mut dyn Backend) -> Result<Value, String>) -> Result<Value, String> {
    let before = b.session().map(|s| Before::take(s));
    let r = run(b);
    match r {
        Err(e) => match (before, b.session()) {
            (Some(before), Some(s)) => {
                before.restore(s);
                Err(format!("nothing of this command was applied. {e}"))
            }
            _ => Err(e),
        },
        ok => ok,
    }
}

/// Run command `id` (its canonical id) for `execute` or a `batch` step: its params checked against its own summary (a misspelt one is
/// refused, as is one of the wrong type, and nothing runs), then the command, with what the tool it replaced did.
pub fn run(b: &mut dyn Backend, id: &str, params: Value) -> Result<Value, String> {
    if let Some((reason, next)) = lifecycle_refusal(id) {
        return Err(format!("{reason}: {next}"));
    }
    let params = if params.is_null() { json!({}) } else { params };
    typed_check(id, &params)?;
    if id == FORMAT_SHAPE {
        check_format_shape(&params)?
    } else if id == DRAW_INK {
        check_ink(&params)?
    } else {
        let extra: &[&str] = EXTRAS.iter().find(|(c, _, _)| *c == id).map_or(&[], |(_, k, _)| k);
        deckcraft_engine::cmd::check_params_with(id, &without(&params, extra), extra)
            .map_err(|e| format!("{e} (nothing was done; list_commands has the command's params)"))?
    }
    let v = match id {
        FORMAT_SHAPE => whole(b, |b| format_shape(b, &params))?,
        DRAW_INK => whole(b, |b| draw_ink(b, &params))?,
        "text.find" => find(b, &params)?,
        "edit.delete" => delete_shapes(b, &params)?,
        "slide.delete" if given(&params, "indices") => whole(b, |b| delete_slides(b, &params))?,
        "shape.sizePosition" => size_position(b, &params)?,
        "shape.insert" if given(&params, "fill") || given(&params, "line") => whole(b, |b| insert_shape(b, &params))?,
        "insert.textBox" if ["size", "color", "align"].iter().any(|k| given(&params, k)) => whole(b, |b| text_box(b, &params))?,
        "insert.picture" if ["x", "y", "w", "h", "rect", "lockAspect"].iter().any(|k| given(&params, k)) => whole(b, |b| picture(b, &params))?,
        _ => exec(b, id, params)?,
    };
    Ok(v)
}

/// Whether command `id` only reads, so its answer pages like a read tool's (calling it again changes nothing).
pub fn reads_only(id: &str, params: &Value) -> bool {
    READ_COMMANDS.iter().any(|c| c.eq_ignore_ascii_case(id)) && params.get("out").is_none_or(Value::is_null)
}

/// (item 29.8, point 162) The commands that only read: they change neither the presentation nor a file — the reads (text, finds,
/// lists, inspections, checks) and the moves of the selection and between slides, as PowerPoint's own are. The engine's own flags
/// (no journal, no undo) are not this: they are also on text.compose, which changes the text. `file.renderPreview` and
/// `file.exportMarkdown` read only without `out` (the `params.out` rule). The platform lets a planning chat and its read-only
/// advisor run these (`whiq/reads_when`).
pub const READ_COMMANDS: &[&str] = &[
    // reads
    "text.find", "text.get", "xml.read", "file.info", "file.templates", "file.recovery.list", "file.renderPreview", "file.exportMarkdown",
    "slide.colorAt", "document.inspect", "slide.inspect", "shape.inspect", "shape.sites", "shape.points", "smartArt.nodes", "font.used",
    "format.state", "shape.presets", "guide.list", "picture.styles", "picture.recolors", "design.themes", "design.variants",
    "design.ideas", "transition.list", "animation.list", "animation.get", "comment.list", "comment.next", "comment.prev",
    "review.accessibility", "review.spelling", "review.dictionary", "review.thesaurus", "review.revisions", "commands.list",
    "media.info",
    // moves of the selection and between slides
    "edit.select", "edit.selectAll", "edit.deselect", "slide.go", "slide.next", "slide.previous", "slide.first", "slide.last",
    "slide.selectSlides", "text.select", "text.selectAll", "text.selectWord", "text.selectParagraph", "table.selectCells", "edit.copy",
];

/// The types the tools these commands replaced checked (their schemas), under the commands' own parameter names: a number sent as
/// text, a flag as a word, an index below 0 are refused in words as the tools refused them (item 26, rule 1) — the command's own
/// summary does not say every type. Parameters not listed here are the command's to check.
fn typed(id: &str) -> Option<Value> {
    let n = json!({"type": "number"});
    let i = json!({"type": "integer", "minimum": 0});
    let ids = json!({"type": "array", "items": {"type": "integer", "minimum": 0}});
    let b = json!({"type": "boolean"});
    let s = json!({"type": "string"});
    let a = json!({"type": "array"});
    let rect = json!({"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4});
    let props = match id {
        "slide.go" | "slide.inspect" => json!({"index": i, "id": i}),
        "slide.new" => json!({"layout": s, "title": s, "body": s, "at": i}),
        "slide.notes" => json!({"text": s, "index": i}),
        "slide.delete" => json!({"index": i, "indices": a, "ids": ids}),
        "text.set" => json!({"id": i, "text": s, "cell": ids}),
        "text.find" => json!({"text": s, "matchCase": b, "wholeWords": b}),
        "text.replace" => json!({"text": s, "with": s, "matchCase": b, "wholeWords": b}),
        "edit.delete" => json!({"ids": ids}),
        "edit.select" => json!({"ids": ids, "add": b, "toggle": b}),
        "shape.insert" => json!({"preset": s, "rect": rect, "text": s, "fill": s, "line": s, "percentOf": i, "relativeTo": s}),
        "insert.textBox" => json!({"rect": rect, "text": s, "size": n, "color": s, "align": s, "percentOf": i, "relativeTo": s}),
        "shape.freeform" => json!({"points": a, "closed": b, "smooth": b, "percentOf": i, "relativeTo": s}),
        "insert.picture" => json!({"path": s, "data": s, "name": s, "rect": rect, "x": n, "y": n, "w": n, "h": n, "lockAspect": b}),
        "insert.table" => json!({"rows": i, "cols": i, "rect": rect, "data": a}),
        "insert.chart" => json!({"type": s, "rect": rect, "categories": a, "series": a, "title": s}),
        "shape.sizePosition" => json!({"x": n, "y": n, "w": n, "h": n, "rot": n, "scaleW": n, "scaleH": n, "lockAspect": b, "ids": ids, "id": i}),
        "chart.type" => json!({"id": i, "type": s}),
        "chart.data" => json!({"id": i, "categories": a, "series": a}),
        "chart.options" => json!({"id": i, "title": {"type": ["string", "null"]}}),
        "design.adoptTemplate" => json!({"path": s}),
        DRAW_INK => json!({"points": a, "tool": s}),
        FORMAT_SHAPE => {
            json!({"ids": ids, "id": i, "fill": s, "line": s, "lineWidth": n, "dash": s, "head": s, "tail": s, "bold": b, "italic": b, "size": n, "color": s, "align": s})
        }
        _ => return None,
    };
    Some(json!({"type": "object", "properties": props}))
}

/// [`typed`]'s check: the first parameter of a wrong type (or an array entry of one) is refused, nothing done.
fn typed_check(id: &str, params: &Value) -> Result<(), String> {
    let Some(schema) = typed(id) else { return Ok(()) };
    let props = &schema["properties"];
    let only: Map<String, Value> =
        params.as_object().into_iter().flatten().filter(|(k, _)| props.get(k.as_str()).is_some()).map(|(k, v)| (k.clone(), v.clone())).collect();
    if let Some(e) = crate::contract::normalize_args(id, &schema, &Value::Object(only.clone())).error {
        let hint = if e.next_step.contains("without quotes") { ": send it without quotes" } else { "" };
        return Err(format!("{id}: {}{hint} (nothing was done; list_commands has the command's params)", e.reason));
    }
    for (k, v) in &only {
        let p = &props[k.as_str()];
        let Some(list) = v.as_array() else { continue };
        if let Some(n) = p.get("minItems").and_then(Value::as_u64).filter(|n| list.len() as u64 != *n) {
            return Err(format!("{id}: `{k}` takes {n} numbers ([x, y, w, h] in points), and {} were sent (nothing was done)", list.len()));
        }
        let want = p["items"]["type"].as_str().unwrap_or_default();
        let fits = |x: &Value| match want {
            "integer" => x.is_u64(),
            "number" => x.is_number(),
            _ => true,
        };
        if let Some(bad) = list.iter().find(|x| !fits(x)) {
            let quoted = bad.as_str().is_some_and(|t| t.trim().parse::<f64>().is_ok());
            return Err(format!(
                "{id}: `{k}` takes {} in its list, and {bad} was sent{} (nothing was done)",
                if want == "integer" { "whole numbers from 0" } else { "numbers" },
                if quoted { ": send it without quotes" } else { "" }
            ));
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ the routes

/// `text.find`: each match with its shape's name; each paragraph a match is in is listed ONCE in `paragraphs` and the match names it
/// (`p`, its index there). (item 26 blind review: every match carried its own copy of its paragraph — one 45,000-character paragraph
/// searched for "ab" held 15,000 copies, 2.6 GB.)
fn find(b: &mut dyn Backend, p: &Value) -> Result<Value, String> {
    let found = exec(b, "text.find", p.clone())?;
    let mut matches = found.as_array().cloned().unwrap_or_default();
    let mut slides: std::collections::HashMap<u64, Value> = std::collections::HashMap::new();
    let mut paragraphs: Vec<Value> = Vec::new();
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for m in matches.iter_mut() {
        let Some(si) = m.get("slide").and_then(Value::as_u64) else { continue };
        let sv = slides.entry(si).or_insert_with(|| exec(b, "slide.inspect", json!({"index": si})).unwrap_or(Value::Null));
        let para = m.get("para").and_then(Value::as_u64).unwrap_or(0) as usize;
        let key = format!(
            "{si}|{}|{}|{para}",
            m.get("shape").map(Value::to_string).unwrap_or_default(),
            m.get("cell").map(Value::to_string).unwrap_or_default()
        );
        let text = match m.get("shape").and_then(Value::as_u64) {
            Some(sid) => find_shape_json(sv.get("shapes"), sid).and_then(|sh| {
                m["name"] = sh.get("name").cloned().unwrap_or(Value::Null);
                match m.get("cell").and_then(Value::as_array) {
                    Some(rc) => cell_text(&sh, rc),
                    None => sh.get("text").and_then(Value::as_str).map(String::from),
                }
            }),
            None => sv.get("notes").and_then(Value::as_str).map(String::from),
        };
        if let Some(t) = text {
            let n = *seen.entry(key).or_insert_with(|| {
                paragraphs.push(json!(t.split('\n').nth(para).unwrap_or("")));
                paragraphs.len() - 1
            });
            m["p"] = json!(n);
        }
    }
    Ok(
        json!({"count": matches.len(), "matches": matches, "paragraphs": paragraphs, "paragraphs_note": "each paragraph a match is in, once; a match's `p` is its index here"}),
    )
}

/// `edit.delete`: `ids` given empty is refused (it would delete the selection, which the caller did not name).
fn delete_shapes(b: &mut dyn Backend, p: &Value) -> Result<Value, String> {
    let ids = p.get("ids").filter(|v| !v.is_null());
    if ids.is_some_and(|v| v.as_array().is_none_or(Vec::is_empty)) {
        return Err("invalid `ids`: name the shapes to delete (inspect with `slide` lists them); nothing was deleted".into());
    }
    let r = exec(b, "edit.delete", p.clone())?;
    // the shapes named, as the tool answered (with how many went, when the command says)
    Ok(match (ids, r.as_u64().or_else(|| r.get("deleted").and_then(Value::as_u64))) {
        (Some(ids), Some(n)) => json!({"deleted": ids, "count": n}),
        (Some(ids), None) if r.is_null() => json!({"deleted": ids}),
        _ => r,
    })
}

/// `slide.delete` with `indices`: each a slide index from 0 (any other entry is refused, nothing deleted); last first, so the indices
/// still name the slides asked for.
fn delete_slides(b: &mut dyn Backend, p: &Value) -> Result<Value, String> {
    if given(p, "index") || given(p, "ids") {
        return Err("invalid arguments: give `indices` or `index` / `ids`, not both; nothing was deleted".into());
    }
    let list = p.get("indices").and_then(Value::as_array).cloned().unwrap_or_default();
    let wrong: Vec<String> = list.iter().filter(|v| v.as_u64().is_none()).map(Value::to_string).collect();
    if !wrong.is_empty() {
        return Err(format!("invalid `indices`: {} — each is a slide index from 0 (inspect lists them); nothing was deleted", wrong.join(", ")));
    }
    let mut idx: Vec<u64> = list.iter().filter_map(Value::as_u64).collect();
    if idx.is_empty() {
        return Err("invalid `indices`: name the slides to delete (0-based); nothing was deleted".into());
    }
    idx.sort_unstable();
    idx.dedup();
    for i in idx.iter().rev() {
        exec(b, "slide.delete", json!({"index": i}))?;
    }
    Ok(json!({"deleted": idx}))
}

/// The shapes a command acts on: `ids`, else `id`, else the selection.
fn targets(b: &mut dyn Backend, p: &Value) -> Vec<u64> {
    if let Some(ids) = p.get("ids").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        return ids.iter().filter_map(Value::as_u64).collect();
    }
    if let Some(id) = p.get("id").and_then(Value::as_u64) {
        return vec![id];
    }
    exec(b, "document.inspect", json!({}))
        .ok()
        .and_then(|d| d["selection"]["shapes"].as_array().map(|a| a.iter().filter_map(Value::as_u64).collect()))
        .unwrap_or_default()
}

/// `shape.sizePosition`: a shape that is not on the slide is refused (it answered ok and changed nothing); a picture keeps its
/// aspect ratio unless `lockAspect: false` is given, as in PowerPoint (owner, 2026-11-02), and the answer says what followed.
fn size_position(b: &mut dyn Backend, p: &Value) -> Result<Value, String> {
    if !["x", "y", "w", "h", "rot", "scaleW", "scaleH"].iter().any(|k| given(p, k)) {
        // no size or position: the command opens its dialog in the app
        return exec(b, "shape.sizePosition", p.clone());
    }
    let ids = targets(b, p);
    let mut before = Vec::new();
    for id in &ids {
        match current_shape(b, *id) {
            Some(sh) => before.push((*id, sh)),
            None => {
                return Err(format!(
                    "invalid `ids`: {id} is no shape of this slide (inspect with `slide` lists the shapes and their ids); nothing was changed"
                ));
            }
        }
    }
    let lock = p.get("lockAspect").and_then(Value::as_bool);
    let is_picture = |sh: &Value| sh.get("kind").and_then(Value::as_str) == Some("picture");
    let pictures: Vec<u64> = before.iter().filter(|(_, sh)| is_picture(sh)).map(|(i, _)| *i).collect();
    let others: Vec<u64> = before.iter().filter(|(_, sh)| !is_picture(sh)).map(|(i, _)| *i).collect();
    // WHIQ (item 78): the engine's note is carried (a table as tall as its text needs, not as asked) — the answer was rebuilt
    // without it
    let note_of = |v: &Value| v.get("note").and_then(Value::as_str).map(str::to_string);
    let mut engine_notes: Vec<String> = Vec::new();
    if lock.is_some() || pictures.is_empty() {
        engine_notes.extend(note_of(&exec(b, "shape.sizePosition", p.clone())?));
    } else {
        // pictures with the ratio locked, any other shape as asked
        let base = without(p, &["id", "ids", "lockAspect"]);
        let got = whole(b, |b| {
            let mut q = base.clone();
            q["ids"] = json!(pictures);
            q["lockAspect"] = json!(true);
            let mut got: Vec<String> = note_of(&exec(b, "shape.sizePosition", q)?).into_iter().collect();
            if !others.is_empty() {
                let mut q = base.clone();
                q["ids"] = json!(others);
                got.extend(note_of(&exec(b, "shape.sizePosition", q)?));
            }
            Ok(json!(got))
        })?;
        engine_notes.extend(got.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string));
    }
    let unlock = lock == Some(false);
    let mut notes = Vec::new();
    for (id, sh) in before.iter().filter(|(_, sh)| is_picture(sh)) {
        let mut one = json!({"id": id});
        let after = current_shape(b, *id);
        aspect_note(&mut one, p, Some(sh), after.as_ref(), unlock);
        notes.push(one);
    }
    let mut out = match (ids.as_slice(), notes.as_slice()) {
        ([_], [one]) => one.clone(),
        (_, []) => json!({"ids": ids}),
        _ => json!({"ids": ids, "pictures": notes}),
    };
    if !engine_notes.is_empty() {
        let mut all: Vec<String> = out.get("note").and_then(Value::as_str).map(str::to_string).into_iter().collect();
        all.extend(engine_notes);
        out["note"] = json!(all.join("; "));
    }
    Ok(out)
}

/// `draw.ink`'s parameters: points of two numbers each, at least two; a tool the pens have; another key refused.
fn check_ink(p: &Value) -> Result<(), String> {
    if let Some(k) = p.as_object().into_iter().flat_map(|o| o.keys()).find(|k| !matches!(k.as_str(), "points" | "tool")) {
        return Err(format!("{DRAW_INK}: `{k}` is not a param of this command (it takes: points, tool) (nothing was done)"));
    }
    let ok = p["points"].as_array().is_some_and(|a| a.len() >= 2 && a.iter().all(|pt| pt.as_array().is_some_and(|xy| xy.len() == 2 && xy.iter().all(Value::is_number))));
    if !ok {
        return Err(format!("{DRAW_INK}: `points` takes at least two [x, y] points in slide pt ([[100, 100], [160, 130]]), and {} was sent (nothing was done)", p["points"]));
    }
    if let Some(t) = p.get("tool").filter(|t| !t.is_null()) {
        if !matches!(t.as_str(), Some("pen" | "highlighter" | "eraser")) {
            return Err(format!("{DRAW_INK}: `tool` is pen, highlighter or eraser, and {t} was sent (nothing was done)"));
        }
    }
    Ok(())
}

/// `draw.ink`: the pen chosen, the stroke drawn through the points (down, drags, up), the pointer back to selecting.
fn draw_ink(b: &mut dyn Backend, p: &Value) -> Result<Value, String> {
    let tool = p.get("tool").and_then(Value::as_str).unwrap_or("pen");
    let pts = p["points"].as_array().cloned().unwrap_or_default();
    let ev = |kind: &str, pt: &Value| json!({"kind": kind, "x": pt[0], "y": pt[1]});
    let mut events = vec![ev("down", &pts[0])];
    events.extend(pts[1..].iter().map(|pt| ev("drag", pt)));
    events.push(ev("up", &pts[pts.len() - 1]));
    b.call("ui.tool.select", json!({"tool": tool}))?;
    let r = b.call("ui.pointer", json!({"events": events}));
    let _ = b.call("ui.tool.select", json!({"tool": "select"}));
    let r = r?;
    // the pointer answers each event; the ink layer is named by the stroke's last answer
    let ink = r.get("result").and_then(|x| x.get("ink")).cloned().or_else(|| r.get("ink").cloned());
    Ok(match ink {
        Some(id) => json!({"ink": id, "tool": tool, "points": pts.len()}),
        None if tool == "eraser" => json!({"tool": tool, "points": pts.len()}),
        None => return Err(format!("{DRAW_INK}: the stroke drew nothing (is a slide open?)")),
    })
}

/// `format.shape`'s parameters: a misspelt one refused, a wrong type refused, nothing asked refused.
fn check_format_shape(p: &Value) -> Result<(), String> {
    if let Some(k) = p.as_object().into_iter().flat_map(|o| o.keys()).find(|k| !FORMAT_SHAPE_KEYS.contains(&k.as_str())) {
        return Err(format!("{FORMAT_SHAPE}: `{k}` is not a param of this command (it takes: {}) (nothing was done)", FORMAT_SHAPE_KEYS.join(", ")));
    }
    for k in ["bold", "italic"] {
        if p.get(k).is_some_and(|v| !v.is_null() && !v.is_boolean()) {
            return Err(format!("{FORMAT_SHAPE}: `{k}` takes true or false, and {} was sent (nothing was done)", p[k]));
        }
    }
    for k in ["size", "lineWidth"] {
        if p.get(k).is_some_and(|v| !v.is_null() && !v.is_number()) {
            return Err(format!("{FORMAT_SHAPE}: `{k}` takes a number of points, and {} was sent (nothing was done)", p[k]));
        }
    }
    if p.get("ids").is_some_and(|v| !v.is_null() && v.as_array().is_none_or(|a| a.is_empty() || a.iter().any(|x| !x.is_u64()))) {
        return Err(format!(
            "{FORMAT_SHAPE}: `ids` takes shape ids ([3, 7]; inspect with `slide` lists them), and {} was sent (nothing was done)",
            p["ids"]
        ));
    }
    if !FORMAT_SHAPE_KEYS[2..].iter().any(|k| given(p, k)) {
        return Err(format!("{FORMAT_SHAPE}: missing what to change: give at least one of {} (nothing was done)", FORMAT_SHAPE_KEYS[2..].join(", ")));
    }
    Ok(())
}

/// `format.shape`: fill, outline, then the text formats on the shapes (selected first when named).
fn format_shape(b: &mut dyn Backend, a: &Value) -> Result<Value, String> {
    let named: Option<Value> = a.get("ids").filter(|v| !v.is_null()).cloned().or_else(|| a.get("id").filter(|v| !v.is_null()).map(|i| json!([i])));
    let on = |mut p: Map<String, Value>| {
        if let Some(ids) = &named {
            p.insert("ids".into(), ids.clone());
        }
        Value::Object(p)
    };
    if let Some(c) = a.get("fill").and_then(Value::as_str) {
        let mut p = Map::new();
        if c == "none" {
            p.insert("none".into(), json!(true));
        } else {
            p.insert("color".into(), json!(c));
        }
        exec(b, "shape.fill", on(p))?;
    }
    let mut line = Map::new();
    if let Some(c) = a.get("line").and_then(Value::as_str) {
        if c == "none" {
            line.insert("none".into(), json!(true));
        } else {
            line.insert("color".into(), json!(c));
        }
    }
    for (k, to) in [("lineWidth", "width"), ("dash", "dash"), ("head", "head"), ("tail", "tail")] {
        if let Some(v) = a.get(k).filter(|v| !v.is_null()) {
            line.insert(to.into(), v.clone());
        }
    }
    if !line.is_empty() {
        exec(b, "shape.line", on(line))?;
    }
    if ["bold", "italic", "size", "color", "align"].iter().any(|k| given(a, k)) {
        let _ = exec(b, "text.exit", json!({}));
        if let Some(ids) = &named {
            exec(b, "edit.select", json!({"ids": ids}))?;
        }
        if let Some(v) = a.get("bold").and_then(Value::as_bool) {
            exec(b, "format.bold", json!({"on": v}))?;
        }
        if let Some(v) = a.get("italic").and_then(Value::as_bool) {
            exec(b, "format.italic", json!({"on": v}))?;
        }
        if let Some(v) = a.get("size").filter(|v| v.is_number()) {
            exec(b, "format.size", json!({"size": v}))?;
        }
        if let Some(v) = a.get("color").filter(|v| v.is_string()) {
            exec(b, "format.color", json!({"color": v}))?;
        }
        if let Some(v) = a.get("align").filter(|v| v.is_string()) {
            exec(b, "format.align", json!({"align": v}))?;
        }
    }
    Ok(json!({"ids": named.unwrap_or_else(|| json!(targets(b, &json!({}))))}))
}

/// `shape.insert` with `fill` / `line`: the shape, then its fill and outline.
fn insert_shape(b: &mut dyn Backend, a: &Value) -> Result<Value, String> {
    let v = exec(b, "shape.insert", without(a, &["fill", "line"]))?;
    let id = v.get("id").cloned().unwrap_or_default();
    for (k, cmd) in [("fill", "shape.fill"), ("line", "shape.line")] {
        if let Some(c) = a.get(k).and_then(Value::as_str) {
            let p = if c == "none" { json!({"id": id, "none": true}) } else { json!({"id": id, "color": c}) };
            exec(b, cmd, p)?;
        }
    }
    Ok(v)
}

/// `insert.textBox` with `size` / `color` / `align`: the box, then its text formats (a format that cannot be applied fails the step,
/// and the box goes too).
fn text_box(b: &mut dyn Backend, a: &Value) -> Result<Value, String> {
    let v = exec(b, "insert.textBox", without(a, &["size", "color", "align"]))?;
    let id = v.get("id").cloned().unwrap_or_default();
    let _ = exec(b, "text.exit", json!({}));
    exec(b, "edit.select", json!({"ids": [id]}))?;
    if let Some(s) = a.get("size").filter(|v| !v.is_null()) {
        exec(b, "format.size", json!({"size": s}))?;
    }
    if let Some(c) = a.get("color").filter(|v| !v.is_null()) {
        exec(b, "format.color", json!({"color": c}))?;
    }
    if let Some(al) = a.get("align").filter(|v| !v.is_null()) {
        exec(b, "format.align", json!({"align": al}))?;
    }
    Ok(v)
}

/// `insert.picture` with a place or size: the picture keeps its aspect ratio unless `lockAspect: false`, as in PowerPoint (owner,
/// 2026-11-02): it goes in at its own size, then the position and size asked for are applied with the ratio locked, and the answer
/// says which side followed. `rect` is the four sides at once.
fn picture(b: &mut dyn Backend, a: &Value) -> Result<Value, String> {
    let sides = ["x", "y", "w", "h"];
    let rect = a.get("rect").filter(|v| !v.is_null());
    if rect.is_some() && sides.iter().any(|k| given(a, k)) {
        return Err("invalid arguments: give `rect` or x, y, w, h, not both; nothing was inserted".into());
    }
    let mut want = Map::new();
    match rect.and_then(Value::as_array) {
        Some(r) if r.len() == 4 && r.iter().all(Value::is_number) => {
            for (k, v) in sides.iter().zip(r) {
                want.insert((*k).into(), v.clone());
            }
        }
        Some(_) | None if rect.is_some() => {
            return Err(format!("invalid `rect`: [x, y, w, h] in points, and {} was sent; nothing was inserted", rect.unwrap_or(&Value::Null)));
        }
        _ => {
            for k in sides {
                if let Some(n) = f(a, k) {
                    want.insert(k.into(), json!(n));
                }
            }
        }
    }
    let unlock = a.get("lockAspect").and_then(Value::as_bool) == Some(false);
    let own = without(a, &["x", "y", "w", "h", "rect", "lockAspect"]);
    if unlock && want.len() == 4 {
        let mut p = own;
        p["rect"] = json!([want["x"], want["y"], want["w"], want["h"]]);
        return exec(b, "insert.picture", p);
    }
    let v = exec(b, "insert.picture", own)?;
    let Some(sid) = v.get("id").and_then(Value::as_u64) else { return Ok(v) };
    if want.is_empty() {
        return Ok(v);
    }
    let before = current_shape(b, sid);
    let asked = Value::Object(want.clone());
    let mut q = Value::Object(want);
    q["ids"] = json!([sid]);
    if !unlock {
        q["lockAspect"] = json!(true);
    }
    exec(b, "shape.sizePosition", q).map_err(|e| format!("the picture's position and size could not be applied: {e}"))?;
    let mut out = v.clone();
    let after = current_shape(b, sid);
    aspect_note(&mut out, &asked, before.as_ref(), after.as_ref(), unlock);
    Ok(out)
}

// ------------------------------------------------------------------ helpers

/// A shape on the current slide, as slide.inspect lists it (kind, box [x, y, w, h]); groups' children too.
fn current_shape(b: &mut dyn Backend, id: u64) -> Option<Value> {
    let sv = exec(b, "slide.inspect", json!({})).ok()?;
    find_shape_json(sv.get("shapes"), id)
}

fn box_of(sh: Option<&Value>) -> Option<[f64; 4]> {
    let v = sh?.get("box")?.as_array()?;
    Some([v.first()?.as_f64()?, v.get(1)?.as_f64()?, v.get(2)?.as_f64()?, v.get(3)?.as_f64()?])
}

/// WHIQ (owner, 2026-11-02): say what a picture resize did — the side that followed the locked ratio, the height that was not
/// used, or that an unlocked resize changed the picture's shape.
fn aspect_note(out: &mut Value, a: &Value, before: Option<&Value>, after: Option<&Value>, unlock: bool) {
    let (Some(b0), Some(b1)) = (box_of(before), box_of(after)) else { return };
    out["box"] = json!(b1.iter().map(|n| (n * 100.0).round() / 100.0).collect::<Vec<_>>());
    let pt = |n: f64| format!("{} pt", (n * 100.0).round() / 100.0);
    let (gw, gh) = (f(a, "w"), f(a, "h"));
    if !unlock {
        let note = match (gw, gh) {
            (Some(_), Some(h)) => format!(
                "Aspect ratio locked (a picture's default): the width was applied and the height followed to {}; the height you asked ({}) was not used. To set both sides freely pass lockAspect: false — a large change of shape squeezes or stretches the photo.",
                pt(b1[3]),
                pt(h)
            ),
            (Some(_), None) => format!("Aspect ratio locked: the height followed to {}.", pt(b1[3])),
            (None, Some(_)) => format!("Aspect ratio locked: the width followed to {}.", pt(b1[2])),
            (None, None) => return,
        };
        out["note"] = json!(note);
    } else if b0[3] > 0.0 && b1[3] > 0.0 {
        let (r0, r1) = (b0[2] / b0[3], b1[2] / b1[3]);
        if (r1 / r0 - 1.0).abs() > 1e-6 {
            out["note"] = json!(format!(
                "Aspect ratio unlocked: the picture's shape changed from {:.3}:1 to {:.3}:1, so the photo is squeezed or stretched — render the slide to check it reads right.",
                r0, r1
            ));
        }
    }
}

fn find_shape_json(shapes: Option<&Value>, id: u64) -> Option<Value> {
    for sh in shapes.and_then(Value::as_array)? {
        if sh.get("id").and_then(Value::as_u64) == Some(id) {
            return Some(sh.clone());
        }
        if let Some(found) = find_shape_json(sh.get("children"), id) {
            return Some(found);
        }
    }
    None
}

fn cell_text(sh: &Value, rc: &[Value]) -> Option<String> {
    let (r, c) = (rc.first()?.as_u64()? as usize, rc.get(1)?.as_u64()? as usize);
    let rows = sh.get("table").and_then(|t| t.get("cells").or_else(|| t.get("rows"))).or_else(|| sh.get("cells"))?;
    let cell = rows.as_array()?.get(r)?.as_array()?.get(c)?;
    cell.as_str().map(String::from).or_else(|| cell.get("text").and_then(Value::as_str).map(String::from))
}
