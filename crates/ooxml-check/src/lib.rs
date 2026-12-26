//! The XML way out of WordCraft, GridCraft and DeckCraft (point 157): read an element or a part of the file as
//! the engine saves it, and write it back all or nothing. A write is checked before anything changes:
//!
//! 1. well-formed, every prefix declared, no deeper than the engine reads;
//! 2. valid against the schemas Office reads — ECMA-376 Transitional and Microsoft's extensions, from the Open
//!    XML SDK's data (MIT) — as Office reads it: Markup Compatibility (ignorable namespaces, the alternative of
//!    mc:AlternateContent Office takes, and its fallback), element order and counts, attributes and their values;
//!    only what the write adds is refused, not what the part held before;
//! 3. nothing that loads or runs by itself when the file opens — code, controls, embedded objects, content
//!    fetched from outside; a click hyperlink is allowed;
//! 4. every relationship id it uses exists, and every relationship it writes points at a part of the file.
//!
//! The engine then reads the result back, saves it again, and [`kept`] checks that it keeps all that was
//! written; the engine commits only then, as one step its undo takes back.

pub mod dom;
pub mod kept;
pub mod package;
pub mod scan;
pub mod schema;
pub mod validate;

#[cfg(test)]
mod tests;

use std::collections::HashMap;

pub use package::{Package, revision};
pub use scan::{Kind, Refusal};

/// The schemas' source, for an engine's description of the check.
pub fn source() -> &'static str {
    &schema::schema().source
}

/// One element or part as the engine saves it.
#[derive(Clone, Debug)]
pub struct ReadOut {
    pub part: String,
    pub path: Option<String>,
    pub content_type: Option<String>,
    pub revision: String,
    pub xml: String,
}

/// The parts of the package with their content types (a map for `xml.read` with no target).
pub fn parts(pkg: &Package) -> Vec<(String, Option<String>)> {
    // [Content_Types].xml is the engine's own (never written by XML)
    pkg.names.iter().filter(|n| *n != "[Content_Types].xml" && is_xml(pkg, n)).map(|n| (n.clone(), pkg.content_type(n))).collect()
}

fn is_xml(pkg: &Package, part: &str) -> bool {
    part.ends_with(".xml") || part.ends_with(".rels") || part.ends_with(".vml") || pkg.content_type(part).is_some_and(|c| c.ends_with("+xml") || c.ends_with("/xml"))
}

fn prefixes() -> impl Fn(&str) -> Option<String> {
    |p: &str| schema::schema().uri_of(p).or_else(|| (p == "rel").then(|| package::REL_NS.to_string()))
}

fn prefix_of(uri: &str) -> String {
    if uri == package::REL_NS {
        return "rel".into();
    }
    if uri == package::CT_NS {
        return "ct".into();
    }
    schema::schema().prefix_of(uri)
}

/// The path of the element that starts at `start` in the part's text.
pub fn path_at(root: &dom::Node, start: usize) -> Option<String> {
    dom::path_of(root, start, &prefix_of)
}

/// The path of each element of a part for which `pick` holds (for an engine's own targets: a shape by its id,
/// a cell by its reference …), in document order.
pub fn find_paths(pkg: &Package, part: &str, pick: &dyn Fn(&dom::Node) -> bool) -> Result<Vec<String>, String> {
    let text = pkg.text(part).ok_or_else(|| format!("the file has no part {part}"))?;
    let root = dom::parse(&text, &[]).map_err(|e| format!("{part}: {e}"))?;
    let mut out = vec![];
    fn walk(n: &dom::Node, root: &dom::Node, pick: &dyn Fn(&dom::Node) -> bool, out: &mut Vec<String>) {
        if pick(n)
            && let Some(p) = path_at(root, n.start)
        {
            out.push(p);
        }
        for c in n.elems() {
            walk(c, root, pick, out);
        }
    }
    walk(&root, &root, pick, &mut out);
    Ok(out)
}

/// Reads a part, or one element of it by its path.
pub fn read(pkg: &Package, part: &str, path: Option<&str>) -> Result<ReadOut, String> {
    let part = part.trim_start_matches('/');
    let bytes = pkg.data.get(part).ok_or_else(|| no_part(pkg, part))?;
    if !is_xml(pkg, part) {
        return Err(format!("{part} is not XML ({}); the XML commands read and write XML parts only", pkg.content_type(part).unwrap_or_else(|| "a binary part".into())));
    }
    let text = package::decode(bytes);
    let (xml, path) = match path {
        None => (text.clone(), None),
        Some(p) => {
            let root = dom::parse(&text, &[]).map_err(|e| format!("{part}: {e}"))?;
            let chain = dom::find(&root, p, &prefixes())?;
            let n = chain.last().copied().ok_or_else(|| format!("{part}: no element at {p}"))?;
            (text.get(n.start..n.end).unwrap_or_default().to_string(), path_at(&root, n.start))
        }
    };
    Ok(ReadOut { part: part.to_string(), path, content_type: pkg.content_type(part), revision: package::revision(bytes), xml })
}

