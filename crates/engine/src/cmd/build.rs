//! WHIQ: the platform's overlay vocabulary on pictures (rectangles, ellipses, lines, freeform paths,
//! dashed and arrowed strokes, text labels, all in percentages of the picture box), and theme
//! adoption from a company template with its masters and layouts.

use std::sync::Arc;

use deckcraft_color::{ColorTransform, Rgba};
use deckcraft_geom::Xfrm;
use deckcraft_model::style::{Dash, LineEnd};
use deckcraft_model::text::{Align, Anchor, AutoFit, Bullet, ParaProps, Paragraph, Run, RunProps, TextBody};
use deckcraft_model::{ColorRef, CustomPath, Fill, Geom, LayoutId, LayoutType, Line, Presentation, Shape, ShapeId, ShapeKind};
use serde_json::{Value, json};

use super::*;
use crate::{EngineError, Result, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "picture.overlay",
            "Picture Overlays",
            [],
            None,
            "{id?: picture (else the selected one), overlays: [{kind: rect|ellipse|line|text|path, x, y, w, h (percent of the picture box), color, label, points, dashed, arrow: end|both, filled, relativeTo?}] | rows: [[shape, x, y, w, h, colour, label, points?, style?]], relativeTo?: box|image} → {ids}",
            has_slide,
            picture_overlay
        ),
        cmd!(
            "design.adoptTemplate",
            "Use Company Template",
            ["Design", "Themes"],
            None,
            "{path} — take the theme (colours, fonts), masters and layouts of a .pptx/.potx; each slide moves to the template layout of the same kind",
            has_doc,
            adopt_template
        ),
    ]
}

// ── theme ────────────────────────────────────────────────────────────────────────────────────

/// The platform's deck palette: hex colours and two font families.
#[derive(Clone, Debug, PartialEq)]
pub struct DeckTheme {
    pub name: String,
    pub bg: Rgba,
    pub text: Rgba,
    pub heading: Rgba,
    pub muted: Rgba,
    pub accent: Rgba,
    pub accent2: Rgba,
    pub table_head_bg: Rgba,
    pub table_head_text: Rgba,
    pub band_bg: Rgba,
    pub band_text: Rgba,
    pub font_head: String,
    pub font_body: String,
}

fn hex(s: &str) -> Rgba {
    Rgba::from_hex(s).unwrap_or(Rgba::BLACK)
}

/// The base an overlay's colours and fonts start from before a deck's own theme is read: the platform's corporate palette.
/// Fonts are open families (AGENTS.md §1).
fn corporate() -> DeckTheme {
    let c = ["FFFFFF", "1C1C1C", "0F2E4C", "6B7280", "1F6FB2", "C8842A", "0F2E4C", "FFFFFF", "0F2E4C", "FFFFFF"];
    DeckTheme {
        name: "corporate".into(),
        bg: hex(c[0]),
        text: hex(c[1]),
        heading: hex(c[2]),
        muted: hex(c[3]),
        accent: hex(c[4]),
        accent2: hex(c[5]),
        table_head_bg: hex(c[6]),
        table_head_text: hex(c[7]),
        band_bg: hex(c[8]),
        band_text: hex(c[9]),
        font_head: "Inter".into(),
        font_body: "Inter".into(),
    }
}

fn is_dark(c: Rgba) -> bool {
    (0.2126 * f64::from(c.r) + 0.7152 * f64::from(c.g) + 0.0722 * f64::from(c.b)) / 255.0 < 0.5
}

/// A deck's own palette, as an overlay takes it: lt1 background, dk1 text, dk2 headings,
/// accent1/accent2, readable contrast forced, major/minor fonts.
pub fn theme_of_template(p: &Presentation) -> DeckTheme {
    use deckcraft_color::SchemeSlot as S;
    let mut t = corporate();
    let Some(m) = p.masters.first() else { return t };
    let c = &m.theme.colors;
    t.name = format!("template({})", m.theme.name);
    t.bg = c.get(S::Lt1);
    t.text = c.get(S::Dk1);
    t.heading = c.get(S::Dk2);
    t.accent = c.get(S::Accent1);
    t.accent2 = c.get(S::Accent2);
    t.table_head_bg = t.accent;
    t.table_head_text = if is_dark(t.accent) { Rgba::WHITE } else { Rgba::rgb(0x11, 0x11, 0x11) };
    t.band_bg = t.heading;
    t.band_text = if is_dark(t.band_bg) { Rgba::WHITE } else { Rgba::rgb(0x11, 0x11, 0x11) };
    if is_dark(t.bg) == is_dark(t.text) {
        t.text = if is_dark(t.bg) { Rgba::rgb(0xE6, 0xE6, 0xE6) } else { Rgba::rgb(0x1C, 0x1C, 0x1C) };
    }
    if is_dark(t.bg) == is_dark(t.heading) {
        t.heading = if is_dark(t.bg) { Rgba::WHITE } else { Rgba::rgb(0x0F, 0x2E, 0x4C) };
    }
    let major = &m.theme.fonts.major.latin;
    let minor = &m.theme.fonts.minor.latin;
    if !major.is_empty() && !major.starts_with('+') {
        t.font_head = major.clone();
    }
    if !minor.is_empty() && !minor.starts_with('+') {
        t.font_body = minor.clone();
    }
    t
}

