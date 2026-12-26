//! WHIQ deck work over MCP, against the built binary: decks made PowerPoint's way (a new slide on a
//! layout, the inserts, in one batch), a picture marked up in percent of it (with a regression slide rendered to
//! PNG), a deck from a company template with its masters and layouts, `.potx`, export, and in-place
//! editing that keeps media, animations, embedded fonts and unmodelled parts.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::io::Write as _;
use std::path::{Path, PathBuf};

use common::{Mcp, native_deck, png_size, scratch, zip_bytes, zip_names, zip_text};
use serde_json::{Value, json};

fn start(dir: &Path) -> Mcp {
    let d = dir.to_str().unwrap();
    Mcp::start(dir, &["--automation-read-root", d, "--automation-write-root", d, "--author", "Deck Test"], &[])
}

/// A plain picture to put on slides: a rendered blank slide.
fn picture(m: &mut Mcp, dir: &Path, name: &str) -> PathBuf {
    m.ok("new", json!({"blank": false}));
    let p = dir.join(name);
    m.ok("render", json!({"path": p.to_str().unwrap(), "scale": 0.5}));
    m.ok("close", json!({}));
    p
}

fn slides(m: &mut Mcp) -> Vec<Value> {
    m.ok("inspect", json!({}))["slides"].as_array().unwrap().clone()
}

fn shapes(m: &mut Mcp, index: usize) -> Vec<Value> {
    m.ok("inspect", json!({"slide": index}))["shapes"].as_array().unwrap().clone()
}


/// Mean colour of the pixels within `r` of (x, y).
fn around(img: &image::RgbaImage, x: f64, y: f64, r: i64) -> Vec<[u8; 3]> {
    let mut v = vec![];
    for dy in -r..=r {
        for dx in -r..=r {
            let (px, py) = (x as i64 + dx, y as i64 + dy);
            if px >= 0 && py >= 0 && (px as u32) < img.width() && (py as u32) < img.height() {
                let p = img.get_pixel(px as u32, py as u32);
                v.push([p[0], p[1], p[2]]);
            }
        }
    }
    v
}

/// The marks a site picture gets, the PowerPoint way: shapes drawn over it, placed in percent of the picture (`percentOf`), then
/// filled and outlined with shape.fill and shape.line (item 64 A2: what picture.overlay drew, without a format of our own).
fn markup(id: &Value) -> Value {
    json!([
        {"command": "shape.insert", "params": {"preset": "rect", "percentOf": id, "rect": [10, 10, 25, 20], "text": "Storage"}},
        {"command": "shape.fill", "params": {"color": "#2B6CB0", "transparency": 0.65}},
        {"command": "shape.line", "params": {"color": "#2B6CB0"}},
        {"command": "shape.insert", "params": {"preset": "ellipse", "percentOf": id, "rect": [55, 15, 30, 40], "text": "Crane radius"}},
        {"command": "shape.fill", "params": {"none": true}},
        {"command": "shape.line", "params": {"color": "#C53030", "dash": "dash"}},
        {"command": "shape.insert", "params": {"preset": "line", "percentOf": id, "rect": [5, 60, 90, 30], "flip": "v"}},
        {"command": "shape.line", "params": {"color": "#2F855A", "width": 2, "head": "triangle", "tail": "triangle"}},
        {"command": "shape.freeform", "params": {"percentOf": id, "points": [[5, 50], [20, 45], [35, 55], [50, 48]]}},
        {"command": "shape.line", "params": {"color": "#DD6B20", "width": 2, "tail": "triangle"}},
        {"command": "shape.freeform", "params": {"percentOf": id, "points": [[60, 70], [80, 65], [90, 85], [65, 90]], "closed": true}},
        {"command": "shape.fill", "params": {"color": "#6B46C1", "transparency": 0.65}},
        {"command": "shape.line", "params": {"color": "#6B46C1"}},
        {"command": "insert.textBox", "params": {"percentOf": id, "rect": [40, 92, 30, 6], "text": "Gate 1", "color": "#1A202C"}}
    ])
}

/// The mark-up regression slide: every kind of mark on a 16:9 picture placed at 224, 122.4, 512 × 288, rendered to PNG and probed
/// where each mark must be, in percent of the picture.
#[test]
fn marking_up_a_picture_in_percent_renders_every_mark() {
    let dir = scratch("markup");
    let mut m = start(&dir);
    picture(&mut m, &dir, "plain.png");
    m.ok("new", json!({"blank": true}));
    m.ok("execute", json!({"command": "slide.new", "params": {"layout": "blank"}}));
    let id = m.ok("execute", json!({"command": "insert.picture", "params": {"path": "plain.png", "x": 224, "y": 122.4, "w": 512, "h": 288}}))["id"].clone();
    let r = m.call("batch", json!({"commands": markup(&id)}));
    assert_eq!(r["isError"], false, "{r}");
    m.ok("save", json!({"path": "markup.pptx"}));
    let png = dir.join("markup-regression.png");
    m.ok("render", json!({"slide": 0, "scale": 1, "path": png.to_str().unwrap()}));
    let bytes = std::fs::read(&png).unwrap();
    // Kept for people to look at.
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("markup-regression.png");
    let _ = std::fs::write(&out, &bytes);
    let _ = std::fs::copy(dir.join("markup.pptx"), PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("markup-regression.pptx"));
    let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
    assert_eq!((img.width(), img.height()), (960, 540));
    let (bx, by, bw, bh) = (224.0, 122.4, 512.0, 288.0);
    let at = |px: f64, py: f64| (bx + px / 100.0 * bw, by + py / 100.0 * bh);
    let any = |pts: &[[u8; 3]], f: &dyn Fn([u8; 3]) -> bool| pts.iter().any(|p| f(*p));
    let all = |pts: &[[u8; 3]], f: &dyn Fn([u8; 3]) -> bool| pts.iter().all(|p| f(*p));
    let (r_, g_, b_) = (|p: [u8; 3]| i32::from(p[0]), |p: [u8; 3]| i32::from(p[1]), |p: [u8; 3]| i32::from(p[2]));
    // Filled rectangle: tinted blue inside (away from its text).
    let (x, y) = at(13.0, 12.0);
    assert!(all(&around(&img, x, y, 2), &|p| b_(p) > r_(p) + 25), "rect fill at {x},{y}");
    // Dashed ellipse: an outline, not filled; its left edge is red somewhere along a dash.
    let (x, y) = at(70.0, 20.0);
    assert!(all(&around(&img, x, y, 2), &|p| r_(p) > 200 && g_(p) > 200 && b_(p) > 200), "dashed ellipse is not filled");
    let (x, y) = at(55.0, 35.0);
    assert!(any(&around(&img, x, y, 6), &|p| r_(p) > g_(p) + 60 && r_(p) > b_(p) + 60), "ellipse outline at {x},{y}");
    // Straight line with arrows: green at its middle.
    let (x, y) = at(50.0, 75.0);
    assert!(any(&around(&img, x, y, 3), &|p| g_(p) > r_(p) + 40 && g_(p) > b_(p) + 10), "line at {x},{y}");
    // Open freeform route: orange along its first leg.
    let (x, y) = at(12.5, 47.5);
    assert!(any(&around(&img, x, y, 3), &|p| r_(p) > b_(p) + 80), "route at {x},{y}");
    // Filled freeform compound: tinted purple inside.
    let (x, y) = at(75.0, 75.0);
    assert!(all(&around(&img, x, y, 2), &|p| b_(p) > g_(p) + 20 && r_(p) > g_(p)), "compound fill at {x},{y}");
    // Text box: dark letters in its box.
    let (x, y) = at(45.0, 94.5);
    assert!(any(&around(&img, x, y, 8), &|p| r_(p) + g_(p) + b_(p) < 250), "label at {x},{y}");

    // The shapes are native and editable: geometry and line ends in the file.
    let xml = zip_text(&dir.join("markup.pptx"), "ppt/slides/slide1.xml");
    for needle in [
        "<a:prstDash val=\"dash\"/>",
        "<a:tailEnd type=\"triangle\"",
        "<a:headEnd type=\"triangle\"",
        "<a:custGeom>",
        "<a:close/>",
        "prst=\"ellipse\"",
        "prst=\"line\"",
        "<a:alpha val=\"35000\"/>",
    ] {
        assert!(xml.contains(needle), "{needle}");
    }
    assert_eq!(shapes(&mut m, 0).len(), 1 + 6, "the picture and six marks");
}

/// A drawing with the Polaris scan's aspect (4967 × 3509), letterboxed in a full-width slot.
fn drawing(dir: &Path) -> PathBuf {
    let p = dir.join("drawing.png");
    image::RgbImage::from_pixel(1415, 1000, image::Rgb([250, 250, 245])).save(&p).unwrap();
    p
}

fn box_of(shapes: &[Value], id: &Value) -> [f64; 4] {
    let s = shapes.iter().find(|s| s["id"] == *id).unwrap_or_else(|| panic!("no shape {id}"));
    let b = s["box"].as_array().unwrap();
    [0, 1, 2, 3].map(|k| b[k].as_f64().unwrap())
}

fn assert_box(got: [f64; 4], want: [f64; 4], what: &str) {
    assert!(got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.05), "{what}: {got:?}, expected {want:?}");
}

