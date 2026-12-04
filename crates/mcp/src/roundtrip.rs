//! WHIQ parity pass: the round-trip check WordCraft has (`roundtrip_check`), for any Open
//! Packaging Conventions file (.xlsx, .pptx…). It compares a package with the package the app
//! saves from it: the part list (a part saved under another name with identical bytes counts as
//! renamed), every part's relationships (by type and target), the content types, binary parts
//! byte for byte, and every XML part as an inventory of its elements by namespace and local name
//! (anything fewer after the save is a loss). The report has the keys WordCraft's has, so an
//! agent reads one shape in every craft app.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

use serde_json::{Value, json};

/// One part of a package: its unpacked size and CRC-32 from the zip's directory (binary parts are
/// compared by these, never inflated), and the bytes of an XML part.
#[derive(PartialEq)]
struct PartInfo {
    size: u64,
    crc: u32,
    xml: Option<Vec<u8>>,
}

/// WHIQ: parts by name (as stored). Binary parts (media, embeddings) are not inflated: the zip
/// directory's size and CRC-32 identify their bytes, so a 600 MB video costs nothing to compare.
/// XML parts are inflated, each within a share of the memory budget (a larger one is an error
/// that says so, never a silent pass).
fn parts<R: Read + std::io::Seek>(r: R) -> Result<BTreeMap<String, PartInfo>, String> {
    let mut z = zip::ZipArchive::new(r).map_err(|e| format!("not a package: {e}"))?;
    // AGREED LIMIT (owner, 2026-11-28): a quarter of the memory budget, at least 96 MB — one XML part the round-trip check compares in memory; larger is an error that says so — why: item 26 rule 5, "Timers, memory, and safety - agreed" — necessary because the parts are held whole to compare.
    let per_part = (deckcraft_engine::model::spill::memory_budget() / 4).max(96 << 20);
    let mut out = BTreeMap::new();
    for i in 0..z.len() {
        let (name, size, crc) = {
            let f = z.by_index_raw(i).map_err(|e| format!("unreadable part: {e}"))?;
            if f.is_dir() {
                continue;
            }
            (f.name().trim_start_matches('/').to_string(), f.size(), f.crc32())
        };
        let xml = if is_xml(&name) {
            if size > per_part {
                return Err(format!("XML part {name} ({} MB) is larger than this process compares in memory ({} MB)", size >> 20, per_part >> 20));
            }
            let mut f = z.by_index(i).map_err(|e| format!("unreadable part: {e}"))?;
            let mut b = Vec::with_capacity(size.min(16 << 20) as usize);
            f.by_ref().take(per_part.saturating_add(1)).read_to_end(&mut b).map_err(|e| format!("{name}: {e}"))?;
            Some(b)
        } else {
            None
        };
        out.insert(name, PartInfo { size, crc, xml });
    }
    Ok(out)
}

fn is_xml(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".xml") || n.ends_with(".rels") || n.ends_with(".vml")
}

/// The part a `_rels/x.rels` part belongs to (`""` for the package's own `_rels/.rels`).
fn rels_source(rels: &str) -> String {
    let (dir, file) = rels.rsplit_once('/').unwrap_or(("", rels));
    let dir = dir.strip_suffix("_rels").unwrap_or(dir).trim_end_matches('/');
    let file = file.strip_suffix(".rels").unwrap_or(file);
    if dir.is_empty() { file.to_string() } else { format!("{dir}/{file}") }
}

/// `target` of a relationship from `source`, as a part name (external targets as they are).
fn resolve(source: &str, target: &str, external: bool) -> String {
    if external {
        return target.to_string();
    }
    if let Some(abs) = target.strip_prefix('/') {
        return abs.to_string();
    }
    let mut segs: Vec<&str> = source.rsplit_once('/').map(|(d, _)| d.split('/').collect()).unwrap_or_default();
    for s in target.split('/') {
        match s {
            "." | "" => {}
            ".." => {
                segs.pop();
            }
            other => segs.push(other),
        }
    }
    segs.join("/")
}

