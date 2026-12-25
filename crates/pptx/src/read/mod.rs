//! PPTX import: package → [`Presentation`].

pub(crate) mod chart;
mod chartex;
pub(crate) mod dml;
mod shapes;
pub(crate) mod source;
mod theme;
mod timing;

pub(crate) use chart::{chart_from as chart_from_el, read_chart_xml};
pub(crate) use chartex::{chartex_from, read_chartex_xml};

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use deckcraft_geom::{Size, emu_to_pt};
use deckcraft_model::text::TextBody;
use deckcraft_model::{
    Background, Comment, CustomShow, EmbeddedFont, Geom, HeaderFooter, Layout, LayoutId, LayoutType, Master, MasterId, MediaId, MediaItem, PhType,
    Presentation, Properties, Section, ShowSettings, Slide, SlideId, defaults,
};

use crate::PptxError;
use crate::opc::{self, Package, Rels};
use crate::xml::{Doc, El, Node};

/// Import state shared by all parts.
pub struct Imp<'a> {
    pub pkg: &'a Package,
    pub media: Vec<MediaItem>,
    pub media_by_part: HashMap<String, MediaId>,
    pub next: u32,
    pub slide_by_part: HashMap<String, SlideId>,
    pub custom_show_names: HashMap<String, String>,
    /// GUIDs (upper case) of the table styles the file defines.
    pub table_style_ids: Vec<String>,
    /// Per legacy VML drawing part: shape id → preview picture part (see `shapes::vml_preview`).
    pub vml_previews: HashMap<String, HashMap<String, String>>,
    /// WHIQ: what the reader left out, with the reason (besides what the package reports).
    pub not_kept: Vec<String>,
}

impl Imp<'_> {
    pub fn alloc(&mut self) -> u32 {
        self.next = self.next.saturating_add(1);
        self.next
    }
    /// Media item for an internal part, read once.
    pub fn media_for(&mut self, part: &str) -> Option<MediaId> {
        let key = opc::norm(part);
        if let Some(m) = self.media_by_part.get(&key) {
            return Some(*m);
        }
        let name = opc::file_of(self.pkg.original_name(part).unwrap_or(part)).to_string();
        let content_type = self.pkg.content_type(part).filter(|c| !c.is_empty()).unwrap_or_else(|| crate::mime_for(&name).to_string());
        // WHIQ: large media goes to a spill file on disk, never dropped (a part that cannot be
        // read is reported by the package).
        let (data, spill) = match self.pkg.media(part, &content_type)? {
            opc::Payload::Mem(d) => (d, None),
            opc::Payload::Disk(s) => (Vec::new(), Some(Arc::new(s))),
        };
        let id = MediaId(self.alloc());
        self.media.push(MediaItem { id, name, content_type, data: Arc::new(data), link: None, spill });
        self.media_by_part.insert(key, id);
        Some(id)
    }
    /// Media item for an external link.
    pub fn media_link(&mut self, url: &str) -> MediaId {
        if let Some(m) = self.media.iter().find(|m| m.link.as_deref() == Some(url)) {
            return m.id;
        }
        let id = MediaId(self.alloc());
        let name = url.rsplit('/').next().unwrap_or(url).to_string();
        let content_type = crate::mime_for(&name).to_string();
        self.media.push(MediaItem { id, name, content_type, data: Arc::new(vec![]), link: Some(url.to_string()), spill: None });
        id
    }
}

/// One part being read: its name, relationships and root namespace declarations.
pub struct Part {
    pub name: String,
    pub rels: Rels,
    pub ns: Vec<(String, String)>,
    /// Prefixes bound below the root only (on a wrapper such as `mc:Choice`), each to one namespace.
    pub inner_ns: Vec<(String, String)>,
}

impl Part {
    pub fn new(pkg: &Package, name: &str, doc: &Doc) -> Self {
        let ns = doc.ns_decls();
        Part { name: name.to_string(), rels: pkg.rels(name), inner_ns: inner_decls(&doc.root, &ns), ns }
    }
    /// Serialize an element with the namespace declarations it needs from the part root.
    pub fn keep(&self, el: &El) -> String {
        keep_xml(el, &self.ns)
    }
    /// Like [`Part::keep`], also declaring prefixes that only an enclosing wrapper binds.
    pub fn keep_inner(&self, el: &El) -> String {
        let ns: Vec<(String, String)> = self.ns.iter().chain(&self.inner_ns).cloned().collect();
        keep_xml(el, &ns)
    }
}

/// Prefixes declared below the root but not on it, skipping any bound to different namespaces.
fn inner_decls(root: &El, ns: &[(String, String)]) -> Vec<(String, String)> {
    fn rec(e: &El, out: &mut Vec<(String, String)>, clash: &mut HashSet<String>, depth: usize) {
        if depth > crate::xml::MAX_DEPTH {
            return;
        }
        for (k, v) in e.attrs.iter().filter(|(k, _)| k.starts_with("xmlns:")) {
            match out.iter().find(|(o, _)| o == k).map(|(_, u)| u != v) {
                Some(true) => {
                    clash.insert(k.clone());
                }
                Some(false) => {}
                None => out.push((k.clone(), v.clone())),
            }
        }
        for c in e.elements() {
            rec(c, out, clash, depth + 1);
        }
    }
    let mut out = vec![];
    let mut clash = HashSet::new();
    for c in root.elements() {
        rec(c, &mut out, &mut clash, 1);
    }
    out.retain(|(k, _)| !clash.contains(k) && !ns.iter().any(|(r, _)| r == k));
    out
}

/// Serialize `el`, declaring every prefix it uses that the source root declared.
pub fn keep_xml(el: &El, ns: &[(String, String)]) -> String {
    let mut used = HashSet::new();
    fn rec(e: &El, used: &mut HashSet<String>, depth: usize) {
        if depth > crate::xml::MAX_DEPTH {
            return;
        }
        if let Some((p, _)) = e.name.split_once(':') {
            used.insert(p.to_string());
        }
        for (k, _) in &e.attrs {
            if let Some((p, _)) = k.split_once(':')
                && p != "xmlns"
                && p != "xml"
            {
                used.insert(p.to_string());
            }
        }
        for c in e.elements() {
            rec(c, used, depth + 1);
        }
    }
    rec(el, &mut used, 0);
    let mut el = el.clone();
    for (k, v) in ns {
        let p = k.strip_prefix("xmlns:").unwrap_or("");
        if !p.is_empty() && used.contains(p) && !el.attrs.iter().any(|(a, _)| a == k) {
            el.attrs.push((k.clone(), v.clone()));
        }
    }
    el.to_xml()
}

/// Namespace prefixes whose `mc:Choice` content we understand.
const SUPPORTED_MC: [&str; 10] = ["p14", "p15", "p159", "a14", "a16", "p1510", "a15", "c14", "p188", "cx1"];

/// Office 2016 charts sit in a `cx1` choice; take it only for a layout DeckCraft reads (the
/// fallback is a picture or "this chart isn't available" text). The part is checked later, when
/// the frame is read, so here only the namespace counts.
fn chartex_readable(ch: &El) -> bool {
    let mut found = vec![];
    ch.find_all("graphicData", &mut found);
    found.iter().any(|g| g.attr("uri").is_some_and(|u| u.ends_with("/chartex")))
}

/// A relationship to an embedded 3-D model (`.glb`).
pub(crate) fn is_model3d(rel: &opc::Rel) -> bool {
    !rel.external && (rel.kind == "model3d" || rel.target.to_ascii_lowercase().ends_with(".glb"))
}

fn choice_has_model3d(el: &El, rels: &Rels) -> bool {
    fn rec(el: &El, rels: &Rels, depth: usize) -> bool {
        if depth > crate::xml::MAX_DEPTH {
            // (the XML's own depth; it was 16)
            return false;
        }
        if el.is("contentPart")
            && let Some(id) = el.attr("r:id").filter(|s| !s.is_empty())
            && rels.get(id).is_some_and(is_model3d)
        {
            return true;
        }
        el.elements().any(|c| rec(c, rels, depth + 1))
    }
    rec(el, rels, 0)
}

/// Add-in tags named by `holder`'s `p:custDataLst`: the name/value pairs of each tags part.
pub fn tags(imp: &Imp, part: &Part, holder: &El) -> Vec<(String, String)> {
    let Some(list) = holder.child("custDataLst") else { return vec![] };
    let mut out = Vec::new();
    for t in list.children_named("tags") {
        // (item 76: every one the file holds — a count over what is already read; it was the first 100 lists, 10,000 tags)
        let Some(doc) = t.attr("r:id").and_then(|id| part.rels.get(id)).and_then(|r| imp.pkg.xml(&r.target)) else { continue };
        for tag in doc.root.children_named("tag") {
            if let Some(name) = tag.attr("name") {
                out.push((name.to_string(), tag.attr("val").unwrap_or("").to_string()));
            }
        }
    }
    out
}

