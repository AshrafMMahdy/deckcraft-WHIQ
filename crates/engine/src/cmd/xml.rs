//! WHIQ (point 157): the XML way out. No set of commands covers the whole file format; these two read an element
//! or a part of the deck as DeckCraft saves it and write it back, all or nothing, checked as PowerPoint reads it
//! (the shared ooxml-check: well-formed, the schemas, Markup Compatibility, nothing that loads or runs by
//! itself, references), then read back by the engine, which must keep everything written. One undo step.

use ooxml_check::{Kind, Package, Write};
use serde_json::{Value, json};

use super::*;
use crate::{Result, Session, Target};

const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "xml.read",
            "Read XML",
            [],
            None,
            "{targets?: [target]} — no targets: the file's parts. A target is {part, path?} (a part, or one element by its path from the part's root, e.g. /p:sld/p:cSld/p:spTree/p:sp[2]) or {slide: index} | {shape: id, slide?} | {chart: shape id, slide?} | {notes: slide index} | {layout: index, master?} | {master: index} | {theme: master index} | {selection: true}. Answers each target's part, path, revision and XML as DeckCraft saves it; xml.write takes them back",
            has_doc,
            read
        ),
        cmd!(
            "xml.write",
            "Write XML",
            [],
            None,
            "{targets: [{…a target as for xml.read, revision (from xml.read), xml (the new element or part; \"\" deletes an element)}]} — for what no command does; a command first. All or nothing: refused with every reason, nothing changed, when the XML is not well-formed, breaks PowerPoint's schema (element order, attributes, values), adds what loads or runs by itself (macros, controls, embedded objects, content from outside; a click hyperlink is allowed), names a relationship or part that is not there, or is not kept by DeckCraft's own save. One undo step",
            has_doc,
            write
        ),
    ]
}

fn instead(k: Kind) -> Option<String> {
    Some(
        match k {
            Kind::LinkedMedia => "a picture, video or sound goes into the file with insert.picture, insert.video or insert.audio",
            Kind::ExternalData => "a link to a web page or file is a click hyperlink (text.hyperlink, or a:hlinkClick in XML)",
            Kind::Object | Kind::Control | Kind::Code | Kind::ExternalTemplate | Kind::AddIn => {
                "DeckCraft has no command for it either: macros, controls, embedded objects and add-ins are not made by DeckCraft"
            }
        }
        .to_string(),
    )
}

/// The deck as DeckCraft saves it, as a package.
fn package(s: &Session, cmd: &str) -> Result<Package> {
    let bytes = deckcraft_pptx::export(&s.doc()?.doc).map_err(|e| EngineError::Internal(cmd.into(), format!("the deck could not be saved to read its XML: {e}")))?;
    Package::from_zip(&bytes).map_err(|e| EngineError::Internal(cmd.into(), e))
}

fn root_part(pkg: &Package) -> String {
    pkg.targets("", "/officeDocument").first().map(|x| x.1.clone()).unwrap_or_else(|| "ppt/presentation.xml".into())
}

/// The parts an id list of `part` names, in its order (`p:sldIdLst/p:sldId` …).
fn listed(pkg: &Package, part: &str, list: &str, item: &str) -> Vec<String> {
    let rels = pkg.rels(part);
    let Some(t) = pkg.text(part) else { return vec![] };
    let Ok(root) = ooxml_check::dom::parse(&t, &[]) else { return vec![] };
    let Some(l) = root.elems().find(|e| e.uri == P && e.local == list) else { return vec![] };
    l.elems()
        .filter(|e| e.uri == P && e.local == item)
        .filter_map(|e| e.attr(R, "id"))
        .filter_map(|id| rels.iter().find(|r| r.id == id && !r.external).map(|r| Package::resolve(part, &r.target)))
        .collect()
}

fn index(t: &Value, key: &str, cmd: &str) -> Result<Option<usize>> {
    match t.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_u64().map(|n| Some(n as usize)).ok_or_else(|| bad(cmd, format!("`{key}` is an index from 0, not {v}"))),
    }
}

/// The shape element with this id (its non-visual properties' cNvPr) in a slide, layout or master part.
fn shape_path(pkg: &Package, part: &str, id: u64) -> Result<Option<String>> {
    let want = id.to_string();
    let paths = ooxml_check::find_paths(pkg, part, &|n| {
        n.uri == P
            && matches!(n.local.as_str(), "sp" | "pic" | "graphicFrame" | "grpSp" | "cxnSp" | "contentPart")
            && n.elems().next().is_some_and(|nv| nv.elems().any(|c| c.uri == P && c.local == "cNvPr" && c.attr("", "id") == Some(want.as_str())))
    })
    .map_err(|e| EngineError::Internal("xml.read".into(), e))?;
    Ok(paths.into_iter().next())
}