fn no_part(pkg: &Package, part: &str) -> String {
    let near: Vec<&str> = pkg.names.iter().filter(|n| n.rsplit('/').next() == part.rsplit('/').next()).map(String::as_str).collect();
    format!(
        "the file has no part {part}{}; xml.read with no target lists the file's parts",
        if near.is_empty() { String::new() } else { format!(" (parts of that name: {})", near.join(", ")) }
    )
}

/// One write: a whole part (`path` none) or one element, replaced by `xml` (an element is deleted by "").
#[derive(Clone, Debug)]
pub struct Write {
    pub part: String,
    pub path: Option<String>,
    pub revision: Option<String>,
    pub xml: String,
}

/// Where a write landed in the written package, for [`kept`].
#[derive(Clone, Debug)]
pub enum Landed {
    Part(String),
    Element { part: String, path: String },
    Deleted { part: String, parent: String, uri: String, local: String, left: usize },
}

#[derive(Debug)]
pub struct Applied {
    pub package: Package,
    pub landed: Vec<Landed>,
    pub changed: Vec<String>,
    /// What the answer must say: parts no schema describes, so checked for form and refusals only.
    pub notes: Vec<String>,
}

pub struct Options<'a> {
    /// The deepest nesting the engine's own reader takes.
    pub max_depth: usize,
    /// The engine's own command for a refused kind, when it has one.
    pub instead: &'a dyn Fn(Kind) -> Option<String>,
}