/// Attributes of each element named `local` in an XML part (namespaces ignored).
fn elements_with_attrs(xml: &[u8], local: &str) -> Vec<BTreeMap<String, String>> {
    let mut r = quick_xml::Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut out = Vec::new();
    loop {
        match r.read_event_into(&mut buf) {
            Ok(quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e)) if e.local_name().as_ref() == local.as_bytes() => {
                let mut m = BTreeMap::new();
                for a in e.attributes().flatten() {
                    let k = String::from_utf8_lossy(a.key.local_name().as_ref()).into_owned();
                    let raw = String::from_utf8_lossy(&a.value).into_owned();
                    let v = quick_xml::escape::unescape(&raw).map(|v| v.into_owned()).unwrap_or(raw);
                    m.insert(k, v);
                }
                out.push(m);
            }
            Ok(quick_xml::events::Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

/// An element of an XML part: `{namespace}local`, its local name, attributes (local name → value), children and text.
struct Node {
    key: String,
    local: String,
    attrs: Vec<(String, String)>,
    children: Vec<Node>,
    text: String,
}

impl Node {
    fn attr(&self, k: &str) -> Option<&str> {
        self.attrs.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str())
    }
    fn child(&self, local: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.local == local)
    }
    /// Every descendant's text, in order.
    fn all_text(&self) -> String {
        let mut s = self.text.clone();
        for c in &self.children {
            s.push_str(&c.all_text());
        }
        s
    }
}

/// The part as a tree (its root's children; a part that does not parse gives what was read).
fn tree(xml: &[u8]) -> Vec<Node> {
    let mut r = quick_xml::NsReader::from_reader(xml);
    let mut buf = Vec::new();
    let mut stack: Vec<Node> = vec![Node { key: String::new(), local: String::new(), attrs: vec![], children: vec![], text: String::new() }];
    let node = |ns: quick_xml::name::ResolveResult, e: &quick_xml::events::BytesStart| {
        let uri = match ns {
            quick_xml::name::ResolveResult::Bound(n) => String::from_utf8_lossy(n.as_ref()).into_owned(),
            _ => String::new(),
        };
        let local = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
        let attrs = e
            .attributes()
            .flatten()
            .filter(|a| a.key.as_ref() != b"xmlns" && !a.key.as_ref().starts_with(b"xmlns:"))
            .map(|a| (String::from_utf8_lossy(a.key.local_name().as_ref()).into_owned(), String::from_utf8_lossy(&a.value).into_owned()))
            .collect();
        Node { key: format!("{{{uri}}}{local}"), local, attrs, children: vec![], text: String::new() }
    };
    loop {
        match r.read_resolved_event_into(&mut buf) {
            Ok((ns, quick_xml::events::Event::Start(e))) => {
                let n = node(ns, &e);
                stack.push(n);
            }
            Ok((ns, quick_xml::events::Event::Empty(e))) => {
                let n = node(ns, &e);
                if let Some(top) = stack.last_mut() {
                    top.children.push(n);
                }
            }
            Ok((_, quick_xml::events::Event::Text(t))) => {
                // (only whether there is text, and what, matters here: entities are left as written)
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&String::from_utf8_lossy(&t));
                }
            }
            Ok((_, quick_xml::events::Event::CData(t))) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&String::from_utf8_lossy(&t));
                }
            }
            Ok((_, quick_xml::events::Event::End(_))) => {
                if stack.len() > 1
                    && let Some(n) = stack.pop()
                    && let Some(top) = stack.last_mut()
                {
                    top.children.push(n);
                }
            }
            Ok((_, quick_xml::events::Event::Eof)) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    while stack.len() > 1 {
        if let Some(n) = stack.pop()
            && let Some(top) = stack.last_mut()
        {
            top.children.push(n);
        }
    }
    stack.pop().map(|r| r.children).unwrap_or_default()
}