/// `percentOf` places each mark in percent of the picture's box; `relativeTo: image` measures the picture as it shows, which is the
/// box itself when nothing pads it (a letterboxed picture, padded by a negative crop as PowerPoint's Crop > Fit writes it, is
/// measured inside its padding: insert::tests::percent_of_the_image_measures_a_letterboxed_picture_inside_its_padding).
#[test]
fn percent_of_a_picture_places_each_mark_on_it() {
    let dir = scratch("markup-image");
    let mut m = start(&dir);
    drawing(&dir);
    m.ok("new", json!({"blank": true}));
    m.ok("batch", json!({"commands": [
        {"command": "slide.new", "params": {"layout": "titleOnly", "title": "Plan"}},
        {"command": "insert.picture", "params": {"path": "drawing.png", "x": 43.2, "y": 122.4, "w": 400}}
    ]}));
    let sh = shapes(&mut m, 0);
    let pic = sh.iter().find(|s| s["kind"] == "picture").unwrap();
    let id = pic["id"].clone();
    let b = pic["box"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect::<Vec<_>>();
    let ins = |m: &mut Mcp, p: Value| m.ok("execute", json!({"command": "shape.insert", "params": p}))["id"].clone();
    let whole = ins(&mut m, json!({"preset": "rect", "percentOf": id, "relativeTo": "image", "rect": [0, 0, 100, 100], "text": "Whole"}));
    let compound = ins(&mut m, json!({"preset": "rect", "percentOf": id, "rect": [8, 12, 22, 14], "text": "TP-001"}));
    let road = ins(&mut m, json!({"preset": "line", "percentOf": id, "rect": [5, 85, 87, 0]}));
    let route = m.ok("execute", json!({"command": "shape.freeform", "params": {"percentOf": id, "points": [[0, 0], [100, 100]]}}))["id"].clone();
    let label = m.ok("execute", json!({"command": "insert.textBox", "params": {"percentOf": id, "rect": [40, 92, 30, 6], "text": "Gate 1"}}))["id"].clone();
    let sh = shapes(&mut m, 0);
    let (ix, iy, iw, ih) = (b[0], b[1], b[2], b[3]);
    assert_box(box_of(&sh, &whole), [ix, iy, iw, ih], "the whole picture");
    assert_box(box_of(&sh, &compound), [ix + 0.08 * iw, iy + 0.12 * ih, 0.22 * iw, 0.14 * ih], "a compound");
    assert_box(box_of(&sh, &road), [ix + 0.05 * iw, iy + 0.85 * ih, 0.87 * iw, 0.0], "a haul road");
    assert_box(box_of(&sh, &route), [ix, iy, iw, ih], "a route corner to corner");
    let lb = box_of(&sh, &label);
    assert!((lb[0] - (ix + 0.4 * iw)).abs() < 0.05 && (lb[1] - (iy + 0.92 * ih)).abs() < 0.05, "a label where it was put: {lb:?}");
}

/// Placing in percent is refused in words when it cannot be read, and nothing is inserted.
#[test]
fn percent_placing_is_refused_in_words_when_it_cannot_be_read() {
    let dir = scratch("markup-refused");
    let mut m = start(&dir);
    let pic = picture(&mut m, &dir, "p.png");
    m.ok("new", json!({}));
    let id = m.ok("execute", json!({"command": "insert.picture", "params": {"path": pic.to_str().unwrap(), "x": 100, "y": 100, "w": 400, "h": 225}}))["id"].clone();
    let rect = m.ok("execute", json!({"command": "shape.insert", "params": {"preset": "rect", "percentOf": id, "rect": [10, 10, 20, 20]}}));
    assert_eq!(box_of(&shapes(&mut m, 0), &rect["id"]), [140.0, 122.5, 80.0, 45.0], "percent of the picture box");
    let before = shapes(&mut m, 0).len();
    for (params, says) in [
        (json!({"preset": "rect", "percentOf": id}), "needs `rect"),
        (json!({"preset": "rect", "relativeTo": "image", "rect": [0, 0, 10, 10]}), "give `percentOf"),
        (json!({"preset": "rect", "percentOf": rect["id"], "relativeTo": "image", "rect": [0, 0, 10, 10]}), "not a picture"),
        (json!({"preset": "rect", "percentOf": 9999, "rect": [0, 0, 10, 10]}), "no shape 9999"),
        (json!({"preset": "rect", "percentOf": id, "rect": [0, 0, 10]}), "4 numbers"),
        (json!({"preset": "rect", "percentOf": id, "relativeTo": "visible", "rect": [0, 0, 10, 10]}), "box, image"),
    ] {
        let e = m.err("execute", json!({"command": "shape.insert", "params": params}));
        assert!(e.to_string().contains(says), "{params}: {e}");
    }
    m.ok("execute", json!({"command": "shape.rotate", "params": {"ids": [id], "deg": 30}}));
    let e = m.err("execute", json!({"command": "shape.insert", "params": {"preset": "rect", "percentOf": id, "rect": [0, 0, 10, 10]}}));
    assert!(e.to_string().contains("rotated"), "{e}");
    let e = m.err("execute", json!({"command": "shape.freeform", "params": {"points": [[0, 0], [10, "x"]]}}));
    assert!(e.to_string().contains("point 1"), "{e}");
    assert_eq!(shapes(&mut m, 0).len(), before, "nothing was inserted");
}

/// A company template: its theme (colours, fonts), masters with their logo and decorations, and
/// its layouts, so a deck made from it the PowerPoint way (open the template, new slides on its
/// layouts, save as a presentation) looks like it; `.potx` saved with the template type.
#[test]
fn a_deck_built_from_a_company_template_takes_its_theme_masters_and_layouts() {
    let dir = scratch("template");
    let mut m = start(&dir);
    let logo = picture(&mut m, &dir, "logo.png");
    // The company's template: own palette and fonts, a logo on the master, renamed layouts.
    m.ok("new", json!({}));
    m.ok("execute", json!({"command": "design.colors", "params": {"colors": {"accent1": "#C0392B", "accent2": "#27AE60", "dk2": "#2C3E50"}}}));
    m.ok("execute", json!({"command": "design.fonts", "params": {"major": "Merriweather", "minor": "Lato"}}));
    m.ok("execute", json!({"command": "view.slideMaster", "params": {"master": 0}}));
    m.ok("execute", json!({"command": "insert.picture", "params": {"path": logo.to_str().unwrap(), "x": 840, "y": 20, "w": 100, "h": 56}}));
    m.ok("execute", json!({"command": "master.renameLayout", "params": {"name": "ACME Title", "master": 0, "layout": 0}}));
    m.ok("execute", json!({"command": "view.closeMaster"}));
    m.ok("save", json!({"path": "acme.potx"}));
    let potx = dir.join("acme.potx");
    let ct = zip_text(&potx, "[Content_Types].xml");
    assert!(ct.contains("application/vnd.openxmlformats-officedocument.presentationml.template.main+xml"), "{ct}");
    let master_xml = zip_text(&potx, "ppt/slideMasters/slideMaster1.xml");
    assert!(master_xml.contains("<p:pic>"), "the logo is on the template's master");
    let tdoc = m.ok("inspect", json!({}));

    // A deck made from it: the template opened, slides added on its layouts, saved as a presentation.
    m.ok("open", json!({"path": "acme.potx"}));
    m.ok("execute", json!({"command": "slide.new", "params": {"layout": "titleAndContent", "title": "Agenda", "body": "one\ntwo"}}));
    m.ok("execute", json!({"command": "slide.new", "params": {"layout": "sectionHeader", "title": "Part 2"}}));
    m.ok("save", json!({"path": "quarterly.pptx"}));
    let doc = m.ok("inspect", json!({}));
    assert_eq!(doc["theme"], tdoc["theme"]);
    assert_eq!(doc["fonts"]["major"], "Merriweather");
    assert_eq!(doc["fonts"]["minor"], "Lato");
    let lnames = |d: &Value| d["layouts"].as_array().unwrap().iter().map(|l| l["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(lnames(&doc), lnames(&tdoc), "the template's layouts");
    assert!(lnames(&doc).contains(&"ACME Title".to_string()));
    let out = dir.join("quarterly.pptx");
    let ct = zip_text(&out, "[Content_Types].xml");
    assert!(ct.contains("presentationml.presentation.main+xml") && !ct.contains("template.main+xml"), "saved as a presentation: {ct}");
    let theme = zip_text(&out, "ppt/theme/theme1.xml");
    assert!(theme.contains("C0392B") && theme.contains("Merriweather"), "palette and fonts");
    assert!(zip_text(&out, "ppt/slideMasters/slideMaster1.xml").contains("<p:pic>"), "the master's logo comes along");
    // Titles sit in the template's own placeholders, on its title layout.
    let s1 = zip_text(&out, "ppt/slides/slide1.xml");
    assert!(s1.contains("type=\"ctrTitle\"") || s1.contains("type=\"title\""), "{s1}");
    let rels = zip_text(&out, "ppt/slides/_rels/slide1.xml.rels");
    let layout_part = rels.split("slideLayouts/").nth(1).unwrap().split('"').next().unwrap();
    let layout_xml = zip_text(&out, &format!("ppt/slideLayouts/{layout_part}"));
    assert!(layout_xml.contains("ACME Title"), "the title slide uses the template's title layout");

    // adopt_template restyles a deck that is already built.
    m.ok("new", json!({"theme": "Harbor"}));
    m.ok("execute", json!({"command": "slide.new", "params": {"layout": "titleAndContent", "title": "Old look", "body": "text"}}));
    let r = m.ok("execute", json!({"command": "design.adoptTemplate", "params": {"path": "acme.potx"}}));
    assert_eq!(r["slides"], 2, "{r}");
    let doc = m.ok("inspect", json!({}));
    assert_eq!(doc["fonts"]["major"], "Merriweather");
    assert_eq!(lnames(&doc), lnames(&tdoc));
    m.ok("save", json!({"path": "restyled.pptx"}));
    assert!(zip_text(&dir.join("restyled.pptx"), "ppt/theme/theme1.xml").contains("C0392B"));
    let slide = m.ok("inspect", json!({"slide": 1}));
    assert_eq!(slide["title"], "Old look", "content kept");
}

#[test]
fn export_png_at_a_scale_pdf_and_outline() {
    let dir = scratch("save");
    let mut m = start(&dir);
    native_deck(&mut m, Some("Exported"), &[json!({"title": "First point", "bullets": ["a"]}), json!({"title": "Q", "bullets": ["q"]})], None);
    m.ok("save", json!({"path": "half.png", "slide": 0, "scale": 0.5}));
    assert_eq!(png_size(&std::fs::read(dir.join("half.png")).unwrap()), (480, 270));
    m.ok("save", json!({"path": "double.png", "slide": 1, "scale": 2}));
    assert_eq!(png_size(&std::fs::read(dir.join("double.png")).unwrap()), (1920, 1080));
    let r = m.ok("save", json!({"path": "all.png", "all": true, "scale": 0.25}));
    assert_eq!(r["files"].as_array().unwrap().len(), 3);
    m.ok("save", json!({"path": "deck.pdf"}));
    let vector = std::fs::read(dir.join("deck.pdf")).unwrap();
    assert!(vector.starts_with(b"%PDF"));
    // Vector artwork with real text (an embedded font subset), unless raster is asked for.
    let has = |b: &[u8], n: &[u8]| b.windows(n.len()).any(|w| w == n);
    assert!(has(&vector, b"/FontFile2") || has(&vector, b"/FontFile3"), "fonts embedded");
    assert!(!has(&vector, b"/Subtype /Image") && !has(&vector, b"/Subtype/Image"), "no slide pictures in the vector PDF");
    m.ok("save", json!({"path": "raster.pdf", "raster": true}));
    let raster = std::fs::read(dir.join("raster.pdf")).unwrap();
    assert!(has(&raster, b"/Subtype /Image") || has(&raster, b"/Subtype/Image"), "raster: slide pictures");
    assert!(vector.len() * 3 < raster.len(), "vector {} vs raster {}", vector.len(), raster.len());
    m.ok("save", json!({"path": "notes.pdf", "layout": "notes"}));
    m.ok("save", json!({"path": "outline.txt"}));
    let outline = std::fs::read_to_string(dir.join("outline.txt")).unwrap();
    assert!(outline.contains("Exported") && outline.contains("First point"), "{outline}");
    let r = m.call("render", json!({"slide": 0, "scale": 0.5}));
    assert_eq!(r["content"][0]["type"], "image");
    assert_eq!(r["structuredContent"]["width"], 480);
}

fn store(z: &mut zip::ZipWriter<std::fs::File>, name: &str, data: &[u8]) {
    z.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
    z.write_all(data).unwrap();
}

/// Editing a customer's deck in place keeps what DeckCraft does not change: pictures (byte for
/// byte), animations, embedded fonts, extension XML and parts it does not model at all.
#[test]
fn editing_in_place_keeps_media_animations_fonts_and_unknown_parts() {
    let dir = scratch("lossless");
    let mut m = start(&dir);
    let pic = picture(&mut m, &dir, "photo.png");
    m.ok("new", json!({}));
    m.ok("execute", json!({"command": "slide.new", "params": {"layout": "titleAndContent", "title": "Customer slide", "body": "keep me"}}));
    m.ok("execute", json!({"command": "insert.picture", "params": {"path": pic.to_str().unwrap(), "x": 500, "y": 200, "w": 300, "h": 170}}));
    m.ok("execute", json!({"command": "animation.add", "params": {"effect": "fade", "class": "entrance"}}));
    m.ok("save", json!({"path": "base.pptx"}));

    // The customer's copy: an embedded font, an add-in's part on the presentation and on the
    // slide, and an extension element on the slide (none of which DeckCraft models).
    let base = dir.join("base.pptx");
    let font = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/fonts/tests/fixtures/legacy-regular.ttf")).unwrap();
    let customer = dir.join("customer.pptx");
    {
        let mut src = zip::ZipArchive::new(std::fs::File::open(&base).unwrap()).unwrap();
        let mut z = zip::ZipWriter::new(std::fs::File::create(&customer).unwrap());
        for i in 0..src.len() {
            let mut f = src.by_index(i).unwrap();
            let name = f.name().to_string();
            let mut data = vec![];
            std::io::Read::read_to_end(&mut f, &mut data).unwrap();
            let text = String::from_utf8(data.clone()).unwrap_or_default();
            let data = match name.as_str() {
                "[Content_Types].xml" => text
                    .replace("</Types>", "<Default Extension=\"fntdata\" ContentType=\"application/x-fontdata\"/><Override PartName=\"/ppt/addin/state.xml\" ContentType=\"application/vnd.acme.state+xml\"/><Override PartName=\"/ppt/addin/slideNote.xml\" ContentType=\"application/vnd.acme.note+xml\"/></Types>")
                    .into_bytes(),
                "ppt/_rels/presentation.xml.rels" => text
                    .replace("</Relationships>", "<Relationship Id=\"rIdFont1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/font\" Target=\"fonts/font1.fntdata\"/><Relationship Id=\"rIdAcme\" Type=\"urn:acme:addin-state\" Target=\"addin/state.xml\"/><Relationship Id=\"rIdShared\" Type=\"urn:acme:shared\" Target=\"addin/slideNote.xml\"/></Relationships>")
                    .into_bytes(),
                "ppt/presentation.xml" => {
                    let at = text.find("<p:notesSz").unwrap();
                    let end = at + text[at..].find("/>").unwrap() + 2;
                    format!("{}<p:embeddedFontLst><p:embeddedFont><p:font typeface=\"Legacy Test\"/><p:regular r:id=\"rIdFont1\"/></p:embeddedFont></p:embeddedFontLst>{}", &text[..end], &text[end..]).into_bytes()
                }
                // The add-in's part takes `rId1`, an id DeckCraft's writer would give the layout.
                "ppt/slides/_rels/slide2.xml.rels" => text
                    .replace("Id=\"rId1\"", "Id=\"rIdLayout\"")
                    .replace("</Relationships>", "<Relationship Id=\"rId1\" Type=\"urn:acme:slide-note\" Target=\"../addin/slideNote.xml\"/></Relationships>")
                    .into_bytes(),
                "ppt/slides/slide2.xml" => {
                    let t = text.trim_end();
                    assert!(t.ends_with("</p:sld>"));
                    format!("{}<p:extLst><p:ext uri=\"{{ACME-0001}}\"><acme:tag xmlns:acme=\"urn:acme\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" r:id=\"rId1\" note=\"kept\"/></p:ext></p:extLst></p:sld>", &t[..t.len() - "</p:sld>".len()]).into_bytes()
                }
                _ => data,
            };
            store(&mut z, &name, &data);
        }
        store(&mut z, "ppt/fonts/font1.fntdata", &font);
        store(&mut z, "ppt/addin/state.xml", b"<?xml version=\"1.0\"?><state xmlns=\"urn:acme\">deck-level add-in data</state>");
        store(&mut z, "ppt/addin/slideNote.xml", b"<?xml version=\"1.0\"?><note xmlns=\"urn:acme\">slide-level add-in data</note>");
        z.finish().unwrap();
    }

    // Open, edit one title in place, save over the same file.
    m.ok("open", json!({"path": "customer.pptx"}));
    let title = shapes(&mut m, 1).into_iter().find(|s| s["placeholder"] == "title").unwrap();
    m.ok("execute", json!({"command": "slide.go", "params": {"index": 1}}));
    m.ok("execute", json!({"command": "text.set", "params": {"id": title["id"], "text": "Customer slide (edited)"}}));
    let r = m.ok("save", json!({}));
    assert_eq!(r["previous_files_renamed"][0]["previous"], json!(dir.join("OLD_customer.pptx").to_str().unwrap()), "{r}");

    let (before, after) = (dir.join("OLD_customer.pptx"), dir.join("customer.pptx"));
    let names_after = zip_names(&after);
    // Every part is still there.
    let missing: Vec<String> = zip_names(&before).into_iter().filter(|n| !names_after.contains(n)).collect();
    assert!(missing.is_empty(), "parts lost: {missing:?}");
    // Media byte for byte.
    for n in zip_names(&before).iter().filter(|n| n.starts_with("ppt/media/") || n.starts_with("ppt/fonts/") || n.starts_with("ppt/addin/")) {
        assert_eq!(zip_bytes(&before, n), zip_bytes(&after, n), "{n} changed");
    }
    // The embedded font is still declared; the animation is still there; extension XML kept.
    assert!(zip_text(&after, "ppt/presentation.xml").contains("Legacy Test"));
    let slide = zip_text(&after, "ppt/slides/slide2.xml");
    assert!(slide.contains("<p:timing>") && slide.contains("presetID=\"10\""), "the fade entrance is kept");
    assert!(slide.contains("ACME-0001") && slide.contains("note=\"kept\""), "extension kept");
    assert!(slide.contains("Customer slide (edited)") && slide.contains("keep me"));
    // Unknown parts are linked again, under their ids.
    assert!(zip_text(&after, "ppt/_rels/presentation.xml.rels").contains("Id=\"rIdAcme\" Type=\"urn:acme:addin-state\""));
    // The kept extension points at the add-in's part by id; the id still names that part, and the
    // writer's own relationships took other ids.
    let rels = zip_text(&after, "ppt/slides/_rels/slide2.xml.rels");
    assert!(rels.contains("Id=\"rId1\" Type=\"urn:acme:slide-note\" Target=\"../addin/slideNote.xml\""), "{rels}");
    assert_eq!(rels.matches("Id=\"rId1\"").count(), 1, "{rels}");
    assert!(slide.contains("r:id=\"rId1\""), "the extension still points at it");
    // A part linked from the deck and from a slide is written once and linked from both.
    assert_eq!(names_after.iter().filter(|n| *n == "ppt/addin/slideNote.xml").count(), 1);
    assert!(zip_text(&after, "ppt/_rels/presentation.xml.rels").contains("Id=\"rIdShared\" Type=\"urn:acme:shared\" Target=\"addin/slideNote.xml\""));
    let ct = zip_text(&after, "[Content_Types].xml");
    assert!(ct.contains("/ppt/addin/state.xml") && ct.contains("application/vnd.acme.note+xml"), "{ct}");
}

/// A 50-slide deck in the platform's layouts: charts, tables, pictures, notes, Arabic.
fn fifty_slides() -> Vec<Value> {
    (0..50)
        .map(|k| match k % 5 {
            0 => json!({"title": format!("Point {k}"), "bullets": ["first", "  second"], "notes": format!("notes {k}")}),
            1 => json!({"title": format!("Register {k}"), "table": [["ID", "Item"], [format!("R-{k}"), "Crane"]]}),
            2 => json!({"title": format!("Output {k}"), "chart": {"type": "bar", "categories": ["Jan", "Feb"], "series": [{"name": "Plan", "values": [k, k + 1]}]}}),
            3 => json!({"title": format!("Plan {k}"), "picture": "pic.png"}),
            _ => json!({"title": format!("مراجعة {k}"), "bullets": ["المرحلة الأولى"]}),
        })
        .collect()
}

#[test]
fn render_preview_and_export_markdown_read_a_fifty_slide_deck_in_windows() {
    let dir = scratch("preview");
    let mut m = start(&dir);
    picture(&mut m, &dir, "pic.png");
    // One batch makes all 50 slides (and the title slide).
    native_deck(&mut m, Some("Big deck"), &fifty_slides(), Some("big.pptx"));
    assert_eq!(slides(&mut m).len(), 51);
    m.ok("close", json!({"discard": true}));

    // The tool reads the file by path (nothing open), a window at a time within the answer budget.
    let tools = m.request("tools/list", json!({}));
    let def = tools["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == "render_preview").unwrap().clone();
    assert_eq!(def["_meta"]["whiq/files"], json!({"read": ["path"], "opens": false}));
    let (mut start_at, mut seen) = (0u64, vec![]);
    let mut first = Value::Null;
    loop {
        let r = m.call("render_preview", json!({"path": "big.pptx", "slide_start": start_at}));
        assert_eq!(r["isError"], false, "{r}");
        let v = r["structuredContent"].clone();
        assert!(v.get("truncated").is_none(), "a window is never trimmed: it stops at the budget");
        let html = v["html"].as_str().unwrap();
        assert!(html.starts_with("<!DOCTYPE html>") && html.ends_with("</body></html>"));
        assert_eq!(v["slide_count"], 51);
        seen.extend(v["slides"].as_array().unwrap().iter().map(|s| s["index"].as_u64().unwrap()));
        if first.is_null() {
            first = v.clone();
        }
        match v["next_slide_start"].as_u64() {
            Some(n) => {
                assert_eq!(v["complete"], false);
                start_at = n;
            }
            None => break,
        }
    }
    assert_eq!(seen, (0..51).collect::<Vec<_>>(), "every slide once, in order");
    assert_eq!(first["slide_size"]["width_emu"], 12_192_000);
    assert_eq!(first["slide_size"]["height_emu"], 6_858_000);
    // The whole deck to a file in one call; pictures as data URIs, charts and text as vectors.
    let v = m.ok("render_preview", json!({"path": "big.pptx", "out": "big.html"}));
    assert_eq!((v["slides_rendered"].clone(), v["complete"].clone()), (json!(51), json!(true)));
    let html = std::fs::read_to_string(dir.join("big.html")).unwrap();
    assert_eq!(html.matches("<section class=\"slide").count(), 51);
    assert!(html.contains("data:image/png;base64,") && v["pictures"]["embedded"].as_u64().unwrap() >= 1);
    // (each piece said when missing, with the preview's own text there: which font drew it differs between machines)
    let texts: Vec<&str> = html.split("<text ").skip(1).filter_map(|t| t.split_once('>').and_then(|(_, r)| r.split("</text>").next())).collect();
    for want in ["Jan", "R-6", "المرحلة الأولى"] {
        assert!(html.contains(&format!(">{want}</text>")), "the preview's text has no {want:?}; its texts near it: {:?}", texts.iter().filter(|t| want.split(' ').any(|w| t.contains(w))).take(8).collect::<Vec<_>>());
    }
    assert!(html.contains("<details class=\"notes\"><summary>Speaker notes</summary><div class=\"n\" dir=\"auto\">notes 5</div>"));
    // A window past the end is out_of_range.
    let e = m.err("render_preview", json!({"path": "big.pptx", "slide_start": 51}));
    assert_eq!(e["code"], "out_of_range", "{e}");

    // Markdown, by window.
    let md = m.ok("export_markdown", json!({"path": "big.pptx", "slide_start": 1, "slide_count": 5}));
    assert_eq!((md["slides_exported"].clone(), md["next_slide_start"].clone()), (json!(5), json!(6)));
    let text = md["markdown"].as_str().unwrap();
    assert!(text.contains("## Slide 2: Point 0") && text.contains("- first\n  - second"), "{text}");
    assert!(text.contains("> notes 0"), "{text}");
    assert!(text.contains("| ID | Item |\n| --- | --- |\n| R-1 | Crane |"), "{text}");
    assert!(text.contains("| Category | Plan |") && text.contains("| Feb | 3 |"), "{text}");
    assert!(text.contains("## Slide 6: مراجعة 4"), "{text}");
    assert!(!text.contains("## Slide 7:"));

    // The open presentation, when no path is given.
    m.ok("open", json!({"path": "big.pptx"}));
    let v = m.ok("render_preview", json!({"slide_start": 10, "slide_count": 3}));
    assert_eq!((v["slide_start"].clone(), v["slides_rendered"].clone(), v["next_slide_start"].clone()), (json!(10), json!(3), json!(13)));
    m.close();
}

#[test]
fn one_batch_applies_hundreds_of_edits() {
    let dir = scratch("bulk");
    let mut m = start(&dir);
    let pic = picture(&mut m, &dir, "pic.png");
    m.ok("new", json!({"blank": true}));
    let mut items = vec![];
    for k in 0..10 {
        items.push(json!({"command": "slide.new", "params": {"layout": "titleOnly", "title": format!("Slide {k}")}}));
    }
    for k in 0..10 {
        for j in 0..15 {
            items.push(json!({"slide": k, "command": "shape.insert", "params": {"preset": "roundRect", "rect": [20 + j * 40, 120, 36, 30], "text": format!("{k}.{j}"), "fill": "accent2"}}));
            if j % 5 == 0 {
                // set_text on the shape just made (the selection).
                items.push(json!({"command": "text.set", "params": {"text": format!("Set {k}.{j}")}}));
            }
        }
        items.push(json!({"slide": k, "command": "insert.table", "params": {"rows": 2, "cols": 2, "data": [["A", "B"], [format!("{k}"), "x"]], "rect": [40, 200, 300, 80]}}));
        items.push(json!({"slide": k, "command": "shape.insert", "params": {"preset": "rightArrow", "rect": [400, 300, 120, 60]}}));
    }
    items.push(json!({"slide": 0, "command": "insert.picture", "params": {"path": pic.to_str().unwrap(), "x": 500, "y": 300, "w": 300, "h": 180}}));
    items.push(json!({"slide": 0, "command": "shape.freeform", "params": {"points": [[500, 300], [600, 350], [550, 420]], "closed": true}}));
    let n = items.len();
    assert!(n >= 200, "{n}");
    let r = m.call("batch", json!({"commands": items}));
    assert_eq!(r["isError"], false, "{r}");
    let steps = r["structuredContent"]["result"].as_array().cloned().unwrap_or_default();
    assert!(steps.iter().all(|s| s["ok"] == true), "{r}");
    let doc = m.ok("inspect", json!({}));
    assert_eq!(doc["slides"].as_array().unwrap().len(), 10);
    for k in 0..10 {
        let shapes = m.ok("inspect", json!({"slide": k}))["shapes"].as_array().unwrap().clone();
        assert!(shapes.len() >= 18, "slide {k}: {} shapes", shapes.len());
        let all = serde_json::to_string(&shapes).unwrap();
        assert!(all.contains(&format!("Set {k}.5")) && all.contains(&format!("{k}.14")) && !all.contains(&format!("\"{k}.5\"")), "slide {k}");
    }
    // A batch with an unknown command is refused before anything runs, with the closest names.
    let e = m.err("batch", json!({"commands": [{"command": "slide.new", "params": {}}, {"command": "paint.everything", "params": {}}]}));
    assert_eq!(e["code"], "not_found", "{e}");
    assert_eq!(m.ok("inspect", json!({}))["slides"].as_array().unwrap().len(), 10, "nothing of it ran");
    m.close();
}

/// The coverage table of WHIQ-CHANGES.md ("A deck worked like a person in PowerPoint"), row by row,
/// on a real .pptx: built, saved, opened again, then read, created in, edited, deleted from and
/// searched through MCP only.
#[test]
fn an_agent_reads_creates_edits_deletes_and_searches_a_real_deck() {
    let dir = scratch("coverage");
    let mut m = start(&dir);
    let pic = picture(&mut m, &dir, "pic.png");
    native_deck(
        &mut m,
        Some("Coverage"),
        &[
            json!({"title": "Scope", "bullets": ["Crane", "  Gate"], "notes": "say scope"}),
            json!({"title": "Register", "table": [["ID", "Item"], ["R-1", "Crane"]]}),
            json!({"title": "Output", "chart": {"type": "column", "categories": ["Jan", "Feb"], "series": [{"name": "Plan", "values": [1, 2]}]}}),
            json!({"title": "Plan", "picture": "pic.png"}),
        ],
        Some("real.pptx"),
    );
    m.ok("close", json!({"discard": true}));
    m.ok("open", json!({"path": "real.pptx"}));

    // READ: slides in order, layouts and masters.
    let doc = m.ok("inspect", json!({}));
    let titles: Vec<&str> = doc["slides"].as_array().unwrap().iter().map(|s| s["title"].as_str().unwrap_or("")).collect();
    assert_eq!(titles, ["Coverage", "Scope", "Register", "Output", "Plan"]);
    assert!(doc["masters"].as_array().unwrap().first().unwrap()["layouts"].as_array().unwrap().len() >= 5, "{doc}");
    assert!(doc["layouts"].as_array().unwrap().len() >= 5);
    // READ: every shape's text, a table's cells, a chart's data, a picture, the notes.
    let s1 = m.ok("inspect", json!({"slide": 1}));
    assert!(serde_json::to_string(&s1["shapes"]).unwrap().contains("Crane\\nGate"), "{s1}");
    assert_eq!(s1["notes"], "say scope", "{s1}");
    let s2 = shapes(&mut m, 2);
    assert!(s2.iter().any(|s| s["table"]["cells"] == json!([["ID", "Item"], ["R-1", "Crane"]])), "{s2:?}");
    let s3 = shapes(&mut m, 3);
    let chart = s3.iter().find(|s| s["chart"].is_object()).unwrap();
    assert_eq!(chart["chart"]["categories"], json!(["Jan", "Feb"]));
    assert_eq!(chart["chart"]["series"][0]["values"], json!([1.0, 2.0]));
    let s4 = shapes(&mut m, 4);
    assert!(s4.iter().any(|s| s["picture"]["type"] == "image/png"), "{s4:?}");
    // READ: a picture of a slide; the whole deck as markdown and as the preview page.
    let png = m.call("render", json!({"slide": 3}));
    assert_eq!(png["content"][0]["type"], "image", "{png}");
    let md = m.ok("export_markdown", json!({}));
    assert!(md["markdown"].as_str().unwrap().contains("| Jan | 1 |"));
    assert_eq!(m.ok("render_preview", json!({}))["slides_rendered"], 5);

    // CREATE: a slide from a layout, shapes, a connector, a text box, a table, a chart, a picture, notes.
    m.ok("execute", json!({"command": "slide.go", "params": {"index": 4}}));
    m.ok("execute", json!({"command": "slide.new", "params": {"layout": "titleOnly", "title": "Created"}}));
    let new_slide = 5;
    let a = m.ok("execute", json!({"command": "shape.insert", "params": {"preset": "rect", "rect": [40, 120, 120, 60], "text": "Box A"}}))["id"].clone();
    let b = m.ok("execute", json!({"command": "shape.insert", "params": {"preset": "ellipse", "rect": [400, 300, 120, 60], "text": "Box B"}}))["id"].clone();
    let line = m.ok("execute", json!({"command": "shape.insert", "params": {"preset": "line", "rect": [40, 450, 300, 0]}}))["id"].clone();
    let conn = m.ok("execute", json!({"command": "shape.connect", "params": {"from": a, "to": b, "preset": "straightConnector1"}}))["id"].clone();
    let tb = m.ok("execute", json!({"command": "insert.textBox", "params": {"rect": [600, 120, 200, 30.0], "text": "Free text"}}))["id"].clone();
    let tbl =
        m.ok("execute", json!({"command": "insert.table", "params": {"rect": [40, 300, 300, 80], "rows": 2, "cols": 2, "data": [["K", "V"], ["a", "1"]]}}))["id"].clone();
    let ch = m.ok("execute", json!({"command": "insert.chart", "params": {"type": "pie", "categories": ["x", "y"], "series": [{"name": "S", "values": [3, 4]}]}}))["id"].clone();
    let im = m.ok("execute", json!({"command": "insert.picture", "params": {"path": pic.to_str().unwrap(), "x": 600, "y": 300, "w": 160, "h": 90}}))["id"].clone();
    m.ok("execute", json!({"command": "slide.notes", "params": {"text": "created notes", "index": new_slide}}));
    let made = shapes(&mut m, new_slide);
    for id in [&a, &b, &line, &conn, &tb, &tbl, &ch, &im] {
        assert!(made.iter().any(|s| &s["id"] == id), "{id} in {made:?}");
    }
    // A group of two shapes reads back with its children.
    m.ok("execute", json!({"command": "arrange.group", "params": {"ids": [a, b]}}));
    let grouped = shapes(&mut m, new_slide);
    let g = grouped.iter().find(|s| s["children"].is_array()).unwrap();
    assert_eq!(g["children"].as_array().unwrap().len(), 2);
    m.ok("execute", json!({"command": "arrange.ungroup", "params": {"ids": [g["id"]]}}));

    // EDIT: text, position and size, style, a chart's data and type, a table cell, the layout; in one batch.
    let r = m.call(
        "batch",
        json!({"commands": [
            {"command": "text.set", "params": {"id": tb, "text": "Edited text"}},
            {"command": "shape.sizePosition", "params": {"ids": [a], "x": 50, "y": 130, "w": 140, "h": 70}},
            {"command": "format.shape", "params": {"ids": [a], "fill": "#00B050", "line": "#C00000", "lineWidth": 3, "bold": true, "size": 20}},
            {"command": "format.shape", "params": {"ids": [conn], "tail": "triangle", "dash": "dash"}},
            {"command": "chart.type", "params": {"id": ch, "type": "bar"}},
            {"command": "chart.data", "params": {"id": ch, "categories": ["x", "y", "z"], "series": [{"name": "S", "values": [5, 6, 7]}]}},
            {"command": "chart.options", "params": {"id": ch, "title": "New title"}},
            {"command": "text.set", "params": {"id": tbl, "cell": [1, 1], "text": "99"}},
            {"command": "table.insertRowBelow", "params": {"id": tbl, "row": 1}},
            {"slide": 1, "command": "slide.layout", "params": {"layout": "twoContent"}}
        ]}),
    );
    assert_eq!(r["isError"], false, "{r}");
    let edited = shapes(&mut m, new_slide);
    let by = |id: &Value| edited.iter().find(|s| &s["id"] == id).unwrap().clone();
    assert_eq!(by(&tb)["text"], "Edited text");
    assert_eq!(by(&a)["box"], json!([50.0, 130.0, 140.0, 70.0]));
    assert_eq!(by(&a)["fill"], "#00B050");
    assert_eq!(by(&ch)["chart"]["categories"], json!(["x", "y", "z"]));
    assert_eq!(by(&ch)["chart"]["title"], "New title");
    assert!(by(&ch)["chart"]["type"].as_str().unwrap().to_lowercase().contains("bar"), "{}", by(&ch));
    assert_eq!(by(&tbl)["table"]["rows"], 3);
    assert_eq!(by(&tbl)["table"]["cells"][1][1], "99");
    m.ok("execute", json!({"command": "slide.go", "params": {"index": new_slide}}));
    let a_full = m.ok("execute", json!({"command": "shape.inspect", "params": {"id": a}}));
    let a_json = serde_json::to_string(&a_full).unwrap();
    assert!(a_json.contains("\"bold\":true") && a_json.contains("\"size\":20"), "{a_json}");
    let c_full = serde_json::to_string(&m.ok("execute", json!({"command": "shape.inspect", "params": {"id": conn}}))).unwrap();
    assert!(c_full.contains("triangle") && c_full.to_lowercase().contains("dash"), "{c_full}");
    assert_eq!(m.ok("inspect", json!({}))["slides"][1]["layout"], "Two Content");

    // SEARCH: find text across slides (slide + shape), then find and replace.
    let f = m.ok("execute", json!({"command": "text.find", "params": {"text": "Crane"}}));
    assert!(f["count"].as_u64().unwrap() >= 2, "{f}");
    let hits: Vec<(u64, bool)> = f["matches"].as_array().unwrap().iter().map(|h| (h["slide"].as_u64().unwrap(), h["shape"].is_u64())).collect();
    assert!(hits.contains(&(1, true)) && hits.contains(&(2, true)), "{f}");
    // each paragraph a match is in, once, and each match names it (item 26 blind review: a copy per match)
    assert!(f["matches"].as_array().unwrap().iter().any(|h| h["p"].as_u64().is_some_and(|p| f["paragraphs"][p as usize] == "Crane")), "{f}");
    let notes_hit = m.ok("execute", json!({"command": "text.find", "params": {"text": "created notes"}}));
    assert_eq!(notes_hit["matches"][0]["slide"], 5);
    assert!(notes_hit["matches"][0]["shape"].is_null(), "a notes match has no shape");
    let rep = m.ok("execute", json!({"command": "text.replace", "params": {"text": "Crane", "with": "Tower crane"}}));
    assert!(rep["replaced"].as_u64().unwrap() >= 2, "{rep}");
    assert_eq!(m.ok("execute", json!({"command": "text.find", "params": {"text": "Tower crane"}}))["count"], rep["replaced"]);

    // DELETE: shapes (a table, a chart, a picture, a line), notes, slides.
    m.ok("execute", json!({"command": "edit.delete", "params": {"ids": [tbl, ch, im, line]}, "slide": new_slide}));
    let left = shapes(&mut m, new_slide);
    for id in [&tbl, &ch, &im, &line] {
        assert!(!left.iter().any(|s| &s["id"] == id), "{id} deleted");
    }
    m.ok("execute", json!({"command": "slide.notes", "params": {"text": "", "index": new_slide}}));
    assert_eq!(m.ok("inspect", json!({"slide": new_slide}))["notes"], "");
    m.ok("execute", json!({"command": "slide.delete", "params": {"indices": [2, 3]}}));
    let after: Vec<String> =
        m.ok("inspect", json!({}))["slides"].as_array().unwrap().iter().map(|s| s["title"].as_str().unwrap_or("").to_string()).collect();
    assert_eq!(after, ["Coverage", "Scope", "Plan", "Created"]);

    // And it all saves to a .pptx that opens again with the edits.
    m.ok("save", json!({"path": "edited.pptx"}));
    m.ok("close", json!({}));
    m.ok("open", json!({"path": "edited.pptx"}));
    let md = m.ok("export_markdown", json!({}))["markdown"].as_str().unwrap().to_string();
    assert!(md.contains("Tower crane") && md.contains("Edited text") && !md.contains("| Jan |"), "{md}");
    m.close();
}

/// `xml` with `add` put just before its first `before` (or before its last `</…>` end tag).
fn put_before(xml: &str, before: &str, add: &str) -> String {
    let at = xml.find(before).unwrap_or_else(|| xml.rfind("</").unwrap());
    format!("{}{add}{}", &xml[..at], &xml[at..])
}

/// A customer's deck made by another producer: the parts and elements DeckCraft does not write
/// itself (the document properties a producer fills in, a thumbnail, a notes page with a slide
/// image and a slide-number placeholder, layout paragraph properties and extension lists, a theme
/// colour from the system, presentation and view property extensions). Built from a DeckCraft deck
/// whose parts are rewritten, so nothing in it comes from another application.
fn customer_deck(m: &mut Mcp, dir: &Path) -> (PathBuf, Vec<u8>) {
    m.ok("new", json!({}));
    m.ok("execute", json!({"command": "slide.new", "params": {"layout": "titleAndContent", "title": "Board update", "body": "Cost and programme"}}));
    m.ok("execute", json!({"command": "slide.notes", "params": {"text": "Say the cost first."}}));
    m.ok("execute", json!({"command": "slide.new", "params": {"layout": "titleOnly", "title": "Approval route"}}));
    m.ok("execute", json!({"command": "insert.textBox", "params": {"rect": [80, 200, 300, 30.0], "text": "Package manager"}}));
    m.ok("execute", json!({"command": "slide.notes", "params": {"text": "Every change goes past the director."}}));
    m.ok("save", json!({"path": "made.pptx"}));
    m.ok("close", json!({}));
    let mut thumb = vec![];
    image::RgbImage::from_pixel(8, 6, image::Rgb([30, 90, 160]))
        .write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut thumb, 80))
        .unwrap();
    let base = dir.join("made.pptx");
    let customer = dir.join("customer.pptx");
    let mut src = zip::ZipArchive::new(std::fs::File::open(&base).unwrap()).unwrap();
    let mut z = zip::ZipWriter::new(std::fs::File::create(&customer).unwrap());
    let creation = |n: usize| {
        format!(
            "<p:extLst><p:ext uri=\"{{BB962C8B-B14F-4D97-AF65-F5344CB8AC3E}}\"><p14:creationId xmlns:p14=\"http://schemas.microsoft.com/office/powerpoint/2010/main\" val=\"{}\"/></p:ext></p:extLst>",
            1000 + n
        )
    };
    for i in 0..src.len() {
        let mut f = src.by_index(i).unwrap();
        let name = f.name().to_string();
        let mut data = vec![];
        std::io::Read::read_to_end(&mut f, &mut data).unwrap();
        let text = String::from_utf8(data.clone()).unwrap_or_default();
        let data = if name == "[Content_Types].xml" {
            put_before(&text, "</Types>", "<Default Extension=\"jpeg\" ContentType=\"image/jpeg\"/>").into_bytes()
        } else if name == "_rels/.rels" {
            put_before(&text, "</Relationships>", "<Relationship Id=\"rIdThumb\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail\" Target=\"docProps/thumbnail.jpeg\"/>").into_bytes()
        } else if name == "docProps/core.xml" {
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" xmlns:dcmitype="http://purl.org/dc/dcmitype/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><dc:title>Aurora Tower board update</dc:title><dc:subject>Period 14</dc:subject><dc:creator>Ann Customer</dc:creator><cp:keywords>cost; programme</cp:keywords><dc:description>Made by the customer's own tool</dc:description><cp:lastModifiedBy>Ann Customer</cp:lastModifiedBy><cp:revision>7</cp:revision><dcterms:created xsi:type="dcterms:W3CDTF">2013-01-27T09:14:16Z</dcterms:created><dcterms:modified xsi:type="dcterms:W3CDTF">2013-01-27T09:15:58Z</dcterms:modified><cp:category>Board</cp:category><cp:contentStatus>Draft</cp:contentStatus></cp:coreProperties>"#.to_vec()
        } else if name == "docProps/app.xml" {
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties" xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes"><TotalTime>12</TotalTime><Words>20</Words><Application>Acme Slides</Application><PresentationFormat>Widescreen</PresentationFormat><Paragraphs>6</Paragraphs><Slides>3</Slides><Notes>2</Notes><HiddenSlides>0</HiddenSlides><MMClips>0</MMClips><ScaleCrop>false</ScaleCrop><HeadingPairs><vt:vector size="2" baseType="variant"><vt:variant><vt:lpstr>Slide Titles</vt:lpstr></vt:variant><vt:variant><vt:i4>3</vt:i4></vt:variant></vt:vector></HeadingPairs><TitlesOfParts><vt:vector size="3" baseType="lpstr"><vt:lpstr>Title</vt:lpstr><vt:lpstr>Board update</vt:lpstr><vt:lpstr>Approval route</vt:lpstr></vt:vector></TitlesOfParts><Manager>M. Manager</Manager><Company>Acme Build</Company><LinksUpToDate>false</LinksUpToDate><SharedDoc>false</SharedDoc><HyperlinksChanged>false</HyperlinksChanged><AppVersion>16.0000</AppVersion></Properties>"#.to_vec()
        } else if name.starts_with("ppt/slideLayouts/slideLayout") && !name.contains("_rels") {
            let n: usize = name.trim_start_matches("ppt/slideLayouts/slideLayout").trim_end_matches(".xml").parse().unwrap();
            // A paragraph with properties DeckCraft does not model, and the layout's creation id.
            let t = text.replacen(
                "<a:p>",
                "<a:p><a:pPr marL=\"0\" indent=\"0\" eaLnBrk=\"0\" latinLnBrk=\"1\" hangingPunct=\"0\"><a:buNone/></a:pPr>",
                1,
            );
            let t = if t.contains("<a:p><a:pPr marL=\"0\"") {
                t
            } else {
                t.replacen(
                    "<a:p/>",
                    "<a:p><a:pPr marL=\"0\" indent=\"0\" eaLnBrk=\"0\" latinLnBrk=\"1\" hangingPunct=\"0\"><a:buNone/></a:pPr></a:p>",
                    1,
                )
            };
            if t.contains("<p:extLst>") { t.into_bytes() } else { put_before(&t, "</p:sldLayout>", &creation(n)).into_bytes() }
        } else if name == "ppt/slideMasters/slideMaster1.xml" && !text.contains("<p:extLst>") {
            put_before(&text, "</p:sldMaster>", &creation(0)).into_bytes()
        } else if name.starts_with("ppt/theme/theme") && !name.contains("_rels") {
            let a = text.find("<a:dk1>").unwrap();
            let b = text.find("</a:dk1>").unwrap();
            format!("{}<a:dk1><a:sysClr val=\"windowText\" lastClr=\"000000\"/>{}", &text[..a], &text[b..]).into_bytes()
        } else if name == "ppt/presProps.xml" {
            put_before(&text, "</p:presentationPr>", "<p:extLst><p:ext uri=\"{E76CE94A-603C-4142-B9EB-6D1370010A27}\"><p14:discardImageEditData xmlns:p14=\"http://schemas.microsoft.com/office/powerpoint/2010/main\" val=\"0\"/></p:ext></p:extLst>").into_bytes()
        } else if name.starts_with("ppt/notesSlides/notesSlide") && !name.contains("_rels") {
            // The slide image and the slide number, beside the notes body.
            let img = "<p:sp><p:nvSpPr><p:cNvPr id=\"90\" name=\"Slide Image Placeholder 1\"/><p:cNvSpPr><a:spLocks noGrp=\"1\" noRot=\"1\" noChangeAspect=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"sldImg\"/></p:nvPr></p:nvSpPr><p:spPr/></p:sp>";
            let num = "<p:sp><p:nvSpPr><p:cNvPr id=\"91\" name=\"Slide Number Placeholder 3\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"sldNum\" sz=\"quarter\" idx=\"5\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:fld id=\"{5E1C0B4F-1D2A-4C3B-9E8F-0A1B2C3D4E5F}\" type=\"slidenum\"><a:rPr lang=\"en-US\"/><a:t>2</a:t></a:fld><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody></p:sp>";
            let at = text.find("<p:sp>").unwrap();
            put_before(&format!("{}{img}{}", &text[..at], &text[at..]), "</p:spTree>", num).into_bytes()
        } else {
            data
        };
        store(&mut z, &name, &data);
    }
    store(&mut z, "docProps/thumbnail.jpeg", &thumb);
    z.finish().unwrap();
    (customer, thumb)
}

/// The owner's rule: editing a customer's file must not lose anything it holds. Open a deck made
/// by another producer, edit one text box, save, and compare every part.
#[test]
fn editing_a_customer_deck_keeps_every_part_the_edit_did_not_touch() {
    let dir = scratch("keep-untouched");
    let mut m = start(&dir);
    let (customer, thumb) = customer_deck(&mut m, &dir);

    // Nothing a save would change.
    let rc = m.ok("open", json!({"path": "customer.pptx"}));
    assert!(rc.get("would_drop").is_none() && rc.get("save_check").is_none(), "{rc}");
    m.ok("close", json!({}));

    // One text box edited.
    m.ok("open", json!({"path": "customer.pptx"}));
    let box_id = shapes(&mut m, 2).into_iter().find(|s| s["text"] == "Package manager").unwrap()["id"].clone();
    m.ok("execute", json!({"command": "slide.go", "params": {"index": 2}}));
    m.ok("execute", json!({"command": "text.set", "params": {"id": box_id, "text": "Package manager (rev B)"}}));
    m.ok("save", json!({"path": "edited.pptx", "caller": "Agent Smith"}));
    let edited = dir.join("edited.pptx");

    let before = zip_names(&customer);
    let after = zip_names(&edited);
    assert_eq!(
        before.iter().collect::<std::collections::BTreeSet<_>>(),
        after.iter().collect::<std::collections::BTreeSet<_>>(),
        "the same parts, under the same names"
    );
    // The edited slide is the only content part that changed.
    let slide = zip_text(&edited, "ppt/_rels/presentation.xml.rels");
    assert!(slide.contains("slides/slide3.xml"));
    let allowed =
        ["[Content_Types].xml", "_rels/.rels", "docProps/core.xml", "docProps/app.xml", "ppt/slides/slide3.xml", "ppt/slides/_rels/slide3.xml.rels"];
    let changed: Vec<&String> = before.iter().filter(|n| zip_bytes(&customer, n) != zip_bytes(&edited, n)).collect();
    for n in &changed {
        assert!(allowed.contains(&n.as_str()), "{n} changed, but the edit did not touch it (changed: {changed:?})");
    }
    assert!(zip_text(&edited, "ppt/slides/slide3.xml").contains("Package manager (rev B)"));
    // The thumbnail, byte for byte, still linked from the package.
    assert_eq!(zip_bytes(&edited, "docProps/thumbnail.jpeg"), thumb);
    assert!(zip_text(&edited, "_rels/.rels").contains("metadata/thumbnail\" Target=\"docProps/thumbnail.jpeg\""));
    // The document properties as they were, with the save's own: modified now, by the caller.
    let core = zip_text(&edited, "docProps/core.xml");
    for kept in [
        "<dc:title>Aurora Tower board update</dc:title>",
        "<dc:subject>Period 14</dc:subject>",
        "<dc:creator>Ann Customer</dc:creator>",
        "<cp:keywords>cost; programme</cp:keywords>",
        "<dc:description>Made by the customer's own tool</dc:description>",
        "<cp:category>Board</cp:category>",
        "<cp:contentStatus>Draft</cp:contentStatus>",
        "<cp:revision>7</cp:revision>",
        "2013-01-27T09:14:16Z",
    ] {
        assert!(core.contains(kept), "{kept} kept: {core}");
    }
    assert!(core.contains("<cp:lastModifiedBy>Agent Smith</cp:lastModifiedBy>"), "{core}");
    assert!(!core.contains("2013-01-27T09:15:58Z"), "modified is now: {core}");
    let app = zip_text(&edited, "docProps/app.xml");
    for kept in [
        "<Company>Acme Build</Company>",
        "<Manager>M. Manager</Manager>",
        "<Application>Acme Slides</Application>",
        "<TitlesOfParts>",
        "<AppVersion>16.0000</AppVersion>",
    ] {
        assert!(app.contains(kept), "{kept} kept: {app}");
    }
    // Every notes page with its slide image and slide number; layouts with their paragraph
    // properties and creation ids; the theme's system colour.
    for n in before.iter().filter(|n| n.starts_with("ppt/notesSlides/notesSlide")) {
        assert_eq!(zip_bytes(&customer, n), zip_bytes(&edited, n), "{n}");
    }
    let layout = zip_text(&edited, "ppt/slideLayouts/slideLayout1.xml");
    assert!(layout.contains("latinLnBrk=\"1\"") && layout.contains("p14:creationId"), "{layout}");
    assert!(zip_text(&edited, "ppt/theme/theme1.xml").contains("<a:sysClr val=\"windowText\""));

    // A notes page whose text is edited keeps its other placeholders.
    m.ok("execute", json!({"command": "slide.notes", "params": {"index": 1, "text": "Say the risk first."}}));
    m.ok("save", json!({"path": "edited2.pptx"}));
    let e2 = dir.join("edited2.pptx");
    let notes_rel = zip_text(&e2, "ppt/slides/_rels/slide2.xml.rels");
    let notes_part = format!("ppt/notesSlides/{}", notes_rel.split("notesSlides/").nth(1).unwrap().split('"').next().unwrap());
    let notes = zip_text(&e2, &notes_part);
    assert!(notes.contains("Say the risk first.") && !notes.contains("Say the cost first."), "{notes}");
    assert!(notes.contains("type=\"sldImg\"") && notes.contains("type=\"sldNum\"") && notes.contains("Slide Number Placeholder 3"), "{notes}");
    for n in before.iter().filter(|n| n.starts_with("ppt/slideLayouts/") || n.starts_with("ppt/slideMasters/") || n.starts_with("ppt/theme/")) {
        assert_eq!(zip_bytes(&customer, n), zip_bytes(&e2, n), "{n}");
    }
    m.close();
}

// ------------------------------------------------------------------ corpus gate D1–D3 (whiq-v0.7.6)
//
// Open → save with no edit: whatever the edit did not touch is kept as it was written. The parts
// below are hand-written to the ECMA-376 schemas (our own layout, style and colour definitions,
// fake object bytes): AGENTS.md §1.1 keeps PowerPoint's own files out of the repository.

const RT: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// A deck DeckCraft made (title slide, a bullet slide, a chart slide, a bullet slide), copied
/// with `edit` applied to its parts and `extra` parts added, as another producer would write it.
fn corpus_deck(m: &mut Mcp, dir: &Path, name: &str, edit: &dyn Fn(&str, String) -> String, extra: &[(&str, Vec<u8>)]) -> PathBuf {
    native_deck(
        m,
        Some("Corpus gate"),
        &[
            json!({"title": "Team", "bullets": ["Design", "Build"]}),
            json!({"title": "Output", "chart": {"type": "column", "categories": ["Jan", "Feb"], "series": [{"name": "Plan", "values": [10, 20]}, {"name": "Actual", "values": [8, 22]}]}}),
            json!({"title": "Object", "bullets": ["The workbook below"]}),
        ],
        Some("base.pptx"),
    );
    m.ok("close", json!({}));
    let base = dir.join("base.pptx");
    let out = dir.join(name);
    let mut src = zip::ZipArchive::new(std::fs::File::open(&base).unwrap()).unwrap();
    let mut z = zip::ZipWriter::new(std::fs::File::create(&out).unwrap());
    for i in 0..src.len() {
        let mut f = src.by_index(i).unwrap();
        let part = f.name().to_string();
        let mut data = vec![];
        std::io::Read::read_to_end(&mut f, &mut data).unwrap();
        let data = match String::from_utf8(data.clone()) {
            Ok(t) if part.ends_with(".xml") || part.ends_with(".rels") => edit(&part, t).into_bytes(),
            _ => data,
        };
        store(&mut z, &part, &data);
    }
    for (part, data) in extra {
        store(&mut z, part, data);
    }
    z.finish().unwrap();
    out
}

/// `rels` with `add` (relationship elements) appended, or a new relationships part holding them.
fn with_rels(rels: Option<String>, add: &str) -> String {
    match rels {
        Some(r) => put_before(&r, "</Relationships>", add),
        None => format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{add}</Relationships>"
        ),
    }
}

/// Open `file`, save it under `saved` with no edit, and give the saved path.
fn open_and_save(m: &mut Mcp, dir: &Path, file: &str, saved: &str) -> PathBuf {
    m.ok("open", json!({"path": file}));
    m.ok("save", json!({"path": saved}));
    m.ok("close", json!({}));
    dir.join(saved)
}

fn png_bytes(rgb: [u8; 3]) -> Vec<u8> {
    let mut b = vec![];
    image::RgbImage::from_pixel(4, 3, image::Rgb(rgb)).write_to(&mut std::io::Cursor::new(&mut b), image::ImageFormat::Png).unwrap();
    b
}

fn count(xml: &str, needle: &str) -> usize {
    xml.matches(needle).count()
}

/// D1 (corpus gate, `poi-SmartArt.pptx`: 26 points → 16, 20 connections → 5): a SmartArt graphic
/// keeps its whole data model — the transition and presentation points and their connections, not
/// only the outline DeckCraft reads — and its layout, quick style, colour and drawing parts.
#[test]
fn a_smartart_graphic_keeps_its_whole_data_model_and_parts_on_save() {
    let dir = scratch("keep-smartart");
    let mut m = start(&dir);
    const DGM: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";
    const DSP: &str = "http://schemas.microsoft.com/office/drawing/2008/diagram";
    let id = |kind: u32, n: u32| format!("{{0000{kind:04}-0000-4000-8000-{n:012}}}");
    let t = |s: &str| format!("<dgm:t><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang=\"en-GB\"/><a:t>{s}</a:t></a:r></a:p></dgm:t>");
    let empty_t = "<dgm:t><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"en-GB\"/></a:p></dgm:t>";
    let names = ["Design", "Build", "Handover"];
    let mut pts = format!(
        "<dgm:pt modelId=\"{}\" type=\"doc\"><dgm:prSet loTypeId=\"urn:deckcraft:test/strip\" loCatId=\"list\" qsTypeId=\"urn:deckcraft:test/flat\" qsCatId=\"simple\" csTypeId=\"urn:deckcraft:test/accent1\" csCatId=\"accent1\" phldr=\"0\"/><dgm:spPr/>{empty_t}</dgm:pt>",
        id(1, 0)
    );
    pts += &format!(
        "<dgm:pt modelId=\"{}\" type=\"pres\"><dgm:prSet presAssocID=\"{}\" presName=\"diagram\" presStyleCnt=\"0\"><dgm:presLayoutVars><dgm:dir/><dgm:resizeHandles val=\"exact\"/></dgm:presLayoutVars></dgm:prSet><dgm:spPr/></dgm:pt>",
        id(4, 0),
        id(1, 0)
    );
    let mut cxns = format!(
        "<dgm:cxn modelId=\"{}\" type=\"presOf\" srcId=\"{}\" destId=\"{}\" srcOrd=\"0\" destOrd=\"0\" presId=\"urn:deckcraft:test/strip\"/>",
        id(5, 0),
        id(1, 0),
        id(4, 0)
    );
    for (i, n) in names.iter().enumerate() {
        let i = i as u32 + 1;
        pts += &format!("<dgm:pt modelId=\"{}\"><dgm:prSet phldrT=\"[Text]\"/><dgm:spPr/>{}</dgm:pt>", id(1, i), t(n));
        pts += &format!("<dgm:pt modelId=\"{}\" type=\"parTrans\" cxnId=\"{}\"><dgm:prSet/><dgm:spPr/>{empty_t}</dgm:pt>", id(2, i), id(6, i));
        pts += &format!("<dgm:pt modelId=\"{}\" type=\"sibTrans\" cxnId=\"{}\"><dgm:prSet/><dgm:spPr/>{empty_t}</dgm:pt>", id(3, i), id(6, i));
        pts += &format!(
            "<dgm:pt modelId=\"{}\" type=\"pres\"><dgm:prSet presAssocID=\"{}\" presName=\"text\" presStyleLbl=\"node1\" presStyleIdx=\"{}\" presStyleCnt=\"3\"><dgm:presLayoutVars><dgm:bulletEnabled val=\"1\"/></dgm:presLayoutVars></dgm:prSet><dgm:spPr/></dgm:pt>",
            id(4, i),
            id(1, i),
            i - 1
        );
        cxns += &format!(
            "<dgm:cxn modelId=\"{}\" srcId=\"{}\" destId=\"{}\" srcOrd=\"{}\" destOrd=\"0\" parTransId=\"{}\" sibTransId=\"{}\"/>",
            id(6, i),
            id(1, 0),
            id(1, i),
            i - 1,
            id(2, i),
            id(3, i)
        );
        cxns += &format!(
            "<dgm:cxn modelId=\"{}\" type=\"presOf\" srcId=\"{}\" destId=\"{}\" srcOrd=\"0\" destOrd=\"0\" presId=\"urn:deckcraft:test/strip\"/>",
            id(7, i),
            id(1, i),
            id(4, i)
        );
        cxns += &format!(
            "<dgm:cxn modelId=\"{}\" type=\"presParOf\" srcId=\"{}\" destId=\"{}\" srcOrd=\"{}\" destOrd=\"0\" presId=\"urn:deckcraft:test/strip\"/>",
            id(8, i),
            id(4, 0),
            id(4, i),
            i - 1
        );
    }
    let data = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<dgm:dataModel xmlns:dgm=\"{DGM}\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><dgm:ptLst>{pts}</dgm:ptLst><dgm:cxnLst>{cxns}</dgm:cxnLst><dgm:bg/><dgm:whole/><dgm:extLst><a:ext uri=\"http://schemas.microsoft.com/office/drawing/2008/diagram\"><dsp:dataModelExt xmlns:dsp=\"{DSP}\" relId=\"rId24\" minVer=\"http://schemas.openxmlformats.org/drawingml/2006/diagram\"/></a:ext></dgm:extLst></dgm:dataModel>"
    );
    let head = |root: &str, uid: &str, cat: &str| {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<dgm:{root} xmlns:dgm=\"{DGM}\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" uniqueId=\"urn:deckcraft:test/{uid}\"><dgm:title val=\"\"/><dgm:desc val=\"\"/><dgm:catLst><dgm:cat type=\"{cat}\" pri=\"500\"/></dgm:catLst>"
        )
    };
    let layout = head("layoutDef", "strip", "list")
        + "<dgm:layoutNode name=\"diagram\"><dgm:varLst><dgm:dir/><dgm:resizeHandles val=\"exact\"/></dgm:varLst><dgm:alg type=\"lin\"/><dgm:shape><dgm:adjLst/></dgm:shape><dgm:presOf/><dgm:constrLst><dgm:constr type=\"w\" for=\"ch\" forName=\"text\" refType=\"w\"/></dgm:constrLst><dgm:forEach name=\"nodes\" axis=\"ch\" ptType=\"node\"><dgm:layoutNode name=\"text\" styleLbl=\"node1\"><dgm:varLst><dgm:bulletEnabled val=\"1\"/></dgm:varLst><dgm:alg type=\"tx\"/><dgm:shape type=\"rect\"><dgm:adjLst/></dgm:shape><dgm:presOf axis=\"desOrSelf\" ptType=\"node\"/></dgm:layoutNode></dgm:forEach></dgm:layoutNode></dgm:layoutDef>";
    let style = head("styleDef", "flat", "simple")
        + "<dgm:scene3d><a:camera prst=\"orthographicFront\"/><a:lightRig rig=\"threePt\" dir=\"t\"/></dgm:scene3d><dgm:styleLbl name=\"node1\"><dgm:scene3d><a:camera prst=\"orthographicFront\"/><a:lightRig rig=\"threePt\" dir=\"t\"/></dgm:scene3d><dgm:sp3d/><dgm:txPr/><dgm:style><a:lnRef idx=\"2\"><a:scrgbClr r=\"0\" g=\"0\" b=\"0\"/></a:lnRef><a:fillRef idx=\"1\"><a:scrgbClr r=\"0\" g=\"0\" b=\"0\"/></a:fillRef><a:effectRef idx=\"0\"><a:scrgbClr r=\"0\" g=\"0\" b=\"0\"/></a:effectRef><a:fontRef idx=\"minor\"><a:schemeClr val=\"lt1\"/></a:fontRef></dgm:style></dgm:styleLbl></dgm:styleDef>";
    let colors = head("colorsDef", "accent1", "accent1")
        + "<dgm:styleLbl name=\"node1\"><dgm:fillClrLst meth=\"repeat\"><a:schemeClr val=\"accent1\"/></dgm:fillClrLst><dgm:linClrLst meth=\"repeat\"><a:schemeClr val=\"lt1\"/></dgm:linClrLst><dgm:effectClrLst/><dgm:txLinClrLst/><dgm:txFillClrLst meth=\"repeat\"><a:schemeClr val=\"lt1\"/></dgm:txFillClrLst><dgm:txEffectClrLst/></dgm:styleLbl></dgm:colorsDef>";
    let mut sps = String::new();
    for (i, n) in names.iter().enumerate() {
        let x = i * 2_000_000;
        sps += &format!(
            "<dsp:sp modelId=\"{}\"><dsp:nvSpPr><dsp:cNvPr id=\"0\" name=\"\"/><dsp:cNvSpPr/></dsp:nvSpPr><dsp:spPr><a:xfrm><a:off x=\"{x}\" y=\"0\"/><a:ext cx=\"1800000\" cy=\"1000000\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val=\"2E6DA4\"/></a:solidFill></dsp:spPr><dsp:txBody><a:bodyPr spcFirstLastPara=\"0\" vert=\"horz\" wrap=\"square\" anchor=\"ctr\"/><a:lstStyle/><a:p><a:r><a:rPr lang=\"en-GB\"/><a:t>{n}</a:t></a:r></a:p></dsp:txBody><dsp:txXfrm><a:off x=\"{x}\" y=\"0\"/><a:ext cx=\"1800000\" cy=\"1000000\"/></dsp:txXfrm></dsp:sp>",
            id(4, i as u32 + 1)
        );
    }
    let drawing = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<dsp:drawing xmlns:dgm=\"{DGM}\" xmlns:dsp=\"{DSP}\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><dsp:spTree><dsp:nvGrpSpPr><dsp:cNvPr id=\"0\" name=\"\"/><dsp:cNvGrpSpPr/></dsp:nvGrpSpPr><dsp:grpSpPr/>{sps}</dsp:spTree></dsp:drawing>"
    );
    let frame = format!(
        "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"40\" name=\"Diagram 1\"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x=\"914400\" y=\"1828800\"/><a:ext cx=\"5800000\" cy=\"1000000\"/></p:xfrm><a:graphic><a:graphicData uri=\"{DGM}\"><dgm:relIds xmlns:dgm=\"{DGM}\" r:dm=\"rId20\" r:lo=\"rId21\" r:qs=\"rId22\" r:cs=\"rId23\"/></a:graphicData></a:graphic></p:graphicFrame>"
    );
    let rels: String = [
        ("rId20", "diagramData", "data1"),
        ("rId21", "diagramLayout", "layout1"),
        ("rId22", "diagramQuickStyle", "quickStyle1"),
        ("rId23", "diagramColors", "colors1"),
    ]
    .iter()
    .map(|(id, kind, part)| format!("<Relationship Id=\"{id}\" Type=\"{RT}/{kind}\" Target=\"../diagrams/{part}.xml\"/>"))
    .collect::<String>()
        + "<Relationship Id=\"rId24\" Type=\"http://schemas.microsoft.com/office/2007/relationships/diagramDrawing\" Target=\"../diagrams/drawing1.xml\"/>";
    let types = [("data1", "diagramData"), ("layout1", "diagramLayout"), ("quickStyle1", "diagramStyle"), ("colors1", "diagramColors")]
        .iter()
        .map(|(p, ct)| {
            format!("<Override PartName=\"/ppt/diagrams/{p}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.drawingml.{ct}+xml\"/>")
        })
        .collect::<String>()
        + "<Override PartName=\"/ppt/diagrams/drawing1.xml\" ContentType=\"application/vnd.ms-office.drawingml.diagramDrawing+xml\"/>";
    let edit = move |part: &str, t: String| match part {
        "ppt/slides/slide2.xml" => put_before(&t, "</p:spTree>", &frame),
        "ppt/slides/_rels/slide2.xml.rels" => with_rels(Some(t), &rels),
        "[Content_Types].xml" => put_before(&t, "</Types>", &types),
        _ => t,
    };
    let parts: Vec<(&str, Vec<u8>)> = vec![
        ("ppt/diagrams/data1.xml", data.into_bytes()),
        ("ppt/diagrams/layout1.xml", layout.into_bytes()),
        ("ppt/diagrams/quickStyle1.xml", style.into_bytes()),
        ("ppt/diagrams/colors1.xml", colors.into_bytes()),
        ("ppt/diagrams/drawing1.xml", drawing.into_bytes()),
    ];
    let customer = corpus_deck(&mut m, &dir, "smartart.pptx", &edit, &parts);
    // The reader sees the graphic (its outline), so this is DeckCraft's SmartArt, not a kept blob.
    m.ok("open", json!({"path": "smartart.pptx"}));
    let frame = shapes(&mut m, 1).into_iter().find(|s| s["name"] == "Diagram 1").unwrap();
    assert_eq!(frame["kind"], "group", "{frame}");
    m.ok("close", json!({}));

    let saved = open_and_save(&mut m, &dir, "smartart.pptx", "smartart-saved.pptx");
    let data = zip_text(&saved, "ppt/diagrams/data1.xml");
    assert_eq!((count(&data, "<dgm:pt "), count(&data, "<dgm:cxn ")), (14, 10), "every point and connection: {data}");
    for (part, _) in &parts {
        assert_eq!(zip_bytes(&saved, part), zip_bytes(&customer, part), "{part} as it was written");
    }
    for part in ["ppt/slides/slide2.xml", "ppt/slides/_rels/slide2.xml.rels"] {
        assert_eq!(zip_bytes(&saved, part), zip_bytes(&customer, part), "{part}: the slide holding it is untouched too");
    }
    let rc = m.ok("open", json!({"path": "smartart.pptx"}));
    assert!(rc.get("would_drop").is_none() && rc.get("save_check").is_none(), "{rc}");
    m.ok("close", json!({}));

    // An edit of the outline still regenerates the graphic from it (DeckCraft's own data model).
    m.ok("open", json!({"path": "smartart.pptx"}));
    let id = shapes(&mut m, 1).into_iter().find(|s| s["name"] == "Diagram 1").unwrap()["id"].clone();
    m.ok("execute", json!({"command": "slide.go", "params": {"index": 1}}));
    m.ok("execute", json!({"command": "smartArt.addNode", "params": {"id": id, "text": "Operate"}}));
    m.ok("save", json!({"path": "smartart-edited.pptx"}));
    let edited = dir.join("smartart-edited.pptx");
    let data = zip_text(&edited, "ppt/diagrams/data1.xml");
    assert!(data.contains("Operate"), "{data}");
    m.close();
}