/// Applies the writes to a copy of the package and checks them; every reason for refusal, or the result.
pub fn apply(pkg: &Package, writes: &[Write], o: &Options) -> Result<Applied, Vec<String>> {
    let s = schema::schema();
    let mut errs = vec![];
    if writes.is_empty() {
        return Err(vec!["give one or more targets to write: {part, path?, revision, xml}".into()]);
    }
    let mut by_part: Vec<(String, Vec<&Write>)> = vec![];
    for w in writes {
        let part = w.part.trim_start_matches('/').to_string();
        match by_part.iter_mut().find(|(p, _)| *p == part) {
            Some((_, v)) => v.push(w),
            None => by_part.push((part, vec![w])),
        }
    }
    let mut out = pkg.clone();
    let mut landed = vec![];
    let mut changed = vec![];
    let mut notes = vec![];
    for (part, ws) in &by_part {
        if part == "[Content_Types].xml" {
            errs.push("[Content_Types].xml: the engine keeps the content types itself; it is not written by XML".into());
            continue;
        }
        let Some(bytes) = pkg.data.get(part) else {
            errs.push(no_part(pkg, part));
            continue;
        };
        if !is_xml(pkg, part) {
            errs.push(format!("{part} is not XML; the XML commands write XML parts only"));
            continue;
        }
        let rev = package::revision(bytes);
        for w in ws {
            match &w.revision {
                None => errs.push(format!("{part}: give the `revision` xml.read returned for this part (it shows the part has not changed since)")),
                Some(r) if *r != rev => errs.push(format!(
                    "{part} has changed since it was read (revision {r}, now {rev}): read it again and write from what it holds now"
                )),
                _ => {}
            }
        }
        let text0 = package::decode(bytes);
        let whole: Vec<&&Write> = ws.iter().filter(|w| w.path.is_none()).collect();
        if !whole.is_empty() && ws.len() > 1 {
            errs.push(format!("{part}: one call writes the whole part or elements of it, not both"));
            continue;
        }
        let text1 = if let Some(w) = whole.first() {
            match dom::parse_written(&w.xml, &[], dom::Written::Part) {
                Ok(n) => {
                    if let Some(e) = too_deep(&n, o.max_depth) {
                        errs.push(format!("{part}: {e}"));
                        continue;
                    }
                    landed.push(Landed::Part(part.clone()));
                    w.xml.clone()
                }
                Err(e) => {
                    errs.push(format!("{part}: {e}"));
                    continue;
                }
            }
        } else {
            let root0 = match dom::parse(&text0, &[]) {
                Ok(r) => r,
                Err(e) => {
                    errs.push(format!("{part} as the engine saves it is not well-formed ({e}): a fault of the engine (platform_fault)"));
                    continue;
                }
            };
            struct Span<'w> {
                start: usize,
                end: usize,
                path: String,
                w: &'w Write,
                scope: Vec<(String, String)>,
                parent: String,
                /// The length of what replaces it.
                new_len: usize,
            }
            let mut spans: Vec<Span> = vec![];
            for w in ws {
                let Some(p) = &w.path else { continue };
                match dom::find(&root0, p, &prefixes()) {
                    Ok(chain) => {
                        let n = chain[chain.len() - 1];
                        let (scope, parent) = if chain.len() == 1 {
                            (vec![], String::new())
                        } else {
                            (dom::scope_of(&chain[..chain.len() - 1]), path_at(&root0, chain[chain.len() - 2].start).unwrap_or_default())
                        };
                        spans.push(Span { start: n.start, end: n.end, path: p.clone(), w, scope, parent, new_len: 0 });
                    }
                    Err(e) => errs.push(format!("{part}: {e}")),
                }
            }
            spans.sort_by_key(|x| x.start);
            for pair in spans.windows(2) {
                if pair[1].start < pair[0].end {
                    errs.push(format!("{part}: the targets {} and {} overlap (one holds the other): write the outer one", pair[0].path, pair[1].path));
                }
            }
            let mut text = text0.clone();
            for sp in spans.iter_mut().rev() {
                if sp.w.xml.trim().is_empty() {
                    if sp.parent.is_empty() {
                        errs.push(format!("{part}: {} is the part's root; a part is written whole, not deleted", sp.path));
                        continue;
                    }
                    let n = dom::find(&root0, &sp.path, &prefixes()).ok().and_then(|c| c.last().copied());
                    let (uri, local) = n.map(|n| (n.uri.clone(), n.local.clone())).unwrap_or_default();
                    let left = dom::find(&root0, &sp.parent, &prefixes())
                        .ok()
                        .and_then(|c| c.last().copied())
                        .map(|pn| pn.elems().filter(|c| c.uri == uri && c.local == local).count().saturating_sub(1))
                        .unwrap_or(0);
                    landed.push(Landed::Deleted { part: part.clone(), parent: sp.parent.clone(), uri, local, left });
                    text.replace_range(sp.start..sp.end, "");
                    sp.new_len = 0;
                    continue;
                }
                match dom::parse_written(&sp.w.xml, &sp.scope, dom::Written::Element) {
                    Ok(n) => {
                        if let Some(e) = too_deep(&n, o.max_depth.saturating_sub(sp.path.matches('/').count())) {
                            errs.push(format!("{part} {}: {e}", sp.path));
                            continue;
                        }
                        let new = sp.w.xml.trim();
                        text.replace_range(sp.start..sp.end, new);
                        sp.new_len = new.len();
                    }
                    Err(e) => errs.push(format!("{part} {}: {e}", sp.path)),
                }
            }
            // where each written element starts in the written part: its old start, moved by every earlier target's
            // change of length
            let mut shift: isize = 0;
            for sp in &spans {
                if !sp.w.xml.trim().is_empty() {
                    let at = (sp.start as isize + shift) as usize;
                    landed.push(Landed::Element { part: part.clone(), path: format!("@{at}") });
                }
                shift += sp.new_len as isize - (sp.end - sp.start) as isize;
            }
            text
        };
        out.set_text(part, &text1);
        changed.push(part.clone());
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    // where each element write landed, as a path in the written part
    for l in landed.iter_mut() {
        if let Landed::Element { part, path } = l
            && let Some(start) = path.strip_prefix('@').and_then(|x| x.parse::<usize>().ok())
            && let Some(t) = out.text(part)
            && let Ok(root) = dom::parse(&t, &[])
        {
            *path = path_at(&root, start).unwrap_or_default();
        }
    }
    // the checks of every written part
    let mut owners = vec![];
    for part in &changed {
        let Some(t1) = out.text(part) else { continue };
        let root1 = match dom::parse(&t1, &[]) {
            Ok(r) => r,
            Err(e) => {
                errs.push(format!("{part}: {e}"));
                continue;
            }
        };
        let root0 = pkg.text(part).and_then(|t| dom::parse(&t, &[]).ok());
        let path_of = |n: &dom::Node| path_at(&root1, n.start).unwrap_or_default();
        if part.ends_with(".rels") {
            errs.extend(rels_form(part, &root1));
            let before = root0.as_ref().map(|r| scan::rels_part(part, r)).unwrap_or_default();
            for r in added_refusals(&before, scan::rels_part(part, &root1)) {
                errs.push(refused(&r, o));
            }
            if let Some(owner) = Package::owner_of_rels(part) {
                owners.push(owner);
            }
            continue;
        }
        let ct = out.content_type(part).unwrap_or_default();
        match s.root_of(&ct) {
            Some(root_ty) => {
                let before = root0.as_ref().map(|r| validate::part(s, r, root_ty)).unwrap_or_default();
                let after = validate::part(s, &root1, root_ty);
                for i in added(&before, &after) {
                    errs.push(format!("{part} {}: {}", i.path, i.message));
                }
            }
            None => notes.push(format!(
                "{part}: no schema describes its content ({}); it was checked as well-formed XML, for references and for what may not be added, not against a schema",
                if ct.is_empty() { "no content type".to_string() } else { ct.clone() }
            )),
        }
        let before = root0
            .as_ref()
            .map(|r| {
                let po = |n: &dom::Node| path_at(r, n.start).unwrap_or_default();
                scan::part(pkg, part, r, &po)
            })
            .unwrap_or_default();
        for r in added_refusals(&before, scan::part(&out, part, &root1, &path_of)) {
            errs.push(refused(&r, o));
        }
        for r in protection(part, root0.as_ref(), &root1, &path_of) {
            errs.push(refused(&r, o));
        }
        let before_refs = root0
            .as_ref()
            .map(|r| {
                let po = |n: &dom::Node| path_at(r, n.start).unwrap_or_default();
                scan::references(pkg, part, r, &po)
            })
            .unwrap_or_default();
        let after_refs = scan::references(&out, part, &root1, &path_of);
        for (p, m) in after_refs {
            if !before_refs.iter().any(|(_, bm)| *bm == m) {
                errs.push(format!("{part} {p}: {m}"));
            }
        }
    }
    // a written relationships part: its owner's ids must still resolve, and what they now point at may not load
    // or run by itself
    for owner in owners {
        if changed.contains(&owner) || !out.has(&owner) {
            continue;
        }
        let Some(t) = out.text(&owner) else { continue };
        let Ok(root) = dom::parse(&t, &[]) else { continue };
        let po = |n: &dom::Node| path_at(&root, n.start).unwrap_or_default();
        let root0 = pkg.text(&owner).and_then(|t| dom::parse(&t, &[]).ok());
        let (before, before_scan): (Vec<String>, Vec<Refusal>) = root0
            .as_ref()
            .map(|r| {
                let po0 = |n: &dom::Node| path_at(r, n.start).unwrap_or_default();
                (scan::references(pkg, &owner, r, &po0).into_iter().map(|x| x.1).collect(), scan::part(pkg, &owner, r, &po0))
            })
            .unwrap_or_default();
        for (p, m) in scan::references(&out, &owner, &root, &po) {
            if !before.contains(&m) {
                errs.push(format!("{owner} {p}: {m}"));
            }
        }
        for r in added_refusals(&before_scan, scan::part(&out, &owner, &root, &po)) {
            errs.push(refused(&r, o));
        }
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    Ok(Applied { package: out, landed, changed, notes })
}

/// The refusals `after` has that `before` did not (by what each is, wherever it stands): what a part already held
/// is not the write's.
fn added_refusals(before: &[Refusal], after: Vec<Refusal>) -> Vec<Refusal> {
    let mut count: HashMap<(String, String), i64> = HashMap::new();
    for r in before {
        *count.entry((format!("{:?}", r.kind), r.key.clone())).or_insert(0) += 1;
    }
    after
        .into_iter()
        .filter(|r| {
            let c = count.entry((format!("{:?}", r.kind), r.key.clone())).or_insert(0);
            if *c > 0 {
                *c -= 1;
                false
            } else {
                true
            }
        })
        .collect()
}

const PROTECTIONS: &[(&str, &str)] = &[
    (package::X_NS, "sheetProtection"),
    (package::X_NS, "workbookProtection"),
    (package::X_NS, "protectedRanges"),
    (package::X_NS, "fileSharing"),
    (package::W_NS, "documentProtection"),
    (package::W_NS, "writeProtection"),
    (package::P_NS, "modifyVerifier"),
];

/// A protection in force (a protected sheet, a locked workbook, an enforced document protection, a password to
/// modify) stays exactly as it was — with the ranges it lets people edit: lifting or changing it is the engine's
/// command, with the password. Protection added where none was in force is the write's to add.
fn protection(part: &str, before: Option<&dom::Node>, after: &dom::Node, path_of: &dyn Fn(&dom::Node) -> String) -> Vec<Refusal> {
    fn collect<'a>(n: &'a dom::Node, out: &mut Vec<&'a dom::Node>) {
        if PROTECTIONS.iter().any(|(u, l)| n.uri == *u && n.local == *l) {
            out.push(n);
        }
        for c in n.elems() {
            collect(c, out);
        }
    }
    let on = |v: Option<&str>| matches!(v, Some("1" | "true" | "on"));
    let in_force = |n: &dom::Node| match n.local.as_str() {
        "sheetProtection" => on(n.attr("", "sheet")),
        "documentProtection" => on(n.attr(package::W_NS, "enforcement")),
        "protectedRanges" => false,
        _ => true,
    };
    let Some(before) = before else { return vec![] };
    let mut b = vec![];
    collect(before, &mut b);
    if !b.iter().any(|n| in_force(n)) {
        return vec![];
    }
    let mut a = vec![];
    collect(after, &mut a);
    let mut left: Vec<String> = a.iter().map(|n| scan::canon(n)).collect();
    let mut out = vec![];
    for n in &b {
        let c = scan::canon(n);
        match left.iter().position(|x| *x == c) {
            Some(i) => {
                left.remove(i);
            }
            None => out.push(Refusal {
                part: part.into(),
                path: String::new(),
                kind: Kind::Protection,
                what: format!("`{}`, a protection in force, removed or changed", n.qname()),
                key: c,
            }),
        }
    }
    for n in a.iter().filter(|n| left.contains(&scan::canon(n))) {
        out.push(Refusal {
            part: part.into(),
            path: path_of(n),
            kind: Kind::Protection,
            what: format!("`{}` added while a protection is in force", n.qname()),
            key: scan::canon(n),
        });
    }
    out
}