/// Relationship types whose parts are kept verbatim, and whether they hang off the package root.
const KEPT_RELS: [(&str, bool); 3] = [
    ("http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXml", false),
    ("http://schemas.microsoft.com/office/2020/02/relationships/classificationlabels", true),
    ("http://schemas.openxmlformats.org/officeDocument/2006/relationships/custom-properties", true),
];

/// A part we may keep: outside `ppt/` and the properties the writer makes itself.
fn keepable(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    !n.is_empty()
        && !n.contains("..")
        && !n.starts_with("ppt/")
        && n != "docprops/core.xml"
        && n != "docprops/app.xml"
        && !n.starts_with("[content_types]")
}

/// Custom XML data, sensitivity labels and custom properties, with the parts they relate to
/// (`itemProps`) and their relationships parts, as written.
fn kept_parts(pkg: &Package, pres_path: &str) -> Vec<deckcraft_model::KeptPart> {
    use deckcraft_model::KeptPart;
    let mut out: Vec<KeptPart> = Vec::new();
    // (item 76: every such part — past 400 they were not kept, and a save lost them; the names seen are a set, so many parts cost no
    // quadratic search)
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let text = |name: &str| pkg.get(name).and_then(|b| std::str::from_utf8(b).ok()).map(str::to_string);
    for (holder, from_root) in [("", true), (pres_path, false)] {
        let Some(doc) = pkg.xml(&opc::rels_path(holder)) else { continue };
        let base = opc::dir_of(holder);
        for r in doc.root.children_named("Relationship") {
            let (Some(ty), Some(target)) = (r.attr("Type"), r.attr("Target")) else { continue };
            if r.attr("TargetMode").is_some_and(|m| m.eq_ignore_ascii_case("external"))
                || !KEPT_RELS.iter().any(|(t, root)| *t == ty && *root == from_root)
            {
                continue;
            }
            let name = opc::resolve(&base, target);
            if !keepable(&name) || !seen.insert(name.to_ascii_lowercase()) {
                continue;
            }
            let Some(xml) = text(&name) else { continue };
            out.push(KeptPart {
                content_type: pkg.content_type(&name).unwrap_or_default(),
                name: name.clone(),
                xml,
                rel_type: ty.to_string(),
                from_root,
                ..Default::default()
            });
            // The part's own relationships (customXml item → itemProps) and their targets.
            let rp = opc::rels_path(&name);
            if let Some(rels_xml) = text(&rp) {
                for sub in pkg.rels(&name).items.iter().filter(|s| !s.external && keepable(&s.target)) {
                    // (item 76 review: the names seen are the set above — the list search grew as a square)
                    if seen.insert(sub.target.to_ascii_lowercase())
                        && let Some(x) = text(&sub.target)
                    {
                        out.push(KeptPart {
                            content_type: pkg.content_type(&sub.target).unwrap_or_default(),
                            name: sub.target.clone(),
                            xml: x,
                            ..Default::default()
                        });
                    }
                }
                out.push(KeptPart { name: rp, xml: rels_xml, ..Default::default() });
            }
        }
    }
    out
}

/// WHIQ: relationship kinds (the type URI's last segment) the reader models from the presentation part.
const PRES_KNOWN_RELS: &[&str] = &[
    "slideMaster",
    "slide",
    "notesMaster",
    "handoutMaster",
    "theme",
    "presProps",
    "viewProps",
    "tableStyles",
    "commentAuthors",
    "authors",
    "font",
    "customXml",
    "tags",
    "custom-properties",
    "classificationlabels",
    // WHIQ (item 29.8.2): not "vbaProject": the macros are kept, and written in a macro-enabled package (.pptm…)
];

/// WHIQ: relationship kinds the reader models from a slide part (their targets are read into the
/// slide's shapes, notes, comments and timing).
const SLIDE_KNOWN_RELS: &[&str] = &[
    "slideLayout",
    "notesSlide",
    "image",
    "video",
    "audio",
    "media",
    "chart",
    "chartEx",
    "chartUserShapes",
    "diagramData",
    "diagramLayout",
    "diagramQuickStyle",
    "diagramColors",
    "diagramDrawing",
    "hyperlink",
    "comments",
    "oleObject",
    "package",
    "tags",
    // WHIQ: not "vmlDrawing": the legacy drawing (the preview pictures of old-style embedded
    // objects, found by `spid`) is kept with the slide, as it was.
    "slide",
    "model3d",
    "customXml",
    "themeOverride",
    // WHIQ (item 29.8.2): not "control" (ActiveX controls' parts are kept with the slide, and the controls with them)
    "slideUpdateInfo",
    "authors",
];

/// WHIQ: the parts `holder` links with relationships the reader doesn't model, with every part
/// they link in turn, kept verbatim so a save writes them back (unknown add-in data, printer
/// settings, revision info, extensions' parts). Bounded: 200 parts, 8 levels.
pub fn foreign_parts(pkg: &Package, holder: &str, known: &[&str]) -> Vec<deckcraft_model::KeptPart> {
    foreign_parts_by(pkg, holder, &|kind| !known.contains(&kind))
}

/// WHIQ: the legacy VML drawings a master or layout links (the preview pictures of its old-style
/// embedded objects, which find them by `spid`), with what they link, kept as they were.
pub fn legacy_drawings(pkg: &Package, holder: &str) -> Vec<deckcraft_model::KeptPart> {
    foreign_parts_by(pkg, holder, &|kind| kind == "vmlDrawing")
}

