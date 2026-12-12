//! WHIQ (item 68): a table from another app's HTML — Excel's or GridCraft's copy or web page, Word's, the P6 clone's report —
//! pasted as a PowerPoint table, as PowerPoint pastes one. Use Destination Styles (Paste's default) keeps the cells' text with
//! its bold, italic and underline, and the deck's table style dresses it; Keep Source Formatting keeps the cells' fills, text
//! colours, fonts, sizes, alignment and borders too. The page's stylesheet applies to its cells before their own `style`, as a
//! browser and Office apply it: type, class, id and universal selectors joined by descendant and child combinators, the more
//! specific rule over the less and the later over the earlier. A rule this reader cannot judge (an attribute selector, a
//! pseudo-class, a sibling combinator) is not applied, nor are the rules inside an @-block (@media, @page …).

use deckcraft_color::Rgba;
use deckcraft_model::style::{ColorRef, Dash, Fill, Line};
use deckcraft_model::table::{Cell, Row, Table};
use deckcraft_model::text::{Align, Anchor, Paragraph, Run, RunProps, TextBody};

/// What a paste of HTML found: its first table, and how many tables the HTML holds.
pub struct Found {
    /// Its columns are as many as the source's; their widths are the source's when `sized`, else 0 (the caller sizes them). `None`
    /// when the table is past PowerPoint's 75 rows or columns (`rows` × `cols` says how large), never built.
    pub table: Option<Table>,
    pub rows: usize,
    pub cols: usize,
    pub sized: bool,
    /// The tables the HTML holds, not counting a table inside another.
    pub tables: usize,
}

/// PowerPoint's largest table: 75 rows and 75 columns (Insert Table's own range).
pub const MAX: usize = 75;

// ---------------------------------------------------------------------------------------------------------------------------
// The stylesheet

/// An element as selectors see it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Tag {
    name: String,
    classes: Vec<String>,
    id: Option<String>,
}