/// The issues of `after` that `before` did not have (by place and message, sibling numbers aside: a write that
/// inserts an element moves the numbers of the ones after it).
fn added(before: &[validate::Issue], after: &[validate::Issue]) -> Vec<validate::Issue> {
    let key = |i: &validate::Issue| (strip_indices(&i.path), i.message.clone());
    let mut count: HashMap<(String, String), i64> = HashMap::new();
    for i in before {
        *count.entry(key(i)).or_insert(0) += 1;
    }
    let mut out = vec![];
    for i in after {
        let c = count.entry(key(i)).or_insert(0);
        if *c > 0 {
            *c -= 1;
        } else {
            out.push(i.clone());
        }
    }
    out
}

fn strip_indices(p: &str) -> String {
    let mut out = String::with_capacity(p.len());
    let mut skip = false;
    for ch in p.chars() {
        match ch {
            '[' => skip = true,
            ']' => skip = false,
            c if !skip => out.push(c),
            _ => {}
        }
    }
    out
}

fn too_deep(n: &dom::Node, max: usize) -> Option<String> {
    fn depth(n: &dom::Node) -> usize {
        1 + n.elems().map(depth).max().unwrap_or(0)
    }
    let d = depth(n);
    (d > max).then(|| format!("the XML is nested {d} levels deep there; the engine reads at most {max} levels in a part"))
}