thread_local! {
    /// Bytes left for the foreign parts the holders of the presentation being read keep ([`KeepPool`]).
    static KEEP_LEFT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// The bytes the slides, layouts and masters of one read may copy as foreign parts: a quarter of the memory budget for the read (item
/// 76 review: each holder copies every part it reaches, so 2,000 slides linking one part that links 20,000 made 40 million copies —
/// the 200 parts and 8 levels a holder that bounded it were gone). Past it a part is not kept for the save, said.
pub(crate) struct KeepPool(Option<usize>);
impl KeepPool {
    pub(crate) fn start() -> Self {
        KeepPool(KEEP_LEFT.replace(Some(usize::try_from(deckcraft_model::spill::memory_budget() / 4).unwrap_or(usize::MAX))))
    }
}
impl Drop for KeepPool {
    fn drop(&mut self) {
        KEEP_LEFT.set(self.0);
    }
}

/// Take `n` bytes from the read's pool: `false` (said) when it has run out.
fn keep_bytes(n: usize) -> bool {
    match KEEP_LEFT.get() {
        Some(left) if n > left => {
            deckcraft_geom::limits::hit("pptx-foreign-parts", || {
                format!(
                    "parts the slides link and DeckCraft does not model, past a quarter of the memory budget ({} MB, --max-memory-mb) copied in all, were not kept for the save",
                    deckcraft_model::spill::memory_budget() >> 22
                )
            });
            false
        }
        Some(left) => {
            KEEP_LEFT.set(Some(left - n));
            true
        }
        None => true,
    }
}

/// [`foreign_parts`] for the relationship kinds `keep` takes.
fn foreign_parts_by(pkg: &Package, holder: &str, keep: &dyn Fn(&str) -> bool) -> Vec<deckcraft_model::KeptPart> {
    use deckcraft_model::KeptPart;
    let mut out: Vec<KeptPart> = Vec::new();
    // (item 76: every part the holder links — past 200 they were not kept; the names seen are a set)
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut rels_seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut kept = |name: &str, out: &mut Vec<KeptPart>| -> bool {
        let n = name.to_ascii_lowercase();
        if n.is_empty() || n.contains("..") || n.starts_with("[content_types]") || n == "_rels/.rels" {
            return false;
        }
        if !seen.insert(n) {
            return false;
        }
        let Some(bytes) = pkg.get(name) else { return false };
        if !keep_bytes(bytes.len()) {
            return false;
        }
        let content_type = pkg.content_type(name).unwrap_or_default();
        let (xml, bytes) = match std::str::from_utf8(bytes) {
            Ok(t) if !t.contains('\0') => (t.to_string(), vec![]),
            _ => (String::new(), bytes.to_vec()),
        };
        out.push(KeptPart { name: name.to_string(), content_type, xml, bytes, ..Default::default() });
        true
    };
    for r in pkg.rels(holder).items.iter().filter(|r| !r.external && keep(r.kind.as_str())) {
        if !kept(&r.target, &mut out) {
            continue;
        }
        if let Some(k) = out.last_mut() {
            k.rel_type = r.ty.clone();
            k.rel_id = r.id.clone();
        }
        // What the kept part links in turn, and its relationships part.
        let mut stack = vec![(r.target.clone(), 0usize)];
        while let Some((part, depth)) = stack.pop() {
            let rp = opc::rels_path(&part);
            // (item 76: every part linked in turn — `kept` stores each once, so a loop ends; past 8 links they were not kept, and a save lost them)
            if pkg.get(&rp).is_none() {
                continue;
            }
            for sub in pkg.rels(&part).items.iter().filter(|s| !s.external) {
                if kept(&sub.target, &mut out) {
                    stack.push((sub.target.clone(), depth + 1));
                }
            }
            if let Some(b) = pkg.get(&rp)
                && rels_seen.insert(rp.to_ascii_lowercase())
                && keep_bytes(b.len())
            {
                out.push(KeptPart { name: rp.clone(), xml: String::from_utf8_lossy(b).into_owned(), ..Default::default() });
            }
        }
    }
    out
}

/// Replace every `mc:AlternateContent` by the children of the branch we can read best.
/// A 3-D model choice is left in place (even when its `Requires` prefix is not one we otherwise
/// understand) so the shape reader can keep the model and its fallback picture. Ink content parts
/// still fall through to the fallback picture.
pub fn resolve_mc(el: &mut El, depth: usize) {
    resolve_mc_rels(el, depth, None);
}

fn resolve_mc_rels(el: &mut El, depth: usize, rels: Option<&Rels>) {
    if depth > crate::xml::MAX_DEPTH {
        return;
    }
    if el.children.iter().any(|c| matches!(c, Node::El(e) if e.is("AlternateContent"))) {
        let mut out = Vec::with_capacity(el.children.len());
        for c in std::mem::take(&mut el.children) {
            match c {
                Node::El(ac) if ac.is("AlternateContent") => {
                    if rels.is_some_and(|rels| ac.children_named("Choice").any(|ch| choice_has_model3d(ch, rels))) {
                        out.push(Node::El(ac));
                        continue;
                    }
                    let choice = ac.children_named("Choice").find(|ch| {
                        let req_ok = ch.attr("Requires").unwrap_or("").split_whitespace().all(|r| SUPPORTED_MC.contains(&r));
                        // Ink content parts are not modelled; prefer their fallback picture.
                        let modelled = !ch.elements().any(|e| e.is("contentPart"))
                            && (!ch.attr("Requires").unwrap_or("").contains("cx1") || chartex_readable(ch));
                        req_ok && modelled
                    });
                    let branch = choice.or_else(|| ac.child("Fallback"));
                    // WHIQ (item 29.8.2): PowerPoint for Mac's PDF of a picture (a choice that requires `ma`), kept on the fallback's
                    // picture fill as a marker the picture reader takes
                    let mac_pdf = if choice.is_none() {
                        ac.children_named("Choice")
                            .find(|ch| ch.attr("Requires").unwrap_or("").split_whitespace().any(|r| r == "ma"))
                            .and_then(|ch| ch.find("blip"))
                            .and_then(|b| b.attr("r:embed"))
                            .map(str::to_string)
                    } else {
                        None
                    };
                    if let Some(b) = branch {
                        for n in &b.children {
                            if let Node::El(e) = n {
                                let mut e = e.clone();
                                if let Some(rid) = &mac_pdf
                                    && e.is("blipFill")
                                {
                                    e.children.push(Node::El(El {
                                        name: "whiqMacPdf".into(),
                                        attrs: vec![("r:embed".into(), rid.clone())],
                                        children: vec![],
                                    }));
                                }
                                // Carry namespace declarations from the branch onto its content.
                                for (k, v) in b.attrs.iter().chain(ac.attrs.iter()) {
                                    if k.starts_with("xmlns") && !e.attrs.iter().any(|(a, _)| a == k) {
                                        e.attrs.push((k.clone(), v.clone()));
                                    }
                                }
                                out.push(Node::El(e));
                            }
                        }
                    }
                }
                other => out.push(other),
            }
        }
        el.children = out;
    }
    for c in el.elements_mut() {
        resolve_mc_rels(c, depth + 1, rels);
    }
}

fn load(pkg: &Package, name: &str) -> Option<Doc> {
    let mut d = pkg.xml(name)?;
    let rels = pkg.rels(name);
    resolve_mc_rels(&mut d.root, 0, Some(&rels));
    Some(d)
}

fn max_cnvpr(el: &El, m: &mut u32) {
    let mut v = vec![];
    el.find_all("cNvPr", &mut v);
    for c in v {
        if let Some(id) = c.u32("id")
            && id < shapes::MAX_KEPT_ID
        {
            *m = (*m).max(id);
        }
    }
}

/// The theme of a `.thmx` theme file (its `officeDocument` is a theme part), or of the first
/// master of a `.pptx` / `.potx`, with the media its format scheme uses (ids from 1).
pub fn import_theme(bytes: &[u8]) -> Result<(deckcraft_model::theme::Theme, Vec<MediaItem>), PptxError> {
    let pkg = Package::open(bytes)?;
    let target = pkg.rels("").first_of("officeDocument").map(|r| r.target.clone());
    let theme_path = match &target {
        Some(t) if pkg.xml(t).is_some_and(|d| d.root.is("theme")) => t.clone(),
        _ => {
            // A presentation: its first master's theme.
            let pres = target.unwrap_or_else(|| "ppt/presentation.xml".into());
            let pres_doc = load(&pkg, &pres).ok_or_else(|| PptxError::NotPptx("neither a theme nor a presentation".into()))?;
            let pres_part = Part::new(&pkg, &pres, &pres_doc);
            let master = pres_doc
                .root
                .child("sldMasterIdLst")
                .and_then(|l| l.children_named("sldMasterId").next())
                .and_then(|m| pres_part.rels.target(m.attr("r:id").unwrap_or("")).map(String::from))
                .or_else(|| pres_part.rels.all_of("slideMaster").next().map(|r| r.target.clone()))
                .ok_or_else(|| PptxError::NotPptx("the presentation has no slide master".into()))?;
            pkg.rels(&master).first_of("theme").map(|r| r.target.clone()).ok_or_else(|| PptxError::NotPptx("the slide master has no theme".into()))?
        }
    };
    let doc = load(&pkg, &theme_path).ok_or_else(|| PptxError::NotPptx(format!("missing or unreadable {theme_path}")))?;
    if !doc.root.is("theme") {
        return Err(PptxError::NotPptx(format!("{theme_path} is not a theme part")));
    }
    let mut imp = Imp {
        pkg: &pkg,
        media: vec![],
        media_by_part: HashMap::new(),
        next: 0,
        slide_by_part: HashMap::new(),
        custom_show_names: HashMap::new(),
        table_style_ids: Vec::new(),
        vml_previews: HashMap::new(),
        not_kept: Vec::new(),
    };
    let part = Part::new(&pkg, &theme_path, &doc);
    let theme = theme::read_theme(&mut imp, &part, &doc.root);
    Ok((theme, imp.media))
}

pub fn import(bytes: &[u8]) -> Result<Presentation, PptxError> {
    import_with(bytes, &mut |_, _| true)
}

/// WHIQ: [`import`], telling `on_slide(done, total)` before each slide is read; reading stops
/// (an error) when it answers `false` (the host cancelled).
pub fn import_with(bytes: &[u8], on_slide: &mut dyn FnMut(usize, usize) -> bool) -> Result<Presentation, PptxError> {
    let pkg = Package::open(bytes)?;
    import_package(&pkg, on_slide).map(|(p, _)| p)
}

/// WHIQ: what an import could not keep.
#[derive(Clone, Debug, Default)]
pub struct ImportReport {
    /// Parts (or pieces of them) left out, one message each with the reason: the file then opens
    /// as a repaired copy, so a save never overwrites the original without them.
    pub not_kept: Vec<String>,
    /// Parts the reader never used: `(part, bytes, referenced)`. An unreferenced part (no
    /// relationship points at it) is dropped on save, as PowerPoint drops it; a referenced one is
    /// a part DeckCraft does not model.
    pub unused: Vec<(String, u64, bool)>,
}

/// WHIQ: read a package from `r` (the file on disk: it is never read whole into memory; large
/// media goes to spill files), with what it could not keep.
pub fn import_reader(r: Box<dyn opc::ReadSeek>, on_slide: &mut dyn FnMut(usize, usize) -> bool) -> Result<(Presentation, ImportReport), PptxError> {
    let pkg = Package::open_reader(r)?;
    let (p, mut not_kept) = import_package(&pkg, on_slide)?;
    let unused = pkg.unused_parts();
    for m in pkg.not_kept() {
        if !not_kept.contains(&m) {
            not_kept.push(m);
        }
    }
    Ok((p, ImportReport { not_kept, unused }))
}

fn import_package(pkg: &Package, on_slide: &mut dyn FnMut(usize, usize) -> bool) -> Result<(Presentation, Vec<String>), PptxError> {
    // (item 76 review: one pool of chart data slots, and one of foreign part bytes, for the whole read)
    let _pool = chart::ReadPool::start();
    let _keep = KeepPool::start();
    let root_rels = pkg.rels("");
    let pres_path = root_rels.first_of("officeDocument").map(|r| r.target.clone()).unwrap_or_else(|| "ppt/presentation.xml".into());
    let pres_doc = load(pkg, &pres_path).ok_or_else(|| PptxError::NotPptx(format!("missing or unreadable {pres_path}")))?;
    let pres_el = &pres_doc.root;
    if !pres_el.is("presentation") {
        return Err(PptxError::NotPptx(format!("{pres_path} is not a presentation part")));
    }
    let pres_part = Part::new(pkg, &pres_path, &pres_doc);
    // WHIQ: what a save needs to keep what an edit does not touch.
    let mut src = source::SourceBuilder::new(pkg, &pres_path);

    // Masters, layouts and slides to read.
    let master_paths: Vec<String> = pres_el
        .child("sldMasterIdLst")
        .map(|l| l.children_named("sldMasterId").filter_map(|m| pres_part.rels.target(m.attr("r:id").unwrap_or(""))).map(String::from).collect())
        .unwrap_or_default();
    let master_paths: Vec<String> =
        if master_paths.is_empty() { pres_part.rels.all_of("slideMaster").map(|r| r.target.clone()).collect() } else { master_paths };
    let slide_entries: Vec<(u32, String)> = pres_el
        .child("sldIdLst")
        .map(|l| {
            l.children_named("sldId")
                .filter_map(|s| Some((s.u32("id").unwrap_or(0), pres_part.rels.target(s.attr("r:id").unwrap_or(""))?.to_string())))
                .collect()
        })
        .unwrap_or_default();

    let mut docs: HashMap<String, Doc> = HashMap::new();
    let mut max_id = 0u32;
    let mut all_parts: Vec<String> = master_paths.clone();
    for m in &master_paths {
        all_parts.extend(pkg.rels(m).all_of("slideLayout").map(|r| r.target.clone()));
    }
    all_parts.extend(slide_entries.iter().map(|(_, p)| p.clone()));
    for p in &all_parts {
        let key = opc::norm(p);
        if docs.contains_key(&key) {
            continue;
        }
        if let Some(d) = load(pkg, p) {
            max_cnvpr(&d.root, &mut max_id);
            docs.insert(key, d);
        }
    }

    let mut imp = Imp {
        pkg,
        media: vec![],
        media_by_part: HashMap::new(),
        next: max_id.max(1),
        slide_by_part: HashMap::new(),
        custom_show_names: HashMap::new(),
        table_style_ids: Vec::new(),
        vml_previews: HashMap::new(),
        not_kept: Vec::new(),
    };
    // Slide ids first so hyperlinks anywhere can point at slides.
    let mut slide_ids: Vec<(u32, String, SlideId)> = vec![];
    for (file_id, path) in &slide_entries {
        if !docs.contains_key(&opc::norm(path)) {
            log::warn!("pptx: slide {path} is missing or unreadable; skipped");
            continue;
        }
        let id = SlideId(imp.alloc());
        imp.slide_by_part.insert(opc::norm(path), id);
        slide_ids.push((*file_id, path.clone(), id));
    }
    if let Some(l) = pres_el.child("custShowLst") {
        for cs in l.children_named("custShow") {
            if let (Some(id), Some(name)) = (cs.attr("id"), cs.attr("name")) {
                imp.custom_show_names.insert(id.to_string(), name.to_string());
            }
        }
    }

    let mut p = defaults::blank_presentation(defaults::WIDE, Default::default(), false);
    p.masters.clear();
    p.media.clear();
    p.default_text_style = Default::default();

    if let Some(sz) = pres_el.child("sldSz") {
        let w = sz.i64("cx").map(emu_to_pt).unwrap_or(960.0);
        let h = sz.i64("cy").map(emu_to_pt).unwrap_or(540.0);
        p.slide_size = Size::new(sane_len(w, 960.0), sane_len(h, 540.0));
    }
    if let Some(sz) = pres_el.child("notesSz") {
        let w = sz.i64("cx").map(emu_to_pt).unwrap_or(540.0);
        let h = sz.i64("cy").map(emu_to_pt).unwrap_or(720.0);
        p.notes_size = Size::new(sane_len(w, 540.0), sane_len(h, 720.0));
    }
    p.first_slide_number = pres_el.u32("firstSlideNum").unwrap_or(1).min(9999);
    if let Some(dts) = pres_el.child("defaultTextStyle") {
        p.default_text_style = dml::list_style(&mut imp, &pres_part, dts);
    }
    if let Some(r) = pres_part.rels.first_of("tableStyles")
        && let Some(d) = load(pkg, &r.target)
    {
        let part = Part::new(pkg, &r.target, &d);
        p.table_styles = table_styles(&mut imp, &part, &d.root);
        imp.table_style_ids = p.table_styles.iter().map(|s| s.id.clone()).collect();
    }

    // Masters and layouts.
    let mut layout_by_part: HashMap<String, LayoutId> = HashMap::new();
    for mp in &master_paths {
        let Some(doc) = docs.get(&opc::norm(mp)) else {
            log::warn!("pptx: master {mp} missing; skipped");
            continue;
        };
        let master = read_master(&mut imp, mp, doc, &docs, &mut layout_by_part);
        src.master(pkg, master.id, mp);
        p.masters.push(Arc::new(master));
    }
    if p.masters.is_empty() {
        log::warn!("pptx: no readable slide master; using a default one");
        let (m, _) = defaults::build_master(p.slide_size, Default::default(), imp.next);
        imp.next = imp.next.saturating_add(200);
        p.masters.push(Arc::new(m));
    }
    for m in &master_paths {
        for r in pkg.rels(m).all_of("slideLayout") {
            if let Some(id) = layout_by_part.get(&opc::norm(&r.target)) {
                src.layout(pkg, *id, &r.target);
            }
        }
    }
    let fallback_layout = p.masters.first().and_then(|m| m.layouts.first()).map(|l| l.id).unwrap_or_default();

    // Slides.
    let mut file_slide_ids: HashMap<u32, SlideId> = HashMap::new();
    let n_slides = slide_ids.len();
    for (k, (file_id, path, id)) in slide_ids.iter().enumerate() {
        if !on_slide(k, n_slides) {
            return Err(PptxError::Unsupported("reading was cancelled".into()));
        }
        let Some(doc) = docs.get(&opc::norm(path)) else { continue };
        let part = Part::new(pkg, path, doc);
        let layout = part.rels.first_of("slideLayout").and_then(|r| layout_by_part.get(&opc::norm(&r.target)).copied()).unwrap_or(fallback_layout);
        let mut slide = read_slide(&mut imp, &part, doc, *id, layout);
        src.slide(pkg, *id, path, part.rels.first_of("notesSlide").map(|n| n.target.as_str()));
        // Notes.
        if let Some(n) = part.rels.first_of("notesSlide")
            && let Some(nd) = load(pkg, &n.target)
        {
            let np = Part::new(pkg, &n.target, &nd);
            slide.notes = read_notes(&mut imp, &np, &nd.root);
        }
        // Comments. A modern part and the legacy part can describe the same threads (PowerPoint
        // writes both): the modern one wins, its flattened legacy copy is skipped.
        let mut parts: Vec<(Doc, bool)> = vec![];
        for c in part.rels.all_of("comments") {
            if let Some(cd) = pkg.xml(&c.target) {
                // The content type names the modern part; a package that types it only through a
                // Default entry instead of an Override is still modern when its root is p188.
                let modern = pkg.content_type(&c.target).as_deref() == Some(crate::write::CT_COMMENTS_MODERN) || cd.root.prefix() == "p188";
                parts.push((cd, modern));
            }
        }
        let has_modern = parts.iter().any(|(_, m)| *m);
        for (cd, modern) in parts {
            if has_modern && !modern {
                continue;
            }
            slide.comments.extend(read_comments(pkg, &pres_part, &cd.root, modern));
        }
        file_slide_ids.insert(*file_id, *id);
        p.slides.push(Arc::new(slide));
    }

    // Sections.
    if let Some(ext) = pres_el.child("extLst") {
        // WHIQ (item 72): the default resolution for pictures (`p14:defaultImageDpi`); the extension itself is kept below.
        p.default_image_dpi = ext.find("defaultImageDpi").and_then(|e| e.u32("val")).filter(|v| *v > 0);
        if let Some(sl) = ext.find("sectionLst") {
            for s in sl.children_named("section") {
                // (item 76: every one the file holds — a count over what is already read; it was the first 10,000)
                let slides = s
                    .child("sldIdLst")
                    .map(|l| l.children_named("sldId").filter_map(|x| x.u32("id").and_then(|i| file_slide_ids.get(&i).copied())).collect())
                    .unwrap_or_default();
                p.sections.push(Section { name: s.attr("name").unwrap_or("").to_string(), slides });
            }
        }
        // WHIQ: an extension pointing only at parts kept verbatim is kept too (their ids are kept).
        let kept_ids: Vec<String> = foreign_parts(pkg, &pres_path, PRES_KNOWN_RELS).into_iter().map(|k| k.rel_id).filter(|i| !i.is_empty()).collect();
        let kept: String = ext
            .children_named("ext")
            .filter(|e| e.attr("uri") != Some(crate::SECTION_EXT_URI) && rel_refs(e).iter().all(|id| kept_ids.contains(id)))
            .map(|e| pres_part.keep(e))
            .collect();
        if !kept.is_empty() {
            p.raw_ext = Some(kept);
        }
    }
    p.tags = tags(&imp, &pres_part, pres_el);
    // Custom shows.
    if let Some(l) = pres_el.child("custShowLst") {
        for cs in l.children_named("custShow") {
            let slides = cs
                .child("sldLst")
                .map(|l| {
                    l.children_named("sld")
                        .filter_map(|s| pres_part.rels.target(s.attr("r:id").unwrap_or("")))
                        .filter_map(|t| imp.slide_by_part.get(&opc::norm(t)).copied())
                        .collect()
                })
                .unwrap_or_default();
            p.custom_shows.push(CustomShow { name: cs.attr("name").unwrap_or("").to_string(), slides });
        }
    }
    // Drawing guides (eighths of a point).
    if let Some(r) = pres_part.rels.first_of("viewProps")
        && let Some(d) = pkg.xml(&r.target)
        && let Some(lst) = d.root.find("slideViewPr").and_then(|v| v.find("guideLst"))
    {
        p.guides = lst
            .children_named("guide")
            .filter_map(|g| {
                let pos = g.attr("pos").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0) / 8.0;
                pos.is_finite().then_some(deckcraft_model::DrawGuide { vertical: g.attr("orient") != Some("horz"), pos })
            })
            .collect(); // (item 76: every guide — it was the first 1,000)
    }
    // Show settings.
    if let Some(r) = pres_part.rels.first_of("presProps")
        && let Some(d) = pkg.xml(&r.target)
        && let Some(sp) = d.root.child("showPr")
    {
        p.show = read_show(sp, &imp.custom_show_names);
    }
    // Notes master.
    if let Some(r) = pres_part.rels.first_of("notesMaster")
        && let Some(d) = load(pkg, &r.target)
    {
        let part = Part::new(pkg, &r.target, &d);
        let mut ctx = shapes::IdCtx::default();
        let mut m = Master { id: MasterId(imp.alloc()), name: "Notes Master".into(), ..Default::default() };
        if let Some(t) = part.rels.first_of("theme")
            && let Some(td) = pkg.xml(&t.target)
        {
            let tp = Part::new(pkg, &t.target, &td);
            m.theme = theme::read_theme(&mut imp, &tp, &td.root);
        }
        if let Some(csld) = d.root.child("cSld") {
            m.background = background(&mut imp, &part, csld);
            if let Some(tree) = csld.child("spTree") {
                m.shapes = shapes::sp_tree(&mut imp, &part, &mut ctx, tree, 0);
            }
        }
        if let Some(cm) = d.root.child("clrMap") {
            m.color_map = color_map(cm);
        }
        // Notes text styles are the body's list style; slide masters use title/body/other instead.
        if let Some(ns) = d.root.child("notesStyle") {
            m.body_style = dml::list_style(&mut imp, &part, ns);
        }
        p.notes_master = Some(Arc::new(m));
        src.names.notes_master = Some(src.other_master(pkg, &r.target));
    }
    // Handout master (header, footer, date and slide number for printed handouts).
    if let Some(r) = pres_part.rels.first_of("handoutMaster")
        && let Some(d) = load(pkg, &r.target)
    {
        let part = Part::new(pkg, &r.target, &d);
        let mut ctx = shapes::IdCtx::default();
        let mut m = Master { id: MasterId(imp.alloc()), name: "Handout Master".into(), ..Default::default() };
        if let Some(t) = part.rels.first_of("theme")
            && let Some(td) = pkg.xml(&t.target)
        {
            let tp = Part::new(pkg, &t.target, &td);
            m.theme = theme::read_theme(&mut imp, &tp, &td.root);
        } else if let Some(first) = p.masters.first() {
            m.theme = first.theme.clone();
        }
        if let Some(csld) = d.root.child("cSld") {
            if let Some(n) = csld.attr("name").filter(|s| !s.is_empty()) {
                m.name = n.to_string();
            }
            m.background = background(&mut imp, &part, csld);
            if let Some(tree) = csld.child("spTree") {
                m.shapes = shapes::sp_tree(&mut imp, &part, &mut ctx, tree, 0);
            }
        }
        if let Some(cm) = d.root.child("clrMap") {
            m.color_map = color_map(cm);
        }
        p.handout_master = Some(Arc::new(m));
        src.names.handout_master = Some(src.other_master(pkg, &r.target));
    }
    // Document properties.
    if let Some(r) = root_rels.first_of("core-properties")
        && let Some(d) = pkg.xml(&r.target)
    {
        read_core(&d.root, &mut p.props);
    }
    if let Some(r) = root_rels.first_of("extended-properties")
        && let Some(d) = pkg.xml(&r.target)
    {
        p.props.company = d.root.child("Company").map(|c| c.text()).unwrap_or_default();
    }

    p.kept_parts = kept_parts(pkg, &pres_path);
    // WHIQ: unmodelled parts linked from the presentation part come along too.
    let mut have: std::collections::HashSet<String> = p.kept_parts.iter().map(|e| e.name.to_ascii_lowercase()).collect();
    for k in foreign_parts(pkg, &pres_path, PRES_KNOWN_RELS) {
        if have.insert(k.name.to_ascii_lowercase()) {
            p.kept_parts.push(k);
        }
    }

    inherit_placeholder_geometry(&mut p);
    default_text_anchor(&mut p);
    p.header_footer = header_footer(&p);
    p.embedded_fonts = read_embedded_fonts(&mut imp, &pres_part, pres_el);
    p.media = std::mem::take(&mut imp.media);
    // WHIQ: the part each media item came from, so a save names it so again.
    src.names.media = imp.media_by_part.iter().map(|(k, id)| (*id, pkg.original_name(k).unwrap_or(k).trim_start_matches('/').to_string())).collect();
    p.next_id = imp.next;
    p.fix_next_id();
    src.finish(pkg, &pres_path, &mut p);
    Ok((p, std::mem::take(&mut imp.not_kept)))
}