/// A target as (part, path). `cmd` names the command in refusals.
fn resolve(s: &Session, pkg: &Package, t: &Value, cmd: &str) -> Result<Vec<(String, Option<String>)>> {
    let st = s.doc()?;
    let pres = root_part(pkg);
    let slides = listed(pkg, &pres, "sldIdLst", "sldId");
    let masters = listed(pkg, &pres, "sldMasterIdLst", "sldMasterId");
    let slide_part = |i: usize| {
        slides.get(i).cloned().ok_or_else(|| bad(cmd, format!("there is no slide {i}: the deck has {} (from 0)", slides.len())))
    };
    let master_part = |i: usize| {
        masters.get(i).cloned().ok_or_else(|| bad(cmd, format!("there is no master {i}: the deck has {} (from 0)", masters.len())))
    };
    if let Some(part) = t.get("part").and_then(Value::as_str) {
        let path = t.get("path").and_then(Value::as_str).map(str::to_string);
        return Ok(vec![(part.trim_start_matches('/').to_string(), path)]);
    }
    if t.get("path").is_some() {
        return Err(bad(cmd, "`path` goes with `part` (the part it is a path in)"));
    }
    // the part a shape or chart is looked for in: the slide named, else the one being edited
    let editing = |slide: Option<usize>| -> Result<String> {
        if let Some(i) = slide {
            return slide_part(i);
        }
        match st.selection.target {
            Target::Slides => slide_part(st.selection.slide),
            Target::Master { master } => master_part(master),
            Target::Layout { master, layout } => {
                let m = master_part(master)?;
                listed(pkg, &m, "sldLayoutIdLst", "sldLayoutId").get(layout).cloned().ok_or_else(|| bad(cmd, format!("there is no layout {layout}")))
            }
            Target::Handout | Target::NotesMaster => Err(bad(cmd, "name the part of a handout or notes master with {part}; xml.read with no target lists them")),
        }
    };
    let slide = index(t, "slide", cmd)?;
    if let Some(id) = t.get("shape").or_else(|| t.get("chart")) {
        let id = id.as_u64().ok_or_else(|| bad(cmd, format!("a shape id is a whole number, not {id}")))?;
        let part = editing(slide)?;
        let Some(path) = shape_path(pkg, &part, id)? else {
            return Err(bad(cmd, format!("{part} has no shape {id} (shape ids belong to one slide: give `slide` when it is on another)")));
        };
        if t.get("chart").is_none() {
            return Ok(vec![(part, Some(path))]);
        }
        let text = pkg.text(&part).unwrap_or_default();
        let root = ooxml_check::dom::parse(&text, &[]).map_err(|e| EngineError::Internal(cmd.into(), e))?;
        let chain = ooxml_check::dom::find(&root, &path, &|p| ooxml_check::schema::schema().uri_of(p)).map_err(|e| bad(cmd, e))?;
        fn rid(n: &ooxml_check::dom::Node) -> Option<String> {
            if n.local == "chart" && let Some(r) = n.attr(R, "id") {
                return Some(r.to_string());
            }
            n.elems().find_map(rid)
        }
        let Some(r) = chain.last().and_then(|n| rid(n)) else { return Err(bad(cmd, format!("shape {id} is not a chart"))) };
        let target = pkg.rels(&part).into_iter().find(|x| x.id == r).map(|x| Package::resolve(&part, &x.target));
        return target.map(|p| vec![(p, None)]).ok_or_else(|| EngineError::Internal(cmd.into(), format!("chart {id}'s part is missing from the saved deck")));
    }
    if let Some(i) = index(t, "notes", cmd)? {
        let sp = slide_part(i)?;
        return pkg
            .targets(&sp, "/notesSlide")
            .first()
            .map(|x| vec![(x.1.clone(), None)])
            .ok_or_else(|| bad(cmd, format!("slide {i} has no notes")));
    }
    if let Some(i) = index(t, "layout", cmd)? {
        let m = master_part(index(t, "master", cmd)?.unwrap_or(0))?;
        let ls = listed(pkg, &m, "sldLayoutIdLst", "sldLayoutId");
        return ls.get(i).map(|p| vec![(p.clone(), None)]).ok_or_else(|| bad(cmd, format!("there is no layout {i}: that master has {} (from 0)", ls.len())));
    }
    if let Some(i) = index(t, "theme", cmd)? {
        let m = master_part(i)?;
        return pkg.targets(&m, "/theme").first().map(|x| vec![(x.1.clone(), None)]).ok_or_else(|| bad(cmd, format!("master {i} has no theme part")));
    }
    if let Some(i) = index(t, "master", cmd)? {
        return Ok(vec![(master_part(i)?, None)]);
    }
    if let Some(i) = slide {
        return Ok(vec![(slide_part(i)?, None)]);
    }
    if t.get("selection").and_then(Value::as_bool) == Some(true) {
        if st.selection.shapes.is_empty() {
            return Err(bad(cmd, "nothing is selected: select shapes, or name a target"));
        }
        let part = editing(None)?;
        let mut out = vec![];
        for id in &st.selection.shapes {
            match shape_path(pkg, &part, u64::from(id.0))? {
                Some(p) => out.push((part.clone(), Some(p))),
                None => return Err(EngineError::Internal(cmd.into(), format!("the selected shape {} is not in the saved {part}", id.0))),
            }
        }
        return Ok(out);
    }
    Err(bad(cmd, format!("a target is {{part, path?}}, {{slide}}, {{shape, slide?}}, {{chart, slide?}}, {{notes}}, {{layout, master?}}, {{master}}, {{theme}} or {{selection: true}}, not {t}")))
}