fn rels_form(part: &str, root: &dom::Node) -> Vec<String> {
    let mut out = vec![];
    if root.uri != package::REL_NS || root.local != "Relationships" {
        out.push(format!("{part}: a relationships part's root is <Relationships xmlns=\"{}\">", package::REL_NS));
        return out;
    }
    let mut ids = std::collections::HashSet::new();
    for (i, e) in root.elems().enumerate() {
        let at = format!("{part} /Relationships/Relationship[{}]", i + 1);
        if e.uri != package::REL_NS || e.local != "Relationship" {
            out.push(format!("{at}: only <Relationship> elements stand in a relationships part, not `{}`", e.qname()));
            continue;
        }
        for need in ["Id", "Type", "Target"] {
            if e.attr("", need).is_none_or(str::is_empty) {
                out.push(format!("{at}: a relationship needs {need}"));
            }
        }
        if let Some(m) = e.attr("", "TargetMode")
            && m != "Internal"
            && m != "External"
        {
            out.push(format!("{at}: TargetMode is Internal or External, not \"{m}\""));
        }
        if let Some(id) = e.attr("", "Id")
            && !ids.insert(id.to_string())
        {
            out.push(format!("{at}: the id {id} is used twice"));
        }
    }
    out
}

fn refused(r: &Refusal, o: &Options) -> String {
    let why = match r.kind {
        Kind::Object => "an embedded or linked object opens content Office runs or fetches",
        Kind::Control => "a control runs code",
        Kind::Code => "it runs code",
        Kind::LinkedMedia => "it loads from outside the file when the file opens",
        Kind::ExternalData => "it fetches from outside the file when the file opens or recalculates",
        Kind::ExternalTemplate => "it loads a template or page from outside when the file opens",
        Kind::AddIn => "an add-in loads with the file",
        Kind::Protection => "it would lift or change a protection without its password",
    };
    let instead = (o.instead)(r.kind).map(|i| format!("; {i}")).unwrap_or_default();
    let at = if r.path.is_empty() { String::new() } else { format!(" {}", r.path) };
    format!("{}{at}: {} — refused in an XML write: {why}{instead}", r.part, r.what)
}