/// `p:embeddedFontLst`: each typeface and the font parts its four face slots point at.
fn read_embedded_fonts(imp: &mut Imp, pres: &Part, root: &El) -> Vec<EmbeddedFont> {
    let Some(list) = root.child("embeddedFontLst") else { return Vec::new() };
    let mut out = Vec::new();
    // (item 76: every embedded typeface, its whole name, and a font part of any size the package holds — they were 64 typefaces, 255
    // characters and 32 MB a part; the package's own part bound is what holds a part)
    for e in list.children_named("embeddedFont") {
        let Some(font) = e.child("font") else { continue };
        let Some(typeface) = font.attr("typeface").map(str::trim).filter(|t| !t.is_empty()) else { continue };
        let typeface: String = typeface.to_string();
        let slot = |imp: &mut Imp, name: &str| -> Option<MediaId> {
            let id = e.child(name)?.attr("r:id")?;
            let part = pres.rels.target(id)?;
            let size = imp.pkg.size_of(part)?;
            if size == 0 {
                // WHIQ: reported, not skipped in silence (the text falls back to another face).
                imp.not_kept.push(format!("embedded font {part} ({size} bytes) is not a font DeckCraft keeps"));
                return None;
            }
            imp.media_for(part)
        };
        let regular = slot(imp, "regular");
        let bold = slot(imp, "bold");
        let italic = slot(imp, "italic");
        let bold_italic = slot(imp, "boldItalic");
        if regular.is_none() && bold.is_none() && italic.is_none() && bold_italic.is_none() {
            continue;
        }
        out.push(EmbeddedFont {
            typeface,
            panose: panose_attr(font),
            pitch_family: byte_attr(font, "pitchFamily"),
            charset: byte_attr(font, "charset"),
            regular,
            bold,
            italic,
            bold_italic,
        });
    }
    out
}