// ── inline markdown ──────────────────────────────────────────────────────────────────────────

/// `**bold**`, `__bold__`, `*italic*`, `_italic_` and `` `code` `` → (text, bold, italic, code)
/// pieces, so a deck never shows literal markers.
pub fn md_runs(text: &str) -> Vec<(String, bool, bool, bool)> {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<(String, bool, bool, bool)> = vec![];
    let mut plain = String::new();
    let mut i = 0usize;
    let find = |from: usize, pat: &[char]| -> Option<usize> {
        let n = pat.len();
        (from..chars.len().saturating_sub(n.saturating_sub(1))).find(|&k| chars.get(k..k + n) == Some(pat))
    };
    while i < chars.len() {
        let c = chars.get(i).copied().unwrap_or(' ');
        let two = chars.get(i + 1).copied() == Some(c);
        let (marker, bold, italic, code): (Vec<char>, bool, bool, bool) = match c {
            '*' | '_' if two => (vec![c, c], true, false, false),
            '*' | '_' => (vec![c], false, true, false),
            '`' => (vec!['`'], false, false, true),
            _ => {
                plain.push(c);
                i += 1;
                continue;
            }
        };
        let start = i + marker.len();
        // `_` inside a word (snake_case) is not emphasis.
        let word_inside = c == '_' && i > 0 && chars.get(i - 1).is_some_and(|p| p.is_alphanumeric());
        match find(start, &marker).filter(|&end| end > start && !word_inside) {
            Some(end) => {
                if !plain.is_empty() {
                    out.push((std::mem::take(&mut plain), false, false, false));
                }
                out.push((chars.get(start..end).map(|s| s.iter().collect()).unwrap_or_default(), bold, italic, code));
                i = end + marker.len();
            }
            None => {
                plain.push(c);
                i += 1;
            }
        }
    }
    if !plain.is_empty() || out.is_empty() {
        out.push((plain, false, false, false));
    }
    out
}

/// Plain text with the markers removed.
pub fn md_plain(text: &str) -> String {
    md_runs(text).into_iter().map(|r| r.0).collect()
}

// ── geometry and shapes ─────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug)]
struct TextStyle {
    size: f64,
    bold: bool,
    italic: bool,
    color: Rgba,
    align: Option<Align>,
    anchor: Anchor,
    shrink: bool,
    head: bool,
}

/// One paragraph to lay out: text (inline markdown), outline level, bullet.
#[derive(Clone, Debug)]
struct Para {
    text: String,
    level: u8,
    bullet: bool,
}

struct Builder {
    doc: Presentation,
    theme: DeckTheme,
    sx: f64,
    sy: f64,
}

impl Builder {
    fn id(&mut self) -> Result<ShapeId> {
        self.doc.alloc_id().map(ShapeId).ok_or_else(|| bad("picture.overlay", NO_ID_SPACE))
    }
    fn font(&self, head: bool) -> String {
        if head { self.theme.font_head.clone() } else { self.theme.font_body.clone() }
    }
    fn run_props(&self, st: &TextStyle, bold: bool, italic: bool, code: bool) -> RunProps {
        RunProps {
            font: Some(if code { "Liberation Mono".to_string() } else { self.font(st.head) }),
            size: Some(st.size),
            bold: Some(st.bold || bold),
            italic: Some(st.italic || italic),
            fill: Some(Fill::solid(ColorRef::rgb(st.color))),
            ..Default::default()
        }
    }
    fn paragraph(&self, p: &Para, st: &TextStyle) -> Paragraph {
        let runs = md_runs(&p.text).into_iter().map(|(t, b, i, c)| Run::with(t, self.run_props(st, b, i, c))).collect();
        let mut props = ParaProps { align: st.align, ..Default::default() };
        if p.bullet {
            let indent = 18.0 * self.sx;
            props.bullet = Some(Bullet::Char { char: "•".into() });
            props.margin_left = Some(indent * (f64::from(p.level) + 1.0));
            props.indent = Some(-indent);
            props.space_before = Some(deckcraft_model::text::Spacing::Pts(4.0));
        } else {
            props.bullet = Some(Bullet::None);
        }
        // Base direction from the first strong character (WHIQ contract §10).
        if deckcraft_model::bidi::first_strong_is_rtl(&md_plain(&p.text)) {
            props.rtl = Some(true);
            if props.align.is_none() || props.align == Some(Align::Left) {
                props.align = Some(Align::Right);
            }
        }
        // AGREED LIMIT (owner, 2026-11-28): bullet levels past 8 are drawn at 8 — why: item 26 rule 6, "Necessary limits - agreed" — necessary because PowerPoint has 9 levels (0–8).
        Paragraph { level: p.level.min(8), props, runs, end_props: self.run_props(st, false, false, false), ..Default::default() }
    }
    fn body(&self, paras: &[Para], st: &TextStyle) -> TextBody {
        let mut b = TextBody { paragraphs: paras.iter().map(|p| self.paragraph(p, st)).collect(), ..Default::default() };
        if b.paragraphs.is_empty() {
            b.paragraphs.push(Paragraph::default());
        }
        b.body.wrap = Some(true);
        b.body.anchor = Some(st.anchor);
        b.body.autofit = Some(if st.shrink { AutoFit::Shrink { font_scale: None, line_reduction: 0.0 } } else { AutoFit::None });
        let inset = 7.2 * self.sx;
        b.body.inset_l = Some(inset);
        b.body.inset_r = Some(inset);
        b.body.inset_t = Some(3.6 * self.sy);
        b.body.inset_b = Some(3.6 * self.sy);
        b
    }
    fn text_box(&mut self, rect: Xfrm, paras: &[Para], st: &TextStyle, name: &str) -> Result<Shape> {
        Ok(Shape {
            id: self.id()?,
            name: name.into(),
            xfrm: Some(rect),
            text_box: true,
            fill: Some(Fill::None),
            line: Some(Line::none()),
            geom: Geom::preset("rect"),
            text: Some(self.body(paras, st)),
            ..Default::default()
        })
    }

}

