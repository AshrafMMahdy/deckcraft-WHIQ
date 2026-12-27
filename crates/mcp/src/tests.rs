//! An agent builds a small deck entirely through MCP and checks its work only through MCP.

use serde_json::{Value, json};

use crate::{Headless, Server};

fn call(s: &mut Server, id: u64, method: &str, params: Value) -> Value {
    let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
    let out = s.handle_line(&line).expect("a response");
    serde_json::from_str(&out).expect("json")
}

fn tool(s: &mut Server, name: &str, args: Value) -> Value {
    let r = call(s, 9, "tools/call", json!({"name": name, "arguments": args}));
    let res = &r["result"];
    assert_eq!(res["isError"], false, "{name} failed: {res}");
    let text =
        res["content"].as_array().unwrap().iter().find(|c| c["type"] == "text").map(|c| c["text"].as_str().unwrap().to_string()).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or(Value::String(text))
}

#[test]
fn handshake_and_tool_list() {
    let mut s = Server::new(Box::new(Headless::new()));
    let r = call(&mut s, 1, "initialize", json!({"protocolVersion": "2025-06-18"}));
    assert_eq!(r["result"]["serverInfo"]["name"], "deckcraft");
    let tools = call(&mut s, 2, "tools/list", json!({}));
    let names: Vec<&str> = tools["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    // (item 29.8) the fourteen tools an agent is given, then the platform's two, in this order
    assert_eq!(
        names,
        [
            "list_commands",
            "execute",
            "batch",
            "new",
            "open",
            "save",
            "close",
            "inspect",
            "export_markdown",
            "render",
            "server_status",
            "job_status",
            "cancel",
            "render_preview",
            "evict"
        ]
    );
    for t in tools["result"]["tools"].as_array().unwrap() {
        let platform = t["name"] == "render_preview" || t["name"] == "evict";
        assert_eq!(t["_meta"]["whiq/audience"] == "platform", platform, "{t}");
    }
    // Garbage never panics.
    assert!(s.handle_line("not json").is_some());
    assert!(s.handle_line("{}").is_some());
}

#[test]
fn agent_builds_a_deck() {
    let mut s = Server::new(Box::new(Headless::new()));
    tool(&mut s, "new", json!({"theme": "Harbor"}));
    let doc = tool(&mut s, "inspect", json!({}));
    let title_id = {
        let sl = tool(&mut s, "execute", json!({"command": "slide.inspect", "params": {}}));
        sl["shapes"][0]["id"].as_u64().unwrap()
    };
    let _ = doc;
    tool(&mut s, "execute", json!({"command": "text.set", "params": {"id": title_id, "text": "Quarterly Review"}}));
    tool(
        &mut s,
        "execute",
        json!({"command": "slide.new", "params": {"layout": "titleAndContent", "title": "Highlights", "body": "Revenue up\n\tNew markets\nCosts down"}}),
    );
    let shape = tool(
        &mut s,
        "execute",
        json!({"command": "shape.insert", "params": {"preset": "roundRect", "rect": [600, 300, 200, 100], "text": "Goal", "fill": "accent2"}}),
    );
    let sid = shape["id"].as_u64().unwrap();
    tool(&mut s, "execute", json!({"command": "shape.rotate", "params": {"id": sid, "deg": 10}}));
    // Drag the shape with the pointer.
    tool(
        &mut s,
        "pointer",
        json!({"events": [{"kind": "down", "x": 700, "y": 350}, {"kind": "drag", "x": 650, "y": 330}, {"kind": "up", "x": 650, "y": 330}]}),
    );
    tool(
        &mut s,
        "execute",
        json!({"command": "insert.chart", "params": {"type": "pie", "categories": ["A", "B"], "series": [{"name": "S", "values": [3, 5]}]}}),
    );
    let sl = tool(&mut s, "execute", json!({"command": "slide.inspect", "params": {}}));
    assert_eq!(sl["title"], "Highlights");
    let shapes = sl["shapes"].as_array().unwrap();
    let goal = shapes.iter().find(|x| x["id"].as_u64() == Some(sid)).unwrap();
    assert_eq!(goal["text"], "Goal");
    assert_eq!(goal["rotation"], 10.0);
    assert!(goal["box"][0].as_f64().unwrap() < 600.0, "moved left: {goal}");
    assert!(shapes.iter().any(|x| x["kind"] == "chart"));
    let doc = tool(&mut s, "inspect", json!({}));
    assert_eq!(doc["slides"].as_array().unwrap().len(), 2);
    assert_eq!(doc["theme"], "Harbor");
    // Look at it.
    let r = call(&mut s, 10, "tools/call", json!({"name": "render", "arguments": {"scale": 0.25}}));
    assert_eq!(r["result"]["content"][0]["type"], "image");
    // Keyboard: select the shape, delete it, undo.
    tool(&mut s, "execute", json!({"command": "edit.select", "params": {"ids": [sid]}}));
    tool(&mut s, "key", json!({"key": "Delete"}));
    let n1 = tool(&mut s, "execute", json!({"command": "slide.inspect", "params": {}}))["shapes"].as_array().unwrap().len();
    tool(&mut s, "key", json!({"key": "z", "mods": {"cmd": true}}));
    let n2 = tool(&mut s, "execute", json!({"command": "slide.inspect", "params": {}}))["shapes"].as_array().unwrap().len();
    assert_eq!(n2, n1 + 1);
}

#[test]
fn set_text_unknown_id_is_error() {
    let mut s = Server::new(Box::new(Headless::new()));
    tool(&mut s, "new", json!({"theme": "Harbor"}));
    let title_id = tool(&mut s, "execute", json!({"command": "slide.inspect", "params": {}}))["shapes"][0]["id"].as_u64().unwrap();
    tool(&mut s, "execute", json!({"command": "edit.select", "params": {"ids": [title_id]}}));
    // -1 and 2^32 are not shape ids; they must not fall back to the selection.
    for bad in [json!(999999), json!(-1), json!(4294967296u64)] {
        let r = call(&mut s, 1, "tools/call", json!({"name": "execute", "arguments": {"command": "text.set", "params": {"id": bad, "text": "x"}}}));
        assert_eq!(r["result"]["isError"], true, "{bad}: {r}");
    }
    // A real id, and a just-created shape, still work; omitting id still uses the selection.
    tool(&mut s, "execute", json!({"command": "text.set", "params": {"id": title_id, "text": "Real"}}));
    let sid =
        tool(&mut s, "execute", json!({"command": "shape.insert", "params": {"preset": "rect", "rect": [10, 10, 50, 50]}}))["id"].as_u64().unwrap();
    tool(&mut s, "execute", json!({"command": "text.set", "params": {"id": sid, "text": "Fresh"}}));
    tool(&mut s, "execute", json!({"command": "edit.select", "params": {"ids": [title_id]}}));
    tool(&mut s, "execute", json!({"command": "text.set", "params": {"text": "Selected"}}));
    let sl = tool(&mut s, "execute", json!({"command": "slide.inspect", "params": {}}));
    let text_of = |id: u64| sl["shapes"].as_array().unwrap().iter().find(|x| x["id"].as_u64() == Some(id)).unwrap()["text"].clone();
    assert_eq!(text_of(sid), "Fresh");
    assert_eq!(text_of(title_id), "Selected");
}

#[test]
fn invalid_id_never_falls_back_to_selection() {
    let mut s = Server::new(Box::new(Headless::new()));
    tool(&mut s, "new", json!({"theme": "Harbor"}));
    let title_id = tool(&mut s, "execute", json!({"command": "slide.inspect", "params": {}}))["shapes"][0]["id"].as_u64().unwrap();
    tool(&mut s, "execute", json!({"command": "edit.select", "params": {"ids": [title_id]}}));
    for cmd in ["text.edit", "text.get", "shape.inspect", "table.selectCells", "arrange.reorder"] {
        for bad in [json!(-1), json!(1.5), json!("7"), json!(4294967296u64)] {
            let r = call(&mut s, 1, "tools/call", json!({"name": "execute", "arguments": {"command": cmd, "params": {"id": bad, "index": 0}}}));
            assert_eq!(r["result"]["isError"], true, "{cmd} {bad}: {r}");
        }
    }
    // Absent id still means the selection, and a real id still works.
    tool(&mut s, "execute", json!({"command": "text.get", "params": {}}));
    tool(&mut s, "execute", json!({"command": "text.get", "params": {"id": title_id}}));
    tool(&mut s, "execute", json!({"command": "shape.inspect", "params": {"id": title_id}}));
}

/// WHIQ item 64, rule A: an argument outside the schema, or a command param outside the command's doc, is refused in words with
/// the names the tool or command takes, and nothing is done (item 26 made them warnings on a call that went ahead without them;
/// the tools refused them before the fork).
#[test]
fn unknown_arguments_and_params_are_refused_in_words() {
    let mut s = Server::new(Box::new(Headless::new()));
    tool(&mut s, "new", json!({}));
    let charts = |v: &Value| v["shapes"].as_array().unwrap().iter().filter(|sh| sh["kind"] == "chart").count();
    let before = charts(&tool(&mut s, "execute", json!({"command": "slide.inspect", "params": {}})));
    let r = call(
        &mut s,
        2,
        "tools/call",
        json!({"name": "execute", "arguments": {"command": "insert.chart", "params": {"type": "column", "data": [["x", "A"], ["q1", 1]]}}}),
    );
    assert_eq!(r["result"]["isError"], true, "{r}");
    let w = r["result"]["structuredContent"]["error"].to_string();
    assert!(w.contains("`data` is not a param of this command") && w.contains("categories") && w.contains("series"), "{w}");
    assert_eq!(charts(&tool(&mut s, "execute", json!({"command": "slide.inspect", "params": {}}))), before, "nothing was inserted");
    // (item 64.3) one way in the five engines: query, offset, limit — `filter` went; one answer, {items, total, offset}
    let r = call(&mut s, 3, "tools/call", json!({"name": "list_commands", "arguments": {"filter": "theme", "limit": 1}}));
    assert_eq!(r["result"]["isError"], true, "{r}");
    assert!(r["result"]["structuredContent"]["error"].to_string().contains("`filter` is not an argument") && r["result"]["structuredContent"]["error"].to_string().contains("query"), "{r}");
    let r = call(&mut s, 4, "tools/call", json!({"name": "list_commands", "arguments": {"query": "theme", "offset": 1, "limit": 1}}));
    let sc = &r["result"]["structuredContent"];
    assert!(sc["items"].as_array().unwrap().len() == 1 && sc["total"].as_u64().unwrap() > 1 && sc["offset"] == 1, "limit and offset are honoured: {sc}");
    // WHIQ (ledger point 122): a query's matches the page leaves out are named by id, in order
    let every = call(&mut s, 7, "tools/call", json!({"name": "list_commands", "arguments": {"query": "theme"}}));
    let every: Vec<Value> = every["result"]["structuredContent"]["items"].as_array().unwrap().iter().map(|c| c["id"].clone()).collect();
    assert!(every.len() > 2, "{every:?}");
    let named = sc["not_shown"].as_array().unwrap();
    assert_eq!(named, &[&every[..1], &every[2..]].concat(), "{sc}");
    let all = call(&mut s, 8, "tools/call", json!({"name": "list_commands", "arguments": {"query": "theme"}}));
    assert!(all["result"]["structuredContent"].get("not_shown").is_none(), "every match shown, nothing named");
    // The command's own parameters stay inside `params`.
    tool(&mut s, "execute", json!({"command": "slide.new", "params": {"layout": "blank"}}));
    let tools = call(&mut s, 5, "tools/list", json!({}));
    let execute = tools["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == "execute").unwrap();
    assert_eq!(execute["inputSchema"]["additionalProperties"], false);
    let r = call(&mut s, 6, "tools/call", json!({"name": "inspect", "arguments": {"slides": 1}}));
    assert_eq!(r["result"]["isError"], true, "{r}");
    assert!(r["result"]["structuredContent"]["error"].to_string().contains("send it as slide"), "the closest name: {r}");
}

#[test]
fn errors_are_reported_not_panics() {
    let mut s = Server::new(Box::new(Headless::new()));
    let r = call(&mut s, 1, "tools/call", json!({"name": "execute", "arguments": {"command": "no.such"}}));
    assert_eq!(r["result"]["isError"], true);
    let r = call(&mut s, 2, "tools/call", json!({"name": "screenshot", "arguments": {}}));
    assert_eq!(r["result"]["isError"], true);
    let r = call(
        &mut s,
        3,
        "tools/call",
        json!({"name": "execute", "arguments": {"command": "shape.insert", "params": {"preset": "nosuchshape", "rect": [0, 0, 10, 10]}}}),
    );
    assert_eq!(r["result"]["isError"], true);
}

/// WHIQ: a backend that says the desktop app is attached (`--connect`); it answers every call with `{}`.
struct FakeApp;

impl crate::backend::Backend for FakeApp {
    fn call(&mut self, _method: &str, _params: Value) -> Result<Value, String> {
        Ok(json!({}))
    }
    fn has_ui(&self) -> bool {
        true
    }
    fn describe(&self) -> String {
        "fake app".into()
    }
}

/// WHIQ (2026-11-27): the tools that need the desktop app are not listed headless — hidden, not removed: a call still
/// answers — and are listed, with their annotations, when the app is attached. The names are written out here, not read
/// from `tools::DESKTOP_ONLY`, so a tool left out of it fails this test.
#[test]
fn desktop_only_tools_are_listed_only_with_the_app() {
    let hidden = ["pointer", "select_tool", "key", "type_text", "screenshot", "call_app"];
    let names = |s: &mut Server| -> Vec<String> {
        let r = call(s, 1, "tools/list", json!({}));
        r["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
    };
    let all: Vec<String> = crate::tools::tool_definitions().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
    let mut headless = Server::new(Box::new(Headless::new()));
    let want: Vec<String> = all.iter().filter(|n| !hidden.contains(&n.as_str())).cloned().collect();
    assert_eq!(names(&mut headless), want, "headless: every tool but the desktop-only ones");
    let r = call(&mut headless, 2, "tools/call", json!({"name": "screenshot", "arguments": {}}));
    let text = r["result"]["content"][0]["text"].as_str().unwrap_or_default();
    assert!(r["result"]["isError"] == true && text.contains("needs the desktop app"), "screenshot still answers that it needs the app: {r}");
    // call_app reaches what the headless session answers (each of those has a tool of its own): it still does
    let r = call(&mut headless, 3, "tools/call", json!({"name": "call_app", "arguments": {"method": "engine.commands"}}));
    assert_eq!(r["result"]["isError"], false, "call_app still answers headless: {r}");
    let mut app = Server::new(Box::new(FakeApp));
    assert_eq!(names(&mut app), all, "with the app every tool, as before");
    // the contract's per-tool checks (tests/mcp-contract) see only what is listed headless: the hidden ones are checked here
    let tools = call(&mut app, 4, "tools/list", json!({}))["result"]["tools"].as_array().unwrap().clone();
    for n in hidden {
        let t = tools.iter().find(|t| t["name"] == n).unwrap();
        for k in ["readOnlyHint", "destructiveHint", "idempotentHint", "openWorldHint"] {
            assert!(t["annotations"][k].is_boolean(), "{n}: {k}");
        }
        let reads = n == "screenshot";
        assert_eq!(t["annotations"]["readOnlyHint"], reads, "{n}");
        assert_eq!(t["annotations"]["destructiveHint"], !reads && n != "select_tool", "{n}");
        if reads || n == "select_tool" {
            assert_eq!(t["annotations"]["idempotentHint"], true, "{n}");
        }
        assert!(t["inputSchema"]["properties"]["caller"].is_object(), "{n} takes caller");
    }
}

fn current_slide_title(s: &mut Server) -> Value {
    tool(s, "execute", json!({"command": "slide.inspect", "params": {}}))["title"].clone()
}

#[test]
fn go_to_slide_out_of_range_is_error() {
    let mut s = Server::new(Box::new(Headless::new()));
    tool(&mut s, "new", json!({"theme": "Harbor"}));
    tool(&mut s, "execute", json!({"command": "slide.new", "params": {"layout": "titleAndContent", "title": "Second", "body": "x"}}));
    // Boundaries stay valid: first and last slide.
    tool(&mut s, "execute", json!({"command": "slide.go", "params": {"index": 0}}));
    tool(&mut s, "execute", json!({"command": "slide.go", "params": {"index": 1}}));
    assert_eq!(current_slide_title(&mut s), "Second");
    for bad in [json!(2), json!(99)] {
        let r = call(&mut s, 1, "tools/call", json!({"name": "execute", "arguments": {"command": "slide.go", "params": {"index": bad}}}));
        assert_eq!(r["result"]["isError"], true, "{bad}: {r}");
        assert_eq!(current_slide_title(&mut s), "Second", "failed go_to_slide must not move");
    }
}

#[test]
fn export_tool_lists_pdf_and_its_options() {
    let mut s = Server::new(Box::new(Headless::new()));
    let tools = call(&mut s, 1, "tools/list", json!({}));
    let export = tools["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == "save").unwrap().clone();
    assert!(export["description"].as_str().unwrap().contains("pdf"), "{export}");
    let props = &export["inputSchema"]["properties"];
    let formats = props["format"]["enum"].as_array().unwrap();
    for f in ["png", "jpeg", "pptx", "deckcraft", "outline", "pdf"] {
        assert!(formats.iter().any(|x| x == f), "format {f}: {export}");
    }
    assert_eq!(props["layout"]["enum"], json!(["slides", "notes", "handouts"]));
    assert_eq!(props["perPage"]["enum"], json!([1, 2, 3, 4, 6, 9]));
    for p in ["dpi", "slides", "includeHidden", "textLayer", "frame", "paper", "orientation"] {
        assert!(props.get(p).is_some(), "{p}: {export}");
    }
    // What the schema describes is accepted.
    let dir = std::env::temp_dir().join(format!("deckcraft-mcp-export-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    tool(&mut s, "new", json!({}));
    for layout in ["slides", "notes", "handouts"] {
        let path = dir.join(format!("{layout}.pdf"));
        tool(
            &mut s,
            "save",
            json!({"path": path.to_string_lossy(), "format": "pdf", "layout": layout, "perPage": 3, "paper": "a4", "orientation": "landscape"}),
        );
        assert!(std::fs::read(&path).unwrap().starts_with(b"%PDF"), "{layout}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_rejects_unknown_format() {
    let mut s = Server::new(Box::new(Headless::new()));
    tool(&mut s, "new", json!({"theme": "Harbor"}));
    let path = std::env::temp_dir().join(format!("deckcraft-mcp-unknown-format-{}.docx", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let r = call(&mut s, 1, "tools/call", json!({"name": "save", "arguments": {"path": path.to_str().unwrap(), "format": "docx"}}));
    assert_eq!(r["result"]["isError"], true, "{r}");
    assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("docx"), "{r}");
    assert!(!path.exists(), "nothing may be written for an unknown format");
}

#[test]
fn export_tool_lists_gif_and_its_options() {
    let mut s = Server::new(Box::new(Headless::new()));
    let tools = call(&mut s, 1, "tools/list", json!({}));
    let export = tools["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == "save").unwrap().clone();
    assert!(export["description"].as_str().unwrap().contains("gif"), "{export}");
    let props = &export["inputSchema"]["properties"];
    assert!(props["format"]["enum"].as_array().unwrap().iter().any(|x| x == "gif"), "{export}");
    assert_eq!(props["width"]["oneOf"][1]["enum"], json!(["small", "medium", "large", "extraLarge"]));
    for p in ["secondsPerSlide", "loop", "slides", "includeHidden"] {
        assert!(props.get(p).is_some(), "{p}: {export}");
    }
    // What the schema describes is accepted, and bad values are tool errors, not crashes.
    let dir = std::env::temp_dir().join(format!("deckcraft-mcp-gif-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    tool(&mut s, "new", json!({}));
    for width in [json!("small"), json!(200)] {
        let path = dir.join("deck.gif");
        tool(&mut s, "save", json!({"path": path.to_string_lossy(), "width": width, "secondsPerSlide": 2, "loop": false, "slides": [0]}));
        assert!(std::fs::read(&path).unwrap().starts_with(b"GIF89a"), "{width}");
    }
    let r = call(&mut s, 9, "tools/call", json!({"name": "save", "arguments": {"path": dir.join("bad.gif").to_string_lossy(), "width": 0}}));
    assert_eq!(r["result"]["isError"], true, "{r}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// (item 29.8) The whole answer of a call that must succeed (its structuredContent).
fn answer(s: &mut Server, name: &str, args: Value) -> Value {
    let r = call(s, 9, "tools/call", json!({"name": name, "arguments": args}));
    assert_eq!(r["result"]["isError"], false, "{name} failed: {r}");
    r["result"]["structuredContent"].clone()
}

/// (item 29.8) The error of a call that must fail.
fn refused(s: &mut Server, name: &str, args: Value) -> Value {
    let r = call(s, 9, "tools/call", json!({"name": name, "arguments": args}));
    assert_eq!(r["result"]["isError"], true, "{name} should fail: {r}");
    r["result"]["structuredContent"]["error"].clone()
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("dc-mcp-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// (item 29.8) Every answer names the presentations the call opened, closed, saved or changed (a supervisor tracks them from it, not
/// from a tool's name); a read touches nothing; the commands that open, make, save or close a presentation are their tools.
#[test]
fn every_answer_names_the_presentations_it_touched() {
    let dir = temp_dir("touched");
    let mut s = Server::new(Box::new(Headless::new()));
    let v = answer(&mut s, "new", json!({}));
    let h = v["document"].as_str().unwrap().to_string();
    assert_eq!(v["documents_touched"], json!({"opened": [{"document": h, "path": null}], "active": h}), "a new presentation has no file: {v}");
    let v = answer(&mut s, "execute", json!({"command": "slide.new", "params": {"title": "Two"}}));
    assert_eq!(v["documents_touched"], json!({"changed": [h]}), "{v}");
    for (name, args) in [
        ("inspect", json!({})),
        ("execute", json!({"command": "slide.inspect", "params": {}})),
        ("execute", json!({"command": "edit.select", "params": {"ids": []}})),
        ("list_commands", json!({"query": "slide."})),
    ] {
        assert!(answer(&mut s, name, args.clone()).get("documents_touched").is_none(), "{name} {args} touches nothing");
    }
    let pptx = dir.join("a.pptx");
    let v = answer(&mut s, "save", json!({"path": pptx.to_string_lossy()}));
    assert_eq!(v["documents_touched"]["saved"], json!([{"document": h, "path": pptx.to_string_lossy()}]), "{v}");
    let v = answer(&mut s, "save", json!({"path": dir.join("a.pdf").to_string_lossy()}));
    assert!(v.get("documents_touched").is_none(), "a PDF is a copy: the presentation stays on its file: {v}");
    assert!(answer(&mut s, "inspect", json!({}))["path"].as_str().unwrap().ends_with("a.pptx"));
    let v = answer(&mut s, "save", json!({"path": dir.join("b.pptx").to_string_lossy(), "slide": 1}));
    assert!(v["warnings"].to_string().contains("`slide` read only by a copy"), "{v}");
    // a file DeckCraft wrote loses nothing on a save: nothing is said
    let v = answer(&mut s, "open", json!({"path": pptx.to_string_lossy()}));
    let h2 = v["document"].as_str().unwrap().to_string();
    assert_ne!(h2, h);
    assert_eq!(v["documents_touched"], json!({"opened": [{"document": h2, "path": pptx.to_string_lossy()}], "active": h2}), "an opened one, its file: {v}");
    assert!(v.get("would_drop").is_none() && v.get("save_check").is_none(), "{v}");
    let v = answer(&mut s, "close", json!({"document": h2}));
    assert_eq!(v["documents_touched"]["closed"], json!([h2]), "{v}");
    assert_eq!(v["documents_touched"]["active"], json!(h), "the one left is active again: {v}");
    // a call on the active presentation does not say `active` (it did not change)
    assert!(answer(&mut s, "execute", json!({"command": "slide.new", "params": {}}))["documents_touched"].get("active").is_none());
    // the lifecycle commands are their tools, in execute and in a batch (where nothing of the batch runs)
    for (cmd, tool) in [("file.save", "save"), ("file.open", "open"), ("file.close", "close"), ("file.new", "new"), ("file.adopt", "open")] {
        let e = refused(&mut s, "execute", json!({"command": cmd, "params": {}}));
        assert!(e["reason"].as_str().unwrap().contains(&format!("is the tool `{tool}`")), "{e}");
    }
    let slides = answer(&mut s, "inspect", json!({}))["slides"].as_array().unwrap().len();
    let e = refused(
        &mut s,
        "batch",
        json!({"commands": [{"command": "slide.new", "params": {}}, {"command": "file.saveAs", "params": {"path": "x.pptx"}}]}),
    );
    assert!(e["reason"].as_str().unwrap().contains("step 1") && e["reason"].as_str().unwrap().contains("nothing of the batch was run"), "{e}");
    assert_eq!(answer(&mut s, "inspect", json!({}))["slides"].as_array().unwrap().len(), slides);
    // a copy in the presentation's own format is the command file.export (the presentation stays on its file)
    let v = answer(&mut s, "execute", json!({"command": "file.export", "params": {"path": dir.join("copy.pptx").to_string_lossy()}}));
    assert!(v.get("documents_touched").is_none() && dir.join("copy.pptx").exists(), "{v}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// (item 29.8, owner D2 A) open of a PowerPoint file says what a save would drop (was roundtrip_check), before anything is edited.
#[test]
fn open_says_what_a_save_would_drop() {
    use std::io::Write as _;
    let dir = temp_dir("would-drop");
    let mut s = Server::new(Box::new(Headless::new()));
    answer(&mut s, "new", json!({}));
    let clean = dir.join("clean.pptx");
    answer(&mut s, "save", json!({"path": clean.to_string_lossy()}));
    // the same package with a part DeckCraft does not keep
    let lossy = dir.join("lossy.pptx");
    {
        let mut src = zip::ZipArchive::new(std::fs::File::open(&clean).unwrap()).unwrap();
        let mut out = zip::ZipWriter::new(std::fs::File::create(&lossy).unwrap());
        for i in 0..src.len() {
            let f = src.by_index_raw(i).unwrap();
            out.raw_copy_file(f).unwrap();
        }
        out.start_file("customXml/item9.xml", zip::write::SimpleFileOptions::default()).unwrap();
        out.write_all(b"<?xml version=\"1.0\"?><kept xmlns=\"urn:x\"/>").unwrap();
        out.finish().unwrap();
    }
    let v = answer(&mut s, "open", json!({"path": lossy.to_string_lossy()}));
    assert!(v["would_drop"].to_string().contains("customXml/item9.xml"), "{v}");
    assert!(v["next_step"].as_str().unwrap().contains("would_drop"), "{v}");
    let v = answer(&mut s, "open", json!({"path": clean.to_string_lossy()}));
    assert!(v.get("would_drop").is_none(), "{v}");
    let _ = std::fs::remove_dir_all(&dir);
}

fn shape_on(s: &mut Server, id: u64) -> Value {
    answer(s, "execute", json!({"command": "slide.inspect", "params": {}}))["shapes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == id)
        .cloned()
        .unwrap()
}

/// (item 29.8) The commands that replaced tools do what the tools did: fill and outline on insert, text formats on a text box, a
/// shape's format in one step, deleting named shapes and several slides, finding text with its shape and paragraph.
#[test]
fn the_commands_do_what_the_tools_they_replaced_did() {
    let mut s = Server::new(Box::new(Headless::new()));
    answer(&mut s, "new", json!({}));
    let id = answer(&mut s, "execute", json!({"command": "shape.insert", "params": {"preset": "rect", "rect": [100, 100, 200, 100], "text": "Alpha beta", "fill": "#FF0000", "line": "none"}}))["id"].as_u64().unwrap();
    assert_eq!(shape_on(&mut s, id)["fill"].as_str().unwrap().to_ascii_uppercase(), "#FF0000");
    let tb = answer(
        &mut s,
        "execute",
        json!({"command": "insert.textBox", "params": {"rect": [50, 300, 300, 40], "text": "Gamma", "size": 28, "align": "center"}}),
    );
    assert!(tb["id"].is_u64() && tb.get("warnings").is_none(), "{tb}");
    // insert.chart takes the title the tool insert_chart took (the engine's command never read it: the title was dropped)
    let ch = answer(
        &mut s,
        "execute",
        json!({"command": "insert.chart", "params": {"type": "column", "title": "Package costs", "categories": ["a", "b"], "series": [{"name": "s", "values": [1, 2]}]}}),
    );
    assert!(ch["id"].is_u64() && ch.get("warnings").is_none(), "{ch}");
    let chart = shape_on(&mut s, ch["id"].as_u64().unwrap());
    assert!(chart.to_string().contains("Package costs"), "{chart}");
    // draw.ink: a pen stroke through points, as the tools select_tool and pointer drew one headless (they are the desktop app's now)
    let ink = answer(&mut s, "execute", json!({"command": "draw.ink", "params": {"points": [[100, 100], [150, 120], [200, 100]]}}));
    assert!(ink["ink"].is_u64() && ink["tool"] == "pen", "{ink}");
    assert!(shape_on(&mut s, ink["ink"].as_u64().unwrap()).to_string().to_lowercase().contains("ink"), "an ink layer");
    let e = refused(&mut s, "execute", json!({"command": "draw.ink", "params": {"points": [[1, 2]]}}));
    assert!(e["reason"].as_str().unwrap().contains("at least two"), "{e}");
    let l = answer(&mut s, "list_commands", json!({"query": "draw.ink"}));
    assert!(l.to_string().contains("highlighter"), "{l}");
    let v = answer(&mut s, "execute", json!({"command": "format.shape", "params": {"ids": [id], "fill": "none", "bold": true, "size": 20}}));
    assert_eq!(v["ids"], json!([id]), "{v}");
    assert_eq!(shape_on(&mut s, id)["fill"], "none");
    for (params, says) in [
        (json!({}), "give at least one of"),
        (json!({"ids": [id], "bold": "yes"}), "`bold` takes boolean"),
        (json!({"ids": [], "fill": "none"}), "takes shape ids"),
    ] {
        let e = refused(&mut s, "execute", json!({"command": "format.shape", "params": params}));
        assert!(e["reason"].as_str().unwrap().contains(says) && e["code"] == "invalid_argument", "{e}");
    }
    // text.find: each match's shape name and its paragraph, once
    let v = answer(&mut s, "execute", json!({"command": "text.find", "params": {"text": "a"}}));
    assert!(v["count"].as_u64().unwrap() >= 3 && v["matches"][0]["name"].is_string() && v["paragraphs"].is_array(), "{v}");
    let e = refused(&mut s, "execute", json!({"command": "edit.delete", "params": {"ids": []}}));
    assert!(e["reason"].as_str().unwrap().contains("name the shapes to delete"), "{e}");
    assert_eq!(answer(&mut s, "execute", json!({"command": "edit.delete", "params": {"ids": [id]}}))["deleted"], json!([id]));
    let e = refused(&mut s, "execute", json!({"command": "shape.sizePosition", "params": {"ids": [id], "w": 10}}));
    assert!(e["reason"].as_str().unwrap().contains("is no shape of this slide"), "{e}");
    // several slides at once, last first; a wrong entry deletes nothing
    for t in ["B", "C", "D"] {
        answer(&mut s, "execute", json!({"command": "slide.new", "params": {"title": t}}));
    }
    let titles =
        |s: &mut Server| -> Vec<Value> { answer(s, "inspect", json!({}))["slides"].as_array().unwrap().iter().map(|x| x["title"].clone()).collect() };
    let e = refused(&mut s, "execute", json!({"command": "slide.delete", "params": {"indices": [1, "x"]}}));
    assert!(e["reason"].as_str().unwrap().contains("nothing was deleted"), "{e}");
    assert_eq!(titles(&mut s).len(), 4);
    assert_eq!(answer(&mut s, "execute", json!({"command": "slide.delete", "params": {"indices": [3, 1]}}))["deleted"], json!([1, 3]));
    assert_eq!(titles(&mut s)[1], "C");
    // list_commands shows format.shape and the parameters the routes read
    let l = answer(&mut s, "list_commands", json!({"query": "format.shape"}));
    assert_eq!(l["items"][0]["id"], "format.shape", "{l}");
    let l = answer(&mut s, "list_commands", json!({"query": "shape.insert"}));
    assert!(l["items"][0]["params"].as_str().unwrap().contains("fill?"), "{l}");
    // the same in a batch, one call
    let v = answer(
        &mut s,
        "batch",
        json!({"commands": [
            {"command": "shape.insert", "params": {"preset": "ellipse", "rect": [10, 10, 50, 50], "fill": "accent1"}},
            {"command": "format.shape", "params": {"line": "#00FF00", "lineWidth": 3}},
            {"command": "slide.notes", "params": {"text": "Say this"}, "slide": 0}
        ]}),
    );
    assert!(v["result"].as_array().unwrap().iter().all(|r| r["ok"] == true), "{v}");
}

/// (item 29.8) A command that only reads pages its answer like a reading tool (calling it again is safe); its list is not cut to 25.
#[test]
fn a_command_that_only_reads_pages_like_a_read() {
    let mut s = Server::new(Box::new(Headless::new()));
    answer(&mut s, "new", json!({}));
    let text = "ab ".repeat(4000);
    answer(&mut s, "execute", json!({"command": "insert.textBox", "params": {"rect": [10, 10, 900, 400], "text": text}}));
    let v = answer(&mut s, "execute", json!({"command": "text.find", "params": {"text": "ab"}}));
    assert_eq!(v["truncated"], true, "{}", v.to_string().len());
    let from = v["continue_from"].as_u64().unwrap();
    assert!(from > 25 && v["matches"].as_array().unwrap().len() as u64 == from, "paged by size, not cut to 25");
    let mut seen = from;
    loop {
        let rest = answer(&mut s, "execute", json!({"command": "text.find", "params": {"text": "ab"}, "continue_from": seen}));
        seen += rest["matches"].as_array().unwrap().len() as u64;
        if rest["truncated"] != true {
            break;
        }
        assert_eq!(rest["continue_from"], seen, "{}", rest["continue_from"]);
    }
    assert_eq!(seen, 4000, "every match, page by page");
}

/// (item 29.8, blind review) A batch run with keepGoing that fails part-way keeps the steps that worked: its error says the presentation
/// changed, so the platform knows there is work to save. (Item 64.4: without keepGoing it is undone whole, and changes nothing.)
#[test]
fn a_failed_batch_says_what_it_changed() {
    let mut s = Server::new(Box::new(Headless::new()));
    let h = answer(&mut s, "new", json!({}))["document"].as_str().unwrap().to_string();
    let cmds = json!([{"command": "slide.new", "params": {}}, {"command": "slide.delete", "params": {"index": 99}}]);
    let r = call(&mut s, 9, "tools/call", json!({"name": "batch", "arguments": {"commands": cmds, "keepGoing": true}}));
    assert_eq!(r["result"]["structuredContent"]["documents_touched"], json!({"changed": [h]}), "{r}");
    let r = call(&mut s, 10, "tools/call", json!({"name": "batch", "arguments": {"commands": cmds}}));
    assert_eq!(r["result"]["isError"], true, "{r}");
    assert!(r["result"]["structuredContent"].get("documents_touched").is_none(), "undone whole, it changed nothing: {r}");
}

/// (item 29.8, blind review) The calls that only read are declared for the platform (its Plan mode and read-only advisor): the
/// command the read-only tool it replaced ran.
#[test]
fn the_calls_that_only_read_are_declared() {
    let mut s = Server::new(Box::new(Headless::new()));
    let tools = call(&mut s, 2, "tools/list", json!({}));
    let def = |n: &str| tools["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == n).cloned().unwrap();
    let rc = json!(crate::commands::READ_COMMANDS);
    assert_eq!(def("execute")["_meta"]["whiq/reads_when"], json!({"command": rc, "params.out": [null]}));
    assert_eq!(def("batch")["_meta"]["whiq/reads_when"], json!({"commands[].command": rc, "commands[].params.out": [null]}));
    assert!(def("save")["_meta"].get("whiq/reads_when").is_none());
    // (point 162) a close reads unless it discards
    assert_eq!(def("close")["_meta"]["whiq/writes_when"], json!(["discard"]));
    assert!(def("execute")["_meta"].get("whiq/writes_when").is_none());
}

/// (point 162) Every command declared as only reading, run as an agent runs it on a presentation holding a title slide, a text box,
/// a table, a comment and notes, touches no presentation (documents_touched is how the server says it changed one) and leaves it
/// unchanged; most run here (a media file, a freeform, SmartArt are not in it).
#[test]
fn every_declared_reading_command_changes_nothing() {
    let mut s = Server::new(Box::new(Headless::new()));
    call(&mut s, 1, "initialize", json!({"protocolVersion": "2025-06-18"}));
    tool(&mut s, "new", json!({}));
    let tb = tool(&mut s, "execute", json!({"command": "insert.textBox", "params": {"text": "Alpha beta gamma"}}));
    let id = tb.to_string();
    let id = id.split("\"id\":").nth(1).and_then(|r| r.split([',', '}']).next()).unwrap_or("1").trim_matches('"').to_string();
    tool(&mut s, "execute", json!({"command": "insert.table", "params": {"rows": 2, "cols": 2}}));
    tool(&mut s, "execute", json!({"command": "comment.add", "params": {"text": "a note"}}));
    tool(&mut s, "execute", json!({"command": "slide.notes", "params": {"text": "speaker notes"}}));
    tool(&mut s, "save", json!({"path": std::env::temp_dir().join("dc-reads-162.pptx").to_str().unwrap()}));
    let params = |cmd: &str| -> Value {
        match cmd {
            "text.find" => json!({"text": "beta"}),
            "shape.inspect" | "shape.sites" => json!({"id": id.parse::<u64>().map(Value::from).unwrap_or(json!(id))}),
            "edit.select" => json!({"ids": [id.parse::<u64>().map(Value::from).unwrap_or(json!(id))]}),
            "slide.go" => json!({"index": 0}),
            "slide.colorAt" => json!({"x": 10, "y": 10}),
            "review.thesaurus" => json!({"word": "big"}),
            "table.selectCells" => json!({"from": [0, 0], "to": [1, 1]}),
            _ => json!({}),
        }
    };
    let mut failed = Vec::new();
    for cmd in crate::commands::READ_COMMANDS {
        let r = call(&mut s, 3, "tools/call", json!({"name": "execute", "arguments": {"command": cmd, "params": params(cmd)}}));
        let v = &r["result"]["structuredContent"];
        assert!(v.get("documents_touched").is_none(), "{cmd} changed the presentation: {v}");
        if r["result"]["isError"] == true {
            failed.push(format!("{cmd}: {}", r["result"]));
        }
    }
    let info = tool(&mut s, "execute", json!({"command": "file.info", "params": {}}));
    assert!(info.to_string().contains("\"dirty\":false"), "the presentation reads as changed: {info}");
    assert!(failed.len() * 10 <= crate::commands::READ_COMMANDS.len() * 2, "{failed:#?}");
    let _ = std::fs::remove_file(std::env::temp_dir().join("dc-reads-162.pptx"));
}

/// WHIQ (point 161 a): a param a command does not take is refused naming every param it takes, the ones this MCP adds
/// included (shape.insert's fill and line: the refusal named the engine's own only, and an agent read that shape.insert
/// takes no styling).
#[test]
fn an_unknown_param_is_refused_naming_the_params_the_route_adds() {
    let mut s = Server::new(Box::new(Headless::new()));
    call(&mut s, 1, "initialize", json!({"protocolVersion": "2025-06-18"}));
    tool(&mut s, "new", json!({}));
    let r = call(&mut s, 2, "tools/call", json!({"name": "execute", "arguments": {"command": "shape.insert", "params": {"preset": "rect", "rect": [10, 10, 100, 50], "color": "#FF0000"}}}));
    let text = r["result"].to_string();
    assert!(text.contains("`color` is not a param") && text.contains("fill") && text.contains("line"), "{text}");
    // and the styling it names works
    let ok = tool(&mut s, "execute", json!({"command": "shape.insert", "params": {"preset": "rect", "rect": [10, 10, 100, 50], "fill": "#FF0000", "line": "none"}}));
    assert!(ok.to_string().contains("id"), "{ok}");
}