fn byte_attr(el: &El, name: &str) -> Option<u8> {
    u8::try_from(el.u32(name)?).ok()
}

/// `panose` is 20 hex digits (ST_Panose). Anything else is dropped.
fn panose_attr(el: &El) -> Option<String> {
    let v = el.attr("panose")?.trim();
    (v.len() == 20 && v.chars().all(|c| c.is_ascii_hexdigit())).then(|| v.to_string())
}

fn sane_len(v: f64, dflt: f64) -> f64 {
    if v.is_finite() && (1.0..=20_000.0).contains(&v) { v } else { dflt }
}

/// Does the element (or a descendant) reference a relationship?
pub fn has_rel_refs(el: &El) -> bool {
    !rel_refs(el).is_empty()
}

/// Is this attribute a relationship id (`r:id`, `r:embed`, `r:dm`…)?
pub fn is_rel_attr(k: &str, v: &str) -> bool {
    !k.starts_with("xmlns")
        && k.contains(':')
        && matches!(k.rsplit(':').next(), Some("id" | "embed" | "link" | "dm" | "lo" | "qs" | "cs" | "pict" | "href"))
        && !v.is_empty()
}

/// Every relationship id `el` and its descendants use, sorted and without repeats.
pub fn rel_refs(el: &El) -> Vec<String> {
    fn rec(e: &El, out: &mut Vec<String>, depth: usize) {
        if depth > crate::xml::MAX_DEPTH {
            return;
        }
        out.extend(e.attrs.iter().filter(|(k, v)| is_rel_attr(k, v)).map(|(_, v)| v.clone()));
        for c in e.elements() {
            rec(c, out, depth + 1);
        }
    }
    let mut out = vec![];
    rec(el, &mut out, 0);
    out.sort();
    out.dedup();
    out
}