// ── overlays ────────────────────────────────────────────────────────────────────────────────

/// One overlay mark, in percent of the picture box.
#[derive(Clone, Debug, PartialEq)]
pub struct Overlay {
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub color: Rgba,
    pub label: String,
    pub points: Vec<(f64, f64)>,
    pub dashed: bool,
    /// `None`, `end` or `both`.
    pub arrow: Option<&'static str>,
    pub filled: bool,
    /// The mark's own `relativeTo`, over the call's, the image's and the slide's.
    pub relative_to: Option<Rel>,
}

/// What an overlay's percentages measure: the picture's box (its slot on the slide) or the visible
/// picture inside it, which is smaller when the picture is letterboxed to keep its aspect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rel {
    Box,
    Image,
}

/// `relativeTo` (or `relative_to`) of an object: `image`/`picture`/`drawing` or `box`/`slot`/`frame`.
fn rel_param(v: &Value) -> Option<Rel> {
    let r = v.get("relativeTo").or_else(|| v.get("relative_to")).and_then(Value::as_str)?;
    match r.trim().to_ascii_lowercase().as_str() {
        "image" | "picture" | "drawing" | "visible" | "content" => Some(Rel::Image),
        "box" | "slot" | "frame" | "shape" => Some(Rel::Box),
        _ => None,
    }
}

/// The visible picture inside its box `bx`, from the picture's crop (fractions of the picture per
/// side, left/top/right/bottom; a negative crop is padding, the letterbox). The box itself when
/// nothing pads it.
pub fn visible_picture(bx: Xfrm, crop: [f64; 4]) -> Xfrm {
    let [l, t, r, b] = crop.map(|c| if c.is_finite() { c } else { 0.0 });
    // The box shows the source rectangle [l, 1-r] × [t, 1-b] of the picture; the picture's own
    // [0, 1] × [0, 1] lands at (u - l) / (1 - l - r) of the box, clipped to the box.
    let span = |a: f64, z: f64, len: f64, origin: f64| -> (f64, f64) {
        let f = (1.0 - a - z).max(1e-6);
        let lo = (0.0f64.max(a) - a) / f;
        let hi = ((1.0 - z).min(1.0) - a) / f;
        let (lo, hi) = (lo.clamp(0.0, 1.0), hi.clamp(0.0, 1.0));
        (origin + lo * len, ((hi - lo) * len).max(1e-3))
    };
    let (x, w) = span(l, r, bx.w, bx.x);
    let (y, h) = span(t, b, bx.h, bx.y);
    Xfrm { x, y, w, h, ..bx }
}

fn pct(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().filter(|f| f.is_finite()).unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().trim_end_matches('%').trim().parse::<f64>().ok().filter(|f| f.is_finite()).unwrap_or(0.0),
        _ => 0.0,
    }
}

