//! MCP tool definitions (names, descriptions, JSON Schemas) and their implementations on top of a
//! [`Backend`].

use serde_json::{Value, json};

use crate::backend::Backend;
use crate::headless::NEEDS_APP;
use crate::rollback::Before;

/// The result of `tools/call`: MCP content blocks plus the `isError` flag.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolResult {
    pub content: Vec<Value>,
    pub is_error: bool,
}

impl ToolResult {
    pub fn text(t: impl Into<String>) -> Self {
        Self { content: vec![json!({"type": "text", "text": t.into()})], is_error: false }
    }
    pub fn json(v: &Value) -> Self {
        Self::text(serde_json::to_string_pretty(v).unwrap_or_default())
    }
    pub fn error(t: impl Into<String>) -> Self {
        Self { content: vec![json!({"type": "text", "text": t.into()})], is_error: true }
    }
    pub fn image(png_base64: String, info: &Value) -> Self {
        Self {
            content: vec![json!({"type": "image", "data": png_base64, "mimeType": "image/png"}), json!({"type": "text", "text": info.to_string()})],
            is_error: false,
        }
    }
    pub fn to_value(&self) -> Value {
        json!({"content": self.content, "isError": self.is_error})
    }
}

fn num(desc: &str) -> Value {
    json!({"type": "number", "description": desc})
}
fn int(desc: &str) -> Value {
    json!({"type": "integer", "minimum": 0, "description": desc})
}
fn string(desc: &str) -> Value {
    json!({"type": "string", "description": desc})
}
fn boolean(desc: &str) -> Value {
    json!({"type": "boolean", "description": desc})
}
fn mods_schema() -> Value {
    json!({"type": "object", "additionalProperties": false, "description": "Modifier keys (cmd = Command on macOS / Ctrl elsewhere; alt = Option)", "properties": {"shift": {"type": "boolean"}, "alt": {"type": "boolean"}, "cmd": {"type": "boolean"}}})
}
fn obj(props: Value, required: &[&str]) -> Value {
    let mut o = json!({"type": "object", "properties": props, "additionalProperties": false});
    if !required.is_empty() {
        o["required"] = json!(required);
    }
    o
}
/// The tools that can write a file: save, the commands of execute and batch (exports), export_markdown and render_preview (`out`),
/// render (`path`).
pub const WRITES_FILES: &[&str] = &["save", "execute", "batch", "export_markdown", "render_preview", "render"];

fn tool(name: &str, title: &str, desc: &str, schema: Value, read_only: bool) -> Value {
    let (destructive, idempotent) = hints(name, read_only);
    let mut schema = schema;
    // WHIQ: every tool takes the caller's name (comments and document properties carry it), and
    // the arguments every craft app's tools take (CONTRACT-PARITY.md).
    if let Some(props) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        props.insert("caller".into(), json!({"type": "string", "description": "Who is making this call (author of comments and of the saved file); default: the server's --author, else \"Presenter\""}));
        if !matches!(name, "server_status" | "job_status" | "cancel") {
            props
                .entry("async")
                .or_insert(json!({"type": "boolean", "description": "Run as a job: answer at once with a job_id and poll job_status"}));
            // WHIQ (item 26, rule 2): a reading tool pages by size (`continue_from`); a tool that changes the presentation is never
            // called again for the rest of its answer (that would repeat its changes): its answer is cut by structure, whole in a file
            // (open, a reader since point 144, takes none: called again it opens the file again)
            if read_only && !props.contains_key("offset") && name != "open" {
                props.entry("continue_from").or_insert(
                    json!({"type": "integer", "minimum": 0, "description": "Where to resume an answer cut to the answer size (its continue_from)"}),
                );
            }
            // (review of item 64) `overwrite` is an argument of the tools that write a file, in their schemas; on any other tool it
            // was taken and did nothing
            if WRITES_FILES.contains(&name) {
                props
                    .entry("overwrite")
                    .or_insert(json!({"type": "boolean", "description": "Replace an existing file at the path instead of renaming it OLD_<name>"}));
            }
        }
    }
    // WHIQ: every tool that acts on a presentation takes `document` (its handle); opening tools answer with it.
    if !NO_DOCUMENT.contains(&name)
        && !crate::server::OPENS_DOCUMENT.contains(&name)
        && let Some(props) = schema.get_mut("properties").and_then(Value::as_object_mut)
    {
        props.insert(
            "document".into(),
            json!({"type": "string", "description": "The presentation to act on: the `document` handle open / new returned (default: the active one)"}),
        );
    }
    let mut def = json!({"name": name, "title": title, "description": desc, "inputSchema": schema, "annotations": {
        "title": title,
        "readOnlyHint": read_only,
        "destructiveHint": destructive,
        "idempotentHint": idempotent,
        "openWorldHint": false
    }});
    if let Some(files) = files_meta(name) {
        def["_meta"] = json!({"whiq/files": files});
    }
    // (item 29.8) `_meta["whiq/reads_when"]`: the values of an argument with which a call only reads (every value at the path one
    // of them); the platform lets a planning chat and its read-only advisor make such a call
    match name {
        "execute" => def["_meta"]["whiq/reads_when"] = json!({"command": crate::commands::READ_COMMANDS, "params.out": [null]}),
        "batch" => def["_meta"]["whiq/reads_when"] = json!({"commands[].command": crate::commands::READ_COMMANDS, "commands[].params.out": [null]}),
        // (point 162) `_meta["whiq/writes_when"]`: a close without `discard` loses nothing (a presentation with unsaved changes is
        // refused), as closing one in PowerPoint that was only read; `discard: true` drops the unsaved changes
        "close" => def["_meta"]["whiq/writes_when"] = json!(["discard"]),
        _ => {}
    }
    // WHIQ (item 29.8): the platform's own tools (its preview pane, its supervisor's memory release) say so; a supervisor keeps them
    // off an agent's list, and they answer any client that calls them.
    if PLATFORM_TOOLS.contains(&name) {
        def["_meta"]["whiq/audience"] = json!("platform");
    }
    def
}