/// PowerPoint's bookkeeping extensions (ids for co-authoring and revisions: `p14:creationId`, `p14:modId`, `a16:creationId`), which
/// PowerPoint writes again on its next save; they hold nothing of the presentation.
const BOOKKEEPING_EXTS: &[&str] =
    &["{BB962C8B-B14F-4D97-AF65-F5344CB8AC3E}", "{D42A27DB-BD31-4B8C-83A1-F6EECF244321}", "{FF2B5EF4-FFF2-40B4-BE49-F238E27FC236}"];

/// (item 29.8) An element whose absence means the same as it, so a save that leaves it out loses nothing: a bookkeeping extension
/// (and a list of only those), a properties element with nothing in it (`<a:pPr/>`, `<a:rPr/>`, `<a:srcRect/>`, `<a:avLst/>`…), a
/// text run with no text, "no warp" (`prstTxWarp textNoShape`), "no transition" (a `p:transition` with at most a speed), and an
/// animation list with no animation (the timing root alone).
fn neutral(n: &Node) -> bool {
    let empty = n.attrs.is_empty() && n.children.is_empty() && n.text.trim().is_empty();
    match n.local.as_str() {
        "ext" => n.attr("uri").is_some_and(|u| BOOKKEEPING_EXTS.iter().any(|b| b.eq_ignore_ascii_case(u))),
        "extLst" => n.children.iter().all(neutral),
        "pPr" | "rPr" | "defRPr" | "defPPr" | "srcRect" | "avLst" | "lstStyle" => empty,
        "r" if n.key.starts_with("{http://schemas.openxmlformats.org/drawingml/") => {
            n.child("t").is_none_or(|t| t.all_text().is_empty()) && n.children.iter().all(|c| matches!(c.local.as_str(), "rPr" | "t"))
        }
        "prstTxWarp" => n.attr("prst") == Some("textNoShape") && n.children.iter().all(neutral),
        "transition" => n.children.is_empty() && n.attrs.iter().all(|(k, _)| k == "spd"),
        "timing" => {
            // tnLst / par / cTn of the timing root, with nothing under it
            let only_root = |tn: &Node| {
                tn.children.len() == 1
                    && tn.children[0].local == "par"
                    && tn.children[0].children.len() == 1
                    && tn.children[0].children[0].local == "cTn"
                    && tn.children[0].children[0].children.is_empty()
            };
            n.children.len() == 1 && n.children[0].local == "tnLst" && only_root(&n.children[0])
        }
        _ => false,
    }
}

/// `{namespace}local` → count, for every element of an XML part that is not [`neutral`] (nor inside one).
fn inventory(xml: &[u8]) -> BTreeMap<String, usize> {
    fn count(nodes: &[Node], out: &mut BTreeMap<String, usize>) {
        for n in nodes {
            if neutral(n) {
                continue;
            }
            *out.entry(n.key.clone()).or_default() += 1;
            count(&n.children, out);
        }
    }
    let mut out = BTreeMap::new();
    count(&tree(xml), &mut out);
    out
}

/// (item 30) `{namespace}local@attr="value"` → count, for every attribute of every element [`inventory`] counts: a setting a save
/// drops (a table's `rtl="1"`, a run's `lang`) loses no element, so elements alone never showed it. Attributes a save renumbers or
/// renames by design are left out ([`NOISE_ATTRS`]).
fn attr_inventory(xml: &[u8]) -> BTreeMap<String, usize> {
    fn count(nodes: &[Node], out: &mut BTreeMap<String, usize>) {
        for n in nodes {
            if neutral(n) {
                continue;
            }
            for (k, v) in &n.attrs {
                if !NOISE_ATTRS.contains(&k.as_str()) {
                    // The schema's two spellings of a boolean are one value.
                    let v = match v.as_str() {
                        "true" => "1",
                        "false" => "0",
                        v => v,
                    };
                    *out.entry(format!("{}@{k}=\"{v}\"", n.key)).or_default() += 1;
                }
            }
            count(&n.children, out);
        }
    }
    let mut out = BTreeMap::new();
    count(&tree(xml), &mut out);
    out
}