fn parse_points(v: Option<&Value>) -> Vec<(f64, f64)> {
    match v {
        Some(Value::String(s)) => s
            .split([';', ' ', '\t', '\n'])
            .filter_map(|pair| {
                let mut it = pair.split(',');
                let (a, b) = (it.next()?, it.next()?);
                if it.next().is_some() {
                    return None;
                }
                let x = a.trim().trim_end_matches('%').parse::<f64>().ok().filter(|f| f.is_finite())?;
                let y = b.trim().trim_end_matches('%').parse::<f64>().ok().filter(|f| f.is_finite())?;
                Some((x, y))
            })
            .collect(),
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|p| match p {
                Value::Array(xy) => Some((pct(xy.first()), pct(xy.get(1)))),
                Value::Object(o) => Some((pct(o.get("x")), pct(o.get("y")))),
                _ => None,
            })
            .collect(),
        _ => vec![],
    }
}

fn style_flags(s: &str) -> (bool, Option<&'static str>, bool) {
    let toks: Vec<String> = s.to_ascii_lowercase().split([' ', ',', ';', '\t']).filter(|t| !t.is_empty()).map(String::from).collect();
    let has = |t: &str| toks.iter().any(|x| x == t);
    let arrow = if has("arrows") || has("both") {
        Some("both")
    } else if has("arrow") {
        Some("end")
    } else {
        None
    };
    (has("dashed") || has("dash"), arrow, has("fill") || has("filled"))
}

const OVERLAY_KINDS: [&str; 5] = ["rect", "ellipse", "line", "text", "path"];

fn overlay_kind(k: &str) -> Option<&'static str> {
    Some(match k.trim().to_ascii_lowercase().as_str() {
        "rect" | "rectangle" | "box" | "square" => "rect",
        "ellipse" | "circle" | "oval" => "ellipse",
        "line" | "arrow" | "leader" => "line",
        "text" | "label" => "text",
        "path" | "freeform" | "polyline" | "polygon" | "route" => "path",
        _ => return None,
    })
}

/// Overlays from `[{kind, x, y, w, h, color, label, points, dashed, arrow, filled, style}]`, or
/// from the platform's overlay table rows `[[shape, x, y, w, h, colour, label, points?, style?]]`
/// (a `shape` header row places the `points` and `style` columns).
pub fn parse_overlays(v: &Value, warnings: &mut Vec<String>) -> Vec<Overlay> {
    let rows = match v {
        Value::Object(o) => o.get("rows").cloned().unwrap_or(Value::Null),
        other => other.clone(),
    };
    let Value::Array(items) = rows else { return vec![] };
    let header: Option<Vec<String>> = items.iter().find_map(|r| {
        let a = r.as_array()?;
        let first = a.first()?.as_str()?.trim().to_ascii_lowercase();
        (first == "shape").then(|| a.iter().map(|c| c.as_str().unwrap_or_default().trim().to_ascii_lowercase()).collect())
    });
    let col = |name: &str, fallback: usize| header.as_ref().and_then(|h| h.iter().position(|c| c == name)).unwrap_or(fallback);
    let (points_col, style_col) = (col("points", 7), col("style", 8));
    let mut out = vec![];
    // AGREED LIMIT (owner, 2026-11-28): 2,000 overlays a picture, the rest said in the warnings — why: item 26 rule 5, "Timers, memory, and
    // safety - agreed" — arbitrary by agreement (B33).
    if items.len() > 2000 {
        warnings.push(format!("{} overlays given; the first 2000 were drawn and {} left out", items.len(), items.len() - 2000));
    }
    for (i, item) in items.iter().enumerate().take(2000) {
        let (kind_raw, x, y, w, h, color, label, points, style, dashed, arrow, filled, relative_to) = match item {
            Value::Array(r) => {
                let s = |k: usize| r.get(k).map(|c| c.as_str().map(String::from).unwrap_or_else(|| c.to_string())).unwrap_or_default();
                let kind = s(0);
                if kind.trim().eq_ignore_ascii_case("shape") {
                    continue;
                }
                (
                    kind,
                    pct(r.get(1)),
                    pct(r.get(2)),
                    pct(r.get(3)),
                    pct(r.get(4)),
                    s(5),
                    s(6),
                    parse_points(r.get(points_col)),
                    s(style_col),
                    None,
                    None,
                    None,
                    None,
                )
            }
            Value::Object(o) => {
                let s = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
                let kind = o.get("kind").or_else(|| o.get("shape")).or_else(|| o.get("type")).and_then(Value::as_str).unwrap_or_default().to_string();
                let color = o.get("color").or_else(|| o.get("colour")).and_then(Value::as_str).unwrap_or_default().to_string();
                let arrow = match o.get("arrow") {
                    Some(Value::Bool(true)) => Some(Some("end")),
                    Some(Value::String(a)) if a.eq_ignore_ascii_case("both") || a.eq_ignore_ascii_case("arrows") => Some(Some("both")),
                    Some(Value::String(a)) if !a.is_empty() && !a.eq_ignore_ascii_case("none") => Some(Some("end")),
                    Some(_) => Some(None),
                    None => None,
                };
                (
                    kind,
                    pct(o.get("x")),
                    pct(o.get("y")),
                    pct(o.get("w").or_else(|| o.get("x2"))),
                    pct(o.get("h").or_else(|| o.get("y2"))),
                    color,
                    o.get("label").or_else(|| o.get("text")).and_then(Value::as_str).unwrap_or_default().to_string(),
                    parse_points(o.get("points")),
                    s("style"),
                    o.get("dashed").and_then(Value::as_bool),
                    arrow,
                    o.get("filled").or_else(|| o.get("fill")).and_then(Value::as_bool),
                    rel_param(item),
                )
            }
            _ => continue,
        };
        let Some(kind) = overlay_kind(&kind_raw) else {
            // The platform skips rows that are not shapes (the header, a stray caption row).
            if matches!(item, Value::Object(_)) {
                warnings.push(format!("overlay {i}: unknown kind `{kind_raw}` (expected one of {})", OVERLAY_KINDS.join(", ")));
            }
            continue;
        };
        let (sd, sa, sf) = style_flags(&style);
        let arrow_word = kind_raw.trim().eq_ignore_ascii_case("arrow").then_some("end");
        let color = Rgba::from_hex(color.trim().trim_start_matches('#')).unwrap_or(Rgba::rgb(0x2B, 0x6C, 0xB0));
        let o = Overlay {
            kind: kind.into(),
            x,
            y,
            w,
            h,
            color,
            label: label.trim().to_string(),
            points,
            dashed: dashed.unwrap_or(sd),
            arrow: arrow.unwrap_or(sa).or(arrow_word),
            filled: filled.unwrap_or(sf),
            relative_to,
        };
        if o.kind == "path" && o.points.len() < 2 {
            warnings.push(format!("overlay {i}: a path needs at least two points"));
            continue;
        }
        out.push(o);
    }
    out
}