pub fn color_map(cm: &El) -> Vec<(String, String)> {
    cm.attrs.iter().filter(|(k, _)| !k.starts_with("xmlns")).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// The anchor the theme's shape defaults (`a:objectDefaults/a:spDef/a:bodyPr`) give new shapes
/// text, if any.
fn theme_shape_anchor(t: &deckcraft_model::Theme) -> Option<deckcraft_model::text::Anchor> {
    let raw = t.raw_extra.as_deref()?;
    let sp = &raw[raw.find("spDef")?..];
    let sp = &sp[..sp.find("/a:spDef").or_else(|| sp.find("txDef")).unwrap_or(sp.len())];
    let b = &sp[sp.find("bodyPr")?..];
    let b = &b[..b.find('>').unwrap_or(b.len())];
    let v = &b[b.find("anchor=\"")? + 8..];
    deckcraft_model::text::Anchor::from_xml(&v[..v.find('"')?])
}

/// A shape's text without an anchor of its own sits at the top, as the standard has it (or where
/// the theme's shape defaults put it). The model's own default for shapes is the middle, so a
/// top or bottom anchor is made explicit here and a middle one left unset (placeholders and text
/// boxes keep inheriting).
fn default_text_anchor(p: &mut Presentation) {
    fn fix(shapes: &mut [deckcraft_model::Shape], a: deckcraft_model::text::Anchor) {
        walk_shapes_mut(shapes, &mut |s| {
            if s.ph.is_none()
                && !s.text_box
                && !matches!(s.kind, deckcraft_model::ShapeKind::Table(_))
                && let Some(t) = &mut s.text
            {
                // Middle is the model's own default for shapes, so it is kept as unset.
                let got = t.body.anchor.unwrap_or(a);
                t.body.anchor = (got != deckcraft_model::text::Anchor::Middle).then_some(got);
            }
        });
    }
    let top = deckcraft_model::text::Anchor::Top;
    let anchors: Vec<_> = p.masters.iter().map(|m| (m.id, theme_shape_anchor(&m.theme).unwrap_or(top))).collect();
    for m in &mut p.masters {
        let a = anchors.iter().find(|(id, _)| *id == m.id).map(|x| x.1).unwrap_or(top);
        let m = Arc::make_mut(m);
        fix(&mut m.shapes, a);
        for l in &mut m.layouts {
            fix(&mut l.shapes, a);
        }
    }
    let per_slide: Vec<_> =
        p.slides.iter().map(|s| p.master_for(s).and_then(|(m, _)| anchors.iter().find(|(id, _)| *id == m.id)).map(|x| x.1).unwrap_or(top)).collect();
    for (s, a) in p.slides.iter_mut().zip(per_slide) {
        fix(&mut Arc::make_mut(s).shapes, a);
    }
}

/// Placeholders read without a geometry (an empty custom geometry, see `shapes::sp`) take the
/// geometry of the layout or master placeholder they inherit from, as PowerPoint draws them: a
/// layout's picture placeholder cut into a shape keeps that shape on the slide. Anything left
/// is a rectangle.
fn inherit_placeholder_geometry(p: &mut Presentation) {
    let unset = |g: &Geom| matches!(g, Geom::Custom { paths } if paths.is_empty());
    // Masters first, then layouts (from their masters), then slides (from layouts and masters).
    for m in &mut p.masters {
        let m = Arc::make_mut(m);
        walk_shapes_mut(&mut m.shapes, &mut |s| {
            if unset(&s.geom) {
                s.geom = Geom::default();
            }
        });
    }
    let mut layout_geoms: Vec<(LayoutId, usize, Geom)> = vec![];
    for m in &p.masters {
        for l in &m.layouts {
            let ctx = deckcraft_model::resolve::Ctx::for_layout(p, m, l);
            for (i, s) in l.shapes.iter().enumerate() {
                if unset(&s.geom) {
                    let (_, mp) = deckcraft_model::resolve::parents(&ctx, s);
                    layout_geoms.push((l.id, i, mp.map(|m| m.geom.clone()).filter(|g| !unset(g)).unwrap_or_default()));
                }
            }
        }
    }
    for m in &mut p.masters {
        let m = Arc::make_mut(m);
        for l in &mut m.layouts {
            for (id, i, g) in layout_geoms.iter().filter(|(id, _, _)| *id == l.id) {
                let _ = id;
                if let Some(s) = l.shapes.get_mut(*i) {
                    s.geom = g.clone();
                }
            }
        }
    }
    let mut slide_geoms: Vec<(usize, usize, Geom)> = vec![];
    for (si, sl) in p.slides.iter().enumerate() {
        let Some(ctx) = deckcraft_model::resolve::Ctx::for_slide(p, sl) else { continue };
        for (i, s) in sl.shapes.iter().enumerate() {
            if unset(&s.geom) {
                let (lp, mp) = deckcraft_model::resolve::parents(&ctx, s);
                let g = lp.map(|l| l.geom.clone()).filter(|g| !unset(g)).or_else(|| mp.map(|m| m.geom.clone()).filter(|g| !unset(g)));
                slide_geoms.push((si, i, g.unwrap_or_default()));
            }
        }
    }
    for (si, i, g) in slide_geoms {
        if let Some(sl) = p.slides.get_mut(si)
            && let Some(s) = Arc::make_mut(sl).shapes.get_mut(i)
        {
            s.geom = g;
        }
    }
    // Placeholders inside groups (rare) and anything still unset: rectangles.
    for sl in &mut p.slides {
        walk_shapes_mut(&mut Arc::make_mut(sl).shapes, &mut |s| {
            if unset(&s.geom) {
                s.geom = Geom::default();
            }
        });
    }
    for m in &mut p.masters {
        for l in &mut Arc::make_mut(m).layouts {
            walk_shapes_mut(&mut l.shapes, &mut |s| {
                if unset(&s.geom) {
                    s.geom = Geom::default();
                }
            });
        }
    }
}

/// Every shape, groups included.
fn walk_shapes_mut(shapes: &mut [deckcraft_model::Shape], f: &mut dyn FnMut(&mut deckcraft_model::Shape)) {
    for s in shapes {
        f(s);
        if let deckcraft_model::ShapeKind::Group { children, .. } = &mut s.kind {
            walk_shapes_mut(children, f);
        }
    }
}

/// `a:tblStyleLst`: the table styles the file defines.
fn table_styles(imp: &mut Imp, part: &Part, root: &El) -> Vec<deckcraft_model::table::TableStyleDef> {
    use deckcraft_model::table::{TableBorder, TablePart, TablePartStyle, TableStyleDef};
    root.children_named("tblStyle")
        .filter_map(|st| {
            let id = st.attr("styleId")?.to_ascii_uppercase();
            let mut def = TableStyleDef { id, name: st.attr("styleName").unwrap_or("").to_string(), raw: part.keep(st), ..Default::default() };
            if let Some(bg) = st.child("tblBg") {
                let mut ps = TablePartStyle::default();
                if let Some(f) = bg.elements().find(|e| e.local().ends_with("Fill")) {
                    ps.fill = dml::fill_el(imp, part, f);
                }
                if let Some(fr) = bg.child("fillRef") {
                    ps.fill_ref = Some((
                        fr.u32("idx").unwrap_or(0),
                        dml::color(fr).unwrap_or(deckcraft_model::ColorRef::scheme(deckcraft_color::SchemeSlot::Accent1)),
                    ));
                }
                def.background = Some(ps);
            }
            for el in st.elements() {
                let Some(kind) = TablePart::from_xml(el.local()) else { continue };
                let mut ps = TablePartStyle::default();
                if let Some(tx) = el.child("tcTxStyle") {
                    ps.text_color = dml::color(tx);
                    ps.bold = tx.attr("b").map(|v| v == "on");
                    ps.italic = tx.attr("i").map(|v| v == "on");
                }
                if let Some(tc) = el.child("tcStyle") {
                    if let Some(f) = tc.child("fill").and_then(|f| f.elements().next()) {
                        ps.fill = dml::fill_el(imp, part, f);
                    }
                    if let Some(fr) = tc.child("fillRef") {
                        ps.fill_ref = Some((
                            fr.u32("idx").unwrap_or(0),
                            dml::color(fr).unwrap_or(deckcraft_model::ColorRef::scheme(deckcraft_color::SchemeSlot::Accent1)),
                        ));
                    }
                    if let Some(bd) = tc.child("tcBdr") {
                        for (i, side) in ["left", "right", "top", "bottom", "insideH", "insideV"].iter().enumerate() {
                            let Some(b) = bd.child(side) else { continue };
                            let border = if let Some(ln) = b.child("ln") {
                                Some(TableBorder::Line { line: dml::line(imp, part, ln) })
                            } else {
                                b.child("lnRef").map(|r| TableBorder::Ref {
                                    idx: r.u32("idx").unwrap_or(0),
                                    color: dml::color(r).unwrap_or(deckcraft_model::ColorRef::scheme(deckcraft_color::SchemeSlot::Accent1)),
                                })
                            };
                            if let Some(slot) = ps.borders.get_mut(i) {
                                *slot = border;
                            }
                        }
                    }
                }
                def.parts.push((kind, ps));
            }
            Some(def)
        })
        .collect()
}

fn background(imp: &mut Imp, part: &Part, csld: &El) -> Option<Background> {
    let bg = csld.child("bg")?;
    if let Some(pr) = bg.child("bgPr") {
        return Some(Background::Fill { fill: dml::fill_of(imp, part, pr).unwrap_or(deckcraft_model::Fill::None) });
    }
    let r = bg.child("bgRef")?;
    Some(Background::Ref {
        idx: r.u32("idx").unwrap_or(1001),
        color: dml::color(r).unwrap_or(deckcraft_model::ColorRef::scheme(deckcraft_color::SchemeSlot::Bg1)),
    })
}

fn read_master(imp: &mut Imp, path: &str, doc: &Doc, docs: &HashMap<String, Doc>, layout_by_part: &mut HashMap<String, LayoutId>) -> Master {
    let pkg = imp.pkg;
    let part = Part::new(pkg, path, doc);
    let root = &doc.root;
    let mut m = Master { id: MasterId(0), preserve: root.bool("preserve").unwrap_or(false), ..Default::default() };
    if let Some(t) = part.rels.first_of("theme")
        && let Some(td) = pkg.xml(&t.target)
    {
        let tp = Part::new(pkg, &t.target, &td);
        m.theme = theme::read_theme(imp, &tp, &td.root);
    }
    m.id = MasterId(imp.alloc());
    if let Some(cm) = root.child("clrMap") {
        m.color_map = color_map(cm);
    }
    if let Some(csld) = root.child("cSld") {
        m.name = csld.attr("name").unwrap_or("").to_string();
        m.background = background(imp, &part, csld);
        if let Some(tree) = csld.child("spTree") {
            let mut ctx = shapes::IdCtx::default();
            m.shapes = shapes::sp_tree(imp, &part, &mut ctx, tree, 0);
        }
    }
    if m.name.is_empty() {
        m.name = m.theme.name.clone();
    }
    if let Some(ts) = root.child("txStyles") {
        if let Some(s) = ts.child("titleStyle") {
            m.title_style = dml::list_style(imp, &part, s);
        }
        if let Some(s) = ts.child("bodyStyle") {
            m.body_style = dml::list_style(imp, &part, s);
        }
        if let Some(s) = ts.child("otherStyle") {
            m.other_style = dml::list_style(imp, &part, s);
        }
    }
    // Layouts in list order, then any other related layouts.
    let mut lpaths: Vec<String> = root
        .child("sldLayoutIdLst")
        .map(|l| l.children_named("sldLayoutId").filter_map(|x| part.rels.target(x.attr("r:id").unwrap_or(""))).map(String::from).collect())
        .unwrap_or_default();
    for r in part.rels.all_of("slideLayout") {
        if !lpaths.iter().any(|x| opc::norm(x) == opc::norm(&r.target)) {
            lpaths.push(r.target.clone());
        }
    }
    for lp in lpaths.iter() {
        // (item 76: every one the file holds — a count over what is already read; it was the first 1,000)
        let key = opc::norm(lp);
        if layout_by_part.contains_key(&key) {
            continue;
        }
        let Some(ld) = docs.get(&key) else { continue };
        let lpart = Part::new(pkg, lp, ld);
        let l = read_layout(imp, &lpart, ld);
        layout_by_part.insert(key, l.id);
        m.layouts.push(l);
    }
    if m.layouts.is_empty() {
        // A master must have a layout for slides to use.
        imp.next = imp.next.saturating_add(1);
        m.layouts.push(Layout {
            id: LayoutId(imp.next),
            name: "Blank".into(),
            kind: LayoutType::Blank,
            show_master_shapes: true,
            ..Default::default()
        });
    }
    if let Some(ext) = root.child("extLst").filter(|e| !has_rel_refs(e)) {
        m.raw_ext = Some(ext.elements().map(|e| part.keep(e)).collect());
    }
    m.kept_parts = legacy_drawings(pkg, path);
    m
}

fn read_layout(imp: &mut Imp, part: &Part, doc: &Doc) -> Layout {
    let root = &doc.root;
    let mut l = Layout {
        id: LayoutId(imp.alloc()),
        kind: LayoutType::from_xml(root.attr("type").unwrap_or("cust")),
        show_master_shapes: root.bool("showMasterSp").unwrap_or(true),
        preserve: root.bool("preserve").unwrap_or(false),
        ..Default::default()
    };
    if let Some(csld) = root.child("cSld") {
        l.name = csld.attr("name").unwrap_or("").to_string();
        l.background = background(imp, part, csld);
        if let Some(tree) = csld.child("spTree") {
            let mut ctx = shapes::IdCtx::default();
            l.shapes = shapes::sp_tree(imp, part, &mut ctx, tree, 0);
        }
    }
    l.color_map = color_map_override(root);
    if let Some(ext) = root.child("extLst").filter(|e| !has_rel_refs(e)) {
        l.raw_ext = Some(ext.elements().map(|e| part.keep(e)).collect());
    }
    l.kept_parts = legacy_drawings(imp.pkg, &part.name);
    l
}

/// A layout's or slide's `clrMapOvr/overrideClrMapping` (None for `masterClrMapping` or none).
fn color_map_override(root: &El) -> Option<Vec<(String, String)>> {
    root.child("clrMapOvr")?.child("overrideClrMapping").map(color_map)
}

fn read_slide(imp: &mut Imp, part: &Part, doc: &Doc, id: SlideId, layout: LayoutId) -> Slide {
    let root = &doc.root;
    let mut s = Slide {
        id,
        layout,
        hidden: root.bool("show") == Some(false),
        show_master_shapes: root.bool("showMasterSp").unwrap_or(true),
        color_map: color_map_override(root),
        ..Default::default()
    };
    let mut ctx = shapes::IdCtx::default();
    if let Some(csld) = root.child("cSld") {
        s.name = csld.attr("name").unwrap_or("").to_string();
        s.tags = tags(imp, part, csld);
        s.background = background(imp, part, csld);
        if let Some(tree) = csld.child("spTree") {
            s.shapes = shapes::sp_tree(imp, part, &mut ctx, tree, 0);
        }
        if let Some(c) = csld.child("controls") {
            let (pics, controls) = shapes::controls(imp, part, &mut ctx, c);
            s.shapes.extend(pics);
            s.controls = controls;
        }
    }
    if let Some(t) = root.child("transition") {
        s.transition = timing::transition(imp, part, t);
    }
    if let Some(t) = root.child("timing") {
        s.animations = timing::animations(imp, part, &ctx, t, &s.shapes);
    }
    // WHIQ: parts linked with relationships we don't model are kept; an extension list that points
    // only at those (or at nothing) is kept with them.
    s.kept_parts = foreign_parts(imp.pkg, &part.name, SLIDE_KNOWN_RELS);
    let kept_ids: Vec<&str> = s.kept_parts.iter().map(|k| k.rel_id.as_str()).filter(|i| !i.is_empty()).collect();
    if let Some(ext) = root.child("extLst").filter(|e| rel_refs(e).iter().all(|id| kept_ids.contains(&id.as_str()))) {
        s.raw_ext = Some(ext.elements().map(|e| part.keep(e)).collect());
    }
    s
}

fn read_notes(imp: &mut Imp, part: &Part, root: &El) -> TextBody {
    let Some(tree) = root.path(&["cSld", "spTree"]) else { return TextBody::default() };
    for sp in tree.children_named("sp") {
        let ph = sp.path(&["nvSpPr", "nvPr", "ph"]);
        let is_body = ph.is_some_and(|ph| matches!(ph.attr("type"), Some("body") | None) && ph.attr("type") != Some("sldImg"));
        if is_body && let Some(tx) = sp.child("txBody") {
            let mut t = dml::text_body(imp, part, tx);
            // Notes keep only content: drop body formatting from the notes master placeholder.
            t.list_style = Default::default();
            if t.is_empty() {
                return TextBody::default();
            }
            return t;
        }
    }
    TextBody::default()
}

fn read_comments(pkg: &Package, pres: &Part, root: &El, modern: bool) -> Vec<Comment> {
    // Authors: legacy commentAuthors.xml (numeric ids) and modern authors.xml (GUIDs).
    let mut authors: HashMap<String, (String, String)> = HashMap::new();
    for kind in ["commentAuthors", "authors"] {
        if let Some(r) = pres.rels.first_of(kind)
            && let Some(d) = pkg.xml(&r.target)
        {
            for a in d.root.elements() {
                if let Some(id) = a.attr("id") {
                    authors.insert(id.to_string(), (a.attr("name").unwrap_or("").to_string(), a.attr("initials").unwrap_or("").to_string()));
                }
            }
        }
    }
    // Legacy positions are 1/8 pt; the modern part's p188:pos is an a:CT_Point2D in EMU.
    let scale = if modern { 12_700.0 } else { 8.0 };
    fn one(e: &El, authors: &HashMap<String, (String, String)>, depth: usize, scale: f64) -> Comment {
        let (author, initials) = e.attr("authorId").and_then(|a| authors.get(a).cloned()).unwrap_or_default();
        let text = if let Some(t) = e.child("text") {
            t.text()
        } else if let Some(tb) = e.child("txBody") {
            tb.children_named("p").map(|p| p.text()).collect::<Vec<_>>().join("\n")
        } else {
            String::new()
        };
        let pos = e.child("pos");
        // AGREED LIMIT (owner, 2026-11-28): replies of a comment read and saved 4 levels deep (PowerPoint's replies are one level) — the
        // deeper ones are left out, said — why: item 26 rule 5, "Timers, memory, and safety - agreed" (classified in item 76 review) —
        // necessary against a damaged file's nesting (the reader recurses).
        let replies = if depth < 4 {
            e.child("replyLst").map(|l| l.children_named("reply").map(|r| one(r, authors, depth + 1, scale)).collect()).unwrap_or_default()
        } else {
            if e.child("replyLst").is_some_and(|l| l.children_named("reply").next().is_some()) {
                deckcraft_geom::limits::hit("pptx-reply-depth", || {
                    "comment replies nested deeper than 4 levels were left out (PowerPoint's replies are one level)".to_string()
                });
            }
            Vec::new()
        };
        Comment {
            author,
            initials,
            text,
            date: e.attr("dt").or(e.attr("created")).unwrap_or("").to_string(),
            x: pos.and_then(|p| p.f64("x")).unwrap_or(0.0) / scale,
            y: pos.and_then(|p| p.f64("y")).unwrap_or(0.0) / scale,
            resolved: e.attr("status") == Some("resolved"),
            replies,
            shape: None,
        }
    }
    // (item 76: every one the file holds — a count over what is already read; it was the first 10,000 comments and 1,000 replies)
    if modern {
        return root.children_named("cm").map(|c| one(c, &authors, 0, scale)).collect();
    }
    // WHIQ (point 138): a classic reply is a comment of its own naming its parent (p15:threadingInfo/p15:parentCm, by author and
    // number, as PowerPoint 2013+ threads them): it is read as that comment's reply — read flat, it came back as a comment of its own.
    let key = |e: &El| (e.attr("authorId").unwrap_or("").to_string(), e.attr("idx").unwrap_or("").to_string());
    let mut out: Vec<Comment> = vec![];
    let mut tops: HashMap<(String, String), usize> = HashMap::new();
    for c in root.children_named("cm") {
        let parent = c.find("parentCm").map(key).and_then(|k| tops.get(&k).copied());
        let comment = one(c, &authors, 0, scale);
        match parent {
            Some(i) => {
                tops.insert(key(c), i);
                out[i].replies.push(comment);
            }
            None => {
                tops.insert(key(c), out.len());
                out.push(comment);
            }
        }
    }
    out
}

fn read_show(sp: &El, shows: &HashMap<String, String>) -> ShowSettings {
    let mut s = ShowSettings {
        loop_until_esc: sp.bool("loop").unwrap_or(false),
        without_narration: sp.bool("showNarration") == Some(false),
        without_animation: sp.bool("showAnimation") == Some(false),
        use_timings: sp.bool("useTimings").unwrap_or(true),
        ..Default::default()
    };
    if sp.child("browse").is_some() {
        s.show_type = "browsed".into();
    } else if sp.child("kiosk").is_some() {
        s.show_type = "kiosk".into();
    }
    if let Some(r) = sp.child("sldRg") {
        s.range = Some((r.u32("st").unwrap_or(1).max(1), r.u32("end").unwrap_or(1).max(1)));
    }
    if let Some(c) = sp.child("custShow") {
        let id = c.attr("id").unwrap_or("");
        s.custom_show = Some(shows.get(id).cloned().unwrap_or_else(|| id.to_string()));
    }
    if let Some(c) = sp.child("penClr").and_then(dml::color)
        && let deckcraft_model::ColorBase::Rgb { rgb } = c.base
    {
        s.pen_color = rgb;
    }
    s
}

fn read_core(root: &El, p: &mut Properties) {
    for e in root.elements() {
        let t = e.text();
        match e.local() {
            "title" => p.title = t,
            "subject" => p.subject = t,
            "creator" => p.author = t,
            "keywords" => p.keywords = t,
            "description" => p.comments = t,
            "category" => p.category = t,
            "lastModifiedBy" => p.last_modified_by = t,
            "revision" => p.revision = t.trim().parse().unwrap_or(0),
            "created" => p.created = t,
            "modified" => p.modified = t,
            _ => {}
        }
    }
}

/// Which footer placeholders the slides show.
fn header_footer(p: &Presentation) -> HeaderFooter {
    let mut hf = HeaderFooter::default();
    for s in &p.slides {
        for sh in &s.shapes {
            match sh.ph_type() {
                Some(PhType::SlideNum) => hf.slide_number = true,
                Some(PhType::Date) => {
                    hf.date = true;
                    if let Some(t) = &sh.text
                        && !t.paragraphs.iter().flat_map(|p| &p.runs).any(|r| matches!(r.kind, deckcraft_model::text::RunKind::Field { .. }))
                        && hf.date_text.is_empty()
                    {
                        hf.date_text = t.text();
                    }
                }
                Some(PhType::Footer) => {
                    hf.footer = true;
                    if hf.footer_text.is_empty()
                        && let Some(t) = &sh.text
                    {
                        hf.footer_text = t.text();
                    }
                }
                _ => {}
            }
        }
    }
    hf
}