/// WHIQ (item 29.8): the platform's tools (`_meta["whiq/audience"] = "platform"`).
pub const PLATFORM_TOOLS: &[&str] = &["render_preview", "evict"];

/// WHIQ: tools that act on no presentation (no `document` argument).
const NO_DOCUMENT: &[&str] =
    &["server_status", "job_status", "cancel", "evict", "list_commands", "screenshot", "call_app", "key", "pointer", "select_tool"];

/// WHIQ: the files a tool reads, for a supervisor that stages them (`_meta["whiq/files"]`, the
/// same in every craft app): `read` lists the arguments that name existing files the call reads;
/// `opens` says the call opens or starts a presentation (it becomes the active one), which is the
/// file of the first `read` argument when one is given. Tools that read no file have no entry.
fn files_meta(name: &str) -> Option<Value> {
    // (item 29.8) the commands `execute` and `batch` run that read a file the call names: their parameters naming it, for a
    // supervisor that stages them (`commands`: command id → the params keys; `pictures[].path`: each picture's)
    if matches!(name, "execute" | "batch") {
        return Some(json!({"read": [], "opens": false, "commands": {
            "insert.picture": ["path"], "insert.audio": ["path"], "insert.video": ["path"], "picture.change": ["path"],
            "slide.reuse": ["path"], "review.compare": ["path"], "design.adoptTemplate": ["path"], "design.browseTheme": ["path"],
            "insert.photoAlbum": ["pictures[].path"], "insert.photoAlbumEdit": ["pictures[].path"], "smartArt.picture": ["path"],
            "transition.sound": ["path"], "file.renderPreview": ["path"], "file.exportMarkdown": ["path"],
            // WHIQ (item 68): another app's copy, carried by a file
            "edit.paste": ["path"], "edit.pasteSpecial": ["path"]
        }}));
    }
    let (read, opens): (&[&str], bool) = match name {
        "open" => (&["path"], true),
        "new" => (&[], true),
        // WHIQ: read by path for a window, never opened as a document.
        "render_preview" | "export_markdown" => (&["path"], false),
        _ => return None,
    };
    Some(json!({"read": read, "opens": opens}))
}