/// The shapes that draw `marks` over a picture (points), as the platform draws them: each mark in
/// percent of the picture's box `slot` or of the visible picture inside it (from the picture's
/// `crop`), by its own `relativeTo`, else `default`.
fn overlay_shapes(b: &mut Builder, slot: Xfrm, crop: [f64; 4], default: Rel, marks: &[Overlay]) -> Result<Vec<Shape>> {
    let visible = visible_picture(slot, crop);
    let min_side = 0.02 * 72.0 * b.sx;
    let stroke = |m: &Overlay, width: f64| Line {
        fill: Some(Fill::solid(ColorRef::rgb(m.color))),
        width: Some(width),
        dash: m.dashed.then(|| Dash::Preset { name: "dash".into() }),
        tail: m.arrow.map(|_| LineEnd { kind: "triangle".into(), w: "med".into(), len: "med".into() }),
        head: (m.arrow == Some("both")).then(|| LineEnd { kind: "triangle".into(), w: "med".into(), len: "med".into() }),
        ..Default::default()
    };
    let translucent = |c: Rgba| Fill::solid(ColorRef::rgb(c).with(ColorTransform::Alpha(35_000)));
    let label_style = |color: Rgba, size: f64, align: Option<Align>| TextStyle {
        size,
        bold: true,
        italic: false,
        color,
        align,
        anchor: Anchor::Top,
        shrink: false,
        head: false,
    };
    let mut out = vec![];
    for m in marks {
        let bx = if m.relative_to.unwrap_or(default) == Rel::Image { visible } else { slot };
        let clamp = |p: f64| p.clamp(0.0, 100.0);
        let fx = |p: f64| bx.x + clamp(p) / 100.0 * bx.w;
        let fy = |p: f64| bx.y + clamp(p) / 100.0 * bx.h;
        let fw = |p: f64| (clamp(p) / 100.0 * bx.w).max(min_side);
        let fh = |p: f64| (clamp(p) / 100.0 * bx.h).max(min_side);
        let label = [Para { text: m.label.clone(), level: 0, bullet: false }];
        match m.kind.as_str() {
            "text" => {
                let w = if m.w > 0.0 { m.w } else { 20.0 };
                let h = if m.h > 0.0 { m.h } else { 5.0 };
                let mut t = b.text_box(Xfrm::new(fx(m.x), fy(m.y), fw(w), fh(h)), &label, &label_style(m.color, 11.0, None), "Overlay Label")?;
                t.descr = m.label.clone();
                out.push(t);
            }
            "path" => {
                let xs: Vec<f64> = m.points.iter().map(|p| fx(p.0)).collect();
                let ys: Vec<f64> = m.points.iter().map(|p| fy(p.1)).collect();
                let x0 = xs.iter().copied().fold(f64::INFINITY, f64::min);
                let y0 = ys.iter().copied().fold(f64::INFINITY, f64::min);
                let bw = (xs.iter().copied().fold(f64::NEG_INFINITY, f64::max) - x0).max(min_side);
                let bh = (ys.iter().copied().fold(f64::NEG_INFINITY, f64::max) - y0).max(min_side);
                let mut d = String::new();
                for (i, (x, y)) in xs.iter().zip(&ys).enumerate() {
                    d.push_str(&format!("{} {:.3} {:.3} ", if i == 0 { "M" } else { "L" }, x - x0, y - y0));
                }
                if m.filled {
                    d.push('Z');
                }
                let shape = Shape {
                    id: b.id()?,
                    name: if m.label.is_empty() { "Overlay Path".into() } else { format!("Overlay Path: {}", m.label) },
                    xfrm: Some(Xfrm::new(x0, y0, bw, bh)),
                    geom: Geom::Custom {
                        paths: vec![CustomPath {
                            w: bw,
                            h: bh,
                            d: d.trim().to_string(),
                            fill: if m.filled { deckcraft_geom::preset::FillMode::Norm } else { deckcraft_geom::preset::FillMode::None },
                            stroke: true,
                        }],
                    },
                    fill: Some(if m.filled { translucent(m.color) } else { Fill::None }),
                    line: Some(stroke(m, 2.0)),
                    descr: m.label.clone(),
                    ..Default::default()
                };
                out.push(shape);
                if !m.label.is_empty() {
                    let r = Xfrm::new(x0, y0 - 0.18 * 72.0 * b.sy, bw.max(1.2 * 72.0 * b.sx), 0.2 * 72.0 * b.sy);
                    out.push(b.text_box(r, &label, &label_style(m.color, 9.0, None), "Overlay Label")?);
                }
            }
            "line" => {
                // w/h are the END point; a leg running right-to-left or upwards is a positive box with
                // the line flipped inside it (a negative extent is invalid OOXML).
                let (x1, y1, x2, y2) = (fx(m.x), fy(m.y), fx(m.w), fy(m.h));
                let mut r = Xfrm::new(x1.min(x2), y1.min(y2), (x2 - x1).abs(), (y2 - y1).abs());
                r.flip_h = x2 < x1;
                r.flip_v = y2 < y1;
                out.push(Shape {
                    id: b.id()?,
                    name: if m.label.is_empty() { "Overlay Line".into() } else { format!("Overlay Line: {}", m.label) },
                    xfrm: Some(r),
                    geom: Geom::preset("line"),
                    line: Some(stroke(m, 2.0)),
                    descr: m.label.clone(),
                    ..Default::default()
                });
            }
            kind => {
                let r = Xfrm::new(fx(m.x), fy(m.y), fw(m.w), fh(m.h));
                // A dashed box or circle is an outline (an exclusion zone, a future compound).
                out.push(Shape {
                    id: b.id()?,
                    name: if m.label.is_empty() { "Overlay Shape".into() } else { format!("Overlay: {}", m.label) },
                    xfrm: Some(r),
                    geom: Geom::preset(if kind == "ellipse" { "ellipse" } else { "rect" }),
                    fill: Some(if m.dashed { Fill::None } else { translucent(m.color) }),
                    line: Some(stroke(m, 1.0)),
                    descr: m.label.clone(),
                    ..Default::default()
                });
                if !m.label.is_empty() {
                    let lr = Xfrm::new(r.x, r.y + r.h / 2.0 - 0.12 * 72.0 * b.sy, r.w, 0.24 * 72.0 * b.sy);
                    out.push(b.text_box(lr, &label, &label_style(Rgba::rgb(0x1A, 0x1A, 0x1A), 9.0, Some(Align::Center)), "Overlay Label")?);
                }
            }
        }
    }
    Ok(out)
}

