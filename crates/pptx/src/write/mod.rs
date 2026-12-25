//! PPTX export: [`Presentation`] → package.

pub(crate) mod chart;
pub(crate) mod dml;
mod keep;
mod shapes;
mod theme;
mod timing;

use std::collections::HashMap;
use std::sync::Arc;

use deckcraft_geom::Xfrm;
use deckcraft_model::text::{ListStyle, Paragraph, TextBody};
use deckcraft_model::theme::Theme;
use deckcraft_model::{
    Background, Comment, Layout, LayoutId, Master, MediaId, PhType, Placeholder, Presentation, Shape, ShapeId, Slide, SlideId, defaults,
};

use crate::PptxError;
use crate::opc::{self, NS_A, NS_P, NS_P14, NS_P15, NS_P188, NS_R, PackageOut, RelsOut};
use crate::xml::{A, W};

pub(crate) const CT_PRES: &str = "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml";
pub(crate) const CT_TEMPLATE: &str = "application/vnd.openxmlformats-officedocument.presentationml.template.main+xml";
pub(crate) const CT_SHOW: &str = "application/vnd.openxmlformats-officedocument.presentationml.slideshow.main+xml";
// WHIQ (item 29.8.2): the macro-enabled presentation, template and show (.pptm, .potm, .ppsm), as PowerPoint writes them
pub(crate) const CT_PRES_MACRO: &str = "application/vnd.ms-powerpoint.presentation.macroEnabled.main+xml";
pub(crate) const CT_TEMPLATE_MACRO: &str = "application/vnd.ms-powerpoint.template.macroEnabled.main+xml";
pub(crate) const CT_SHOW_MACRO: &str = "application/vnd.ms-powerpoint.slideshow.macroEnabled.main+xml";

/// WHIQ (item 29.8.2): the kept parts that are the presentation's macros: its VBA project and what that links (its signature,
/// its data), lower-case. A macro-free package (.pptx, .potx, .ppsx) is written without them, as PowerPoint saves it.
pub fn macro_parts(p: &Presentation) -> Vec<String> {
    let mut names: Vec<String> = p.kept_parts.iter().filter(|k| k.rel_type.ends_with("/vbaProject")).map(|k| k.name.to_ascii_lowercase()).collect();
    let mut i = 0;
    while let Some(n) = names.get(i).cloned() {
        let rels = opc::rels_path(&n);
        if let Some(r) = p.kept_parts.iter().find(|k| k.name.eq_ignore_ascii_case(&rels)) {
            let mut add = vec![rels.to_ascii_lowercase()];
            let bytes = if r.bytes.is_empty() { r.xml.as_bytes() } else { &r.bytes[..] };
            add.extend(opc::rels_from_bytes(bytes, &n).items.iter().filter(|t| !t.external).map(|t| t.target.to_ascii_lowercase()));
            for a in add {
                if !names.contains(&a) {
                    names.push(a);
                }
            }
        }
        i += 1;
    }
    names
}
const CT_SLIDE: &str = "application/vnd.openxmlformats-officedocument.presentationml.slide+xml";
const CT_LAYOUT: &str = "application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml";
const CT_MASTER: &str = "application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml";
const CT_NOTES_MASTER: &str = "application/vnd.openxmlformats-officedocument.presentationml.notesMaster+xml";
const CT_HANDOUT_MASTER: &str = "application/vnd.openxmlformats-officedocument.presentationml.handoutMaster+xml";
const CT_NOTES: &str = "application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml";
const CT_THEME: &str = "application/vnd.openxmlformats-officedocument.theme+xml";
const CT_PRES_PROPS: &str = "application/vnd.openxmlformats-officedocument.presentationml.presProps+xml";
const CT_VIEW_PROPS: &str = "application/vnd.openxmlformats-officedocument.presentationml.viewProps+xml";
const CT_TABLE_STYLES: &str = "application/vnd.openxmlformats-officedocument.presentationml.tableStyles+xml";
const CT_TAGS: &str = "application/vnd.openxmlformats-officedocument.presentationml.tags+xml";
const CT_CHART: &str = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";
const CT_CHARTEX: &str = "application/vnd.ms-office.chartex+xml";
const RT_CHARTEX: &str = "http://schemas.microsoft.com/office/2014/relationships/chartEx";
const CT_COMMENTS: &str = "application/vnd.openxmlformats-officedocument.presentationml.comments+xml";
const CT_AUTHORS: &str = "application/vnd.openxmlformats-officedocument.presentationml.commentAuthors+xml";
/// Modern threaded comments (read by PowerPoint 2021+ and DeckCraft; the flattened legacy
/// part next to it serves older readers).
pub(crate) const CT_COMMENTS_MODERN: &str = "application/vnd.ms-powerpoint.comments+xml";
const CT_AUTHORS_MODERN: &str = "application/vnd.ms-powerpoint.authors+xml";
const RT_COMMENTS_MODERN: &str = "http://schemas.microsoft.com/office/2018/10/relationships/comments";
const RT_AUTHORS_MODERN: &str = "http://schemas.microsoft.com/office/2018/10/relationships/authors";
const CT_CORE: &str = "application/vnd.openxmlformats-package.core-properties+xml";
const CT_APP: &str = "application/vnd.openxmlformats-officedocument.extended-properties+xml";

/// Export state.
pub struct Exp<'a> {
    pub p: &'a Presentation,
    pub pkg: PackageOut,
    media_parts: HashMap<MediaId, String>,
    n_chart: u32,
    n_tags: u32,
    n_chartex: u32,
    /// Parts kept from an unchanged chart (`ppt/…/keptN.ext`).
    n_kept: u32,
    pub slide_parts: HashMap<SlideId, String>,
    /// WHIQ: kept parts written so far (lower-case names).
    kept_written: std::collections::HashSet<String>,
    pub table_styles: Vec<String>,
    placeholder: Option<String>,
    /// WHIQ: part names (the file's own for what it had).
    namer: keep::Namer,
}

/// A part being written: its name and relationships.
pub struct Out {
    pub name: String,
    pub rels: RelsOut,
}

impl Out {
    fn new(name: &str) -> Self {
        Out { name: name.to_string(), rels: RelsOut::default() }
    }
}

fn ext_for(content_type: &str, name: &str, data: &[u8]) -> String {
    let by_ct = match content_type {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpeg",
        "image/gif" => "gif",
        "image/bmp" => "bmp",
        "image/tiff" => "tiff",
        "image/svg+xml" => "svg",
        "image/x-emf" | "image/emf" => "emf",
        "image/x-wmf" | "image/wmf" => "wmf",
        "image/webp" => "webp",
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "video/x-ms-wmv" => "wmv",
        "video/x-msvideo" => "avi",
        "video/webm" => "webm",
        "audio/mpeg" => "mp3",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "audio/x-ms-wma" => "wma",
        "audio/ogg" => "ogg",
        "audio/flac" => "flac",
        "model/gltf-binary" => "glb",
        _ => "",
    };
    if !by_ct.is_empty() {
        return by_ct.to_string();
    }
    if data.starts_with(b"\x89PNG") {
        return "png".into();
    }
    if data.starts_with(&[0xFF, 0xD8]) {
        return "jpeg".into();
    }
    if data.starts_with(b"GIF8") {
        return "gif".into();
    }
    let e = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    if !e.is_empty() && e.len() <= 5 && e.chars().all(|c| c.is_ascii_alphanumeric()) { e } else { "bin".into() }
}