impl Tag {
    fn of(name: &str, attrs: &[(String, String)]) -> Tag {
        Tag {
            name: name.to_string(),
            classes: attr(attrs, "class").map(|c| c.split_whitespace().map(str::to_string).collect()).unwrap_or_default(),
            id: attr(attrs, "id").map(|i| i.trim().to_string()).filter(|i| !i.is_empty()),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Compound {
    tag: Option<String>,
    classes: Vec<String>,
    id: Option<String>,
}

impl Compound {
    fn matches(&self, t: &Tag) -> bool {
        self.tag.as_ref().is_none_or(|n| *n == t.name)
            && self.id.as_ref().is_none_or(|i| t.id.as_ref() == Some(i))
            && self.classes.iter().all(|c| t.classes.contains(c))
    }
}

/// A selector, its subject first; each step's flag says it is a child (`>`) of the step after it.
#[derive(Clone, Debug, PartialEq)]
struct Selector {
    steps: Vec<(Compound, bool)>,
    /// (ids, classes, types)
    spec: (u32, u32, u32),
}

impl Selector {
    fn matches(&self, el: &Tag, ancestors: &[Tag]) -> bool {
        let Some((subject, child)) = self.steps.first() else { return false };
        subject.matches(el) && Self::up(&self.steps[1..], *child, ancestors)
    }

    fn up(steps: &[(Compound, bool)], child: bool, ancestors: &[Tag]) -> bool {
        let Some((step, next_child)) = steps.first() else { return true };
        if child {
            return ancestors.split_last().is_some_and(|(p, rest)| step.matches(p) && Self::up(&steps[1..], *next_child, rest));
        }
        (0..ancestors.len()).rev().any(|i| step.matches(&ancestors[i]) && Self::up(&steps[1..], *next_child, &ancestors[..i]))
    }
}

fn ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '-' || c == '_' || !c.is_ascii()
}

/// One selector; `None` for one this reader cannot judge.
fn parse_selector(text: &str) -> Option<Selector> {
    fn push(cur: &mut Compound, started: &mut bool, child: &mut bool, steps: &mut Vec<(Compound, bool)>) {
        if *started {
            steps.push((std::mem::take(cur), *child));
            *started = false;
            *child = false;
        }
    }
    let mut steps: Vec<(Compound, bool)> = Vec::new();
    let mut cur = Compound::default();
    let (mut started, mut child) = (false, false);
    let mut chars = text.trim().chars().peekable();
    let ident = |chars: &mut std::iter::Peekable<std::str::Chars>| {
        let mut out = String::new();
        while let Some(&c) = chars.peek() {
            if !ident_char(c) {
                break;
            }
            out.push(c);
            chars.next();
        }
        out
    };
    while let Some(&c) = chars.peek() {
        match c {
            c if c.is_whitespace() => {
                chars.next();
                push(&mut cur, &mut started, &mut child, &mut steps);
            }
            '>' => {
                chars.next();
                push(&mut cur, &mut started, &mut child, &mut steps);
                if steps.is_empty() {
                    return None;
                }
                child = true;
            }
            '*' => {
                chars.next();
                started = true;
            }
            '.' | '#' => {
                chars.next();
                let n = ident(&mut chars);
                if n.is_empty() {
                    return None;
                }
                if c == '.' {
                    cur.classes.push(n);
                } else {
                    cur.id = Some(n);
                }
                started = true;
            }
            c if ident_char(c) => {
                if started {
                    return None;
                }
                cur.tag = Some(ident(&mut chars).to_ascii_lowercase());
                started = true;
            }
            _ => return None,
        }
    }
    push(&mut cur, &mut started, &mut child, &mut steps);
    if steps.is_empty() || child {
        return None;
    }
    let steps: Vec<(Compound, bool)> = steps.into_iter().rev().collect();
    let spec =
        steps.iter().fold((0, 0, 0), |(a, b, c), (s, _)| (a + u32::from(s.id.is_some()), b + s.classes.len() as u32, c + u32::from(s.tag.is_some())));
    Some(Selector { steps, spec })
}

#[derive(Clone, Debug, Default)]
struct Css {
    rules: Vec<(Selector, usize, String)>,
}

fn strip_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("/*") {
        out.push_str(&rest[..i]);
        match rest[i + 2..].find("*/") {
            Some(j) => rest = &rest[i + 2 + j + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// The next `want` in `text` from `from` that is not inside a quoted string.
fn unquoted(text: &str, from: usize, want: u8) -> Option<usize> {
    let b = text.as_bytes();
    let (mut i, mut quote) = (from, None::<u8>);
    while i < b.len() {
        let c = b[i];
        match quote {
            Some(_) if c == b'\\' => i += 1,
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == b'"' || c == b'\'' => quote = Some(c),
            None if c == want => return Some(i),
            None => {}
        }
        i += 1;
    }
    None
}

/// The `}` that closes the block opened at `open`, braces in quoted strings not counted.
fn block_end(text: &str, open: usize) -> usize {
    let mut depth = 0usize;
    let mut i = open;
    loop {
        let next = [unquoted(text, i, b'{'), unquoted(text, i, b'}')];
        match next {
            [Some(o), Some(c)] if o < c => {
                depth += 1;
                i = o + 1;
            }
            [_, Some(c)] => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return c;
                }
                i = c + 1;
            }
            _ => return text.len(),
        }
    }
}

/// `css`'s declarations split by `!important`: (normal, important).
fn by_weight(css: &str) -> (Vec<&str>, Vec<&str>) {
    css.split(';').filter(|d| !d.trim().is_empty()).partition(|d| !d.trim_end().to_ascii_lowercase().ends_with("!important"))
}

impl Css {
    fn add(&mut self, sheet: &str) {
        let text = strip_comments(sheet);
        let text = text.trim().trim_start_matches("<!--").trim_end_matches("-->");
        let mut i = 0usize;
        while i < text.len() {
            // an at-rule without a block (`@charset "utf-8";`, `@import url(x.css);`) ends at its `;`
            let rest = text[i..].trim_start();
            i = text.len() - rest.len();
            if rest.starts_with('@') {
                let (semi, brace) = (unquoted(text, i, b';'), unquoted(text, i, b'{'));
                if let Some(s) = semi.filter(|s| brace.is_none_or(|b| *s < b)) {
                    i = s + 1;
                    continue;
                }
            }
            let Some(open) = unquoted(text, i, b'{') else { break };
            let prelude = text[i..open].trim();
            let close = block_end(text, open);
            let body = text.get(open + 1..close).unwrap_or("");
            if !prelude.starts_with('@') {
                for sel in prelude.split(',') {
                    if let Some(sel) = parse_selector(sel) {
                        let order = self.rules.len();
                        self.rules.push((sel, order, body.to_string()));
                    }
                }
            }
            i = close + 1;
        }
    }

    /// The declarations that apply to `el`, least specific first: (normal, `!important`).
    fn decls_for(&self, el: &Tag, ancestors: &[Tag]) -> (String, String) {
        let mut hits: Vec<&(Selector, usize, String)> = self.rules.iter().filter(|r| r.0.matches(el, ancestors)).collect();
        hits.sort_by_key(|r| (r.0.spec, r.1));
        let (mut normal, mut important) = (Vec::new(), Vec::new());
        for r in hits {
            let (n, i) = by_weight(&r.2);
            normal.extend(n);
            important.extend(i);
        }
        (normal.join(";"), important.join(";"))
    }
}

/// The open elements as selectors see them: a row straight in a table sits in a `tbody`, as a browser reads it.
fn as_parsed(stack: &[El], el: &str) -> Vec<Tag> {
    let mut out: Vec<Tag> = Vec::with_capacity(stack.len() + 1);
    for e in stack {
        if e.tag.name == "tr" && out.last().is_some_and(|t| t.name == "table") {
            out.push(Tag { name: "tbody".into(), ..Tag::default() });
        }
        out.push(e.tag.clone());
    }
    if el == "tr" && out.last().is_some_and(|t| t.name == "table") {
        out.push(Tag { name: "tbody".into(), ..Tag::default() });
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------------------
// Reading the markup

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

/// A tag's name and attributes (`<td class=n colspan="2">`).
fn parse_tag(raw: &str) -> (String, Vec<(String, String)>, bool) {
    let raw = raw.trim();
    let self_close = raw.ends_with('/');
    let raw = raw.trim_end_matches('/');
    let name_end = raw.find(|c: char| c.is_whitespace()).unwrap_or(raw.len());
    let name = raw[..name_end].to_ascii_lowercase();
    let mut attrs = Vec::new();
    let b = raw.as_bytes();
    let mut i = name_end;
    while i < b.len() {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let k0 = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'=' {
            i += 1;
        }
        if k0 == i {
            i += 1;
            continue;
        }
        let key = raw[k0..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut val = String::new();
        if b.get(i) == Some(&b'=') {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            match b.get(i) {
                Some(&q) if q == b'"' || q == b'\'' => {
                    let v0 = i + 1;
                    let e = raw[v0..].find(q as char).map(|k| v0 + k).unwrap_or(raw.len());
                    val = super::richclip::decode_text(&raw[v0..e]);
                    i = e + 1;
                }
                _ => {
                    let v0 = i;
                    while i < b.len() && !b[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    val = super::richclip::decode_text(&raw[v0..i]);
                }
            }
        }
        attrs.push((key, val));
    }
    (name, attrs, self_close)
}

/// A CSS colour: `#rgb`, `#rrggbb`, `rgb(r, g, b)` or a basic name.
fn css_color(v: &str) -> Option<Rgba> {
    let v = v.trim().to_ascii_lowercase();
    if let Some(h) = v.strip_prefix('#') {
        let h = if h.len() == 3 { h.chars().flat_map(|c| [c, c]).collect::<String>() } else { h.to_string() };
        return Rgba::from_hex(&h);
    }
    if let Some(inner) = v.strip_prefix("rgb(").or_else(|| v.strip_prefix("rgba(")).and_then(|x| x.strip_suffix(')')) {
        let n: Vec<u8> = inner.split(',').take(3).filter_map(|x| x.trim().parse::<f64>().ok()).map(|x| x.clamp(0.0, 255.0) as u8).collect();
        return (n.len() == 3).then(|| Rgba { r: n[0], g: n[1], b: n[2], a: 255 });
    }
    let rgb = match v.as_str() {
        "black" | "windowtext" => (0, 0, 0),
        "white" | "window" => (255, 255, 255),
        "red" => (255, 0, 0),
        "green" => (0, 128, 0),
        "blue" => (0, 0, 255),
        "yellow" => (255, 255, 0),
        "gray" | "grey" => (128, 128, 128),
        "silver" => (192, 192, 192),
        "navy" => (0, 0, 128),
        "maroon" => (128, 0, 0),
        "orange" => (255, 165, 0),
        "purple" => (128, 0, 128),
        "teal" => (0, 128, 128),
        "olive" => (128, 128, 0),
        "lime" => (0, 255, 0),
        "aqua" | "cyan" => (0, 255, 255),
        "fuchsia" | "magenta" => (255, 0, 255),
        _ => return None,
    };
    Some(Rgba { r: rgb.0, g: rgb.1, b: rgb.2, a: 255 })
}

/// A CSS length in points (`13px`, `11pt`, `0.5in`); `None` for a relative one.
fn css_len_pt(v: &str) -> Option<f64> {
    let v = v.trim().to_ascii_lowercase();
    let num = |s: &str| s.trim().parse::<f64>().ok().filter(|x| x.is_finite());
    if let Some(x) = v.strip_suffix("pt") {
        num(x)
    } else if let Some(x) = v.strip_suffix("px") {
        num(x).map(|p| p * 0.75)
    } else if let Some(x) = v.strip_suffix("in") {
        num(x).map(|p| p * 72.0)
    } else if let Some(x) = v.strip_suffix("cm") {
        num(x).map(|p| p * 72.0 / 2.54)
    } else if let Some(x) = v.strip_suffix("mm") {
        num(x).map(|p| p * 72.0 / 25.4)
    } else {
        num(&v).map(|p| p * 0.75)
    }
}

/// The formatting an element passes to what it holds.
#[derive(Clone, Debug, Default)]
struct Fmt {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    color: Option<Rgba>,
    size: Option<f64>,
    font: Option<String>,
    align: Option<Align>,
    background: Option<Rgba>,
}

fn family(v: &str) -> Option<String> {
    let f = v.split(',').next().unwrap_or("").trim().trim_matches(['"', '\'']).to_string();
    (!f.is_empty() && !matches!(f.to_ascii_lowercase().as_str(), "serif" | "sans-serif" | "monospace" | "inherit" | "initial")).then_some(f)
}

fn apply(css: &str, f: &mut Fmt) {
    for decl in css.split(';') {
        let Some((k, v)) = decl.split_once(':') else { continue };
        let k = k.trim().to_ascii_lowercase();
        let v = v.trim().trim_end_matches("!important").trim();
        let lv = v.to_ascii_lowercase();
        match k.as_str() {
            "font-weight" => f.bold = lv.starts_with("bold") || lv.parse::<u32>().is_ok_and(|w| w >= 600),
            "font-style" => f.italic = lv == "italic" || lv == "oblique",
            "text-decoration" | "text-decoration-line" => {
                if lv.contains("none") {
                    f.underline = false;
                    f.strike = false;
                }
                f.underline |= lv.contains("underline");
                f.strike |= lv.contains("line-through");
            }
            "color" => f.color = css_color(v).or(f.color),
            "background-color" | "background" => {
                if let Some(c) = v.split_whitespace().find_map(css_color) {
                    f.background = Some(c);
                }
            }
            "font-size" => f.size = css_len_pt(v).filter(|p| *p >= 1.0 && *p <= 4000.0).or(f.size),
            "font-family" => f.font = family(v).or(f.font.take()),
            "font" => {
                let toks: Vec<&str> = v.split_whitespace().collect();
                let is_size = |t: &str| {
                    let t = t.split('/').next().unwrap_or("").to_ascii_lowercase();
                    ["pt", "px", "in", "cm", "mm"].iter().any(|u| t.ends_with(u))
                };
                if let Some(at) = toks.iter().position(|t| is_size(t)) {
                    let lead: Vec<String> = toks[..at].iter().map(|t| t.to_ascii_lowercase()).collect();
                    f.italic = lead.iter().any(|t| t == "italic" || t == "oblique");
                    f.bold = lead.iter().any(|t| t.starts_with("bold") || t.parse::<u32>().is_ok_and(|w| w >= 600));
                    f.size = css_len_pt(toks[at].split('/').next().unwrap_or("")).filter(|p| *p >= 1.0 && *p <= 4000.0).or(f.size);
                    f.font = family(&toks[at + 1..].join(" ")).or(f.font.take());
                }
            }
            "text-align" => {
                f.align = match lv.as_str() {
                    "center" => Some(Align::Center),
                    "right" | "end" => Some(Align::Right),
                    "justify" => Some(Align::Justify),
                    "left" | "start" => Some(Align::Left),
                    _ => f.align,
                }
            }
            _ => {}
        }
    }
}

/// One side of a CSS border; `Some(None)`: no border.
fn css_border(v: &str) -> Option<Option<Line>> {
    let (mut style, mut width, mut color): (Option<&str>, Option<f64>, Option<Rgba>) = (None, None, None);
    for tok in v.split_whitespace() {
        let t = tok.to_ascii_lowercase();
        match t.as_str() {
            "none" | "hidden" => return Some(None),
            "solid" | "groove" | "ridge" | "inset" | "outset" | "double" => style = Some("solid"),
            "dashed" => style = Some("dash"),
            "dotted" => style = Some("sysDot"),
            "thin" => width = Some(0.75),
            "medium" => width = Some(2.25),
            "thick" => width = Some(3.75),
            _ => {
                if let Some(w) = css_len_pt(&t).filter(|_| t.chars().next().is_some_and(|c| c.is_ascii_digit() || c == '.')) {
                    width = Some(w);
                } else if let Some(c) = css_color(tok) {
                    color = Some(c);
                }
            }
        }
    }
    let style = style?;
    let width = width.unwrap_or(2.25);
    if width <= 0.0 {
        return Some(None);
    }
    let color = color.unwrap_or(Rgba { r: 0, g: 0, b: 0, a: 255 });
    Some(Some(Line {
        fill: Some(Fill::Solid { color: ColorRef::rgb(color) }),
        width: Some(width),
        dash: (style != "solid").then(|| Dash::Preset { name: style.into() }),
        ..Default::default()
    }))
}

/// A cell's own borders (left, right, top, bottom) from its CSS.
fn css_borders(css: &str) -> [Option<Line>; 4] {
    let mut b: [Option<Line>; 4] = Default::default();
    for decl in css.split(';') {
        let Some((k, v)) = decl.split_once(':') else { continue };
        let sides: &[usize] = match k.trim().to_ascii_lowercase().as_str() {
            "border" => &[0, 1, 2, 3],
            "border-left" => &[0],
            "border-right" => &[1],
            "border-top" => &[2],
            "border-bottom" => &[3],
            _ => continue,
        };
        if let Some(side) = css_border(v.trim().trim_end_matches("!important")) {
            for s in sides {
                b[*s] = side.clone();
            }
        }
    }
    b
}

/// A width in points from CSS `width` (absolute), else the `width` attribute (pixels); none for a percentage.
fn width_pt(attrs: &[(String, String)], css: &str) -> Option<f64> {
    let len = |v: &str| {
        let v = v.trim().to_ascii_lowercase();
        if v.is_empty() || v.ends_with('%') || v.ends_with("em") || v == "auto" { None } else { css_len_pt(&v).filter(|w| *w > 0.0) }
    };
    match css.split(';').filter_map(|d| d.split_once(':')).filter(|(k, _)| k.trim().eq_ignore_ascii_case("width")).last() {
        Some((_, v)) => len(v),
        None => attr(attrs, "width").and_then(len),
    }
}

struct HCell {
    paras: Vec<Paragraph>,
    colspan: usize,
    rowspan: usize,
    fill: Option<Rgba>,
    borders: [Option<Line>; 4],
    anchor: Option<Anchor>,
}

struct El {
    tag: Tag,
    fmt: Fmt,
}

/// The first index of `needle` (ASCII, lower case) in `hay` from `from`, any case.
fn find_ci(hay: &str, from: usize, needle: &str) -> Option<usize> {
    let (h, n) = (hay.as_bytes(), needle.as_bytes());
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    (from..=h.len() - n.len()).find(|&i| h[i..i + n.len()].iter().zip(n).all(|(a, b)| a.to_ascii_lowercase() == *b))
}

/// Text as a browser shows it: runs of white space one space, kept at the edges (the caller drops a space a line starts with).
fn collapsed(raw: &str) -> String {
    let text = super::richclip::decode_text(raw);
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !space {
                out.push(' ');
            }
            space = true;
        } else {
            out.push(ch);
            space = false;
        }
    }
    out
}

/// A paragraph without the spaces at its edges.
fn trim_edges(p: &mut Paragraph) {
    while p.runs.first().is_some_and(|r| r.text.trim().is_empty()) {
        p.runs.remove(0);
    }
    while p.runs.last().is_some_and(|r| r.text.trim().is_empty()) {
        p.runs.pop();
    }
    if let Some(r) = p.runs.first_mut() {
        r.text = r.text.trim_start().to_string();
    }
    if let Some(r) = p.runs.last_mut() {
        r.text = r.text.trim_end().to_string();
    }
}

/// A new paragraph in the cell, unless the last one is still empty.
fn break_para(c: &mut HCell) {
    if c.paras.last().is_none_or(|p| !p.runs.is_empty()) {
        c.paras.push(Paragraph::default());
    }
}

/// The first table of `html` as a PowerPoint table (see the module), and how many tables the HTML holds; `None` when it holds
/// no table. A table inside a cell becomes that cell's text, one paragraph a cell (PowerPoint has no table in a table); a cell
/// spans at most the rows the table has (as a browser reads a rowspan past the last row).
pub fn read(html: &str, keep_source: bool) -> Option<Found> {
    let mut css = Css::default();
    let mut stack: Vec<El> = Vec::new();
    let mut tables = 0usize;
    // the first table, while it is read: its depth on the stack, rows, the cell being read
    let mut depth: Option<usize> = None;
    let mut done = false;
    let mut rows: Vec<Vec<HCell>> = Vec::new();
    let mut row: Option<Vec<HCell>> = None;
    let mut cell: Option<HCell> = None;
    let mut cols: Vec<Option<f64>> = Vec::new();
    let mut first: Vec<Option<f64>> = Vec::new();
    let b = html.as_bytes();
    let mut i = 0usize;
    let finish_cell = |cell: &mut Option<HCell>, row: &mut Option<Vec<HCell>>| {
        if let Some(c) = cell.take() {
            row.get_or_insert_with(Vec::new).push(c);
        }
    };
    let finish_row = |row: &mut Option<Vec<HCell>>, rows: &mut Vec<Vec<HCell>>| {
        if let Some(r) = row.take().filter(|r| !r.is_empty()) {
            rows.push(r);
        }
    };
    // the tables open inside the first one (their rows and cells are text of the cell holding them)
    let nested = |stack: &[El], depth: Option<usize>| depth.map_or(0, |d| stack.iter().skip(d + 1).filter(|e| e.tag.name == "table").count());
    while i < b.len() {
        if b[i] == b'<' {
            if html[i..].starts_with("<!--") {
                i = html[i..].find("-->").map(|k| i + k + 3).unwrap_or(b.len());
                continue;
            }
            let end = html[i..].find('>').map(|k| i + k).unwrap_or(b.len());
            let raw = &html[i + 1..end];
            i = end + 1;
            if raw.starts_with('!') || raw.starts_with('?') {
                continue;
            }
            if let Some(name) = raw.strip_prefix('/') {
                let name = name.trim().to_ascii_lowercase();
                if let Some(k) = stack.iter().rposition(|e| e.tag.name == name) {
                    if depth.is_some() && !done {
                        let inner = nested(&stack[..=k], depth) > 0;
                        match name.as_str() {
                            _ if inner && matches!(name.as_str(), "td" | "th" | "tr" | "table" | "p" | "div" | "li") => {
                                if let Some(c) = cell.as_mut() {
                                    break_para(c);
                                }
                            }
                            "td" | "th" => finish_cell(&mut cell, &mut row),
                            "tr" => {
                                finish_cell(&mut cell, &mut row);
                                finish_row(&mut row, &mut rows);
                            }
                            "table" if depth == Some(k) => {
                                finish_cell(&mut cell, &mut row);
                                finish_row(&mut row, &mut rows);
                                done = true;
                            }
                            "p" | "div" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                                if let Some(c) = cell.as_mut() {
                                    break_para(c);
                                }
                            }
                            _ => {}
                        }
                    }
                    stack.truncate(k);
                }
                continue;
            }
            let (name, attrs, self_close) = parse_tag(raw);
            if matches!(name.as_str(), "style" | "script" | "title" | "textarea") {
                let to = find_ci(html, i, &format!("</{name}")).unwrap_or(b.len());
                if name == "style" {
                    css.add(&html[i..to]);
                }
                i = html[to..].find('>').map(|k| to + k + 1).unwrap_or(b.len());
                continue;
            }
            let tag = Tag::of(&name, &attrs);
            // a background is the fill of the cells under it (a row's, a table's: inherited down to the cell, never into its text)
            let mut fmt = stack.last().map(|e| e.fmt.clone()).unwrap_or_default();
            match name.as_str() {
                "b" | "strong" | "th" => fmt.bold = true,
                "i" | "em" => fmt.italic = true,
                "u" | "ins" => fmt.underline = true,
                "s" | "strike" | "del" => fmt.strike = true,
                _ => {}
            }
            if let Some(a) = attr(&attrs, "align").filter(|_| name != "table") {
                fmt.align = match a.to_ascii_lowercase().as_str() {
                    "center" | "middle" => Some(Align::Center),
                    "right" => Some(Align::Right),
                    "justify" => Some(Align::Justify),
                    "left" => Some(Align::Left),
                    _ => fmt.align,
                };
            }
            let inherited = fmt.background;
            if let Some(c) = attr(&attrs, "bgcolor").and_then(css_color) {
                fmt.background = Some(c);
            }
            // the stylesheet, then the element's own style, then what either marks !important (the element's last)
            let (sheet, sheet_important) = if css.rules.is_empty() { Default::default() } else { css.decls_for(&tag, &as_parsed(&stack, &name)) };
            let own = attr(&attrs, "style").unwrap_or("");
            let (own_normal, own_important) = by_weight(own);
            let decls = [sheet.as_str(), &own_normal.join(";"), &sheet_important, &own_important.join(";")].join(";");
            apply(&decls, &mut fmt);
            // a page's or a paragraph's background fills no cell
            if !matches!(name.as_str(), "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th") {
                fmt.background = inherited;
            }
            let inner = nested(&stack, depth) > 0;
            if name == "table" && !stack.iter().any(|e| e.tag.name == "table") {
                tables += 1;
            }
            let reading = depth.is_some() && !done;
            match name.as_str() {
                "table" if depth.is_none() => depth = Some(stack.len()),
                "table" | "tr" | "td" | "th" if reading && (inner || name == "table") => {
                    if let Some(c) = cell.as_mut() {
                        break_para(c);
                    }
                }
                "col" if reading && !inner && row.is_none() && rows.is_empty() => {
                    let span = attr(&attrs, "span").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1).clamp(1, MAX + 1);
                    cols.extend(std::iter::repeat_n(width_pt(&attrs, &decls), span));
                }
                "tr" if reading => {
                    finish_cell(&mut cell, &mut row);
                    finish_row(&mut row, &mut rows);
                    row = Some(Vec::new());
                }
                "td" | "th" if reading => {
                    finish_cell(&mut cell, &mut row);
                    // past PowerPoint's 75, a span only says the table is too large (it is refused before any grid is made)
                    let span = |k: &str| attr(&attrs, k).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1).clamp(1, MAX + 1);
                    let colspan = span("colspan");
                    if rows.is_empty() {
                        let w = if colspan == 1 { width_pt(&attrs, &decls) } else { None };
                        first.extend(std::iter::repeat_n(w, colspan));
                    }
                    let anchor = decls
                        .split(';')
                        .filter_map(|d| d.split_once(':'))
                        .filter(|(k, _)| k.trim().eq_ignore_ascii_case("vertical-align"))
                        .last()
                        .map(|(_, v)| v.trim().trim_end_matches("!important").trim().to_ascii_lowercase())
                        .or_else(|| attr(&attrs, "valign").map(str::to_ascii_lowercase))
                        .and_then(|v| match v.as_str() {
                            "top" => Some(Anchor::Top),
                            "middle" | "center" => Some(Anchor::Middle),
                            "bottom" => Some(Anchor::Bottom),
                            _ => None,
                        });
                    cell = Some(HCell {
                        paras: vec![Paragraph::default()],
                        colspan,
                        rowspan: span("rowspan"),
                        fill: fmt.background,
                        borders: css_borders(&decls),
                        anchor,
                    });
                    fmt.background = None;
                }
                "br" | "p" | "div" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" if reading => {
                    if let Some(c) = cell.as_mut() {
                        break_para(c);
                    }
                }
                _ => {}
            }
            let void = matches!(name.as_str(), "br" | "col" | "img" | "hr" | "meta" | "link" | "input" | "wbr" | "area" | "base");
            if !void && !self_close {
                stack.push(El { tag, fmt });
            }
            continue;
        }
        let end = html[i..].find('<').map(|k| i + k).unwrap_or(b.len());
        let raw = &html[i..end];
        i = end;
        let Some(c) = cell.as_mut().filter(|_| depth.is_some() && !done) else { continue };
        let mut text = collapsed(raw);
        let f = stack.last().map(|e| e.fmt.clone()).unwrap_or_default();
        let Some(p) = c.paras.last_mut() else { continue };
        // a space at a line's start, or after one already there, is not shown
        if p.runs.last().is_none_or(|r| r.text.ends_with(' ')) {
            text = text.trim_start().to_string();
        }
        if text.is_empty() {
            continue;
        }
        if p.props.align.is_none() && keep_source {
            p.props.align = f.align;
        }
        let mut props = RunProps {
            bold: f.bold.then_some(true),
            italic: f.italic.then_some(true),
            underline: f.underline.then(|| "sng".to_string()),
            ..Default::default()
        };
        if keep_source {
            if f.strike {
                props.strike = Some(deckcraft_model::text::Strike::Single);
            }
            props.fill = f.color.map(|c| Fill::Solid { color: ColorRef::rgb(c) });
            props.size = f.size;
            props.font = f.font.clone();
        }
        p.runs.push(Run::with(text, props));
    }
    finish_cell(&mut cell, &mut row);
    finish_row(&mut row, &mut rows);
    if depth.is_none() || rows.is_empty() {
        return None;
    }
    let nrows = rows.len();
    // how wide: the widest row's spans (a lower bound of the grid), refused past 75 before any grid is made
    let widest = rows.iter().map(|r| r.iter().map(|c| c.colspan).sum::<usize>()).max().unwrap_or(1);
    if nrows > MAX || widest > MAX {
        return Some(Found { table: None, rows: nrows, cols: widest, sized: false, tables });
    }
    // The grid: each cell at the first free column of its row, rows a merged cell spans above taken
    let mut grid: Vec<Vec<Option<Cell>>> = vec![Vec::new(); nrows];
    for (r, hrow) in rows.into_iter().enumerate() {
        let mut c = 0usize;
        for h in hrow {
            while grid[r].get(c).is_some_and(Option::is_some) {
                c += 1;
            }
            let rowspan = h.rowspan.min(nrows - r);
            let mut paras: Vec<Paragraph> = h.paras;
            paras.iter_mut().for_each(trim_edges);
            while paras.len() > 1 && paras.last().is_some_and(|p| p.runs.is_empty()) {
                paras.pop();
            }
            let mut cell = Cell {
                text: TextBody { paragraphs: paras, ..TextBody::from_text("") },
                grid_span: h.colspan as u32,
                row_span: rowspan as u32,
                ..Cell::new("")
            };
            if keep_source {
                cell.fill = h.fill.map(|c| Fill::Solid { color: ColorRef::rgb(c) });
                cell.borders = h.borders;
                cell.anchor = h.anchor;
            }
            for (rr, grid_row) in grid.iter_mut().enumerate().skip(r).take(rowspan) {
                for cc in c..c + h.colspan {
                    if grid_row.len() <= cc {
                        grid_row.resize(cc + 1, None);
                    }
                    grid_row[cc] = Some(if rr == r && cc == c {
                        cell.clone()
                    } else {
                        Cell { h_merge: cc > c, v_merge: rr > r, grid_span: 1, row_span: 1, ..Cell::new("") }
                    });
                }
            }
            c += h.colspan;
        }
    }
    let ncols = grid.iter().map(Vec::len).max().unwrap_or(1).max(1);
    if ncols > MAX {
        return Some(Found { table: None, rows: nrows, cols: ncols, sized: false, tables });
    }
    let given = |w: &Vec<Option<f64>>| (w.len() == ncols && w.iter().all(Option::is_some)).then(|| w.iter().flatten().copied().collect::<Vec<f64>>());
    let widths = given(&cols).or_else(|| given(&first));
    let mut table = Table { style: if keep_source { "none".into() } else { Table::default().style }, ..Table::default() };
    let sized = widths.is_some();
    table.cols = widths.unwrap_or_else(|| vec![0.0; ncols]);
    table.rows = grid
        .into_iter()
        .map(|cells| {
            let mut cells: Vec<Cell> = cells.into_iter().map(|c| c.unwrap_or_else(|| Cell::new(""))).collect();
            cells.resize_with(ncols, || Cell::new(""));
            // one line of its largest text and the cell's default margins; the caller lays the rows out to their text
            let size =
                cells.iter().flat_map(|c| c.text.paragraphs.iter().flat_map(|p| p.runs.iter().filter_map(|r| r.props.size))).fold(0.0f64, f64::max);
            let size = if size > 0.0 { size } else { 18.0 };
            Row { height: size * 1.2 + 7.2, cells }
        })
        .collect();
    Some(Found { table: Some(table), rows: nrows, cols: ncols, sized, tables })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(c: &Cell) -> String {
        c.text.paragraphs.iter().map(|p| p.runs.iter().map(|r| r.text.as_str()).collect::<String>()).collect::<Vec<_>>().join("\n")
    }

    const REPORT: &str = "<!doctype html><html><head><style>\nbody { font: 13px Arial, Helvetica, sans-serif }\n\
        th { background: #dde4ee; border: 1px solid #8a9ab0; text-align: left }\ntd { border: 1px solid #d0d0d0 } td.n { text-align: right }\n\
        tr.g td { background: #eef2fa; font-weight: bold }\n@media print { td { color: red } }\n</style></head><body><h1>1-Week Lookahead</h1>\
        <table><thead><tr><th>Activity ID</th><th>Name</th><th>Total Float</th></tr></thead><tbody>\
        <tr class=g><td colspan=3>WBS 2 Engineering</td></tr>\
        <tr><td>A1000</td><td>Pile caps &amp; raft<br>zone 2</td><td class=n>-35</td></tr></tbody></table>\
        <table><tr><td>a second table</td></tr></table></body></html>";

    #[test]
    fn a_report_table_with_the_destination_style() {
        let f = read(REPORT, false).expect("a table");
        assert_eq!(f.tables, 2);
        let t = f.table.as_ref().expect("built");
        assert_eq!((t.n_rows(), t.n_cols()), (3, 3));
        assert_eq!(t.style, Table::default().style, "the deck's table style");
        assert_eq!(text(&t.rows[0].cells[0]), "Activity ID");
        assert_eq!(t.rows[0].cells[0].text.paragraphs[0].runs[0].props.bold, Some(true), "a header cell's text is bold");
        // the merged group row
        assert_eq!(t.rows[1].cells[0].grid_span, 3);
        assert!(t.rows[1].cells[1].h_merge && t.rows[1].cells[2].h_merge);
        assert_eq!(text(&t.rows[2].cells[1]), "Pile caps & raft\nzone 2");
        // the source's fills, borders, fonts and alignment are left to the style
        assert!(t.rows[0].cells[0].fill.is_none() && t.rows[0].cells[0].borders.iter().all(Option::is_none));
        assert!(t.rows[2].cells[2].text.paragraphs[0].props.align.is_none());
        assert!(!f.sized, "no widths given");
    }

    #[test]
    fn a_report_table_keeping_its_source_formatting() {
        let f = read(REPORT, true).expect("a table");
        let t = f.table.as_ref().expect("built");
        assert_eq!(t.style, "none");
        let head = &t.rows[0].cells[0];
        assert_eq!(head.fill, Some(Fill::Solid { color: ColorRef::rgb(Rgba { r: 0xdd, g: 0xe4, b: 0xee, a: 255 }) }));
        let top = head.borders[2].as_ref().expect("its own border");
        assert_eq!(top.width, Some(0.75));
        assert_eq!(top.fill, Some(Fill::Solid { color: ColorRef::rgb(Rgba { r: 0x8a, g: 0x9a, b: 0xb0, a: 255 }) }));
        // the group row's cells: shaded and bold through a descendant selector
        assert_eq!(t.rows[1].cells[0].fill, Some(Fill::Solid { color: ColorRef::rgb(Rgba { r: 0xee, g: 0xf2, b: 0xfa, a: 255 }) }));
        assert_eq!(t.rows[1].cells[0].text.paragraphs[0].runs[0].props.bold, Some(true));
        // a class selector aligns the float; the page's font reaches the cells; an @media rule is not applied
        let float = &t.rows[2].cells[2].text.paragraphs[0];
        assert_eq!(float.props.align, Some(Align::Right));
        assert_eq!((float.runs[0].props.size, float.runs[0].props.font.as_deref()), (Some(9.75), Some("Arial")));
        assert!(float.runs[0].props.fill.is_none());
    }

    #[test]
    fn excels_web_page_gives_its_column_widths() {
        let html = "<table><col width=64 style='width:48pt'><col width=128 span=2 style='width:96pt'>\
                    <tr><td>1</td><td>2</td><td>3</td></tr><tr><td rowspan=2>a</td><td>b</td><td>c</td></tr><tr><td>d</td><td>e</td></tr></table>";
        let t = read(html, false).expect("a table").table.expect("built");
        assert_eq!(t.cols, vec![48.0, 96.0, 96.0]);
        assert_eq!(t.rows[1].cells[0].row_span, 2);
        assert!(t.rows[2].cells[0].v_merge);
        assert_eq!(text(&t.rows[2].cells[1]), "d");
        assert!(read("<p>no table here</p>", false).is_none());
    }

    fn built(html: &str, keep: bool) -> Table {
        read(html, keep).expect("a table").table.expect("built")
    }

    #[test]
    fn spans_past_the_table_are_bounded_never_allocated() {
        // a 60-byte page with rowspan=2000000 killed the process (the grid was made before the 75 check)
        let f = read("<table><tr><td rowspan=2000000>a</td><td>b</td></tr></table>", false).expect("a table");
        let t = f.table.expect("a rowspan past the last row reaches the last row, as a browser reads it");
        assert_eq!((t.n_rows(), t.n_cols()), (1, 2));
        let f = read("<table><tr><td colspan=100000000>a</td></tr></table>", false).expect("a table");
        assert!(f.table.is_none() && f.cols > MAX, "refused, never built");
        let t = built("<table><tr><td rowspan=3>a</td><td>b</td></tr></table>", false);
        assert_eq!(t.n_rows(), 1, "no empty rows added");
    }

    #[test]
    fn a_table_in_a_cell_is_that_cells_text() {
        let t = built(
            "<table><tr><td>outer1<table><tr><td>in1</td><td>in2</td></tr><tr><td>in3</td><td>in4</td></tr></table></td><td>outer2</td></tr><tr><td>o3</td><td>o4</td></tr></table>",
            false,
        );
        assert_eq!((t.n_rows(), t.n_cols()), (2, 2));
        assert_eq!(text(&t.rows[0].cells[0]), "outer1\nin1\nin2\nin3\nin4");
        assert_eq!(text(&t.rows[0].cells[1]), "outer2");
        assert_eq!(read("<table><tr><td><table><tr><td>x</td></tr></table></td></tr></table>", false).unwrap().tables, 1);
    }

    #[test]
    fn spaces_between_runs_and_paragraphs_in_a_cell() {
        let t = built(
            "<table><tr><td>Total <b>cost</b></td><td>Pile caps <span>and</span> raft</td><td>a<p>b</p></td><td>  x  </td></tr></table>",
            false,
        );
        assert_eq!(text(&t.rows[0].cells[0]), "Total cost");
        assert_eq!(text(&t.rows[0].cells[1]), "Pile caps and raft");
        assert_eq!(text(&t.rows[0].cells[2]), "a\nb");
        assert_eq!(text(&t.rows[0].cells[3]), "x");
    }

    #[test]
    fn a_rows_or_tables_background_fills_its_cells_but_the_pages_does_not() {
        let html = "<style>body { background: #ffffff } tr.g { background: #eef2fa } table { background: #fafafa } td.own { background: #101010 }</style>\
                    <table><tr class=g><td>a</td><td class=own>b</td></tr><tr bgcolor=\"#00ff00\"><td>c</td></tr><tr><td>d</td></tr></table>";
        let t = built(html, true);
        let fill = |r: usize, c: usize| match &t.rows[r].cells[c].fill {
            Some(Fill::Solid { color: ColorRef { base: deckcraft_model::style::ColorBase::Rgb { rgb }, .. } }) => *rgb,
            _ => Rgba { r: 1, g: 2, b: 3, a: 0 },
        };
        assert_eq!(fill(0, 0), Rgba { r: 0xee, g: 0xf2, b: 0xfa, a: 255 });
        assert_eq!(fill(0, 1), Rgba { r: 0x10, g: 0x10, b: 0x10, a: 255 });
        assert_eq!(fill(1, 0), Rgba { r: 0, g: 255, b: 0, a: 255 });
        assert_eq!(fill(2, 0), Rgba { r: 0xfa, g: 0xfa, b: 0xfa, a: 255 }, "the table's, not the page's");
    }

    #[test]
    fn the_stylesheet_reader_takes_at_rules_quotes_important_and_tbody() {
        let html = "<style>@charset \"utf-8\"; @import url(x.css); td { color: #010101 !important } th { color: #020202 } \
                    td.q { font-family: \"a}b\"; color: #030303 } table > tbody > tr > td { font-weight: bold } table > tr > td { font-style: italic }</style>\
                    <table><tr><td style='color:#ff0000'>a</td><td class=q>b</td></tr></table>";
        let t = built(html, true);
        let run = |c: usize| t.rows[0].cells[c].text.paragraphs[0].runs[0].props.clone();
        assert_eq!(run(0).fill, Some(Fill::Solid { color: ColorRef::rgb(Rgba { r: 1, g: 1, b: 1, a: 255 }) }), "!important over the own style");
        assert_eq!(run(0).bold, Some(true), "a row straight in a table sits in a tbody");
        assert_eq!(run(0).italic, None, "so `table > tr` does not match, as in a browser");
        assert_eq!(run(1).font.as_deref(), Some("a}b"), "a brace in a quoted string does not end the rule");
        // the font shorthand keeps a size within 1 to 4000 pt
        let t = built("<table><tr><td style='font: 99999px Arial'>x</td></tr></table>", true);
        assert_eq!(t.rows[0].cells[0].text.paragraphs[0].runs[0].props.size, None);
    }
}