// ── layouts ─────────────────────────────────────────────────────────────────────────────────

// ── picture.overlay ─────────────────────────────────────────────────────────────────────────

fn picture_overlay(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let id = match id_param(p, "id", "picture.overlay")? {
        Some(id) => id,
        None => st
            .selected_shapes()
            .into_iter()
            .find(|x| matches!(x.kind, ShapeKind::Picture { .. }))
            .map(|x| x.id)
            .or_else(|| st.shapes().iter().find(|x| matches!(x.kind, ShapeKind::Picture { .. })).map(|x| x.id))
            .ok_or_else(|| bad("picture.overlay", "no picture on this slide; give `id` (see slide.inspect)"))?,
    };
    let pic = st.shape(id).cloned().ok_or_else(|| bad("picture.overlay", format!("no shape {}", id.0)))?;
    let ShapeKind::Picture { fill } = &pic.kind else {
        return Err(bad("picture.overlay", format!("shape {} is not a picture", id.0)));
    };
    let bx = xfrm_of(&st.doc, &st.selection, &pic);
    // Percent of the picture box unless `relativeTo: image` (the call's, or a mark's own).
    let (crop, default) = (fill.crop, rel_param(p).unwrap_or(Rel::Box));
    let mut warnings = vec![];
    let src = p.get("overlays").or_else(|| p.get("rows").map(|_| p)).cloned().unwrap_or(Value::Null);
    let marks = parse_overlays(&src, &mut warnings);
    if marks.is_empty() {
        return Err(bad("picture.overlay", "no overlays given: pass `overlays: [{kind, x, y, w, h, color, label}]` or the overlay table `rows`"));
    }
    let doc_clone = st.doc.as_ref().clone();
    let size = doc_clone.slide_size;
    let theme = theme_of_template(&doc_clone);
    let mut b = Builder {
        doc: doc_clone,
        theme,
        sx: size.width / 960.0,
        sy: size.height / 540.0,
    };
    let shapes = overlay_shapes(&mut b, bx, crop, default, &marks)?;
    let next_id = b.doc.next_id;
    let ids: Vec<u32> = shapes.iter().map(|x| x.id.0).collect();
    s.edit(|doc, sel| {
        doc.next_id = doc.next_id.max(next_id);
        let list = crate::shapes_mut(doc, sel).ok_or_else(|| bad("picture.overlay", "no slide"))?;
        let at = list.iter().position(|x| x.id == id).map_or(list.len(), |k| k + 1);
        for (k, sh) in shapes.into_iter().enumerate() {
            list.insert((at + k).min(list.len()), sh);
        }
        Ok(())
    })?;
    Ok(json!({"ids": ids, "picture": id.0, "warnings": warnings}))
}