/// D2 (corpus gate, `poi-aascu-5864.pptx` chart3): a chart keeps its theme override part and the
/// relationship to it, so its colours stay the ones it was drawn with.
#[test]
fn a_chart_keeps_its_theme_override_on_save() {
    let dir = scratch("keep-theme-override");
    let mut m = start(&dir);
    // The override: the deck's own theme, with another accent 1.
    let theme = {
        m.ok("new", json!({}));
        m.ok("save", json!({"path": "theme-source.pptx"}));
        m.ok("close", json!({}));
        zip_text(&dir.join("theme-source.pptx"), "ppt/theme/theme1.xml")
    };
    let inner = |tag: &str| {
        let a = theme.find(&format!("<a:{tag}")).unwrap();
        let close = format!("</a:{tag}>");
        let b = theme.find(&close).unwrap() + close.len();
        theme[a..b].to_string()
    };
    let clr = inner("clrScheme");
    let at = clr.find("<a:accent1>").unwrap();
    let end = clr.find("</a:accent1>").unwrap();
    let clr = format!("{}<a:accent1><a:srgbClr val=\"C0504D\"/>{}", &clr[..at], &clr[end..]);
    let ovr = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<a:themeOverride xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\">{clr}{}{}</a:themeOverride>",
        inner("fontScheme"),
        inner("fmtScheme")
    );
    // DeckCraft's chart has no workbook, so the override is its only relationship.
    let (chart, rels) = ("ppt/charts/chart1.xml", "ppt/charts/_rels/chart1.xml.rels");
    let edit = |part: &str, t: String| {
        assert_ne!(part, rels, "the built chart has no relationships of its own");
        if part == "[Content_Types].xml" {
            return put_before(
                &t,
                "</Types>",
                "<Override PartName=\"/ppt/theme/themeOverride1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.themeOverride+xml\"/>",
            );
        }
        t
    };
    let chart_rels = with_rels(None, &format!("<Relationship Id=\"rId9\" Type=\"{RT}/themeOverride\" Target=\"../theme/themeOverride1.xml\"/>"));
    let customer = corpus_deck(
        &mut m,
        &dir,
        "override.pptx",
        &edit,
        &[("ppt/theme/themeOverride1.xml", ovr.clone().into_bytes()), (rels, chart_rels.into_bytes())],
    );
    assert!(zip_names(&customer).iter().any(|n| n == chart), "the built deck has its chart");

    let saved = open_and_save(&mut m, &dir, "override.pptx", "override-saved.pptx");
    assert_eq!(zip_text(&saved, "ppt/theme/themeOverride1.xml"), ovr, "the override as it was written");
    let r = zip_text(&saved, rels);
    assert!(r.contains("relationships/themeOverride\" Target=\"../theme/themeOverride1.xml\""), "the chart still points at it: {r}");
    assert!(
        zip_text(&saved, "[Content_Types].xml")
            .contains("/ppt/theme/themeOverride1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.themeOverride+xml\"")
    );
    for part in [chart, rels] {
        assert_eq!(zip_bytes(&saved, part), zip_bytes(&customer, part), "{part}: the chart is untouched");
    }
    let rc = m.ok("open", json!({"path": "override.pptx"}));
    assert!(rc.get("would_drop").is_none() && rc.get("save_check").is_none(), "{rc}");
    m.ok("close", json!({}));
    m.close();
}