/// Attributes a save rewrites by design: ids and relationship ids (renumbered on save, a shape's
/// id where two share one, with the animation targets that name it: `spid`; VML's `o:href`), and
/// PowerPoint's own bookkeeping on runs (`dirty`, `err`: the spell-check state it writes again).
const NOISE_ATTRS: &[&str] = &["id", "embed", "link", "pict", "dm", "lo", "qs", "cs", "spid", "href", "dirty", "err"];

/// (item 29.8) A notes page with nothing on it: only its placeholders (the slide picture, an empty body, the number, date, header and
/// footer). DeckCraft writes no such page, as PowerPoint makes one when its notes are opened, so its part and its relationships are
/// not a loss. A notes page with any text or anything else on it is compared as every part is.
fn empty_notes_page(name: &str, xml: &[u8]) -> bool {
    if !name.to_ascii_lowercase().starts_with("ppt/notesslides/notesslide") || name.ends_with(".rels") {
        return false;
    }
    let roots = tree(xml);
    let Some(tree) = roots.iter().find(|n| n.local == "notes").and_then(|n| n.child("cSld")).and_then(|c| c.child("spTree")) else { return false };
    tree.children.iter().all(|sh| match sh.local.as_str() {
        "nvGrpSpPr" | "grpSpPr" | "extLst" => true,
        "sp" => {
            let ph = sh.child("nvSpPr").and_then(|n| n.child("nvPr")).and_then(|n| n.child("ph"));
            match ph.map(|p| p.attr("type").unwrap_or("body")) {
                Some("sldImg" | "sldNum" | "dt" | "hdr" | "ftr") => true,
                Some("body") => sh.child("txBody").is_none_or(|t| t.all_text().trim().is_empty()),
                _ => false,
            }
        }
        _ => false,
    })
}

/// Elements a reader can't see the loss of are left out of the comparison: the package's
/// bookkeeping (relationships and content types are compared on their own).
fn compared_xml(name: &str) -> bool {
    is_xml(name) && !name.ends_with(".rels") && name != "[Content_Types].xml"
}

/// Compare a package with the one saved from it. `Err` when either is not a package.
#[cfg(test)]
pub fn compare(before: &[u8], after: &[u8]) -> Result<Value, String> {
    compare_readers(std::io::Cursor::new(before), std::io::Cursor::new(after))
}