// ── design.adoptTemplate ────────────────────────────────────────────────────────────────────

fn adopt_template(s: &mut Session, p: &Value) -> Result<Value> {
    let path = str_param(p, "path").ok_or_else(|| bad("design.adoptTemplate", "missing `path` (a .pptx or .potx)"))?;
    let bytes = crate::io::read_file(path).map_err(EngineError::Other)?;
    if !deckcraft_pptx::sniff(&bytes) {
        return Err(bad("design.adoptTemplate", format!("{path}: not a .pptx or .potx file")));
    }
    let tpl = super::file::open_presentation(path, &bytes)?;
    if tpl.masters.is_empty() {
        return Err(bad("design.adoptTemplate", format!("{path} has no slide master")));
    }
    let mut moved = 0usize;
    s.edit(|doc, _| {
        // Ids from the template are moved past the deck's so nothing collides.
        let mut tpl = tpl;
        let offset = doc.next_id.max(1);
        renumber(&mut tpl, offset).ok_or_else(|| bad("design.adoptTemplate", NO_ID_SPACE))?;
        // Media the template's masters use come along (its slides' do not).
        tpl.slides.clear();
        let used = crate::media_refs::presentation_media(&tpl);
        let mut media_map: Vec<(deckcraft_model::MediaId, deckcraft_model::MediaId)> = vec![];
        for m in tpl.media.iter().filter(|m| used.contains(&m.id)) {
            if let Some(id) = doc.adopt_media(m) {
                media_map.push((m.id, id));
            }
        }
        for master in &mut tpl.masters {
            crate::media_refs::visit_mut::master(Arc::make_mut(master), &mut |id: &mut deckcraft_model::MediaId| {
                if let Some((_, n)) = media_map.iter().find(|(o, _)| o == id) {
                    *id = *n;
                }
            });
        }
        let new_layouts: Vec<(LayoutId, LayoutType, String)> =
            tpl.masters.iter().flat_map(|m| m.layouts.iter().map(|l| (l.id, l.kind, l.name.clone()))).collect();
        let old_kinds: std::collections::HashMap<LayoutId, (LayoutType, String)> =
            doc.masters.iter().flat_map(|m| m.layouts.iter().map(|l| (l.id, (l.kind, l.name.clone())))).collect();
        let pick = |kind: LayoutType, name: &str| -> LayoutId {
            new_layouts
                .iter()
                .find(|(_, k, _)| *k == kind && kind != LayoutType::Custom)
                .or_else(|| new_layouts.iter().find(|(_, _, n)| n.eq_ignore_ascii_case(name)))
                .or_else(|| new_layouts.iter().find(|(_, k, _)| *k == LayoutType::TitleAndContent))
                .or_else(|| new_layouts.first())
                .map(|(id, _, _)| *id)
                .unwrap_or_default()
        };
        for sl in &mut doc.slides {
            let (kind, name) = old_kinds.get(&sl.layout).cloned().unwrap_or((LayoutType::TitleAndContent, String::new()));
            Arc::make_mut(sl).layout = pick(kind, &name);
            moved += 1;
        }
        doc.masters = tpl.masters;
        doc.next_id = doc.next_id.max(tpl.next_id);
        doc.fix_next_id();
        Ok(())
    })?;
    let st = s.doc()?;
    Ok(json!({
        "slides": moved,
        "theme": st.doc.masters.first().map(|m| m.theme.name.clone()),
        "layouts": st.doc.masters.iter().flat_map(|m| m.layouts.iter().map(|l| l.name.clone())).collect::<Vec<_>>(),
    }))
}