fn targets_of<'a>(p: &'a Value, cmd: &str) -> Result<&'a [Value]> {
    match p.get("targets") {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(a)) => Ok(a.as_slice()),
        Some(v) => Err(bad(cmd, format!("`targets` is a list of targets, not {v}"))),
    }
}

fn read(s: &mut Session, p: &Value) -> Result<Value> {
    let pkg = package(s, "xml.read")?;
    let ts = targets_of(p, "xml.read")?;
    if ts.is_empty() {
        let parts: Vec<Value> = ooxml_check::parts(&pkg).into_iter().map(|(n, ct)| json!({"part": n, "contentType": ct})).collect();
        return Ok(json!({"parts": parts}));
    }
    let mut out = vec![];
    for t in ts {
        for (part, path) in resolve(s, &pkg, t, "xml.read")? {
            let r = ooxml_check::read(&pkg, &part, path.as_deref()).map_err(|e| bad("xml.read", e))?;
            out.push(json!({"part": r.part, "path": r.path, "contentType": r.content_type, "revision": r.revision, "xml": r.xml}));
        }
    }
    Ok(json!({"targets": out}))
}

fn write(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "xml.write";
    let pkg = package(s, CMD)?;
    let ts = targets_of(p, CMD)?;
    if ts.is_empty() {
        return Err(bad(CMD, "give `targets`: [{…target, revision, xml}] (xml.read gives each target's revision and XML)"));
    }
    let mut writes = vec![];
    for t in ts {
        let xml = t.get("xml").and_then(Value::as_str).ok_or_else(|| bad(CMD, "each target needs `xml`: the new element or part (\"\" deletes an element)"))?;
        let revision = t.get("revision").and_then(Value::as_str).map(str::to_string);
        let found = resolve(s, &pkg, t, CMD)?;
        if found.len() != 1 {
            return Err(bad(CMD, "a written target names one element or part: write each selected shape as its own target"));
        }
        let (part, path) = found.into_iter().next().unwrap_or_default();
        writes.push(Write { part, path, revision, xml: xml.to_string() });
    }
    let opts = ooxml_check::Options { max_depth: deckcraft_pptx::XML_MAX_DEPTH, instead: &instead };
    let applied = ooxml_check::apply(&pkg, &writes, &opts).map_err(|e| bad(CMD, format!("nothing was changed: {}", e.join("; "))))?;
    let bytes = applied.package.to_zip().map_err(|e| EngineError::Internal(CMD.into(), e))?;
    let mut doc = deckcraft_pptx::import(&bytes).map_err(|e| {
        EngineError::Internal(CMD.into(), format!("DeckCraft could not read the written deck back ({e}); nothing was changed — the XML passed PowerPoint's schema, so this is DeckCraft's reader (platform_fault)"))
    })?;
    let saved = deckcraft_pptx::export(&doc).map_err(|e| EngineError::Internal(CMD.into(), format!("the written deck could not be saved again: {e}")))?;
    let saved = Package::from_zip(&saved).map_err(|e| EngineError::Internal(CMD.into(), e))?;
    if let Err(lost) = ooxml_check::kept(&applied, &saved) {
        return Err(bad(
            CMD,
            format!(
                "nothing was changed: DeckCraft would not keep what was written on its next save — {}. DeckCraft writes these from its own model: look for a command that sets them (list_commands), or write them where DeckCraft keeps XML as written",
                lost.join("; ")
            ),
        ));
    }
    let collateral = ooxml_check::differing(&pkg, &saved, &applied.changed);
    if !collateral.is_empty() {
        return Err(EngineError::Internal(
            CMD.into(),
            format!("reading the written deck back would also change {} (DeckCraft's own save and read differ there, platform_fault); nothing was changed", collateral.join(", ")),
        ));
    }
    // pictures and media the write did not touch stay shared with the undo step
    let old = s.doc()?.doc.clone();
    for m in &mut doc.media {
        if let Some(o) = old.media.iter().find(|o| o.name == m.name && *o.data == *m.data) {
            m.data = o.data.clone();
        }
    }
    let revisions: serde_json::Map<String, Value> =
        applied.changed.iter().filter_map(|part| saved.data.get(part).map(|b| (part.clone(), Value::String(ooxml_check::revision(b))))).collect();
    let written: Vec<Value> = writes.iter().map(|w| json!({"part": w.part, "path": w.path})).collect();
    s.edit(move |d, _| {
        *d = doc;
        Ok(())
    })?;
    s.select(|_, _| {})?;
    let mut out = json!({"written": written, "revisions": revisions});
    if !applied.notes.is_empty() {
        out["notes"] = json!(applied.notes);
    }
    Ok(out)
}