impl Exp<'_> {
    fn media_part(&mut self, id: MediaId) -> Option<String> {
        if let Some(p) = self.media_parts.get(&id) {
            return Some(p.clone());
        }
        let m = self.p.media(id)?;
        if !m.has_bytes() {
            return None;
        }
        let ext = ext_for(&m.content_type, &m.name, &m.head(16));
        let ct = if m.content_type.is_empty() || !m.content_type.contains('/') {
            crate::mime_for(&format!("x.{ext}")).to_string()
        } else {
            m.content_type.clone()
        };
        // WHIQ: a media item read from a file keeps the name it had there (pictures and media under
        // `ppt/media/`, embedded objects under `ppt/embeddings/`); a part kept with a slide, layout
        // or master (a legacy drawing's picture) that has the name is this same part.
        let original = self.p.source.get().and_then(|s| s.names.media.get(&id)).filter(|n| media_name_ok(n)).cloned();
        if let Some(o) = &original
            && self.kept_written.contains(&o.to_ascii_lowercase())
            && self.pkg.has(o)
        {
            self.media_parts.insert(id, o.clone());
            return Some(o.clone());
        }
        let stem = if ct.starts_with("image/") { "ppt/media/image" } else { "ppt/media/media" };
        let pkg = &self.pkg;
        let name = self.namer.name_ext(original.as_ref(), stem, &ext, &|n| pkg.has(n));
        // WHIQ: the model's bytes are shared, not copied; a spilled part streams from disk.
        let data = match &m.spill {
            Some(sp) if m.data.is_empty() => opc::PartData::Disk(Arc::clone(sp)),
            _ => opc::PartData::Shared(Arc::clone(&m.data)),
        };
        self.pkg.binary(&name, &ct, data);
        self.media_parts.insert(id, name.clone());
        Some(name)
    }
    /// A relationship from `o` to a media item (embedded part, or external link).
    pub fn media_rel(&mut self, o: &mut Out, id: MediaId, kind: &str) -> Option<String> {
        let m = self.p.media(id)?;
        if !m.has_bytes() {
            let link = m.link.clone()?;
            return Some(o.rels.add(kind, &link, true));
        }
        let part = self.media_part(id)?;
        Some(o.rels.add(kind, &opc::relative(&o.name, &part), false))
    }
    pub fn media_rel_new(&mut self, o: &mut Out, id: MediaId, kind: &str) -> Option<String> {
        let m = self.p.media(id)?;
        if !m.has_bytes() {
            return None;
        }
        let part = self.media_part(id)?;
        Some(o.rels.add(kind, &opc::relative(&o.name, &part), false))
    }
    /// A tiny transparent PNG for pictures whose image is missing.
    pub fn placeholder_rel(&mut self, o: &mut Out) -> String {
        let part = match &self.placeholder {
            Some(p) => p.clone(),
            None => {
                let pkg = &self.pkg;
                let name = self.namer.name_ext(None, "ppt/media/image", "png", &|n| pkg.has(n));
                self.pkg.binary(&name, "image/png", crate::png::transparent_1x1());
                self.placeholder = Some(name.clone());
                name
            }
        };
        o.rels.add("image", &opc::relative(&o.name, &part), false)
    }
    /// A new `ppt/tags/tagN.xml` part holding `tags`, related from `o`.
    pub fn tags_rel(&mut self, o: &mut Out, tags: &Tags) -> String {
        self.n_tags += 1;
        let name = format!("ppt/tags/tag{}.xml", self.n_tags);
        let mut w = W::new();
        root_open(&mut w, "p:tagLst", A::new());
        for (n, v) in tags.iter() {
            // (item 76: every tag — it was 10,000)
            w.empty("p:tag", A::new().a("name", n).a("val", v));
        }
        w.close("p:tagLst");
        self.pkg.xml_part(&name, CT_TAGS, w.finish());
        o.rels.add_new("tags", &opc::relative(&o.name, &name), false)
    }
    /// An unchanged Office 2016 chart's `chartEx` part and its relationship id.
    pub fn chartex_rel(&mut self, o: &mut Out, c: &deckcraft_model::Chart) -> Option<String> {
        let (xml, preserved) = chart::chartex_part(c)?;
        self.n_chartex += 1;
        let name = format!("ppt/charts/chartEx{}.xml", self.n_chartex);
        self.pkg.xml_part(&name, CT_CHARTEX, xml);
        if preserved {
            chart::write_kept(&mut self.pkg, &name, c, &mut self.n_kept, None);
        } else if !c.kept.parts.is_empty() {
            log::warn!("pptx: chart data changed; the embedded workbook was not written back");
        }
        Some(o.rels.add_new(RT_CHARTEX, &opc::relative(&o.name, &name), false))
    }

    pub fn chart_rel(&mut self, o: &mut Out, c: &deckcraft_model::Chart) -> String {
        self.n_chart += 1;
        let (xml, preserved) = chart::chart_xml(c);
        // WHIQ: an unchanged chart keeps its part name.
        let original = (preserved && !c.kept.part.is_empty()).then_some(&c.kept.part);
        let name = self.namer.name(original, "ppt/charts/chart");
        self.pkg.xml_part(&name, CT_CHART, xml);
        if preserved {
            chart::write_kept(&mut self.pkg, &name, c, &mut self.n_kept, Some(&mut self.namer));
        } else if !c.kept.parts.is_empty() {
            log::warn!("pptx: chart data changed; the embedded workbook was not written back");
        }
        o.rels.add_new("chart", &opc::relative(&o.name, &name), false)
    }
}

/// `p:custDataLst` pointing at a tags part, when there are tags.
pub fn cust_data(w: &mut W, x: &mut Exp, o: &mut Out, tags: &Tags) {
    if tags.is_empty() {
        return;
    }
    let id = x.tags_rel(o, tags);
    w.open0("p:custDataLst");
    w.empty("p:tags", A::new().a("r:id", id));
    w.close("p:custDataLst");
}

fn root_open(w: &mut W, tag: &str, extra: A) {
    let mut a = A::new().a("xmlns:a", NS_A).a("xmlns:r", NS_R).a("xmlns:p", NS_P);
    a.v.extend(extra.v);
    w.open(tag, a);
}

fn background(w: &mut W, x: &mut Exp, o: &mut Out, bg: &Background) {
    w.open0("p:bg");
    match bg {
        Background::Fill { fill } => {
            w.open0("p:bgPr");
            match fill {
                deckcraft_model::Fill::Background | deckcraft_model::Fill::Group => w.empty0("a:noFill"),
                f => dml::fill(w, x, o, f),
            }
            w.empty0("a:effectLst");
            w.close("p:bgPr");
        }
        Background::Ref { idx, color } => {
            let idx = if (1..=3).contains(idx) || (1001..=1003).contains(idx) { *idx } else { 1001 };
            w.open("p:bgRef", A::new().a("idx", idx));
            dml::color(w, color);
            w.close("p:bgRef");
        }
    }
    w.close("p:bg");
}

type Tags = [(String, String)];

fn csld(
    w: &mut W,
    x: &mut Exp,
    o: &mut Out,
    name: &str,
    bg: Option<&Background>,
    list: &[Shape],
    tags: &Tags,
    controls: &[deckcraft_model::SlideControl],
) -> shapes::IdMap {
    w.open("p:cSld", A::new().o("name", (!name.is_empty()).then_some(name)));
    if let Some(bg) = bg {
        background(w, x, o, bg);
    }
    w.open0("p:spTree");
    shapes::tree_header(w);
    let mut ids = shapes::IdMap::build(list);
    // WHIQ (item 29.8.2): an ActiveX control's picture is written inside its control, not in the tree
    let in_control = |s: &Shape| matches!(s.kind, deckcraft_model::ShapeKind::Picture { .. }) && controls.iter().any(|c| c.shape == Some(s.id));
    {
        let mut cx = shapes::Ctx { ids: &mut ids, written: Default::default() };
        if list.iter().any(in_control) {
            let tree: Vec<Shape> = list.iter().filter(|s| !in_control(s)).cloned().collect();
            shapes::shapes(w, x, o, &mut cx, &tree, 0);
        } else {
            shapes::shapes(w, x, o, &mut cx, list, 0);
        }
    }
    w.close("p:spTree");
    cust_data(w, x, o, tags);
    let live: Vec<(&deckcraft_model::SlideControl, Option<&Shape>)> = controls
        .iter()
        .filter_map(|c| match c.shape {
            None => Some((c, None)),
            // its picture deleted or grouped: the control goes with it
            Some(id) => list.iter().find(|s| s.id == id && in_control(s)).map(|s| (c, Some(s))),
        })
        .collect();
    if !live.is_empty() {
        w.open0("p:controls");
        for (c, pic) in live {
            let xml = c.xml.trim_end();
            match pic {
                None => w.raw(xml),
                Some(s) => {
                    // the picture is the control's last child (after its extension list)
                    let tag = xml.get(1..).unwrap_or("").split(|c: char| c.is_whitespace() || c == '>' || c == '/').next().unwrap_or("p:control");
                    let (head, tail) = match xml.strip_suffix("/>") {
                        Some(h) => (format!("{h}>"), format!("</{tag}>")),
                        None => match xml.rfind("</") {
                            Some(i) => (xml[..i].to_string(), xml[i..].to_string()),
                            None => (xml.to_string(), String::new()),
                        },
                    };
                    w.raw(&head);
                    let mut cx = shapes::Ctx { ids: &mut ids, written: Default::default() };
                    shapes::shapes(w, x, o, &mut cx, std::slice::from_ref(s), 0);
                    w.raw(&tail);
                }
            }
        }
        w.close("p:controls");
    }
    w.close("p:cSld");
    ids
}

const CLR_KEYS: [(&str, &str); 12] = [
    ("bg1", "lt1"),
    ("tx1", "dk1"),
    ("bg2", "lt2"),
    ("tx2", "dk2"),
    ("accent1", "accent1"),
    ("accent2", "accent2"),
    ("accent3", "accent3"),
    ("accent4", "accent4"),
    ("accent5", "accent5"),
    ("accent6", "accent6"),
    ("hlink", "hlink"),
    ("folHlink", "folHlink"),
];

fn clr_map(w: &mut W, map: &[(String, String)]) {
    w.empty("p:clrMap", clr_map_attrs(map));
}

/// `p:clrMapOvr`: the layout's or slide's own colour map, else `a:masterClrMapping`.
fn clr_map_ovr(w: &mut W, map: Option<&[(String, String)]>) {
    w.open0("p:clrMapOvr");
    match map {
        Some(m) => w.empty("a:overrideClrMapping", clr_map_attrs(m)),
        None => w.empty0("a:masterClrMapping"),
    }
    w.close("p:clrMapOvr");
}

/// The twelve colour map attributes, each a theme slot (the default for anything else).
fn clr_map_attrs(map: &[(String, String)]) -> A {
    let mut a = A::new();
    for (k, d) in CLR_KEYS {
        let v = map
            .iter()
            .find(|(mk, _)| mk == k)
            .map(|(_, v)| v.as_str())
            .filter(|v| deckcraft_color::SchemeSlot::from_xml(v).is_some_and(|s| deckcraft_color::SchemeSlot::THEME.contains(&s)))
            .unwrap_or(d);
        a = a.a(k, v);
    }
    a
}

fn ext_list(w: &mut W, raw: Option<&str>) {
    let Some(raw) = raw.filter(|r| !r.trim().is_empty()) else { return };
    // Only keep well-formed extension elements.
    let Ok(d) = crate::xml::parse(format!("<x>{raw}</x>").as_bytes()) else { return };
    let exts: Vec<String> = d.root.elements().filter(|e| e.is("ext") && e.has_attr("uri")).map(|e| e.to_xml()).collect();
    if exts.is_empty() {
        return;
    }
    w.open0("p:extLst");
    for e in exts {
        w.raw(&e);
    }
    w.close("p:extLst");
}

/// Strip an `<p:extLst>` wrapper (masters/layouts keep the whole element).
fn ext_children(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    let d = crate::xml::parse(raw.as_bytes()).ok()?;
    if d.root.is("extLst") {
        let ns = d.ns_decls();
        return Some(d.root.elements().map(|e| crate::read::keep_xml(e, &ns)).collect());
    }
    Some(raw.to_string())
}