/// Shift every id of `p`'s masters and layouts (and media) by `offset`. `None` when ids overflow.
fn renumber(p: &mut Presentation, offset: u32) -> Option<()> {
    let bump = |v: &mut u32| -> Option<()> {
        *v = v.checked_add(offset)?;
        Some(())
    };
    let mut layout_map = std::collections::HashMap::new();
    for m in &mut p.masters {
        let m = Arc::make_mut(m);
        bump(&mut m.id.0)?;
        for l in &mut m.layouts {
            let old = l.id;
            bump(&mut l.id.0)?;
            layout_map.insert(old, l.id);
            renumber_shapes(&mut l.shapes, offset)?;
        }
        renumber_shapes(&mut m.shapes, offset)?;
    }
    p.next_id = p.next_id.checked_add(offset)?;
    Some(())
}

fn renumber_shapes(shapes: &mut [Shape], offset: u32) -> Option<()> {
    for s in shapes {
        s.id.0 = s.id.0.checked_add(offset)?;
        if let Some(kids) = s.children_mut() {
            renumber_shapes(kids, offset)?;
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn inline_markdown_becomes_runs() {
        let r = md_runs("A **bold** and *it* `code` snake_case");
        let texts: Vec<&str> = r.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(texts, ["A ", "bold", " and ", "it", " ", "code", " snake_case"]);
        assert!(r.get(1).unwrap().1 && r.get(3).unwrap().2 && r.get(5).unwrap().3);
        assert_eq!(md_plain("**x** y"), "x y");
        assert_eq!(md_plain("a * b"), "a * b");
    }




    #[test]
    fn overlay_table_rows_follow_the_header() {
        let rows = json!([
            ["shape", "x", "y", "w", "h", "colour", "label", "style", "points"],
            ["rect", "12", "40", "22", "8", "#2b6cb0", "TP-001", "dashed", ""],
            ["path", "0", "0", "0", "0", "C05621", "Route", "arrow fill", "5,50 12,48 20,55"],
            ["caption", "x"]
        ]);
        let mut w = vec![];
        let o = parse_overlays(&rows, &mut w);
        assert_eq!(o.len(), 2);
        assert!(o[0].dashed && o[0].arrow.is_none());
        assert_eq!(o[1].points.len(), 3);
        assert_eq!(o[1].arrow, Some("end"));
        assert!(o[1].filled);
    }

    /// D1/D2: the visible picture inside a letterboxed box, both ways, and a mark's own relativeTo.
    #[test]
    fn whiq_overlays_measure_the_visible_picture_of_a_letterboxed_box() {
        let near = |a: Xfrm, b: [f64; 4]| {
            for (x, y) in [a.x, a.y, a.w, a.h].into_iter().zip(b) {
                assert!((x - y).abs() < 1e-6, "{a:?} vs {b:?}");
            }
        };
        let bx = Xfrm::new(43.2, 122.4, 873.6, 288.0);
        // A 4967 × 3509 scan in a 3.03:1 slot: padded left and right (pad > 0.5 of its width,
        // where the old formula collapsed it to one point at its left edge).
        let ia = 4967.0 / 3509.0;
        let pad = (bx.w / bx.h / ia - 1.0) / 2.0;
        assert!(pad > 0.5);
        let iw = bx.h * ia;
        near(visible_picture(bx, [-pad, 0.0, -pad, 0.0]), [43.2 + (873.6 - iw) / 2.0, 122.4, iw, 288.0]);
        // A tall picture in a wide box, and a wide one in a tall box: padded top and bottom.
        near(visible_picture(Xfrm::new(0.0, 0.0, 100.0, 400.0), [0.0, -0.5, 0.0, -0.5]), [0.0, 100.0, 100.0, 200.0]);
        // Nothing padded (a real crop): the box itself.
        near(visible_picture(bx, [0.1, 0.0, 0.2, 0.0]), [43.2, 122.4, 873.6, 288.0]);
        near(visible_picture(bx, [0.0; 4]), [43.2, 122.4, 873.6, 288.0]);

        let mut w = vec![];
        let o = parse_overlays(
            &json!([{"kind": "rect", "x": 0, "y": 0, "w": 50, "h": 50, "relativeTo": "box"}, {"kind": "rect", "x": 0, "y": 0, "w": 50, "h": 50}]),
            &mut w,
        );
        assert_eq!((o[0].relative_to, o[1].relative_to), (Some(Rel::Box), None));
        assert_eq!(rel_param(&json!({"relativeTo": "image"})), Some(Rel::Image));
        assert_eq!(rel_param(&json!({"relative_to": "slot"})), Some(Rel::Box));
        assert_eq!(rel_param(&json!({"relativeTo": "?"})), None);
    }
}