/// What every save derives from the content, as Office does: no change of the file's content. A package's parts
/// are compared in this view.
struct View<'a> {
    pkg: &'a Package,
    /// The workbook's shared strings (each `si`), read once.
    sst: std::cell::OnceCell<Vec<dom::Node>>,
}

const SST_CT: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml";

impl<'a> View<'a> {
    fn new(pkg: &'a Package) -> View<'a> {
        View { pkg, sst: std::cell::OnceCell::new() }
    }

    fn sst(&self) -> &[dom::Node] {
        self.sst.get_or_init(|| {
            let Some(name) = self.pkg.names.iter().find(|n| self.pkg.content_type(n).as_deref() == Some(SST_CT)) else { return vec![] };
            let Some(root) = self.pkg.text(name).and_then(|t| dom::parse(&t, &[]).ok()) else { return vec![] };
            root.elems().filter(|e| e.local == "si").cloned().collect()
        })
    }

    /// The part as compared: the save time and the extended properties' statistics (word and paragraph counts
    /// follow a paragraph written or deleted); a sheet's used range (`dimension`), and its shared-string cells
    /// read as the text they show (a save numbers the shared strings afresh, and may store a cell's text inline
    /// or shared); the workbook's recalculate-on-open flag (set when a formula has no stored result).
    fn of(&self, part: &str) -> Option<dom::Node> {
        let mut r = dom::parse(&self.pkg.text(part)?, &[]).ok()?;
        const DC_TERMS: &str = "http://purl.org/dc/terms/";
        if part == "docProps/core.xml" {
            r.children.retain(|c| !matches!(c, dom::Child::Elem(e) if e.uri == DC_TERMS && e.local == "modified"));
        }
        if part == "docProps/app.xml" {
            const DERIVED: &[&str] = &[
                "TotalTime", "Pages", "Words", "Characters", "CharactersWithSpaces", "Lines", "Paragraphs", "Slides", "Notes", "HiddenSlides",
                "MMClips", "HeadingPairs", "TitlesOfParts",
            ];
            r.children.retain(|c| !matches!(c, dom::Child::Elem(e) if DERIVED.contains(&e.local.as_str())));
        }
        if r.uri == package::X_NS && r.local == "worksheet" {
            r.children.retain(|c| !matches!(c, dom::Child::Elem(e) if e.uri == package::X_NS && e.local == "dimension"));
            let sst = self.sst();
            fn cells(n: &mut dom::Node, sst: &[dom::Node]) {
                if n.uri == package::X_NS && n.local == "c" && n.attr("", "t") == Some("s") {
                    let i = n.elems().find(|e| e.local == "v").and_then(|v| v.text().trim().parse::<usize>().ok());
                    if let Some(si) = i.and_then(|i| sst.get(i)) {
                        n.children.retain(|c| !matches!(c, dom::Child::Elem(e) if e.local == "v"));
                        n.children.push(dom::Child::Elem(dom::Node {
                            uri: package::X_NS.into(),
                            prefix: String::new(),
                            local: "is".into(),
                            attrs: vec![],
                            decls: vec![],
                            children: si.children.clone(),
                            start: 0,
                            end: 0,
                        }));
                        if let Some(a) = n.attrs.iter_mut().find(|a| a.uri.is_empty() && a.local == "t") {
                            a.value = "inlineStr".into();
                        }
                    }
                    return;
                }
                for c in n.children.iter_mut() {
                    if let dom::Child::Elem(e) = c {
                        cells(e, sst);
                    }
                }
            }
            cells(&mut r, sst);
        }
        if r.uri == package::X_NS && r.local == "workbook" {
            for c in r.children.iter_mut() {
                if let dom::Child::Elem(e) = c
                    && e.local == "calcPr"
                {
                    e.attrs.retain(|a| a.local != "fullCalcOnLoad");
                }
            }
        }
        Some(r)
    }
}

/// After the engine read the written package and saved it again: does it keep everything that was written, and
/// leave the rest of each written part as it was? (The engine may add to a written element what it always writes;
/// anywhere else in the part, a difference is a change nobody asked for.)
pub fn kept(applied: &Applied, saved: &Package) -> Result<(), Vec<String>> {
    let mut errs = vec![];
    let (wv, sv) = (View::new(&applied.package), View::new(saved));
    let mut by_part: Vec<(&str, Vec<&Landed>)> = vec![];
    for l in &applied.landed {
        let part = match l {
            Landed::Part(p) | Landed::Element { part: p, .. } | Landed::Deleted { part: p, .. } => p.as_str(),
        };
        match by_part.iter_mut().find(|(p, _)| *p == part) {
            Some((_, v)) => v.push(l),
            None => by_part.push((part, vec![l])),
        }
    }
    for (part, ls) in by_part {
        if !saved.has(part) {
            errs.push(format!("{part}: the engine does not keep this part when it saves"));
            continue;
        }
        let (Some(wroot), Some(sroot)) = (wv.of(part), sv.of(part)) else {
            errs.push(format!("{part}: the engine saves it as XML that does not parse (platform_fault)"));
            continue;
        };
        if ls.iter().any(|l| matches!(l, Landed::Part(_))) {
            if let Err(e) = kept::contains(&sroot, &wroot, &format!("/{}", wroot.qname())) {
                errs.push(format!("{part} {e}"));
            }
            continue;
        }
        let written: Vec<&str> = ls.iter().filter_map(|l| if let Landed::Element { path, .. } = l { Some(path.as_str()) } else { None }).collect();
        if let Err(e) = same_but(&wroot, &sroot, &format!("/{}", step_of(&wroot, 1)), &written) {
            errs.push(format!("{part} {e}"));
        }
    }
    if errs.is_empty() { Ok(()) } else { Err(errs) }
}

/// The schema check of the engine's own save of each written part: what the engine writes back, inside or
/// around what was written, may not break the schema where the part was sound before. Each issue it adds.
pub fn resaved(before: &Package, applied: &Applied, saved: &Package) -> Vec<String> {
    let s = schema::schema();
    let mut out = vec![];
    for part in &applied.changed {
        if part.ends_with(".rels") {
            continue;
        }
        let Some(root_ty) = saved.content_type(part).and_then(|ct| s.root_of(&ct)) else { continue };
        let Some(after) = saved.text(part).and_then(|t| dom::parse(&t, &[]).ok()) else { continue };
        let b = before.text(part).and_then(|t| dom::parse(&t, &[]).ok()).map(|r| validate::part(s, &r, root_ty)).unwrap_or_default();
        for i in added(&b, &validate::part(s, &after, root_ty)) {
            out.push(format!("{part} {}: {}", i.path, i.message));
        }
    }
    out
}

fn step_of(n: &dom::Node, index: usize) -> String {
    let p = prefix_of(&n.uri);
    let name = if p.is_empty() { n.local.clone() } else { format!("{p}:{}", n.local) };
    if index > 1 { format!("{name}[{index}]") } else { name }
}

/// `saved` equals `written` (prefixes and attribute order aside), except at the written paths, where it must
/// hold all that was written.
fn same_but(written: &dom::Node, saved: &dom::Node, path: &str, at: &[&str]) -> Result<(), String> {
    if at.contains(&path) {
        return kept::contains(saved, written, path);
    }
    if written.uri != saved.uri || written.local != saved.local {
        return Err(format!("{path}: reading the result back, the engine writes `{}` here (the write did not touch it)", saved.qname()));
    }
    let attrs_same = written.attrs.len() == saved.attrs.len() && written.attrs.iter().all(|a| saved.attr(&a.uri, &a.local) == Some(a.value.as_str()));
    if !attrs_same || written.text().trim() != saved.text().trim() {
        return Err(format!("{path}: reading the result back, the engine changes this element too (the write did not touch it)"));
    }
    let wc: Vec<&dom::Node> = written.elems().collect();
    let sc: Vec<&dom::Node> = saved.elems().collect();
    if wc.len() != sc.len() {
        return Err(format!(
            "{path}: reading the result back, the engine saves {} child elements here where {} were written",
            sc.len(),
            wc.len()
        ));
    }
    let mut counts: HashMap<(&str, &str), usize> = HashMap::new();
    for (w, s) in wc.iter().zip(sc.iter()) {
        let k = counts.entry((w.uri.as_str(), w.local.as_str())).or_insert(0);
        *k += 1;
        same_but(w, s, &format!("{path}/{}", step_of(w, *k)), at)?;
    }
    Ok(())
}

/// The relationship ids a part names (r:id, r:embed … and VML's o:relid).
fn named_ids(root: &dom::Node) -> std::collections::HashSet<String> {
    const VML_O: &str = "urn:schemas-microsoft-com:office:office";
    let mut out = std::collections::HashSet::new();
    fn go(n: &dom::Node, out: &mut std::collections::HashSet<String>) {
        for a in &n.attrs {
            if a.uri == package::R_NS || (a.uri == VML_O && a.local == "relid") {
                out.insert(a.value.clone());
            }
        }
        for c in n.elems() {
            go(c, out);
        }
    }
    go(root, &mut out);
    out
}

/// The parts besides `except` (the written ones) that differ between the package before the write and the
/// engine's save after it, by their XML as [`View`] compares it, or that one has and the other not. What a write
/// takes with it is no difference: a part nothing points at any more (the picture of a deleted shape), the
/// relationships of a written part that it no longer names, and their content types.
pub fn differing(a: &Package, b: &Package, except: &[String]) -> Vec<String> {
    let (va, vb) = (View::new(a), View::new(b));
    let targeted: std::collections::HashSet<String> = b
        .names
        .iter()
        .filter(|n| n.ends_with(".rels"))
        .flat_map(|r| {
            let owner = Package::owner_of_rels(r).unwrap_or_default();
            b.rels(&owner).into_iter().filter(|x| !x.external).map(move |x| Package::resolve(&owner, &x.target))
        })
        .collect();
    let mut out = vec![];
    for n in a.names.iter().chain(b.names.iter().filter(|n| !a.data.contains_key(*n))) {
        if except.contains(n) {
            continue;
        }
        let sst = |p: &Package| p.content_type(n).as_deref() == Some(SST_CT);
        if sst(a) || sst(b) {
            // read through the cells that show its strings
            continue;
        }
        if n == "[Content_Types].xml" {
            if b.names.iter().any(|p| p != n && a.has(p) && a.content_type(p) != b.content_type(p)) {
                out.push(n.clone());
            }
            continue;
        }
        match (a.data.get(n), b.data.get(n)) {
            (Some(x), Some(y)) if x == y => {}
            (Some(_), Some(_)) => {
                let owner = Package::owner_of_rels(n);
                let same = match owner.as_ref().filter(|o| except.contains(o)) {
                    // the relationships of a written part: the same, but for those the written part no longer names
                    Some(o) => {
                        let named = b.text(o).and_then(|t| dom::parse(&t, &[]).ok()).map(|r| named_ids(&r)).unwrap_or_default();
                        let (ra, rb) = (a.rels(o), b.rels(o));
                        let same = |x: &package::Rel, y: &package::Rel| x.id == y.id && x.ty == y.ty && x.target == y.target && x.external == y.external;
                        rb.iter().all(|y| ra.iter().any(|x| same(x, y))) && ra.iter().all(|x| rb.iter().any(|y| same(x, y)) || !named.contains(&x.id))
                    }
                    None => match (va.of(n), vb.of(n)) {
                        (Some(p), Some(q)) => equal(&p, &q),
                        _ => false,
                    },
                };
                if !same {
                    out.push(n.clone());
                }
            }
            // gone with what the write removed: nothing points at it now (or it held the relationships of such a part)
            (Some(_), None) => {
                let orphan = match Package::owner_of_rels(n) {
                    Some(o) => !b.has(&o),
                    None => !targeted.contains(n),
                };
                if !orphan {
                    out.push(n.clone());
                }
            }
            _ => out.push(n.clone()),
        }
    }
    out
}

fn equal(a: &dom::Node, b: &dom::Node) -> bool {
    if a.uri != b.uri || a.local != b.local || a.attrs.len() != b.attrs.len() {
        return false;
    }
    if !a.attrs.iter().all(|x| b.attr(&x.uri, &x.local) == Some(x.value.as_str())) {
        return false;
    }
    let ta: String = a.text();
    let tb: String = b.text();
    if ta.trim() != tb.trim() {
        return false;
    }
    let ca: Vec<&dom::Node> = a.elems().collect();
    let cb: Vec<&dom::Node> = b.elems().collect();
    ca.len() == cb.len() && ca.iter().zip(cb.iter()).all(|(x, y)| equal(x, y))
}