/// The slide's extension list, plus the modern-comments anchor when the slide has a threaded
/// comment part: the rel reference is how PowerPoint finds it.
fn slide_ext_list(w: &mut W, raw: Option<&str>, comment_rel: Option<&str>) {
    let mut exts: Vec<String> = raw
        .filter(|r| !r.trim().is_empty())
        .and_then(|raw| crate::xml::parse(format!("<x>{raw}</x>").as_bytes()).ok())
        .map(|d| d.root.elements().filter(|e| e.is("ext") && e.has_attr("uri")).map(|e| e.to_xml()).collect())
        .unwrap_or_default();
    if let Some(rid) = comment_rel {
        let mut e = W::frag();
        e.open("p:ext", A::new().a("uri", crate::COMMENTS_EXT_URI));
        e.empty("p188:commentRel", A::new().a("xmlns:p188", NS_P188).a("r:id", rid));
        e.close("p:ext");
        exts.push(e.s);
    }
    if exts.is_empty() {
        return;
    }
    w.open0("p:extLst");
    for e in exts {
        w.raw(&e);
    }
    w.close("p:extLst");
}

fn notes_master_shapes(size: deckcraft_geom::Size) -> Vec<Shape> {
    let (w, h) = (size.width, size.height);
    let mk = |id: u32, name: &str, kind: PhType, idx: u32, x: f64, y: f64, ww: f64, hh: f64| Shape {
        id: ShapeId(id),
        name: name.into(),
        xfrm: Some(Xfrm::new(x, y, ww, hh)),
        ph: Some(Placeholder { kind, idx, size: (kind != PhType::SlideImage).then(|| "quarter".to_string()), ..Default::default() }),
        text: (kind != PhType::SlideImage).then(TextBody::default),
        ..Default::default()
    };
    let mut img = mk(4, "Slide Image Placeholder 3", PhType::SlideImage, 2, w * 0.125, h * 0.125, w * 0.75, h * 0.375);
    img.fill = Some(deckcraft_model::Fill::None);
    img.line = Some(deckcraft_model::Line::solid(deckcraft_model::ColorRef::rgb(deckcraft_color::Rgba::BLACK), 1.0));
    let mut body = mk(5, "Notes Placeholder 4", PhType::Body, 3, w * 0.1, h * 0.53, w * 0.8, h * 0.36);
    if let Some(t) = body.text.as_mut() {
        t.paragraphs = vec![Paragraph::new("Click to edit Master text styles")];
    }
    vec![
        mk(2, "Header Placeholder 1", PhType::Header, 0, 0.0, 0.0, w * 0.43, h * 0.05),
        mk(3, "Date Placeholder 2", PhType::Date, 1, w * 0.57, 0.0, w * 0.43, h * 0.05),
        img,
        body,
        mk(6, "Footer Placeholder 5", PhType::Footer, 4, 0.0, h * 0.95, w * 0.43, h * 0.05),
        mk(7, "Slide Number Placeholder 6", PhType::SlideNum, 5, w * 0.57, h * 0.95, w * 0.43, h * 0.05),
    ]
}

/// What the notes master should be on save. A master we read is written back, including its
/// header, footer, date and slide-number text. A deck that has never had one gets the placeholders
/// we generate.
struct NotesMasterWrite {
    shapes: Vec<Shape>,
    background: Option<Background>,
    color_map: Vec<(String, String)>,
    style: ListStyle,
    theme: Option<Theme>,
}

/// WHIQ (item 29.8.2): whether slide `s` gets a notes page: it has notes, or it had a notes page in the file it was read from (an
/// empty one too: dropping it made every slide that links it fail the keep-as-is check and be written from the model, which drops
/// what the model does not hold — a shape's partial locks, bullets that follow the text, animations).
fn writes_notes(p: &Presentation, s: &deckcraft_model::Slide) -> bool {
    !s.notes.is_empty() || p.source.get().is_some_and(|src| src.names.notes.contains_key(&s.id))
}

fn notes_master_write(p: &Presentation) -> Option<NotesMasterWrite> {
    let nm = p.notes_master.as_deref();
    let kept = nm.filter(|m| !m.shapes.is_empty());
    let has_notes = p.slides.iter().any(|s| writes_notes(p, s));
    if !has_notes && nm.is_none() {
        return None;
    }
    let default_bg = || Background::Ref { idx: 1001, color: deckcraft_model::ColorRef::scheme(deckcraft_color::SchemeSlot::Bg1) };
    Some(match kept {
        Some(m) => NotesMasterWrite {
            shapes: m.shapes.clone(),
            background: Some(m.background.clone().unwrap_or_else(default_bg)),
            color_map: m.color_map.clone(),
            style: if m.body_style.is_empty() { notes_style() } else { m.body_style.clone() },
            theme: Some(m.theme.clone()),
        },
        // A master without placeholders of its own gets PowerPoint's defaults, keeping its
        // background and colour map.
        None => NotesMasterWrite {
            shapes: notes_master_shapes(p.notes_size),
            background: Some(nm.and_then(|m| m.background.clone()).unwrap_or_else(default_bg)),
            color_map: nm.map(|m| m.color_map.clone()).unwrap_or_default(),
            style: notes_style(),
            theme: None,
        },
    })
}

fn notes_style() -> ListStyle {
    let mut ls = deckcraft_model::text::ListStyle::default();
    for i in 0..9u8 {
        ls.set(
            i,
            deckcraft_model::text::LevelStyle {
                para: deckcraft_model::text::ParaProps {
                    margin_left: Some(36.0 * i as f64),
                    align: Some(deckcraft_model::text::Align::Left),
                    ..Default::default()
                },
                run: deckcraft_model::text::RunProps {
                    size: Some(12.0),
                    font: Some("+mn-lt".into()),
                    fill: Some(deckcraft_model::Fill::solid(deckcraft_model::ColorRef::scheme(deckcraft_color::SchemeSlot::Tx1))),
                    ..Default::default()
                },
            },
        );
    }
    ls
}

/// A plausible xsd:dateTime (`YYYY-MM-DD[THH:MM:SS(.frac)?(Z|±HH:MM)?]`): the ranges are
/// checked, so a model value like `2025-13-45T99:99` falls back to the default instead of
/// reaching a required `dt`/`created` attribute.
fn valid_date(s: &str) -> bool {
    let b = s.as_bytes();
    let n = |r: std::ops::Range<usize>| s.get(r).and_then(|v| v.parse::<u32>().ok());
    let (Some(_), Some(mo), Some(d)) = (n(0..4), n(5..7), n(8..10)) else { return false };
    if b.get(4) != Some(&b'-') || b.get(7) != Some(&b'-') || !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return false;
    }
    match b.get(10) {
        None => true,
        Some(b'T') => match (n(11..13), n(14..16), n(17..19)) {
            (Some(h), Some(mi), Some(sec)) => h <= 23 && mi <= 59 && sec <= 60 && b.get(13) == Some(&b':') && b.get(16) == Some(&b':'),
            _ => false,
        },
        Some(_) => false,
    }
}

/// A copy of the presentation with every slide pointing at a layout that exists.
fn sanitized<'a>(p: &'a Presentation, main_ct: &str) -> std::borrow::Cow<'a, Presentation> {
    let mut need = p.masters.is_empty() || p.masters.iter().any(|m| m.layouts.is_empty());
    need |= p.slides.iter().any(|s| p.layout(s.layout).is_none());
    // WHIQ (item 29.8.2): a macro-free package is written without the macros
    let drop_macros = !main_ct.contains(".macroEnabled.") && p.kept_parts.iter().any(|k| k.rel_type.ends_with("/vbaProject"));
    if !need && !drop_macros {
        return std::borrow::Cow::Borrowed(p);
    }
    let mut q = p.clone();
    if drop_macros {
        let m = macro_parts(&q);
        q.kept_parts.retain(|k| !m.contains(&k.name.to_ascii_lowercase()));
    }
    if q.masters.is_empty() {
        let (m, next) = defaults::build_master(q.slide_size, Default::default(), q.next_id.max(1));
        q.next_id = next;
        q.masters.push(Arc::new(m));
    }
    for m in q.masters.iter_mut() {
        if m.layouts.is_empty() {
            // An exhausted id space exports without the synthesized layout rather than with a
            // duplicated one (#407).
            let Some(raw) = q.next_id.max(1).checked_add(1) else { continue };
            let id = LayoutId(raw);
            q.next_id = raw;
            Arc::make_mut(m).layouts.push(Layout {
                id,
                name: "Blank".into(),
                kind: deckcraft_model::LayoutType::Blank,
                show_master_shapes: true,
                ..Default::default()
            });
        }
    }
    let first = q.masters.first().and_then(|m| m.layouts.first()).map(|l| l.id).unwrap_or_default();
    let ok: Vec<LayoutId> = q.masters.iter().flat_map(|m| m.layouts.iter().map(|l| l.id)).collect();
    for s in q.slides.iter_mut() {
        if !ok.contains(&s.layout) {
            Arc::make_mut(s).layout = first;
        }
    }
    std::borrow::Cow::Owned(q)
}

pub fn export(p: &Presentation, main_ct: &str) -> Result<Vec<u8>, PptxError> {
    export_with(p, main_ct, &mut |_, _, _| true)
}