/// WHIQ: [`compare`] on open files (neither package is read whole into memory).
pub fn compare_readers<A: Read + std::io::Seek, B: Read + std::io::Seek>(before: A, after: B) -> Result<Value, String> {
    let a = parts(before)?;
    let b = parts(after)?;
    let lower = |m: &BTreeMap<String, PartInfo>| -> BTreeMap<String, String> { m.keys().map(|k| (k.to_ascii_lowercase(), k.clone())).collect() };
    let (la, lb) = (lower(&a), lower(&b));
    let mut missing: Vec<String> = la.iter().filter(|(k, _)| !lb.contains_key(*k)).map(|(_, v)| v.clone()).collect();
    let mut added: Vec<String> = lb.iter().filter(|(k, _)| !la.contains_key(*k)).map(|(_, v)| v.clone()).collect();
    // A part saved under another name with the same bytes (media renumbered) is renamed, not lost.
    let mut renamed: Vec<(String, String)> = Vec::new();
    missing.retain(|m| {
        let Some(bytes) = a.get(m) else { return true };
        match added.iter().position(|n| b.get(n) == Some(bytes)) {
            Some(i) => {
                renamed.push((m.clone(), added.remove(i)));
                false
            }
            None => true,
        }
    });
    // (item 29.8) a relationships part is not a loss of its own (its relationships are compared one by one below); nor is a notes
    // page with nothing on it, with its relationships
    let empty_notes: BTreeSet<String> = missing
        .iter()
        .filter(|m| a.get(*m).and_then(|p| p.xml.as_deref()).is_some_and(|x| empty_notes_page(m, x)))
        .map(|m| m.to_ascii_lowercase())
        .collect();
    missing.retain(|m| !m.to_ascii_lowercase().ends_with(".rels") && !empty_notes.contains(&m.to_ascii_lowercase()));
    let rename: BTreeMap<String, String> = renamed.iter().map(|(x, y)| (x.to_ascii_lowercase(), y.to_ascii_lowercase())).collect();
    let after_name = |n: &str| -> String {
        let l = n.to_ascii_lowercase();
        rename.get(&l).cloned().unwrap_or(l)
    };
    // Binary parts byte for byte.
    let mut changed_binary = Vec::new();
    for (k, name) in &la {
        if is_xml(name) {
            continue;
        }
        if let Some(other) = lb.get(k)
            && a.get(name) != b.get(other)
        {
            changed_binary.push(name.clone());
        }
    }
    // Relationships: (source, type, target) before that are not there after.
    let rels_of = |m: &BTreeMap<String, PartInfo>, map: &dyn Fn(&str) -> String| -> BTreeSet<(String, String, String)> {
        let mut out = BTreeSet::new();
        for (name, info) in m {
            let Some(bytes) = info.xml.as_deref() else { continue };
            if !name.to_ascii_lowercase().ends_with(".rels") {
                continue;
            }
            let source = rels_source(name);
            for r in elements_with_attrs(bytes, "Relationship") {
                let external = r.get("TargetMode").is_some_and(|t| t.eq_ignore_ascii_case("External"));
                let target = resolve(&source, r.get("Target").map(String::as_str).unwrap_or(""), external);
                let target = if external { target } else { map(&target) };
                let kind = r.get("Type").map(|t| t.rsplit('/').next().unwrap_or(t).to_string()).unwrap_or_default();
                out.insert((map(&source), kind, target));
            }
        }
        out
    };
    let ra = rels_of(&a, &after_name);
    let rb = rels_of(&b, &|n: &str| n.to_ascii_lowercase());
    let missing_rels: Vec<String> = ra
        .difference(&rb)
        .filter(|(s, _, x)| !empty_notes.contains(s) && !empty_notes.contains(x))
        .map(|(s, t, x)| format!("{s} -> {x} ({t})"))
        .collect();
    // Content types of parts kept.
    let types = |m: &BTreeMap<String, PartInfo>| -> (BTreeMap<String, String>, BTreeMap<String, String>) {
        let ct = m.get("[Content_Types].xml").and_then(|p| p.xml.as_deref()).unwrap_or(&[]);
        let defaults = elements_with_attrs(ct, "Default")
            .into_iter()
            .filter_map(|d| Some((d.get("Extension")?.to_ascii_lowercase(), d.get("ContentType")?.clone())))
            .collect();
        let overrides = elements_with_attrs(ct, "Override")
            .into_iter()
            .filter_map(|d| Some((d.get("PartName")?.trim_start_matches('/').to_ascii_lowercase(), d.get("ContentType")?.clone())))
            .collect();
        (defaults, overrides)
    };
    let (da, oa) = types(&a);
    let (db, ob) = types(&b);
    let type_of = |d: &BTreeMap<String, String>, o: &BTreeMap<String, String>, n: &str| -> Option<String> {
        o.get(n).cloned().or_else(|| n.rsplit_once('.').and_then(|(_, e)| d.get(e).cloned()))
    };
    let mut changed_types = Vec::new();
    for k in la.keys() {
        let k2 = after_name(k);
        if !lb.contains_key(&k2) || k.ends_with(".rels") || k == "[content_types].xml" {
            continue;
        }
        if let (Some(x), Some(y)) = (type_of(&da, &oa, k), type_of(&db, &ob, &k2))
            && x != y
        {
            changed_types.push(format!("{} ({x} -> {y})", la.get(k).cloned().unwrap_or_default()));
        }
    }
    // XML parts: an element inventory each.
    let mut stories = Vec::new();
    for (k, name) in &la {
        if !compared_xml(name) {
            continue;
        }
        let Some(other) = lb.get(&after_name(k)) else { continue };
        let (Some(x), Some(y)) = (a.get(name).and_then(|p| p.xml.as_deref()), b.get(other).and_then(|p| p.xml.as_deref())) else { continue };
        let (ix, iy) = (inventory(x), inventory(y));
        let (ax, ay) = (attr_inventory(x), attr_inventory(y));
        let losses: Vec<String> = ix
            .iter()
            .chain(ax.iter())
            .filter_map(|(el, n)| {
                let m = iy.get(el).or_else(|| ay.get(el)).copied().unwrap_or(0);
                (m < *n).then(|| format!("{el} {n}->{m}"))
            })
            .collect();
        stories.push(json!({"part": name, "identical": x == y, "losses": losses, "textChanges": 0, "firstDifference": null}));
    }
    let mut problems: Vec<String> = Vec::new();
    problems.extend(missing.iter().map(|p| format!("missing part {p}")));
    problems.extend(changed_binary.iter().map(|p| format!("binary part changed {p}")));
    problems.extend(missing_rels.iter().map(|r| format!("missing relationship {r}")));
    problems.extend(changed_types.iter().map(|t| format!("content type changed {t}")));
    for s in &stories {
        for l in s["losses"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            problems.push(format!("{}: lost {l}", s["part"].as_str().unwrap_or("")));
        }
    }
    Ok(json!({
        "lossless": problems.is_empty(),
        "missingParts": missing,
        "addedParts": added,
        "changedBinaryParts": changed_binary,
        "missingRelationships": missing_rels,
        "changedContentTypes": changed_types,
        "renamed_parts": renamed.iter().map(|(x, y)| json!([x, y])).collect::<Vec<_>>(),
        "stories": stories,
        "problems": problems,
    }))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn package(parts: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (n, b) in parts {
            w.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut w, b).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn the_diff_reports_parts_relationships_and_elements() {
        let ct: &[u8] = br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#;
        let rels: &[u8] = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://x/officeDocument" Target="doc/main.xml"/><Relationship Id="rId2" Type="http://x/thumb" Target="doc/pic.png"/></Relationships>"#;
        let main: &[u8] = br#"<m:root xmlns:m="urn:m"><m:a/><m:a/><m:b/></m:root>"#;
        let before =
            package(&[("[Content_Types].xml", ct), ("_rels/.rels", rels), ("doc/main.xml", main), ("doc/pic.png", b"PNG1"), ("doc/extra.bin", b"x")]);
        // Same content, other prefix and a renamed picture: lossless.
        let main2: &[u8] = br#"<root xmlns="urn:m"><a/><a/><b/></root>"#;
        let rels2: &[u8] = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://x/officeDocument" Target="/doc/main.xml"/><Relationship Id="rId9" Type="http://x/thumb" Target="doc/image1.png"/></Relationships>"#;
        let same = package(&[
            ("[Content_Types].xml", ct),
            ("_rels/.rels", rels2),
            ("doc/main.xml", main2),
            ("doc/image1.png", b"PNG1"),
            ("doc/extra.bin", b"x"),
        ]);
        let r = compare(&before, &same).unwrap();
        assert_eq!(r["lossless"], true, "{r}");
        assert_eq!(r["renamed_parts"][0][0], "doc/pic.png");
        // A lost element, a lost part and a changed binary part.
        let main3: &[u8] = br#"<root xmlns="urn:m"><a/><b/></root>"#;
        let lossy = package(&[("[Content_Types].xml", ct), ("_rels/.rels", rels), ("doc/main.xml", main3), ("doc/pic.png", b"PNG2")]);
        let r = compare(&before, &lossy).unwrap();
        assert_eq!(r["lossless"], false);
        assert_eq!(r["missingParts"], json!(["doc/extra.bin"]));
        assert_eq!(r["changedBinaryParts"], json!(["doc/pic.png"]));
        assert!(r["problems"].to_string().contains("{urn:m}a 2->1"), "{r}");
        assert!(compare(b"not a zip", &lossy).is_err());
    }

    /// Item 30: a setting a save drops loses no element: an Arabic table's `rtl="1"` was reported lossless. Ids a save renumbers
    /// are not a loss.
    #[test]
    fn a_dropped_attribute_is_a_loss_and_a_renumbered_id_is_not() {
        let ct: &[u8] = br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#;
        let rels: &[u8] = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://x/officeDocument" Target="ppt/slides/slide1.xml"/></Relationships>"#;
        let slide = |tbl: &str, id: u32| {
            format!(
                r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:cNvPr id="{id}" name="Table"/><a:tbl><a:tblPr {tbl}firstRow="1"/></a:tbl></p:spTree></p:cSld></p:sld>"#
            )
        };
        let pkg = |s: String| package(&[("[Content_Types].xml", ct), ("_rels/.rels", rels), ("ppt/slides/slide1.xml", s.as_bytes())]);
        let before = pkg(slide(r#"rtl="1" "#, 4));
        let r = compare(&before, &pkg(slide(r#"rtl="1" "#, 7))).unwrap();
        assert_eq!(r["lossless"], true, "a renumbered shape id is no loss: {r}");
        // The schema's two spellings of a boolean are one value.
        let r = compare(&pkg(slide(r#"rtl="true" "#, 4)), &pkg(slide(r#"rtl="1" "#, 4))).unwrap();
        assert_eq!(r["lossless"], true, "true and 1 are one value: {r}");
        let r = compare(&before, &pkg(slide("", 4))).unwrap();
        assert_eq!(r["lossless"], false, "{r}");
        assert!(r["problems"].to_string().contains(r#"tblPr@rtl=\"1\" 1->0"#), "{r}");
    }

    /// (item 29.8) What a save leaves out that means nothing is not a loss; the same kinds of thing holding something are.
    #[test]
    fn what_a_save_leaves_out_that_means_nothing_is_not_a_loss() {
        let ct: &[u8] = br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#;
        const NS: &str =
            r#"xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#;
        let slide = |body: &str| format!(r#"<p:sld {NS}><p:cSld><p:spTree>{body}</p:spTree></p:cSld></p:sld>"#);
        let sp = |txt: &str| {
            let body = if txt.starts_with("<a:bodyPr>") { String::new() } else { "<a:bodyPr/>".to_string() };
            format!(r#"<p:sp><p:txBody>{body}{txt}</p:txBody></p:sp>"#)
        };
        let notes = |body_text: &str| {
            format!(
                r#"<p:notes {NS}><p:cSld><p:spTree><p:nvGrpSpPr/><p:grpSpPr/><p:sp><p:nvSpPr><p:nvPr><p:ph type="sldImg"/></p:nvPr></p:nvSpPr></p:sp><p:sp><p:nvSpPr><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr><p:txBody><a:p>{body_text}</a:p></p:txBody></p:sp><p:sp><p:nvSpPr><p:nvPr><p:ph type="sldNum" idx="5"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:fld type="slidenum"><a:t>3</a:t></a:fld></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:notes>"#
            )
        };
        let rels = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://x/notesSlide" Target="../notesSlides/notesSlide1.xml"/></Relationships>"#;
        let notes_rels = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://x/slide" Target="../slides/slide1.xml"/></Relationships>"#;
        let kept = slide(&sp(r#"<a:p><a:r><a:rPr lang="en-US"/><a:t>Hello</a:t></a:r></a:p>"#));
        let check = |before_slide: &str, before_notes: Option<&str>| {
            let mut parts: Vec<(&str, Vec<u8>)> =
                vec![("[Content_Types].xml", ct.to_vec()), ("ppt/slides/slide1.xml", before_slide.as_bytes().to_vec())];
            if let Some(n) = before_notes {
                parts.push(("ppt/slides/_rels/slide1.xml.rels", rels.to_vec()));
                parts.push(("ppt/notesSlides/notesSlide1.xml", n.as_bytes().to_vec()));
                parts.push(("ppt/notesSlides/_rels/notesSlide1.xml.rels", notes_rels.to_vec()));
            }
            let before = package(&parts.iter().map(|(n, b)| (*n, b.as_slice())).collect::<Vec<_>>());
            let after = package(&[("[Content_Types].xml", ct), ("ppt/slides/slide1.xml", kept.as_bytes())]);
            compare(&before, &after).unwrap()
        };
        // nothing lost
        for (what, body) in [
            (
                "bookkeeping ids",
                r#"<a:p><a:r><a:rPr lang="en-US"/><a:t>Hello</a:t></a:r></a:p><p:extLst><p:ext uri="{BB962C8B-B14F-4D97-AF65-F5344CB8AC3E}"><p14:creationId xmlns:p14="urn:p14" val="1"/></p:ext></p:extLst>"#,
            ),
            ("empty properties", r#"<a:lstStyle/><a:p><a:pPr/><a:r><a:rPr lang="en-US"/><a:t>Hello</a:t></a:r></a:p>"#),
            (
                "an empty run",
                r#"<a:p><a:r><a:rPr lang="en-US"/><a:t>Hello</a:t></a:r><a:r><a:rPr lang="en-US" b="1"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill></a:rPr><a:t></a:t></a:r></a:p>"#,
            ),
            (
                "no warp",
                r#"<a:bodyPr><a:prstTxWarp prst="textNoShape"><a:avLst/></a:prstTxWarp></a:bodyPr><a:p><a:r><a:rPr lang="en-US"/><a:t>Hello</a:t></a:r></a:p>"#,
            ),
        ] {
            let r = check(&slide(&sp(body)), None);
            assert_eq!(r["lossless"], true, "{what}: {r}");
        }
        let no_transition = kept.replace("</p:sld>", r#"<p:transition spd="slow"/><p:timing><p:tnLst><p:par><p:cTn id="1" dur="indefinite" nodeType="tmRoot"/></p:par></p:tnLst></p:timing></p:sld>"#);
        assert_eq!(check(&no_transition, None)["lossless"], true, "no transition, no animation");
        let r = check(&kept, Some(&notes("")));
        assert_eq!(r["lossless"], true, "an empty notes page and its relationships: {r}");
        // a loss
        for (what, body, says) in [
            (
                "another extension",
                r#"<a:p><a:r><a:rPr lang="en-US"/><a:t>Hello</a:t></a:r></a:p><p:extLst><p:ext uri="{C183D7F6-B498-43B3-948B-1728B52AA6E4}"><x:y xmlns:x="urn:x"/></p:ext></p:extLst>"#,
                "ext",
            ),
            ("a level", r#"<a:p><a:pPr lvl="1"/><a:r><a:rPr lang="en-US"/><a:t>Hello</a:t></a:r></a:p>"#, "pPr"),
            (
                "a run with text",
                r#"<a:p><a:r><a:rPr lang="en-US"/><a:t>Hello</a:t></a:r><a:r><a:rPr lang="en-US"/><a:t> world</a:t></a:r></a:p>"#,
                "}r 2->1",
            ),
            (
                "a warp",
                r#"<a:bodyPr><a:prstTxWarp prst="textArchUp"><a:avLst/></a:prstTxWarp></a:bodyPr><a:p><a:r><a:rPr lang="en-US"/><a:t>Hello</a:t></a:r></a:p>"#,
                "prstTxWarp",
            ),
        ] {
            let r = check(&slide(&sp(body)), None);
            assert!(r["problems"].to_string().contains(says), "{what}: {r}");
        }
        let fade = kept.replace("</p:sld>", r#"<p:transition><p:fade/></p:transition></p:sld>"#);
        assert!(check(&fade, None)["problems"].to_string().contains("transition"));
        let anim = kept.replace(
            "</p:sld>",
            r#"<p:timing><p:tnLst><p:par><p:cTn id="1" nodeType="tmRoot"><p:childTnLst><p:seq><p:cTn id="2"/></p:seq></p:childTnLst></p:cTn></p:par></p:tnLst></p:timing></p:sld>"#,
        );
        assert!(check(&anim, None)["problems"].to_string().contains("timing"));
        let r = check(&kept, Some(&notes("<a:r><a:t>Say this</a:t></a:r>")));
        assert!(r["problems"].to_string().contains("missing part ppt/notesSlides/notesSlide1.xml"), "a notes page with text: {r}");
        assert!(r["problems"].to_string().contains("missing relationship"), "{r}");
        assert!(!r["problems"].to_string().contains(".rels"), "a relationships part is not reported on its own: {r}");
    }
}