/// WHIQ contract §8: `(destructiveHint, idempotentHint)` per tool. Destructive: may delete or
/// overwrite (replacing text, deleting via keys or commands, saving with `overwrite`). Idempotent:
/// calling twice with the same arguments leaves the same state.
fn hints(name: &str, read_only: bool) -> (bool, bool) {
    if read_only {
        return (false, true);
    }
    match name {
        "execute" | "batch" | "call_app" | "key" | "pointer" | "type_text" => (true, false),
        "save" => (true, false),
        // They change no presentation; `out` is written like an export (an existing file kept as OLD_).
        "render_preview" | "export_markdown" => (false, true),
        "close" => (true, false),
        "select_tool" | "cancel" | "evict" => (false, true),
        _ => (false, false),
    }
}

const APP_ONLY: &str = " Desktop app only (`deckcraft-cli mcp --connect PORT`).";

/// WHIQ: the tools that need the desktop app (`--connect`). Without it they are not listed (hidden, not removed: a call still
/// answers that it needs the app), so a headless agent is not offered a tool that can only refuse. The mouse and keyboard ones
/// (item 29.8, the owner's 29.2 rule: the UI actions stay where they are seen) drive a window nobody sees headless; the commands do
/// the same work.
pub const DESKTOP_ONLY: [&str; 6] = ["pointer", "select_tool", "key", "type_text", "screenshot", "call_app"];

/// WHIQ: what `tools/list` shows: every tool with the desktop app, all but [`DESKTOP_ONLY`] without it.
pub fn listed_tools(has_ui: bool) -> Vec<Value> {
    tool_definitions().into_iter().filter(|t| has_ui || !DESKTOP_ONLY.iter().any(|n| t["name"].as_str() == Some(*n))).collect()
}

/// WHIQ: whether `name` only reads (its readOnlyHint): a reading tool pages its answer by size, any other has its lists cut to 25.
pub fn read_only(name: &str) -> bool {
    static RO: std::sync::OnceLock<std::collections::HashSet<String>> = std::sync::OnceLock::new();
    RO.get_or_init(|| {
        tool_definitions()
            .into_iter()
            .filter(|t| t["annotations"]["readOnlyHint"] == true)
            .filter_map(|t| t["name"].as_str().map(str::to_string))
            .collect()
    })
    .contains(name)
}

/// `save`'s description: one tool writes the presentation to any file (item 29.8: save_presentation and export were two).
const SAVE_DESC: &str = "Write the presentation to a file; the format is `format`, else the path's extension. .pptx, .potx (a \
template), .ppsx (a show), their macro-enabled .pptm, .potm, .ppsm and .deckcraft save the presentation: it is on that file after \
(without `path`, it is saved where it is); a presentation with macros saved as .pptx, .potx or .ppsx loses them, as in PowerPoint \
(the answer's macrosDropped says so). Any \
other format writes a copy and the presentation stays on its file: png / jpeg pictures (the slide `slide`, or every slide with all: \
true), pdf (slides, notes pages or handouts), an animated gif (one frame per slide), outline text (.txt / .md). A pdf, a gif or every \
slide as pictures of a large deck runs as a job (the answer is a job_id; poll job_status). An existing file is never silently \
replaced: it is renamed OLD_<name> first (the answer says so) unless overwrite is true. (To write a copy as .pptx or .deckcraft and \
stay on the file: execute file.export.)";

const EXECUTE_DESC: &str = "Run any DeckCraft command by id with its params — every ribbon and menu action is a command (list_commands \
finds them and says their params). E.g. {\"command\": \"slide.new\", \"params\": {\"layout\": \"titleAndContent\", \"title\": \"Q3\", \
\"body\": \"Revenue\\n\\tUp 12%\"}}, {\"command\": \"shape.insert\", \"params\": {\"preset\": \"roundRect\", \"rect\": [60, 120, 240, \
80], \"text\": \"Next steps\", \"fill\": \"accent1\"}}, {\"command\": \"format.shape\", \"params\": {\"ids\": [5], \"line\": \"none\", \
\"bold\": true, \"size\": 20}}. `slide` makes that slide current first (shape commands act on the current slide). A parameter the \
command does not read is said in `warnings`; one of the wrong type is refused and nothing runs. Opening, creating, saving and \
closing are the tools new / open / save / close. For an edit no command makes, xml.read and xml.write edit the file's XML directly \
(checked as PowerPoint reads it, all or nothing, one undo step) — a command first.";