/// D3 (corpus gate, `poi-aascu-5864.pptx` slide 10 and `poi-alterman_security.pptx`'s master and
/// layout): an old-style embedded object keeps the legacy VML drawing that holds its preview
/// picture (found by `spid`), with the picture, on a slide and on a master.
#[test]
fn an_ole_object_keeps_its_legacy_drawing_and_preview_on_save() {
    let dir = scratch("keep-ole-vml");
    let mut m = start(&dir);
    let vml = |id: &str, spid: &str, n: u32| {
        format!(
            "<xml xmlns:v=\"urn:schemas-microsoft-com:vml\"\n xmlns:o=\"urn:schemas-microsoft-com:office:office\"\n xmlns:p=\"urn:schemas-microsoft-com:office:powerpoint\">\n <o:shapelayout v:ext=\"edit\">\n  <o:idmap v:ext=\"edit\" data=\"{n}\"/>\n </o:shapelayout><v:shapetype id=\"_x0000_t75\" coordsize=\"21600,21600\" o:spt=\"75\"\n  o:preferrelative=\"t\" path=\"m@4@5l@4@11@9@11@9@5xe\" filled=\"f\" stroked=\"f\">\n  <v:stroke joinstyle=\"miter\"/>\n  <v:path o:extrusionok=\"f\" gradientshapeok=\"t\" o:connecttype=\"rect\"/>\n  <o:lock v:ext=\"edit\" aspectratio=\"t\"/>\n </v:shapetype><v:shape id=\"{id}\"{spid}\n  type=\"#_x0000_t75\" style='position:absolute;left:54pt;top:90pt;width:315pt;height:157.5pt'>\n  <v:imagedata o:relid=\"rId1\" o:title=\"\"/>\n </v:shape></xml>"
        )
    };
    let image_rel = |n: u32| {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{RT}/image\" Target=\"../media/image{n}.png\"/></Relationships>"
        )
    };
    // On slide 4, PowerPoint 2007's form: the object names its VML shape by `o:spid`, the shape has
    // an id of its own.
    let slide_frame = "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"50\" name=\"Worksheet 1\"/><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp=\"1\"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x=\"685800\" y=\"1143000\"/><a:ext cx=\"4000500\" cy=\"2000250\"/></p:xfrm><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/presentationml/2006/ole\"><p:oleObj spid=\"_x0000_s1026\" name=\"Worksheet\" r:id=\"rId31\" imgW=\"4000500\" imgH=\"2000250\" progId=\"Acme.Sheet.1\"><p:embed/></p:oleObj></a:graphicData></a:graphic></p:graphicFrame>";
    // On the master, the later form: a VML choice and a fallback picture.
    let master_frame = "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"60\" name=\"Object 2\"/><p:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect=\"1\"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x=\"7000000\" y=\"100000\"/><a:ext cx=\"1000000\" cy=\"500000\"/></p:xfrm><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/presentationml/2006/ole\"><mc:AlternateContent xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\"><mc:Choice xmlns:v=\"urn:schemas-microsoft-com:vml\" Requires=\"v\"><p:oleObj spid=\"_x0000_s2049\" name=\"Image\" r:id=\"rId41\" imgW=\"1000000\" imgH=\"500000\" progId=\"Acme.Image.1\"><p:embed/></p:oleObj></mc:Choice><mc:Fallback><p:oleObj name=\"Image\" r:id=\"rId41\" imgW=\"1000000\" imgH=\"500000\" progId=\"Acme.Image.1\"><p:embed/><p:pic><p:nvPicPr><p:cNvPr id=\"0\" name=\"Object 2\"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed=\"rId42\"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x=\"7000000\" y=\"100000\"/><a:ext cx=\"1000000\" cy=\"500000\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr></p:pic></p:oleObj></mc:Fallback></mc:AlternateContent></a:graphicData></a:graphic></p:graphicFrame>";
    let edit = move |part: &str, t: String| match part {
        "ppt/slides/slide4.xml" => put_before(&t, "</p:spTree>", slide_frame),
        "ppt/slides/_rels/slide4.xml.rels" => with_rels(
            Some(t),
            &format!(
                "<Relationship Id=\"rId30\" Type=\"{RT}/vmlDrawing\" Target=\"../drawings/vmlDrawing1.vml\"/><Relationship Id=\"rId31\" Type=\"{RT}/oleObject\" Target=\"../embeddings/oleObject1.bin\"/>"
            ),
        ),
        "ppt/slideMasters/slideMaster1.xml" => put_before(&t, "</p:spTree>", master_frame),
        "ppt/slideMasters/_rels/slideMaster1.xml.rels" => with_rels(
            Some(t),
            &format!(
                "<Relationship Id=\"rId40\" Type=\"{RT}/vmlDrawing\" Target=\"../drawings/vmlDrawing2.vml\"/><Relationship Id=\"rId41\" Type=\"{RT}/oleObject\" Target=\"../embeddings/oleObject2.bin\"/><Relationship Id=\"rId42\" Type=\"{RT}/image\" Target=\"../media/image10.png\"/>"
            ),
        ),
        "[Content_Types].xml" => put_before(
            &t,
            "</Types>",
            "<Override PartName=\"/ppt/drawings/vmlDrawing1.vml\" ContentType=\"application/vnd.openxmlformats-officedocument.vmlDrawing\"/><Override PartName=\"/ppt/drawings/vmlDrawing2.vml\" ContentType=\"application/vnd.openxmlformats-officedocument.vmlDrawing\"/><Override PartName=\"/ppt/embeddings/oleObject1.bin\" ContentType=\"application/vnd.openxmlformats-officedocument.oleObject\"/><Override PartName=\"/ppt/embeddings/oleObject2.bin\" ContentType=\"application/vnd.openxmlformats-officedocument.oleObject\"/><Override PartName=\"/ppt/media/image9.png\" ContentType=\"image/png\"/><Override PartName=\"/ppt/media/image10.png\" ContentType=\"image/png\"/>",
        ),
        _ => t,
    };
    let parts: Vec<(&str, Vec<u8>)> = vec![
        ("ppt/drawings/vmlDrawing1.vml", vml("Worksheet_x0020_1", " o:spid=\"_x0000_s1026\"", 1).into_bytes()),
        ("ppt/drawings/_rels/vmlDrawing1.vml.rels", image_rel(9).into_bytes()),
        ("ppt/drawings/vmlDrawing2.vml", vml("_x0000_s2049", "", 2).into_bytes()),
        ("ppt/drawings/_rels/vmlDrawing2.vml.rels", image_rel(10).into_bytes()),
        ("ppt/media/image9.png", png_bytes([200, 40, 40])),
        ("ppt/media/image10.png", png_bytes([40, 160, 60])),
        ("ppt/embeddings/oleObject1.bin", b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1 an embedded workbook (test bytes)".to_vec()),
        ("ppt/embeddings/oleObject2.bin", b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1 an embedded picture (test bytes)".to_vec()),
    ];
    let customer = corpus_deck(&mut m, &dir, "ole.pptx", &edit, &parts);

    let saved = open_and_save(&mut m, &dir, "ole.pptx", "ole-saved.pptx");
    for (part, _) in &parts {
        assert_eq!(zip_bytes(&saved, part), zip_bytes(&customer, part), "{part} as it was written");
    }
    for part in [
        "ppt/slides/slide4.xml",
        "ppt/slides/_rels/slide4.xml.rels",
        "ppt/slideMasters/slideMaster1.xml",
        "ppt/slideMasters/_rels/slideMaster1.xml.rels",
    ] {
        assert_eq!(zip_bytes(&saved, part), zip_bytes(&customer, part), "{part}: the part holding the object is untouched");
    }
    let rc = m.ok("open", json!({"path": "ole.pptx"}));
    assert!(rc.get("would_drop").is_none() && rc.get("save_check").is_none(), "{rc}");
    m.ok("close", json!({}));

    // Edited elsewhere on the slide, the slide is written from the model: the object still names
    // its VML shape and the slide still links the drawing.
    m.ok("open", json!({"path": "ole.pptx"}));
    m.ok("execute", json!({"command": "slide.go", "params": {"index": 3}}));
    m.ok("execute", json!({"command": "insert.textBox", "params": {"rect": [80, 400, 300, 30.0], "text": "Added"}}));
    m.ok("save", json!({"path": "ole-edited.pptx"}));
    let edited = dir.join("ole-edited.pptx");
    let slide = zip_text(&edited, "ppt/slides/slide4.xml");
    assert!(slide.contains("Added") && slide.contains("spid=\"_x0000_s1026\""), "{slide}");
    let rels = zip_text(&edited, "ppt/slides/_rels/slide4.xml.rels");
    assert!(rels.contains("relationships/vmlDrawing\" Target=\"../drawings/vmlDrawing1.vml\""), "{rels}");
    assert!(rels.contains("Target=\"../embeddings/oleObject1.bin\""), "{rels}");
    assert_eq!(zip_bytes(&edited, "ppt/drawings/vmlDrawing1.vml"), zip_bytes(&customer, "ppt/drawings/vmlDrawing1.vml"));
    assert_eq!(zip_bytes(&edited, "ppt/media/image9.png"), zip_bytes(&customer, "ppt/media/image9.png"));
    m.close();
}