/// WHIQ: [`export`] reporting progress: `on(stage, done, total)` per slide written ("writing
/// slides") and per byte of parts compressed ("compressing the package"); returning `false`
/// stops the export (`PptxError::Write("cancelled")`).
pub fn export_with(p: &Presentation, main_ct: &str, on: &mut dyn FnMut(&'static str, usize, usize) -> bool) -> Result<Vec<u8>, PptxError> {
    build_package(p, main_ct, on)?.finish_with(on)
}

/// WHIQ: [`export_with`] straight into `out` (a file): the package is never held in memory, and
/// media kept on disk streams from its spill file. Returns the bytes written.
pub fn export_into<O: std::io::Write + std::io::Seek>(
    p: &Presentation,
    main_ct: &str,
    out: &mut O,
    on: &mut dyn FnMut(&'static str, usize, usize) -> bool,
) -> Result<u64, PptxError> {
    build_package(p, main_ct, on)?.finish_into(out, on)
}

/// WHIQ: the package for `p`; a presentation read from a file keeps every part the edit did not
/// touch as it was in that file (`keep.rs`).
fn build_package(p: &Presentation, main_ct: &str, on: &mut dyn FnMut(&'static str, usize, usize) -> bool) -> Result<PackageOut, PptxError> {
    let mut pkg = build_written(p, main_ct, on)?;
    let Some(src) = p.source.get() else { return Ok(pkg) };
    let Some(pristine) = src.pristine.as_ref() else { return Ok(pkg) };
    let then = build_written(pristine, main_ct, &mut |stage, done, total| on(stage, done, total))?;
    let names = &src.names;
    let kept = keep::pass_through(&mut pkg, &then, names);
    // A notes page whose text changed keeps its other shapes.
    for (sid, nname) in &names.notes {
        if kept.iter().any(|k| k.eq_ignore_ascii_case(nname)) || !p.slides.iter().any(|s| s.id == *sid && writes_notes(p, s)) {
            continue;
        }
        let (Some(orig), Some(fresh)) = (names.parts.get(nname), pkg.bytes_of(nname)) else { continue };
        let Some(orig_rels) = names.parts.get(&opc::rels_path(nname)) else { continue };
        let rels_ok = opc::rels_from_bytes(orig_rels, nname)
            .items
            .iter()
            .filter(|r| !r.external)
            .all(|r| pkg.names().any(|n| n.eq_ignore_ascii_case(&opc::norm(&r.target)) || opc::norm(n) == opc::norm(&r.target)));
        if !rels_ok {
            continue;
        }
        if let Some(spliced) = keep::splice_notes(orig, fresh) {
            pkg.replace(nname, spliced);
            pkg.replace(&opc::rels_path(nname), orig_rels.clone());
        }
    }
    keep::drop_unreachable(&mut pkg, names);
    Ok(pkg)
}

fn build_written(p: &Presentation, main_ct: &str, on: &mut dyn FnMut(&'static str, usize, usize) -> bool) -> Result<PackageOut, PptxError> {
    let source_names = p.source.get().map(|s| s.names.clone());
    let src_names = source_names.as_deref();
    let classic_comments = src_names.is_some_and(|n| n.classic_comments());
    let namer = keep::Namer::new(p);
    let p = sanitized(p, main_ct);
    let p: &Presentation = &p;
    let mut x = Exp {
        p,
        pkg: PackageOut::default(),
        media_parts: HashMap::new(),
        n_chart: 0,
        n_tags: 0,
        n_chartex: 0,
        n_kept: 0,
        slide_parts: HashMap::new(),
        kept_written: Default::default(),
        table_styles: vec![],
        placeholder: None,
        namer,
    };
    // WHIQ: masters, layouts, slides and notes keep the part names they had in the file.
    let mut master_names = vec![];
    let mut theme_names = vec![];
    let mut layout_names: HashMap<LayoutId, String> = HashMap::new();
    for m in &p.masters {
        master_names.push(x.namer.name(src_names.and_then(|n| n.masters.get(&m.id)), "ppt/slideMasters/slideMaster"));
        theme_names.push(x.namer.name(src_names.and_then(|n| n.themes.get(&m.id)), "ppt/theme/theme"));
        for l in &m.layouts {
            layout_names.insert(l.id, x.namer.name(src_names.and_then(|n| n.layouts.get(&l.id)), "ppt/slideLayouts/slideLayout"));
        }
    }
    for s in p.slides.iter() {
        x.slide_parts.insert(s.id, x.namer.name(src_names.and_then(|n| n.slides.get(&s.id)), "ppt/slides/slide"));
    }
    let mut notes_names: HashMap<deckcraft_model::SlideId, String> = HashMap::new();
    for s in p.slides.iter().filter(|s| writes_notes(p, s)) {
        notes_names.insert(s.id, x.namer.name(src_names.and_then(|n| n.notes.get(&s.id)), "ppt/notesSlides/notesSlide"));
    }
    let mut pres = Out::new("ppt/presentation.xml");
    // WHIQ: kept parts linked from the presentation take their own ids first (see the slides).
    let pres_renumbered = link_kept(&mut pres.rels, "ppt/presentation.xml", &p.kept_parts);
    let patched_p;
    let p: &Presentation = if pres_renumbered.is_empty() {
        p
    } else {
        let mut c = p.clone();
        c.raw_ext = c.raw_ext.as_deref().map(|r| renumber_refs(r, &pres_renumbered));
        patched_p = c;
        &patched_p
    };
    x.p = p;

    // Masters, themes and layouts.
    let mut master_rids = vec![];
    let mut layout_parts: HashMap<LayoutId, String> = HashMap::new();
    let mut big_id: u64 = 2_147_483_648;
    for (mi, m) in p.masters.iter().enumerate() {
        let mname = master_names.get(mi).cloned().unwrap_or_else(|| format!("ppt/slideMasters/slideMaster{}.xml", mi + 1));
        let tname = theme_names.get(mi).cloned().unwrap_or_else(|| format!("ppt/theme/theme{}.xml", mi + 1));
        let mut mo = Out::new(&mname);
        // WHIQ: a master's and a layout's legacy drawing comes along under its own id, like a
        // slide's kept parts (nothing in the XML names it by id: its objects find it by `spid`).
        link_kept(&mut mo.rels, &mname, &m.kept_parts);
        for k in m.kept_parts.iter().filter(|k| kept_name_ok(&k.name)) {
            write_kept(&mut x.pkg, &mut x.kept_written, k);
        }
        let mut lrids = vec![];
        for l in &m.layouts {
            let lname = layout_names.get(&l.id).cloned().unwrap_or_else(|| x.namer.name(None, "ppt/slideLayouts/slideLayout"));
            layout_parts.insert(l.id, lname.clone());
            let rid = mo.rels.add("slideLayout", &opc::relative(&mname, &lname), false);
            lrids.push(rid);
            let mut lo = Out::new(&lname);
            link_kept(&mut lo.rels, &lname, &l.kept_parts);
            for k in l.kept_parts.iter().filter(|k| kept_name_ok(&k.name)) {
                write_kept(&mut x.pkg, &mut x.kept_written, k);
            }
            lo.rels.add("slideMaster", &opc::relative(&lname, &mname), false);
            let xml = layout_xml(&mut x, &mut lo, l);
            x.pkg.xml_part(&lname, CT_LAYOUT, xml);
            x.pkg.rels(&lname, &lo.rels);
        }
        mo.rels.add("theme", &opc::relative(&mname, &tname), false);
        let mut to = Out::new(&tname);
        let txml = theme::theme_xml(&mut x, &mut to, &m.theme);
        x.pkg.xml_part(&tname, CT_THEME, txml);
        x.pkg.rels(&tname, &to.rels);
        let master_id = big_id;
        big_id += 1;
        let mut layout_ids = vec![];
        for rid in lrids {
            layout_ids.push((big_id, rid));
            big_id += 1;
        }
        let xml = master_xml(&mut x, &mut mo, m, &layout_ids);
        x.pkg.xml_part(&mname, CT_MASTER, xml);
        x.pkg.rels(&mname, &mo.rels);
        master_rids.push((master_id, pres.rels.add("slideMaster", &opc::relative("ppt/presentation.xml", &mname), false)));
    }

    // Notes master when a slide has notes, or the file already has one (its header and footer
    // live on the master, not on the notes slides).
    let nm_src = src_names.and_then(|n| n.notes_master.clone());
    let notes_master_name = nm_src.as_ref().map(|(m, _)| m.clone()).unwrap_or_else(|| "ppt/notesMasters/notesMaster1.xml".into());
    let notes_master = notes_master_name.as_str();
    let mut notes_master_rid = None;
    if let Some(nm) = notes_master_write(p) {
        let tname = x.namer.name(nm_src.as_ref().and_then(|(_, t)| t.as_ref()), "ppt/theme/theme");
        let mut no = Out::new(notes_master);
        no.rels.add("theme", &opc::relative(notes_master, &tname), false);
        let theme = nm.theme.or_else(|| p.masters.first().map(|m| m.theme.clone())).unwrap_or_default();
        let mut to = Out::new(&tname);
        let txml = theme::theme_xml(&mut x, &mut to, &theme);
        x.pkg.xml_part(&tname, CT_THEME, txml);
        x.pkg.rels(&tname, &to.rels);
        let mut w = W::new();
        root_open(&mut w, "p:notesMaster", A::new());
        csld(&mut w, &mut x, &mut no, "", nm.background.as_ref(), &nm.shapes, &[], &[]);
        clr_map(&mut w, &nm.color_map);
        dml::list_style(&mut w, &mut x, &mut no, "p:notesStyle", &nm.style);
        w.close("p:notesMaster");
        x.pkg.xml_part(notes_master, CT_NOTES_MASTER, w.finish());
        x.pkg.rels(notes_master, &no.rels);
        notes_master_rid = Some(pres.rels.add("notesMaster", &opc::relative("ppt/presentation.xml", notes_master), false));
    }

    // Handout master. Its header, footer, date and slide-number text live on this part; a deck
    // that has never had one does not gain an empty master on save.
    let hm_src = src_names.and_then(|n| n.handout_master.clone());
    let handout_name = hm_src.as_ref().map(|(m, _)| m.clone()).unwrap_or_else(|| "ppt/handoutMasters/handoutMaster1.xml".into());
    let handout_path = handout_name.as_str();
    let mut handout_rid = None;
    if let Some(hm) = p.handout_master.as_ref() {
        let tname = x.namer.name(hm_src.as_ref().and_then(|(_, t)| t.as_ref()), "ppt/theme/theme");
        let mut ho = Out::new(handout_path);
        ho.rels.add("theme", &opc::relative(handout_path, &tname), false);
        let mut to = Out::new(&tname);
        let txml = theme::theme_xml(&mut x, &mut to, &hm.theme);
        x.pkg.xml_part(&tname, CT_THEME, txml);
        x.pkg.rels(&tname, &to.rels);
        let mut w = W::new();
        root_open(&mut w, "p:handoutMaster", A::new());
        csld(&mut w, &mut x, &mut ho, &hm.name, hm.background.as_ref(), &hm.shapes, &[], &[]);
        clr_map(&mut w, &hm.color_map);
        w.close("p:handoutMaster");
        x.pkg.xml_part(handout_path, CT_HANDOUT_MASTER, w.finish());
        x.pkg.rels(handout_path, &ho.rels);
        handout_rid = Some(pres.rels.add("handoutMaster", &opc::relative("ppt/presentation.xml", handout_path), false));
    }

    // Comment authors.
    let mut authors: Vec<(String, String, u32)> = vec![];

    // Slides.
    let mut slide_rids = vec![];
    for (i, s) in p.slides.iter().enumerate() {
        if !on("writing slides", i, p.slides.len()) {
            return Err(PptxError::Write("cancelled".into()));
        }
        let sname = x.slide_parts.get(&s.id).cloned().unwrap_or_else(|| format!("ppt/slides/slide{}.xml", i + 1));
        let mut so = Out::new(&sname);
        // WHIQ: parts the slide linked that DeckCraft doesn't model are linked first, under their own
        // ids, so the writer's ids never take theirs; should one be taken all the same, the slide's
        // kept XML is renumbered with it.
        let renumbered = link_kept(&mut so.rels, &sname, &s.kept_parts);
        for k in s.kept_parts.iter().filter(|k| kept_name_ok(&k.name)) {
            write_kept(&mut x.pkg, &mut x.kept_written, k);
        }
        let patched;
        let s: &Slide = if renumbered.is_empty() {
            s
        } else {
            let mut c = s.as_ref().clone();
            c.raw_ext = c.raw_ext.as_deref().map(|r| renumber_refs(r, &renumbered));
            for k in &mut c.controls {
                k.xml = renumber_refs(&k.xml, &renumbered);
            }
            patched = c;
            &patched
        };
        if let Some(lp) = layout_parts.get(&s.layout) {
            so.rels.add("slideLayout", &opc::relative(&sname, lp), false);
        }
        if writes_notes(p, s) {
            let nname = notes_names.get(&s.id).cloned().unwrap_or_else(|| format!("ppt/notesSlides/notesSlide{}.xml", i + 1));
            so.rels.add("notesSlide", &opc::relative(&sname, &nname), false);
            let mut no = Out::new(&nname);
            no.rels.add("notesMaster", &opc::relative(&nname, notes_master), false);
            no.rels.add("slide", &opc::relative(&nname, &sname), false);
            let xml = notes_xml(&mut x, &mut no, &s.notes);
            x.pkg.xml_part(&nname, CT_NOTES, xml);
            x.pkg.rels(&nname, &no.rels);
        }
        let mut comment_rel = None;
        if !s.comments.is_empty() {
            // (item 29.8.2) the names the comment parts had in the file
            let had = src_names.and_then(|n| n.comments.get(&s.id));
            // WHIQ (point 138): one form of comments a file, as PowerPoint keeps it (the first comment decides): a deck whose comments
            // came classic is saved classic, replies threaded as PowerPoint 2013+ threads them; any other the modern threaded part
            // (issue #70: replies nest and the resolved state is kept). Both together, PowerPoint showed every comment twice.
            if classic_comments {
                let cname = x.namer.name(had.and_then(|h| h.0.as_ref()), "ppt/comments/comment");
                so.rels.add("comments", &opc::relative(&sname, &cname), false);
                x.pkg.xml_part(&cname, CT_COMMENTS, comments_xml(&s.comments, &mut authors));
            } else {
                let mname = x.namer.name(had.and_then(|h| h.1.as_ref()), "ppt/comments/modernComment");
                let rid = so.rels.add(RT_COMMENTS_MODERN, &opc::relative(&sname, &mname), false);
                x.pkg.xml_part(&mname, CT_COMMENTS_MODERN, modern_comments_xml(&s.comments, &mname, &mut authors));
                comment_rel = Some(rid);
            }
        }
        let xml = slide_xml(&mut x, &mut so, s, comment_rel.as_deref());
        x.pkg.xml_part(&sname, CT_SLIDE, xml);
        x.pkg.rels(&sname, &so.rels);
        slide_rids.push(pres.rels.add("slide", &opc::relative("ppt/presentation.xml", &sname), false));
    }
    if !authors.is_empty() && classic_comments {
        let had = src_names.map(|n| &n.comment_authors);
        let name_owned = match had.and_then(|h| h.0.as_ref()) {
            Some(o) => x.namer.name(Some(o), "ppt/commentAuthors"),
            None if x.namer.claim("ppt/commentAuthors.xml") => "ppt/commentAuthors.xml".to_string(),
            None => x.namer.name(None, "ppt/commentAuthors"),
        };
        let name = name_owned.as_str();
        let mut w = W::new();
        root_open(&mut w, "p:cmAuthorLst", A::new());
        for (i, (n, ini, last)) in authors.iter().enumerate() {
            w.empty("p:cmAuthor", A::new().a("id", i).a("name", n).a("initials", ini).a("lastIdx", last).a("clrIdx", i % 8));
        }
        w.close("p:cmAuthorLst");
        x.pkg.xml_part(name, CT_AUTHORS, w.finish());
        pres.rels.add("commentAuthors", &opc::relative("ppt/presentation.xml", name), false);
    }
    if !authors.is_empty() && !classic_comments {
        let had = src_names.map(|n| &n.comment_authors);
        // The modern authors part the threaded comments' authorId GUIDs point at.
        let mut w = W::new();
        w.open("p188:authorLst", A::new().a("xmlns:p188", NS_P188));
        for (n, ini, _) in authors.iter() {
            w.empty("p188:author", A::new().a("id", author_guid(n)).a("name", n).a("initials", ini).a("userId", "").a("providerId", "None"));
        }
        w.close("p188:authorLst");
        let modern = match had.and_then(|h| h.1.as_ref()) {
            Some(o) => x.namer.name(Some(o), "ppt/authors"),
            None if x.namer.claim("ppt/authors.xml") => "ppt/authors.xml".to_string(),
            None => x.namer.name(None, "ppt/authors"),
        };
        x.pkg.xml_part(&modern, CT_AUTHORS_MODERN, w.finish());
        pres.rels.add(RT_AUTHORS_MODERN, &opc::relative("ppt/presentation.xml", &modern), false);
    }

    // Presentation-level parts.
    let theme1 = theme_names.first().map(|t| opc::relative("ppt/presentation.xml", t)).unwrap_or_else(|| "theme/theme1.xml".into());
    pres.rels.add("theme", &theme1, false);
    pres.rels.add("presProps", "presProps.xml", false);
    pres.rels.add("viewProps", "viewProps.xml", false);
    pres.rels.add("tableStyles", "tableStyles.xml", false);
    x.pkg.xml_part("ppt/presProps.xml", CT_PRES_PROPS, pres_props_xml(p));
    x.pkg.xml_part("ppt/viewProps.xml", CT_VIEW_PROPS, view_props_xml(p));
    let ts = crate::tables::table_styles_xml(&x.table_styles, &p.table_styles);
    x.pkg.xml_part("ppt/tableStyles.xml", CT_TABLE_STYLES, ts);
    let pxml = presentation_xml(&mut x, &mut pres, &master_rids, notes_master_rid.as_deref(), handout_rid.as_deref(), &slide_rids);
    x.pkg.xml_part("ppt/presentation.xml", main_ct, pxml);
    // Kept parts never replace a part the writer makes (WHIQ: parts under ppt/ are kept too, when
    // the writer made no part of that name).
    // (WHIQ: a part a slide kept too is written once and linked from both.)
    let kept: Vec<_> = p
        .kept_parts
        .iter()
        .filter(|k| {
            let n = k.name.to_ascii_lowercase();
            kept_name_ok(&n)
                && !(n.starts_with("ppt/") && x.pkg.has(&n) && !x.kept_written.contains(&n))
                && !n.starts_with("ppt/presentation.xml")
                && n != "ppt/_rels/presentation.xml.rels"
        })
        .collect();
    for k in kept.iter().filter(|k| !k.rel_type.is_empty() && !k.from_root && k.rel_id.is_empty()) {
        pres.rels.add_new(&k.rel_type, &opc::relative("ppt/presentation.xml", &k.name), false);
    }
    x.pkg.rels("ppt/presentation.xml", &pres.rels);
    for k in &kept {
        write_kept(&mut x.pkg, &mut x.kept_written, k);
    }

    // Document properties and package relationships.
    // WHIQ: a file's own document properties are kept, with what changed set; its thumbnail too.
    let then_props = p.source.get().and_then(|s| s.pristine.as_ref()).map(|q| &q.props);
    let (core_name, core_bytes) = match src_names.and_then(|n| n.core.as_ref()) {
        Some((name, b)) => match keep::core_xml(b, &p.props, then_props) {
            Some(x) => (name.clone(), x),
            None => ("docProps/core.xml".to_string(), core_xml(p)),
        },
        None => ("docProps/core.xml".to_string(), core_xml(p)),
    };
    let (app_name, app_bytes) = match src_names.and_then(|n| n.app.as_ref()) {
        Some((name, b)) => match keep::app_xml(b, p, then_props) {
            Some(x) => (name.clone(), x),
            None => ("docProps/app.xml".to_string(), app_xml(p)),
        },
        None => ("docProps/app.xml".to_string(), app_xml(p)),
    };
    x.pkg.xml_part(&core_name, CT_CORE, core_bytes);
    x.pkg.xml_part(&app_name, CT_APP, app_bytes);
    let mut root = RelsOut::default();
    root.add("officeDocument", "ppt/presentation.xml", false);
    root.add(opc::RT_CORE, &core_name, false);
    root.add("extended-properties", &app_name, false);
    if let Some((name, ct, bytes)) = src_names.and_then(|n| n.thumbnail.as_ref())
        && !x.pkg.has(name)
    {
        x.pkg.typed(name, ct, bytes.clone(), false);
        root.add("http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail", name, false);
    }
    for k in kept.iter().filter(|k| !k.rel_type.is_empty() && k.from_root) {
        root.add_new(&k.rel_type, &k.name, false);
    }
    x.pkg.rels("", &root);
    Ok(x.pkg)
}

/// WHIQ: a media item may keep the name it had in its file: a picture, media or embedded object
/// part (`ppt/media/…`, `ppt/embeddings/…`), never a name the writer gives other parts.
fn media_name_ok(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    (n.starts_with("ppt/media/") || n.starts_with("ppt/embeddings/"))
        && !n.contains("..")
        && !n.ends_with(".rels")
        && !n.contains("/_rels/")
        && n.rsplit('/').next().is_some_and(|f| !f.is_empty())
}

/// A kept part may be written at this name: inside the package, not one the writer always makes.
fn kept_name_ok(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    !n.is_empty()
        && !n.contains("..")
        && !n.starts_with('/')
        && !n.starts_with("docprops/core")
        && !n.starts_with("docprops/app")
        && !n.starts_with("[content_types]")
        && n != "_rels/.rels"
}

/// WHIQ: link the kept parts that carry a relationship from `holder`, under their original ids
/// where free. Returns (old id, new id) for each one that had to be renumbered.
fn link_kept(rels: &mut opc::RelsOut, holder: &str, kept: &[deckcraft_model::KeptPart]) -> Vec<(String, String)> {
    let mut renumbered = vec![];
    // Parts kept without an id of their own (custom XML…) are linked later, under fresh ids.
    let linkable: Vec<&deckcraft_model::KeptPart> =
        kept.iter().filter(|k| !k.rel_type.is_empty() && !k.rel_id.is_empty() && !k.from_root && kept_name_ok(&k.name)).collect();
    let taken = |rels: &opc::RelsOut, id: &str| rels.items.iter().any(|i| i.0 == id);
    // First every kept id that is free, then new ids (past all of those) for the ones taken.
    let (free, clash): (Vec<_>, Vec<_>) = linkable.into_iter().partition(|k| !taken(rels, &k.rel_id));
    for k in free {
        rels.add_with_id(&k.rel_id, &k.rel_type, &opc::relative(holder, &k.name));
    }
    for k in clash {
        let id = rels.add_with_id("", &k.rel_type, &opc::relative(holder, &k.name));
        renumbered.push((k.rel_id.clone(), id));
    }
    renumbered
}

/// WHIQ: `xml` with every relationship-id attribute value in `map` (old → new) replaced, all at
/// once (an id renumbered to another's old id is not renumbered twice).
pub(crate) fn renumber_refs(xml: &str, map: &[(String, String)]) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(i) = rest.find('"') {
        let (head, tail) = rest.split_at(i + 1);
        out.push_str(head);
        let Some(j) = tail.find('"') else {
            rest = tail;
            break;
        };
        let value = tail.get(..j).unwrap_or_default();
        // Only attribute values of relationship-id attributes (`r:id="…"`, `r:embed="…"`…).
        let attr = head.trim_end_matches('"').trim_end_matches('=').rsplit([' ', '<', '\t', '\n', '\r']).next().unwrap_or("");
        match map.iter().find(|(o, _)| o == value).filter(|_| crate::read::is_rel_attr(attr, value)) {
            Some((_, new)) => out.push_str(new),
            None => out.push_str(value),
        }
        out.push('"');
        rest = tail.get(j + 1..).unwrap_or_default();
    }
    out.push_str(rest);
    out
}

/// WHIQ: write a kept part once (two slides, or a slide and the deck, may keep the same one);
/// never over a part the writer made.
fn write_kept(pkg: &mut opc::PackageOut, written: &mut std::collections::HashSet<String>, k: &deckcraft_model::KeptPart) {
    if pkg.has(&k.name) {
        return;
    }
    written.insert(k.name.to_ascii_lowercase());
    let data = if k.bytes.is_empty() { k.xml.clone().into_bytes() } else { k.bytes.clone() };
    if k.content_type.is_empty() {
        pkg.raw(&k.name, data);
    } else {
        pkg.xml_part(&k.name, &k.content_type, data);
    }
}

fn layout_xml(x: &mut Exp, o: &mut Out, l: &Layout) -> Vec<u8> {
    let mut w = W::new();
    root_open(
        &mut w,
        "p:sldLayout",
        A::new().o("showMasterSp", (!l.show_master_shapes).then_some("0")).a("type", l.kind.xml()).t("preserve", l.preserve),
    );
    csld(&mut w, x, o, &l.name, l.background.as_ref(), &l.shapes, &[], &[]);
    clr_map_ovr(&mut w, l.color_map.as_deref());
    ext_list(&mut w, ext_children(l.raw_ext.as_deref()).as_deref());
    w.close("p:sldLayout");
    w.finish()
}

fn master_xml(x: &mut Exp, o: &mut Out, m: &Master, layouts: &[(u64, String)]) -> Vec<u8> {
    let mut w = W::new();
    root_open(&mut w, "p:sldMaster", A::new().t("preserve", m.preserve));
    csld(&mut w, x, o, &m.name, m.background.as_ref(), &m.shapes, &[], &[]);
    clr_map(&mut w, &m.color_map);
    w.open0("p:sldLayoutIdLst");
    for (id, rid) in layouts {
        w.empty("p:sldLayoutId", A::new().a("id", id).a("r:id", rid));
    }
    w.close("p:sldLayoutIdLst");
    w.open0("p:txStyles");
    let (dt, db, dother) = defaults::master_styles();
    let pick = |s: &deckcraft_model::text::ListStyle, d: deckcraft_model::text::ListStyle| if s.is_empty() { d } else { s.clone() };
    dml::list_style(&mut w, x, o, "p:titleStyle", &pick(&m.title_style, dt));
    dml::list_style(&mut w, x, o, "p:bodyStyle", &pick(&m.body_style, db));
    dml::list_style(&mut w, x, o, "p:otherStyle", &pick(&m.other_style, dother));
    w.close("p:txStyles");
    ext_list(&mut w, ext_children(m.raw_ext.as_deref()).as_deref());
    w.close("p:sldMaster");
    w.finish()
}

fn slide_xml(x: &mut Exp, o: &mut Out, s: &Slide, comment_rel: Option<&str>) -> Vec<u8> {
    let mut w = W::new();
    root_open(&mut w, "p:sld", A::new().o("showMasterSp", (!s.show_master_shapes).then_some("0")).o("show", s.hidden.then_some("0")));
    let ids = csld(&mut w, x, o, &s.name, s.background.as_ref(), &s.shapes, &s.tags, &s.controls);
    clr_map_ovr(&mut w, s.color_map.as_deref());
    if let Some(t) = &s.transition {
        timing::transition(&mut w, x, o, t);
    }
    if !s.animations.is_empty() {
        timing::timing(&mut w, x, &s.animations, &s.shapes, &ids);
    }
    slide_ext_list(&mut w, s.raw_ext.as_deref(), comment_rel);
    w.close("p:sld");
    w.finish()
}

fn notes_xml(x: &mut Exp, o: &mut Out, notes: &TextBody) -> Vec<u8> {
    let mut w = W::new();
    root_open(&mut w, "p:notes", A::new());
    let img = Shape {
        id: ShapeId(2),
        name: "Slide Image Placeholder 1".into(),
        ph: Some(Placeholder { kind: PhType::SlideImage, ..Default::default() }),
        ..Default::default()
    };
    let mut tb = notes.clone();
    tb.body = Default::default();
    let body = Shape {
        id: ShapeId(3),
        name: "Notes Placeholder 2".into(),
        ph: Some(Placeholder { kind: PhType::Body, idx: 1, ..Default::default() }),
        text: Some(tb),
        ..Default::default()
    };
    csld(&mut w, x, o, "", None, &[img, body], &[], &[]);
    w.open0("p:clrMapOvr");
    w.empty0("a:masterClrMapping");
    w.close("p:clrMapOvr");
    w.close("p:notes");
    w.finish()
}

fn comments_xml(list: &[Comment], authors: &mut Vec<(String, String, u32)>) -> Vec<u8> {
    let mut w = W::new();
    root_open(&mut w, "p:cmLst", A::new());
    // (item 76: every comment and reply — they were 10,000 and 1,000.) WHIQ (point 138): a reply is a comment of its own naming its
    // parent (p15:threadingInfo, as PowerPoint 2013+ threads a classic comment's replies), the parent by its author and number.
    fn one(w: &mut W, c: &Comment, parent: Option<(usize, u32)>, authors: &mut Vec<(String, String, u32)>) {
        let ai = author_slot(c, authors);
        let idx = match authors.get_mut(ai) {
            Some(a) => {
                a.2 += 1;
                a.2
            }
            None => 1,
        };
        let dt = if valid_date(&c.date) { c.date.clone() } else { "2024-01-01T00:00:00.000".into() };
        w.open("p:cm", A::new().a("authorId", ai).a("dt", dt).a("idx", idx));
        let pos = |v: f64| if v.is_finite() { (v * 8.0).round().clamp(0.0, 1.0e9) as i64 } else { 0 };
        w.empty("p:pos", A::new().a("x", pos(c.x)).a("y", pos(c.y)));
        w.elt("p:text", &c.text);
        if let Some((pa, pi)) = parent {
            w.open0("p:extLst");
            w.open("p:ext", A::new().a("uri", "{C676402C-5697-4E1C-873F-D02D1690AC5C}"));
            w.open("p15:threadingInfo", A::new().a("xmlns:p15", NS_P15).a("timeZoneBias", 0));
            w.empty("p15:parentCm", A::new().a("authorId", pa).a("idx", pi));
            w.close("p15:threadingInfo");
            w.close("p:ext");
            w.close("p:extLst");
        }
        w.close("p:cm");
        for r in c.replies.iter() {
            one(w, r, Some((ai, idx)), authors);
        }
    }
    for c in list.iter() {
        one(&mut w, c, None, authors);
    }
    w.close("p:cmLst");
    w.finish()
}

/// The author's slot in the shared bucket list, adding them on first use. Legacy parts index the
/// list by number, the modern authors part gives every slot a GUID.
fn author_slot(c: &Comment, authors: &mut Vec<(String, String, u32)>) -> usize {
    let author = if c.author.is_empty() { "Author".to_string() } else { c.author.clone() };
    match authors.iter().position(|(n, _, _)| *n == author) {
        Some(i) => i,
        None => {
            let ini = if c.initials.is_empty() { author.chars().filter(|ch| ch.is_alphabetic()).take(2).collect() } else { c.initials.clone() };
            authors.push((author.clone(), ini, 0));
            authors.len() - 1
        }
    }
}

/// The modern (p188) threaded-comment part: replies nest and the resolved state is kept, which
/// the flattened legacy part cannot express (issue #70).
fn modern_comments_xml(list: &[Comment], part: &str, authors: &mut Vec<(String, String, u32)>) -> Vec<u8> {
    let mut w = W::new();
    w.open("p188:cmLst", A::new().a("xmlns:p188", NS_P188).a("xmlns:a", NS_A).a("xmlns:r", NS_R));
    for (ti, c) in list.iter().enumerate() {
        modern_comment(&mut w, c, part, ti, authors, 0);
    }
    w.close("p188:cmLst");
    w.finish()
}

fn modern_comment(w: &mut W, c: &Comment, part: &str, ti: usize, authors: &mut Vec<(String, String, u32)>, depth: usize) {
    let ai = author_slot(c, authors);
    let author = authors.get(ai).map(|(n, _, _)| n.clone()).unwrap_or_default();
    let dt = if valid_date(&c.date) { c.date.clone() } else { "2024-01-01T00:00:00.000".into() };
    let mut a = A::new().a("id", crate::tables::guid(&format!("deckcraft-comment:{part}:{ti}"))).a("authorId", author_guid(&author)).a("created", dt);
    if c.resolved {
        a = a.a("status", "resolved");
    }
    w.open("p188:cm", a);
    w.empty0("p188:unknownAnchor");
    let emu = |v: f64| if v.is_finite() { (v * 12_700.0).round().clamp(0.0, 1.0e9) as i64 } else { 0 };
    w.empty("p188:pos", A::new().a("x", emu(c.x)).a("y", emu(c.y)));
    // (the reader's 4 levels of replies, marked there; deeper ones are not saved, said — item 76 review)
    if depth >= 4 && !c.replies.is_empty() {
        deckcraft_geom::limits::hit("pptx-reply-depth-write", || {
            "comment replies nested deeper than 4 levels were not saved (PowerPoint's replies are one level)".to_string()
        });
    }
    if depth < 4 && !c.replies.is_empty() {
        w.open0("p188:replyLst");
        for (ri, r) in c.replies.iter().enumerate() {
            let ri_ai = author_slot(r, authors);
            let r_author = authors.get(ri_ai).map(|(n, _, _)| n.clone()).unwrap_or_default();
            let rdt = if valid_date(&r.date) { r.date.clone() } else { "2024-01-01T00:00:00.000".into() };
            let mut ra = A::new()
                .a("id", crate::tables::guid(&format!("deckcraft-comment:{part}:{ti}:{ri}")))
                .a("authorId", author_guid(&r_author))
                .a("created", rdt);
            if r.resolved {
                ra = ra.a("status", "resolved");
            }
            w.open("p188:reply", ra);
            tx_body(w, &r.text);
            w.close("p188:reply");
        }
        w.close("p188:replyLst");
    }
    tx_body(w, &c.text);
    w.close("p188:cm");
}

/// An `a:txBody` with one paragraph per line, the shape the reader re-joins with `\n`.
fn tx_body(w: &mut W, text: &str) {
    w.open0("p188:txBody");
    w.empty0("a:bodyPr");
    for line in text.split('\n') {
        w.open0("a:p");
        w.open0("a:r");
        w.empty("a:rPr", A::new().a("lang", "en-US"));
        w.elt("a:t", line);
        w.close("a:r");
        w.close("a:p");
    }
    w.close("p188:txBody");
}

/// The modern author id for a name: the same GUID the authors part writes.
fn author_guid(name: &str) -> String {
    crate::tables::guid(&format!("deckcraft-comment-author:{name}"))
}

/// Sections with every slide in exactly one section, in slide order.
fn section_slides(p: &Presentation) -> Vec<(String, Vec<usize>)> {
    let mut out: Vec<(String, Vec<usize>)> = p.sections.iter().map(|s| (s.name.clone(), vec![])).collect();
    if out.is_empty() {
        return out;
    }
    let mut cur = 0usize;
    for (i, s) in p.slides.iter().enumerate() {
        if let Some(k) = p.sections.iter().position(|sec| sec.slides.contains(&s.id))
            && k >= cur
        {
            cur = k;
        }
        if let Some(sec) = out.get_mut(cur) {
            sec.1.push(i);
        }
    }
    out
}

/// One embedded typeface, with the relationship id of each face that had bytes.
struct WrittenFont {
    typeface: String,
    panose: Option<String>,
    pitch_family: Option<u8>,
    charset: Option<u8>,
    regular: Option<String>,
    bold: Option<String>,
    italic: Option<String>,
    bold_italic: Option<String>,
}

impl WrittenFont {
    fn any(&self) -> bool {
        self.regular.is_some() || self.bold.is_some() || self.italic.is_some() || self.bold_italic.is_some()
    }
}

/// Font parts for `p:embeddedFontLst`. One part per distinct media item, named `ppt/fonts/fontN.fntdata`.
fn write_embedded_fonts(x: &mut Exp, o: &mut Out) -> Vec<WrittenFont> {
    struct Plan {
        typeface: String,
        panose: Option<String>,
        pitch_family: Option<u8>,
        charset: Option<u8>,
        regular: Option<MediaId>,
        bold: Option<MediaId>,
        italic: Option<MediaId>,
        bold_italic: Option<MediaId>,
    }
    let mut plans = Vec::new();
    for font in x.p.embedded_fonts.iter() {
        // (item 76: every embedded font, its whole name — they were 64 and 255 characters)
        let typeface = font.typeface.trim();
        if typeface.is_empty() {
            continue;
        }
        plans.push(Plan {
            typeface: typeface.to_string(),
            panose: font.panose.clone().filter(|s| s.len() == 20 && s.chars().all(|c| c.is_ascii_hexdigit())),
            pitch_family: font.pitch_family,
            charset: font.charset,
            regular: font.regular,
            bold: font.bold,
            italic: font.italic,
            bold_italic: font.bold_italic,
        });
    }
    let mut seen_part: HashMap<MediaId, String> = HashMap::new();
    let mut n = 0u32;
    let mut rel = |x: &mut Exp, o: &mut Out, id: Option<MediaId>| -> Option<String> {
        let id = id?;
        if let Some(rid) = seen_part.get(&id) {
            return Some(rid.clone());
        }
        let m = x.p.media(id)?;
        if m.data.is_empty() || m.data.len() > 32 * 1024 * 1024 {
            return None;
        }
        let bytes = opc::PartData::Shared(Arc::clone(&m.data));
        n = n.saturating_add(1);
        let name = format!("ppt/fonts/font{n}.fntdata");
        x.pkg.binary(&name, "application/x-fontdata", bytes);
        let rid = o.rels.add("font", &opc::relative("ppt/presentation.xml", &name), false);
        seen_part.insert(id, rid.clone());
        Some(rid)
    };
    let mut seen_face = Vec::new();
    let mut out = Vec::new();
    for font in plans {
        let written = WrittenFont {
            typeface: font.typeface,
            panose: font.panose,
            pitch_family: font.pitch_family,
            charset: font.charset,
            regular: rel(x, o, font.regular),
            bold: rel(x, o, font.bold),
            italic: rel(x, o, font.italic),
            bold_italic: rel(x, o, font.bold_italic),
        };
        if written.any() && !seen_face.iter().any(|s| s == &written.typeface) {
            seen_face.push(written.typeface.clone());
            out.push(written);
        }
    }
    out
}

fn presentation_xml(x: &mut Exp, o: &mut Out, masters: &[(u64, String)], notes: Option<&str>, handout: Option<&str>, slides: &[String]) -> Vec<u8> {
    let fonts = write_embedded_fonts(x, o);
    let p = x.p;
    let mut w = W::new();
    let first = (p.first_slide_number != 1).then_some(p.first_slide_number.min(9999));
    root_open(&mut w, "p:presentation", A::new().a("saveSubsetFonts", 1).t("embedTrueTypeFonts", !fonts.is_empty()).o("firstSlideNum", first));
    w.open0("p:sldMasterIdLst");
    for (id, rid) in masters {
        w.empty("p:sldMasterId", A::new().a("id", id).a("r:id", rid));
    }
    w.close("p:sldMasterIdLst");
    if let Some(n) = notes {
        w.open0("p:notesMasterIdLst");
        w.empty("p:notesMasterId", A::new().a("r:id", n));
        w.close("p:notesMasterIdLst");
    }
    if let Some(h) = handout {
        w.open0("p:handoutMasterIdLst");
        w.empty("p:handoutMasterId", A::new().a("r:id", h));
        w.close("p:handoutMasterIdLst");
    }
    if !slides.is_empty() {
        w.open0("p:sldIdLst");
        for (i, rid) in slides.iter().enumerate() {
            w.empty("p:sldId", A::new().a("id", 256 + i).a("r:id", rid));
        }
        w.close("p:sldIdLst");
    }
    let clamp = |v: f64| dml::emu(v).clamp(914_400, 51_206_400);
    w.empty("p:sldSz", A::new().a("cx", clamp(p.slide_size.width)).a("cy", clamp(p.slide_size.height)));
    w.empty("p:notesSz", A::new().a("cx", dml::emu_pos(p.notes_size.width).max(1)).a("cy", dml::emu_pos(p.notes_size.height).max(1)));
    if !fonts.is_empty() {
        w.open0("p:embeddedFontLst");
        for f in &fonts {
            w.open0("p:embeddedFont");
            w.empty(
                "p:font",
                A::new().a("typeface", &f.typeface).o("panose", f.panose.clone()).o("pitchFamily", f.pitch_family).o("charset", f.charset),
            );
            for (tag, rid) in [("p:regular", &f.regular), ("p:bold", &f.bold), ("p:italic", &f.italic), ("p:boldItalic", &f.bold_italic)] {
                if let Some(rid) = rid {
                    w.empty(tag, A::new().a("r:id", rid));
                }
            }
            w.close("p:embeddedFont");
        }
        w.close("p:embeddedFontLst");
    }
    if !p.custom_shows.is_empty() {
        w.open0("p:custShowLst");
        for (i, cs) in p.custom_shows.iter().enumerate() {
            w.open("p:custShow", A::new().a("name", &cs.name).a("id", i));
            w.open0("p:sldLst");
            for sid in &cs.slides {
                if let Some(part) = x.slide_parts.get(sid).cloned() {
                    let rid = o.rels.add("slide", &opc::relative("ppt/presentation.xml", &part), false);
                    w.empty("p:sld", A::new().a("r:id", rid));
                }
            }
            w.close("p:sldLst");
            w.close("p:custShow");
        }
        w.close("p:custShowLst");
    }
    cust_data(&mut w, x, o, &p.tags);
    let dts = if p.default_text_style.is_empty() { defaults::default_text_style() } else { p.default_text_style.clone() };
    dml::list_style(&mut w, x, o, "p:defaultTextStyle", &dts);
    let sections = section_slides(p);
    let raw = p.raw_ext.as_deref().filter(|r| !r.trim().is_empty());
    if !sections.is_empty() || raw.is_some() {
        let mut inner = W::frag();
        if !sections.is_empty() {
            inner.open("p:ext", A::new().a("uri", crate::SECTION_EXT_URI));
            inner.open("p14:sectionLst", A::new().a("xmlns:p14", NS_P14));
            for (i, (name, list)) in sections.iter().enumerate() {
                inner.open("p14:section", A::new().a("name", name).a("id", crate::tables::guid(&format!("section:{i}:{name}"))));
                inner.open0("p14:sldIdLst");
                for si in list {
                    inner.empty("p14:sldId", A::new().a("id", 256 + si));
                }
                inner.close("p14:sldIdLst");
                inner.close("p14:section");
            }
            inner.close("p14:sectionLst");
            inner.close("p:ext");
        }
        if let Some(r) = raw {
            inner.raw(r);
        }
        ext_list(&mut w, Some(&inner.s));
    }
    w.close("p:presentation");
    w.finish()
}

fn pres_props_xml(p: &Presentation) -> Vec<u8> {
    let s = &p.show;
    let mut w = W::new();
    root_open(&mut w, "p:presentationPr", A::new());
    w.open(
        "p:showPr",
        A::new()
            .t("loop", s.loop_until_esc)
            .a("showNarration", if s.without_narration { 0 } else { 1 })
            .o("showAnimation", s.without_animation.then_some("0"))
            .o("useTimings", (!s.use_timings).then_some("0")),
    );
    match s.show_type.as_str() {
        "browsed" => w.empty("p:browse", A::new()),
        "kiosk" => w.empty("p:kiosk", A::new()),
        _ => w.empty0("p:present"),
    }
    let custom = s.custom_show.as_ref().and_then(|n| p.custom_shows.iter().position(|c| c.name == *n));
    match (custom, s.range) {
        (Some(i), _) => w.empty("p:custShow", A::new().a("id", i)),
        (None, Some((a, b))) => w.empty("p:sldRg", A::new().a("st", a.max(1)).a("end", b.max(a).max(1))),
        _ => w.empty0("p:sldAll"),
    }
    w.open0("p:penClr");
    w.val("a:srgbClr", s.pen_color.hex());
    w.close("p:penClr");
    w.close("p:showPr");
    w.close("p:presentationPr");
    w.finish()
}

fn view_props_xml(p: &Presentation) -> Vec<u8> {
    let mut w = W::new();
    root_open(&mut w, "p:viewPr", A::new());
    w.open0("p:normalViewPr");
    w.empty("p:restoredLeft", A::new().a("sz", 15620));
    w.empty("p:restoredTop", A::new().a("sz", 94660));
    w.close("p:normalViewPr");
    if !p.guides.is_empty() {
        // Drawing guides; `pos` is in eighths of a point (576 per inch).
        w.open0("p:slideViewPr");
        w.open0("p:cSldViewPr");
        w.open0("p:cViewPr");
        w.open0("p:scale");
        w.empty("a:sx", A::new().a("n", 100).a("d", 100));
        w.empty("a:sy", A::new().a("n", 100).a("d", 100));
        w.close("p:scale");
        w.empty("p:origin", A::new().a("x", 0).a("y", 0));
        w.close("p:cViewPr");
        w.open0("p:guideLst");
        for g in &p.guides {
            let pos = (g.pos * 8.0).round().clamp(-1.0e9, 1.0e9) as i64;
            let a = if g.vertical { A::new().a("pos", pos) } else { A::new().a("orient", "horz").a("pos", pos) };
            w.empty("p:guide", a);
        }
        w.close("p:guideLst");
        w.close("p:cSldViewPr");
        w.close("p:slideViewPr");
    }
    w.empty("p:gridSpacing", A::new().a("cx", 76200).a("cy", 76200));
    w.close("p:viewPr");
    w.finish()
}

fn core_xml(p: &Presentation) -> Vec<u8> {
    let pr = &p.props;
    let mut w = W::new();
    w.open(
        "cp:coreProperties",
        A::new()
            .a("xmlns:cp", "http://schemas.openxmlformats.org/package/2006/metadata/core-properties")
            .a("xmlns:dc", "http://purl.org/dc/elements/1.1/")
            .a("xmlns:dcterms", "http://purl.org/dc/terms/")
            .a("xmlns:dcmitype", "http://purl.org/dc/dcmitype/")
            .a("xmlns:xsi", "http://www.w3.org/2001/XMLSchema-instance"),
    );
    for (tag, v) in [
        ("dc:title", &pr.title),
        ("dc:subject", &pr.subject),
        ("dc:creator", &pr.author),
        ("cp:keywords", &pr.keywords),
        ("dc:description", &pr.comments),
        ("cp:category", &pr.category),
        ("cp:lastModifiedBy", &pr.last_modified_by),
    ] {
        if !v.is_empty() {
            w.elt(tag, v);
        }
    }
    if pr.revision > 0 {
        w.elt("cp:revision", &pr.revision.to_string());
    }
    for (tag, v) in [("dcterms:created", &pr.created), ("dcterms:modified", &pr.modified)] {
        if valid_date(v) {
            w.open(tag, A::new().a("xsi:type", "dcterms:W3CDTF"));
            w.text(v);
            w.close(tag);
        }
    }
    w.close("cp:coreProperties");
    w.finish()
}

fn app_xml(p: &Presentation) -> Vec<u8> {
    let mut w = W::new();
    w.open(
        "Properties",
        A::new()
            .a("xmlns", "http://schemas.openxmlformats.org/officeDocument/2006/extended-properties")
            .a("xmlns:vt", "http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes"),
    );
    w.elt("Application", "DeckCraft");
    w.elt("Slides", &p.slides.len().to_string());
    w.elt("Notes", &p.slides.iter().filter(|s| writes_notes(p, s)).count().to_string());
    w.elt("HiddenSlides", &p.slides.iter().filter(|s| s.hidden).count().to_string());
    if !p.props.company.is_empty() {
        w.elt("Company", &p.props.company);
    }
    w.close("Properties");
    w.finish()
}

#[cfg(test)]
mod kept_id_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// WHIQ: a kept part whose id the writer already gave out is linked under a new one, and the
    /// kept XML that pointed at the old id is renumbered with it (all at once: no chains).
    #[test]
    fn a_taken_kept_id_is_renumbered_with_the_xml_that_names_it() {
        let mut rels = opc::RelsOut::default();
        rels.add("slideLayout", "../slideLayouts/slideLayout1.xml", false); // rId1
        let kept = vec![
            deckcraft_model::KeptPart { name: "ppt/x/a.xml".into(), rel_type: "urn:a".into(), rel_id: "rId1".into(), ..Default::default() },
            deckcraft_model::KeptPart { name: "ppt/x/b.xml".into(), rel_type: "urn:b".into(), rel_id: "rId2".into(), ..Default::default() },
        ];
        let map = link_kept(&mut rels, "ppt/slides/slide1.xml", &kept);
        assert_eq!(map.len(), 1);
        let (old, new) = map.first().unwrap();
        assert_eq!(old, "rId1");
        assert_ne!(new, "rId1");
        assert_ne!(new, "rId2", "never another kept part's id");
        let xml = r#"<p:ext uri="{X}"><a:t r:id="rId1" val="rId1"/><b:t r:embed="rId2"/></p:ext>"#;
        let out = renumber_refs(xml, &map);
        assert!(out.contains(&format!(r#"r:id="{new}""#)), "{out}");
        assert!(out.contains(r#"val="rId1""#), "only relationship attributes change: {out}");
        assert!(out.contains(r#"r:embed="rId2""#), "{out}");
        let ids: Vec<&String> = rels.items.iter().map(|i| &i.0).collect();
        let mut unique = ids.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(ids.len(), unique.len(), "ids stay unique: {ids:?}");
    }
}