pub fn tool_definitions() -> Vec<Value> {
    vec![
        tool(
            "list_commands",
            "List commands",
            "Every command (id, label, ribbon/menu place, shortcut, parameter summary, whether it is enabled now), as {items, total, offset}. Filter with `query` (a substring of id or label); page with offset / limit. With a query, the ids of the matches a page leaves out are in `not_shown`.",
            obj(
                json!({"query": string("Substring of the id or label, e.g. `format.` or `slide`"), "offset": int("Skip this many (continue_from of a truncated answer)"), "limit": int("At most this many")}),
                &[],
            ),
            true,
        ),
        tool(
            "execute",
            "Run a command",
            EXECUTE_DESC,
            obj(
                json!({
                    "command": string("Command id from list_commands"),
                    "params": {"type": "object", "description": "Parameters (the command's params in list_commands)"},
                    "slide": int("Make this slide (0-based) current before the command runs"),
                    "continue_from": {"type": "integer", "minimum": 0, "description": "A command that only reads (text.find, slide.inspect…): where to resume an answer cut to the answer size (its continue_from)"}
                }),
                &["command"],
            ),
            false,
        ),
        tool(
            "batch",
            "Run several commands",
            "Run many commands in one call, in order: each item is {command, params} as for execute; `slide` on an item makes that slide current first. A step that fails undoes the whole batch (the presentation is as it was before the call) and the error says which failed: fix it and send the batch again; with keepGoing the rest run past a failure, what worked is kept and each result says ok or its error. A cancel (stop) undoes the whole batch too. Returns each result. Thousands of items fit one call.",
            obj(
                json!({"commands": {"type": "array", "items": obj(json!({
                    "command": string("Command id from list_commands"),
                    "params": {"type": "object", "description": "The command's parameters"},
                    "slide": int("Make this slide (0-based) current before the item runs")
                }), &["command"])}, "keepGoing": boolean("Continue after errors")}),
                &["commands"],
            ),
            false,
        ),
        tool(
            "new",
            "New presentation",
            "Start a new presentation (one title slide) and make it active. theme: DeckCraft, Harbor, Ember, Meadow, Nocturne, Paper, Coral Reef, Slate; template: a starter presentation (execute file.templates lists them); size: [width, height] in points (default 960×540, 16:9).",
            obj(
                json!({
                    "theme": string("Theme name"),
                    "template": string("A starter presentation's name (execute file.templates lists them)"),
                    "size": {"type": "array", "items": {"type": "number", "minimum": 72, "maximum": 4032}, "minItems": 2, "maxItems": 2, "description": "Slide size [width, height] in points, 72–4032 each (1–56 in, PowerPoint's; default widescreen 960 × 540)"},
                    "blank": boolean("No first slide")
                }),
                &[],
            ),
            false,
        ),
        tool(
            "open",
            "Open presentation",
            "Open a .deckcraft or PowerPoint file (.pptx, .potx, .ppsx, or macro-enabled .pptm, .potm, .ppsm) by path (relative paths are inside the write root) and make it active; the answer gives its `document` handle. A PowerPoint file is also checked for what a save would drop (`would_drop`: said only when something would). A very large file opens as a job: the answer is a job_id; poll job_status.",
            obj(json!({"path": string("File path"), "async": boolean("Open as a job even when the file is small")}), &["path"]),
            // WHIQ (point 144): opening a deck to read it changes no file — a reader, as every engine's open
            true,
        ),
        tool(
            "save",
            "Save",
            SAVE_DESC,
            obj(
                json!({
                    "path": string("File path (optional for a save when the presentation was opened from a file); relative paths are inside the write root"),
                    "format": {"type": "string", "enum": ["pptx", "potx", "ppsx", "pptm", "potm", "ppsm", "deckcraft", "png", "jpeg", "pdf", "gif", "outline"], "description": "Format (default: from the path's extension)"},
                    "overwrite": boolean("Replace an existing file instead of renaming it OLD_<name>"),
                    "async": boolean("A copy: run as a job even for a small deck"),
                    "slide": int("png / jpeg: the slide (default: current)"),
                    "all": boolean("png / jpeg: every slide, one file each"),
                    "scale": {"type": "number", "minimum": 0.01, "maximum": 16, "description": "png / jpeg: pixels per point, 0.01–16 (default 2); a picture is at most 16,000 pixels a side, so a scale that passes it on this deck's slides is refused, naming the largest that fits"},
                    "layout": {"type": "string", "enum": ["slides", "notes", "handouts"], "description": "PDF page layout (default slides)"},
                    "perPage": {"type": "integer", "enum": [1, 2, 3, 4, 6, 9], "description": "PDF handouts: slides per page (default 6)"},
                    "dpi": num("PDF: resolution of pictures and effects (and of the whole slide with raster), 36-600 (default 200)"),
                    "raster": boolean("PDF: draw each slide as one picture (with an invisible text layer) instead of vector artwork with real text (default false)"),
                    "slides": {"type": "array", "items": {"type": "integer", "minimum": 0}, "description": "PDF and GIF: slide indices to export, in order (default all)"},
                    "includeHidden": boolean("PDF and GIF: include hidden slides (default false)"),
                    "textLayer": boolean("PDF: invisible text layer for search, select and copy (default true)"),
                    "frame": boolean("PDF notes/handouts: thin frame around each slide (default true)"),
                    "paper": {"type": "string", "enum": ["letter", "a4", "legal", "a3"], "description": "PDF notes/handouts: paper size (default letter)"},
                    "orientation": {"type": "string", "enum": ["portrait", "landscape"], "description": "PDF notes/handouts: page orientation (default portrait)"},
                    "width": {
                        "oneOf": [
                            {"type": "integer", "minimum": 16, "maximum": 3840},
                            {"type": "string", "enum": ["small", "medium", "large", "extraLarge"]}
                        ],
                        "description": "GIF: frame width in pixels, or a size: small 640, medium 960 (default), large 1280, extraLarge 1920; the height follows the slide's shape"
                    },
                    "secondsPerSlide": {"type": "number", "minimum": 0.1, "maximum": 600, "description": "GIF: seconds each slide shows (default 5)"},
                    "loop": boolean("GIF: loop forever (true, default) or play once (false)")
                }),
                &[],
            ),
            false,
        ),
        tool(
            "close",
            "Close presentation",
            "Close an open presentation (by its `document` handle, default the active one) to free its memory; the other open presentations are untouched. A presentation with unsaved changes stays open unless discard: true.",
            obj(json!({"discard": boolean("Close even with unsaved changes (they are lost). Default false")}), &[]),
            false,
        ),
        tool(
            "inspect",
            "Inspect",
            "The presentation: slides (index, id, title, layout, shape count, transition, animations, notes), sections, theme, masters and layouts, media and the selection. With `slide`, that slide instead: its shapes with ids, kinds, boxes [x,y,w,h], placeholder types, text, fills, tables, charts; plus background, transition, animations, notes. Long lists (slides, or a slide's shapes) are paged with offset/limit.",
            obj(
                json!({"slide": int("A slide's index: that slide's shapes instead of the deck"), "offset": int("First slide (or shape) to list (continue_from of a truncated answer)"), "limit": int("At most this many")}),
                &[],
            ),
            true,
        ),
        tool(
            "export_markdown",
            "Export markdown",
            "The presentation as markdown to read: per slide `## Slide N: title`, its text (bullet levels, numbering, bold and italic), tables (as markdown tables), chart data (categories × series), pictures' descriptions and speaker notes. Reads `path` (not opened) or else the open presentation. Any size: a window of slides (slide_start 0-based, slide_count); without `out` the text comes back in `markdown` and stops before the slide that would pass one answer (next_slide_start says where to go on); with `out` it is written to that .md file.",
            obj(
                json!({
                    "path": string("Presentation file to read (default: the open presentation)"),
                    "slide_start": int("First slide, 0-based (default 0)"),
                    "slide_count": int("Slides to export (default: all, or as many as one answer holds)"),
                    "out": string("Write the markdown to this .md file instead of returning it")
                }),
                &[],
            ),
            false,
        ),
        tool(
            "render",
            "Render slide",
            "Render a slide to a PNG image and return it, to check your work visually.",
            obj(
                json!({"slide": int("Slide index (default: current)"), "scale": json!({"type": "number", "minimum": 0.05, "maximum": 8, "description": "Pixels per point, 0.05–8 (default 1 = 960×540 for 16:9); a picture is at most 16,000 pixels a side, so a scale that passes it on this deck's slides is refused, naming the largest that fits"}), "edit": boolean("Show placeholder prompts like the editor"), "path": string("Write the PNG to this file instead of returning it")}),
                &[],
            ),
            true,
        ),
        tool(
            "server_status",
            "Server status",
            "Version, memory, open presentations, running jobs, file roots, recovered files and limits. Always answers at once, even while other work runs.",
            obj(json!({}), &[]),
            true,
        ),
        tool(
            "job_status",
            "Job status",
            "Progress and result of a job (a large open, a copy of many slides, any call past --job-after-ms): status (running, done, failed, cancelled), progress 0..1, stage, steps and the stages passed, then its result or error. Results stay available after the client timed out. Without job_id: every job of this server (newest 200).",
            obj(json!({"job_id": string("The job_id a call returned")}), &[]),
            true,
        ),
        tool(
            "cancel",
            "Cancel",
            "Stop the call that is running now (or the job `job_id`) at its next safe point: between slides of a build, pages of an export, slides of a file being read, commands of a batch. The presentation is left as it was before the stopped command. queued: true also drops the calls waiting behind it (each is answered `cancelled`). Answers at once.",
            obj(
                json!({"job_id": string("A job to cancel instead of the running call"), "queued": boolean("Also drop the calls waiting in the queue")}),
                &[],
            ),
            false,
        ),
        tool(
            "render_preview",
            "Preview page",
            "The presentation drawn by DeckCraft as one self-contained HTML page for a preview pane (nothing fetched: pictures are data URIs): a card per slide in order, each slide vector SVG drawn by the renderer itself (layout and master background, text as formatted, RTL included, preset shapes, lines, connectors and arrows, freeforms, tables, native charts, pictures, slide numbers), its speaker notes under it, hidden slides marked. Reads `path` (a PowerPoint file or a .deckcraft; not opened, the open presentations are untouched) or else the open presentation (`document`). Any size of deck: a window of slides (slide_start is 0-based, slide_count); without `out` the page comes back in `html` and stops before the slide that would pass one answer (next_slide_start says where to go on); with `out` the page is written to that .html file. The answer gives slide_count and slide_size.",
            obj(
                json!({
                    "path": string("Presentation file to read (default: the open presentation)"),
                    "slide_start": int("First slide, 0-based (default 0)"),
                    "slide_count": int("Slides on the page (default: all, or as many as one answer holds)"),
                    "out": string("Write the page to this .html file instead of returning it (no size limit)"),
                    "notes": boolean("Speaker notes under each slide (default true)")
                }),
                &[],
            ),
            false,
        ),
        tool(
            "evict",
            "Evict documents",
            "Free memory now: auto-save every open presentation with unsaved work to a recovered file, then close them all (for supervisors). The next call names the files.",
            obj(json!({}), &[]),
            false,
        ),
        tool(
            "pointer",
            "Pointer gesture",
            &format!(
                "Drive the active tool with pointer events in slide points: down/drag/up/move/doubleclick/contextclick, exactly like the mouse (draws, moves, resizes, rotates, places the caret; contextclick selects like a right click).{APP_ONLY}"
            ),
            obj(
                json!({"events": {"type": "array", "items": obj(json!({"kind": string("down|drag|up|move|doubleclick|tripleclick|contextclick"), "x": num("x (pt)"), "y": num("y (pt)"), "mods": mods_schema()}), &["kind", "x", "y"])}, "mods": mods_schema()}),
                &["events"],
            ),
            false,
        ),
        tool(
            "select_tool",
            "Select tool",
            &format!("Pick the pointer tool: select, textBox, shape (with preset), pen, highlighter, eraser — or a preset name.{APP_ONLY}"),
            obj(json!({"tool": string("Tool name"), "preset": string("Shape preset for the shape tool")}), &["tool"]),
            false,
        ),
        tool(
            "key",
            "Press key",
            &format!("Press a key as on the keyboard: text editing keys (arrows, Backspace, Enter, Tab), nudges, and shortcuts (cmd+B…).{APP_ONLY}"),
            obj(json!({"key": string("Key name or character"), "mods": mods_schema()}), &["key"]),
            false,
        ),
        tool(
            "type_text",
            "Type text",
            &format!("Type text into the text being edited (or into the selected shape).{APP_ONLY}"),
            obj(json!({"text": string("Text")}), &["text"]),
            false,
        ),
        tool("screenshot", "Screenshot", &format!("Screenshot of the whole DeckCraft window (UI included).{APP_ONLY}"), obj(json!({}), &[]), true),
        tool(
            "call_app",
            "Call app method",
            &format!("Call any control-channel method (ui.click, ui.set, ui.dialog.*, ui.inspect…).{APP_ONLY}"),
            obj(json!({"method": string("Method"), "params": {"type": "object"}}), &["method"]),
            false,
        ),
    ]
}

fn exec(b: &mut dyn Backend, cmd: &str, params: Value) -> Result<Value, String> {
    b.call("engine.execute", json!({"command": cmd, "params": params}))
}

fn wrap(r: Result<Value, String>) -> ToolResult {
    match r {
        Ok(v) => ToolResult::json(&v),
        Err(e) => ToolResult::error(e),
    }
}

/// The text a batch's failed step carries when the batch was undone as a whole (a cancel, or a failed step without keepGoing).
pub(crate) const BATCH_UNDONE: &str = "; the batch was undone (the presentation is as it was before it)";

/// Put back what a cancelled or failed batch did; the note its failed step carries.
fn undo_batch(b: &mut dyn Backend, before: Option<Before>) -> &'static str {
    match (before, b.session()) {
        (Some(before), Some(s)) => {
            before.restore(s);
            BATCH_UNDONE
        }
        _ => "",
    }
}

/// Run a tool (its arguments normalised; `export` is `save`'s copy, the engine's file.export).
pub fn call_tool(b: &mut dyn Backend, name: &str, a: &Value) -> ToolResult {
    let a = if a.is_object() { a.clone() } else { json!({}) };
    match name {
        // (item 64.3, owner 2026-12-10: one way in the five engines — query, offset, limit, continue_from — and one answer,
        // {items, total, offset}; offset / limit page it as every reading list pages)
        "list_commands" => wrap(b.call("engine.commands", json!({})).map(|v| {
            let f = a.get("query").and_then(Value::as_str).unwrap_or("").to_lowercase();
            let items: Vec<Value> = crate::commands::listed(v.as_array().cloned().unwrap_or_default())
                .into_iter()
                .filter(|c| {
                    f.is_empty()
                        || c.get("id").and_then(Value::as_str).is_some_and(|i| i.to_lowercase().contains(&f))
                        || c.get("label").and_then(Value::as_str).is_some_and(|i| i.to_lowercase().contains(&f))
                })
                .collect();
            let mut out = json!({"total": items.len(), "offset": 0, "items": items});
            // WHIQ (point 157): a search that finds no command names the way out
            if items.is_empty() && !f.is_empty() {
                out["note"] = json!(format!(
                    "no command matches \"{f}\": search other words, or edit the file's XML with xml.read and xml.write (for what no command does)"
                ));
            }
            out
        })),
        "execute" => {
            let Some(c) = a.get("command").and_then(Value::as_str) else { return ToolResult::error("missing `command`") };
            if let Some(sl) = a.get("slide").filter(|v| !v.is_null())
                && let Err(e) = exec(b, "slide.go", json!({"index": sl}))
            {
                return ToolResult::error(format!("slide {sl}: {e} (nothing was done)"));
            }
            wrap(crate::commands::run(b, c, a.get("params").cloned().unwrap_or(json!({}))))
        }
        "batch" => {
            let keep = a.get("keepGoing").and_then(Value::as_bool).unwrap_or(false);
            let mut out = vec![];
            let commands = a.get("commands").and_then(Value::as_array).cloned().unwrap_or_default();
            let n = commands.len();
            deckcraft_engine::task::phase("running commands", 0.0, 1.0);
            // WHIQ parity pass: a cancelled batch is undone as a whole (the presentation as it was
            // before the call), as in every craft app. WHIQ (item 64.4, owner 2026-12-10): a failed step undoes it as a whole too,
            // unless keepGoing, as GridCraft's batch does.
            let mut before = b.session().map(|s| Before::take(s));
            for (k, c) in commands.into_iter().enumerate() {
                let id = c.get("command").and_then(Value::as_str).unwrap_or("");
                // WHIQ: a safe point between commands, with the progress of the batch.
                if let Err(e) = deckcraft_engine::task::step(k, n) {
                    let note = undo_batch(b, before.take());
                    out.push(json!({"command": id, "ok": false, "error": format!("{e}{note}")}));
                    return ToolResult { content: vec![json!({"type": "text", "text": Value::Array(out).to_string()})], is_error: true };
                }
                // WHIQ: `slide` makes that slide current first.
                let r = match c.get("slide").filter(|v| !v.is_null()) {
                    Some(sl) => exec(b, "slide.go", json!({"index": sl})).map(|_| Value::Null),
                    None => Ok(Value::Null),
                }
                .and_then(|_| crate::commands::run(b, id, c.get("params").cloned().unwrap_or(json!({}))));
                match r {
                    Ok(mut v) => {
                        let said = v.as_object_mut().and_then(|o| o.remove("warnings"));
                        let v = match v.as_object() {
                            Some(o) if o.len() == 1 && o.contains_key("result") && said.is_some() => v["result"].take(),
                            _ => v,
                        };
                        match said {
                            Some(w) => out.push(json!({"command": id, "ok": true, "result": v, "warnings": w})),
                            None => out.push(json!({"command": id, "ok": true, "result": v})),
                        }
                    }
                    // A cancel that reached a safe point inside the step undoes the whole batch too.
                    Err(e) if deckcraft_engine::task::check().is_err() => {
                        let note = undo_batch(b, before.take());
                        out.push(json!({"command": id, "ok": false, "error": format!("{e}{note}")}));
                        return ToolResult { content: vec![json!({"type": "text", "text": Value::Array(out).to_string()})], is_error: true };
                    }
                    Err(e) => {
                        if !keep {
                            let note = undo_batch(b, before.take());
                            out.push(json!({"command": id, "ok": false, "error": format!("{e}{note}")}));
                            return ToolResult { content: vec![json!({"type": "text", "text": Value::Array(out).to_string()})], is_error: true };
                        }
                        out.push(json!({"command": id, "ok": false, "error": e}));
                    }
                }
            }
            ToolResult::json(&Value::Array(out))
        }
        "new" => wrap(exec(b, "file.new", a)),
        "open" => wrap(exec(b, "file.open", a)),
        "save" => wrap(exec(b, "file.save", a)),
        "export" => wrap(exec(b, "file.export", a)),
        "inspect" => match a.get("slide").filter(|v| !v.is_null()) {
            Some(sl) => wrap(exec(b, "slide.inspect", json!({"index": sl}))),
            None => wrap(b.call("document.inspect", json!({}))),
        },
        "render_preview" => wrap(exec(b, "file.renderPreview", a)),
        "export_markdown" => wrap(exec(b, "file.exportMarkdown", a)),
        "render" => match b.call("ui.render", a.clone()) {
            Ok(v) => match v.get("png").and_then(Value::as_str) {
                Some(png) => {
                    ToolResult::image(png.to_string(), &json!({"width": v.get("width"), "height": v.get("height"), "slide": v.get("slide")}))
                }
                None => ToolResult::json(&v),
            },
            Err(e) => ToolResult::error(e),
        },
        "pointer" => wrap(b.call("ui.pointer", a)),
        "select_tool" => wrap(b.call("ui.tool.select", a)),
        "key" => {
            let mut p = a.get("mods").cloned().filter(Value::is_object).unwrap_or(json!({}));
            p["key"] = a.get("key").cloned().unwrap_or_default();
            wrap(b.call("ui.key", p))
        }
        "type_text" => wrap(b.call("ui.text", a)),
        "screenshot" => {
            if !b.has_ui() {
                return ToolResult::error(format!("screenshot: {NEEDS_APP}. Use render to see a slide headlessly."));
            }
            match b.call("ui.screenshot", json!({"base64": true})) {
                Ok(v) => match v.get("png").and_then(Value::as_str) {
                    Some(png) => ToolResult::image(png.to_string(), &json!({"width": v.get("width"), "height": v.get("height")})),
                    None => ToolResult::json(&v),
                },
                Err(e) => ToolResult::error(e),
            }
        }
        "call_app" => {
            let Some(m) = a.get("method").and_then(Value::as_str) else { return ToolResult::error("missing `method`") };
            wrap(b.call(m, a.get("params").cloned().unwrap_or(json!({}))))
        }
        other => ToolResult::error(format!("unknown tool `{other}`")),
    }
}
