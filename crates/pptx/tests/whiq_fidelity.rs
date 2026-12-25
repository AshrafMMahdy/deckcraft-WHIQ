//! WHIQ (item 29.8.2): what PowerPoint wrote that a save kept only as the file's own bytes is held by the model too, so a
//! slide the user edits keeps it: partial locks, bullets and an underline that follow the text (and a bullet's size in points,
//! an underline's own line), a run's own (empty) effect
//! list, macro / object / no-action links, shape-property extensions, a custom geometry as written, the behaviours of an
//! effect PowerPoint wrote and a build's paragraphs on click, ActiveX controls, the Mac PDF of a picture; and the macros
//! (the VBA project), kept in a .pptm and dropped from a .pptx as PowerPoint saves it.

use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use deckcraft_model::text::Action;
use deckcraft_model::{Presentation, ShapeKind, defaults};
use zip::write::SimpleFileOptions;

const NS_MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

const SHAPE: &str = r#"<p:sp><p:nvSpPr><p:cNvPr id="900" name="Kept"><a:hlinkClick r:id="" action="ppaction://macro?name=Module1.Answer"/></p:cNvPr><p:cNvSpPr txBox="1"><a:spLocks noSelect="1" noTextEdit="1" noMove="1"/></p:cNvSpPr><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="914400" y="914400"/><a:ext cx="1828800" cy="914400"/></a:xfrm><a:custGeom><a:avLst/><a:gdLst><a:gd name="hc" fmla="*/ w 1 2"/></a:gdLst><a:ahLst><a:ahXY gdRefX="hc" minX="0" maxX="w"><a:pos x="hc" y="0"/></a:ahXY></a:ahLst><a:cxnLst><a:cxn ang="0"><a:pos x="hc" y="0"/></a:cxn></a:cxnLst><a:rect l="0" t="0" r="r" b="b"/><a:pathLst><a:path w="100" h="100"><a:moveTo><a:pt x="0" y="0"/></a:moveTo><a:lnTo><a:pt x="100" y="0"/></a:lnTo><a:arcTo wR="50" hR="50" stAng="0" swAng="5400000"/><a:close/></a:path></a:pathLst></a:custGeom><a:extLst><a:ext uri="{909E8E84-426E-40DD-AFC4-6F175D3DCCD1}"><a14:hiddenFill xmlns:a14="http://schemas.microsoft.com/office/drawing/2010/main"><a:noFill/></a14:hiddenFill></a:ext></a:extLst></p:spPr><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:pPr marL="342900" indent="-342900"><a:buClrTx/><a:buSzTx/><a:buFontTx/><a:buChar char="&#8226;"/></a:pPr><a:r><a:rPr lang="en-US" u="sng"><a:effectLst/><a:uFillTx/><a:hlinkClick r:id="" action="ppaction://ole?verb=1"/></a:rPr><a:t>One</a:t></a:r></a:p><a:p><a:pPr><a:buSzPts val="1400"/></a:pPr><a:r><a:rPr lang="en-US" u="sng"><a:uLn w="12700"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></a:uLn><a:hlinkClick r:id=""/></a:rPr><a:t>Two</a:t></a:r></a:p></p:txBody></p:sp>"#;

/// A picture with PowerPoint for Mac's PDF of it beside it.
fn mac_picture() -> String {
    format!(
        r#"<p:pic><p:nvPicPr><p:cNvPr id="901" name="Mac picture"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><mc:AlternateContent xmlns:mc="{NS_MC}"><mc:Choice xmlns:ma="http://schemas.microsoft.com/office/mac/drawingml/2008/main" Requires="ma"><p:blipFill><a:blip r:embed="rIdPdf"/><a:srcRect/><a:stretch><a:fillRect/></a:stretch></p:blipFill></mc:Choice><mc:Fallback><p:blipFill><a:blip r:embed="rIdPng"/><a:srcRect/><a:stretch><a:fillRect/></a:stretch></p:blipFill></mc:Fallback></mc:AlternateContent><p:spPr><a:xfrm><a:off x="3657600" y="914400"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>"#
    )
}

/// One by-paragraph Zoom ("slightly", which DeckCraft does not draw so) effect: paragraph `para` of shape 900.
fn zoom(id: u32, para: u32, node: &str) -> String {
    let tgt = format!(r#"<p:tgtEl><p:spTgt spid="900"><p:txEl><p:pRg st="{para}" end="{para}"/></p:txEl></p:spTgt></p:tgtEl>"#);
    format!(
        r##"<p:par><p:cTn id="{id}" presetID="23" presetClass="entr" presetSubtype="272" fill="hold" grpId="0" nodeType="{node}"><p:stCondLst><p:cond delay="0"/></p:stCondLst><p:childTnLst><p:set><p:cBhvr><p:cTn id="{}" dur="1" fill="hold"><p:stCondLst><p:cond delay="0"/></p:stCondLst></p:cTn>{tgt}<p:attrNameLst><p:attrName>style.visibility</p:attrName></p:attrNameLst></p:cBhvr><p:to><p:strVal val="visible"/></p:to></p:set><p:anim calcmode="lin" valueType="num"><p:cBhvr><p:cTn id="{}" dur="500" fill="hold"/>{tgt}<p:attrNameLst><p:attrName>ppt_w</p:attrName></p:attrNameLst></p:cBhvr><p:tavLst><p:tav tm="0"><p:val><p:strVal val="2/3*#ppt_w"/></p:val></p:tav><p:tav tm="100000"><p:val><p:strVal val="#ppt_w"/></p:val></p:tav></p:tavLst></p:anim></p:childTnLst></p:cTn></p:par>"##,
        id + 1,
        id + 2
    )
}

/// The build: paragraph 1 after the slide starts, paragraph 2 on the click after.
fn timing() -> String {
    format!(
        r#"<p:timing><p:tnLst><p:par><p:cTn id="1" dur="indefinite" restart="never" nodeType="tmRoot"><p:childTnLst><p:seq concurrent="1" nextAc="seek"><p:cTn id="2" dur="indefinite" nodeType="mainSeq"><p:childTnLst><p:par><p:cTn id="3" fill="hold"><p:stCondLst><p:cond delay="indefinite"/><p:cond evt="onBegin" delay="0"><p:tn val="2"/></p:cond></p:stCondLst><p:childTnLst><p:par><p:cTn id="4" fill="hold"><p:stCondLst><p:cond delay="0"/></p:stCondLst><p:childTnLst>{}</p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par><p:par><p:cTn id="8" fill="hold"><p:stCondLst><p:cond delay="indefinite"/></p:stCondLst><p:childTnLst><p:par><p:cTn id="9" fill="hold"><p:stCondLst><p:cond delay="0"/></p:stCondLst><p:childTnLst>{}</p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn><p:prevCondLst><p:cond evt="onPrev" delay="0"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:prevCondLst><p:nextCondLst><p:cond evt="onNext" delay="0"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:nextCondLst></p:seq></p:childTnLst></p:cTn></p:par></p:tnLst><p:bldLst><p:bldP spid="900" grpId="0" build="p"/></p:bldLst></p:timing>"#,
        zoom(5, 0, "afterEffect"),
        zoom(10, 1, "clickEffect")
    )
}

/// Two ActiveX controls: one drawn by the slide's legacy drawing (2007), one with its picture (2010).
const CONTROLS: &str = r#"<p:controls><p:control spid="2053" name="ShockwaveFlash1" r:id="rIdAx1" imgW="914400" imgH="914400"/><p:control name="CheckBox1" r:id="rIdAx2" imgW="914400" imgH="457200"><p:pic><p:nvPicPr><p:cNvPr id="902" name="CheckBox1"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rIdPng"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x="914400" y="3657600"/><a:ext cx="914400" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic></p:control></p:controls>"#;

const AX: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="no"?><ax:ocx ax:classid="{8BD21D40-EC42-11CE-9E0D-00AA006002F3}" ax:persistence="persistPropertyBag" xmlns:ax="http://schemas.microsoft.com/office/2006/activeX"><ax:ocxPr ax:name="Caption" ax:value="Yes"/></ax:ocx>"#;

fn png() -> Vec<u8> {
    let img = image::RgbImage::from_pixel(4, 4, image::Rgb([10, 200, 30]));
    let mut out = Cursor::new(vec![]);
    image::DynamicImage::ImageRgb8(img).write_to(&mut out, image::ImageFormat::Png).expect("png");
    out.into_inner()
}

const PDF: &[u8] = b"%PDF-1.4\n1 0 obj<</Type/Catalog>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n";
const VBA: &[u8] = b"\xd0\xcf\x11\xe0 not a real VBA project, kept as bytes";

/// A macro-enabled deck (.pptm) whose slide 1 holds all of the above.
fn deck() -> Vec<u8> {
    let p = defaults::new_presentation(None);
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let mut src = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip");
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let ins = |d: Vec<u8>, at: &str, add: &str| {
        let s = String::from_utf8(d).expect("utf8");
        assert!(s.contains(at), "no {at}");
        s.replacen(at, &format!("{add}{at}"), 1).into_bytes()
    };
    for i in 0..src.len() {
        let mut f = src.by_index(i).expect("entry");
        let name = f.name().to_string();
        let mut data = Vec::new();
        f.read_to_end(&mut data).expect("read");
        let data = match name.as_str() {
            "[Content_Types].xml" => {
                let s = String::from_utf8(data).expect("utf8").replace(
                    "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml",
                    "application/vnd.ms-powerpoint.presentation.macroEnabled.main+xml",
                );
                ins(
                    s.into_bytes(),
                    "</Types>",
                    r#"<Default Extension="pdf" ContentType="application/pdf"/><Override PartName="/ppt/media/whiq1.png" ContentType="image/png"/><Override PartName="/ppt/vbaProject.bin" ContentType="application/vnd.ms-office.vbaProject"/><Override PartName="/ppt/activeX/activeX1.xml" ContentType="application/vnd.ms-office.activeX+xml"/><Override PartName="/ppt/activeX/activeX2.xml" ContentType="application/vnd.ms-office.activeX+xml"/>"#,
                )
            }
            "ppt/_rels/presentation.xml.rels" => ins(
                data,
                "</Relationships>",
                r#"<Relationship Id="rIdVba" Type="http://schemas.microsoft.com/office/2006/relationships/vbaProject" Target="vbaProject.bin"/>"#,
            ),
            "ppt/slides/_rels/slide1.xml.rels" => ins(
                data,
                "</Relationships>",
                r#"<Relationship Id="rIdPng" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/whiq1.png"/><Relationship Id="rIdPdf" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/whiq1.pdf"/><Relationship Id="rIdAx1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/control" Target="../activeX/activeX1.xml"/><Relationship Id="rIdAx2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/control" Target="../activeX/activeX2.xml"/>"#,
            ),
            "ppt/slides/slide1.xml" => {
                let d = ins(data, "</p:spTree>", &format!("{SHAPE}{}", mac_picture()));
                let d = ins(d, "</p:cSld>", CONTROLS);
                let s = String::from_utf8(d).expect("utf8");
                let at = if s.contains("<p:extLst>") { "<p:extLst>" } else { "</p:sld>" };
                ins(s.into_bytes(), at, &timing())
            }
            _ => data,
        };
        out.start_file(name, SimpleFileOptions::default()).expect("start");
        out.write_all(&data).expect("write");
    }
    let png = png();
    for (n, d) in [
        ("ppt/media/whiq1.png", &png[..]),
        ("ppt/media/whiq1.pdf", PDF),
        ("ppt/vbaProject.bin", VBA),
        ("ppt/activeX/activeX1.xml", AX.as_bytes()),
        ("ppt/activeX/activeX2.xml", AX.as_bytes()),
    ] {
        out.start_file(n, SimpleFileOptions::default()).expect("start");
        out.write_all(d).expect("write");
    }
    out.finish().expect("finish").into_inner()
}

fn part(bytes: &[u8], name: &str) -> Option<Vec<u8>> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).expect("zip");
    let mut f = z.by_name(name).ok()?;
    let mut d = vec![];
    f.read_to_end(&mut d).expect("read");
    Some(d)
}

fn text(bytes: &[u8], name: &str) -> String {
    String::from_utf8(part(bytes, name).unwrap_or_else(|| panic!("no {name}"))).expect("utf8")
}

/// The deck with slide 1 edited (its name), so slide 1 is written from the model.
fn edited(input: &[u8]) -> Presentation {
    let mut p = deckcraft_pptx::import(input).expect("import");
    Arc::make_mut(&mut p.slides[0]).name = "Edited".into();
    p
}

#[test]
fn an_unchanged_pptm_save_keeps_the_slide_and_the_macros_as_they_were() {
    let input = deck();
    let p = deckcraft_pptx::import(&input).expect("import");
    assert!(deckcraft_pptx::has_macros(&p));
    let out = deckcraft_pptx::export_as(&p, "pptm").expect("export");
    assert_eq!(part(&out, "ppt/slides/slide1.xml"), part(&input, "ppt/slides/slide1.xml"));
    assert_eq!(part(&out, "ppt/vbaProject.bin").as_deref(), Some(VBA));
    assert!(text(&out, "[Content_Types].xml").contains("presentation.macroEnabled.main+xml"));
    assert!(part(&out, "ppt/activeX/activeX1.xml").is_some() && part(&out, "ppt/activeX/activeX2.xml").is_some());
    assert_eq!(part(&out, "ppt/media/whiq1.pdf").as_deref(), Some(PDF));
}

#[test]
fn an_edited_slide_keeps_what_powerpoint_wrote() {
    let out = deckcraft_pptx::export_as(&edited(&deck()), "pptm").expect("export");
    let s = text(&out, "ppt/slides/slide1.xml");
    assert!(s.contains("name=\"Edited\""), "the slide was written from the model");
    for want in [
        // locks beyond PowerPoint's Lock
        "noSelect=\"1\"",
        "noTextEdit=\"1\"",
        // the bullet and the underline follow the text; the run's own empty effect list
        "<a:buClrTx/><a:buSzTx/><a:buFontTx/>",
        "<a:effectLst",
        "<a:uFillTx/>",
        // the bullet's size in points, the underline's own line
        "<a:buSzPts val=\"1400\"/>",
        "<a:uLn w=\"12700\">",
        // Action Settings: Run macro, Object action, None
        "ppaction://macro?name=Module1.Answer",
        "ppaction://ole?verb=1",
        "ppaction://noaction",
        // the shape properties' extension, the custom geometry as written
        "a14:hiddenFill",
        "<a:ahXY",
        "<a:cxn ",
        "<a:arcTo",
        // the Mac PDF of the picture
        "Requires=\"ma\"",
        // the ActiveX controls, the 2010 one with its picture
        "name=\"ShockwaveFlash1\"",
        "name=\"CheckBox1\"",
    ] {
        assert!(s.contains(want), "{want} lost:\n{s}");
    }
    assert!(s.find("<p:controls>").is_some_and(|c| s[c..].contains("<p:pic>")), "the 2010 control keeps its picture inside it");
    // the Zoom's behaviours as PowerPoint wrote them, for both paragraphs; the second paragraph on click
    assert_eq!(s.matches("2/3*#ppt_w").count(), 2, "{s}");
    assert_eq!(s.matches("presetSubtype=\"272\"").count(), 2);
    assert!(s.contains("nodeType=\"afterEffect\"") && s.matches("nodeType=\"clickEffect\"").count() == 1, "{s}");
    // the timing nodes' ids are unique
    let mut ids: Vec<&str> = s.match_indices("<p:cTn id=\"").map(|(i, m)| s[i + m.len()..].split('"').next().unwrap_or("")).collect();
    let n = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), n, "timing node ids repeat");
    let rels = text(&out, "ppt/slides/_rels/slide1.xml.rels");
    assert!(rels.contains("activeX/activeX1.xml") && rels.contains("activeX/activeX2.xml"), "{rels}");
    assert!(rels.contains(".pdf"), "the PDF is linked: {rels}");
    assert_eq!(part(&out, "ppt/vbaProject.bin").as_deref(), Some(VBA));

    // read back: the model holds it all
    let q = deckcraft_pptx::import(&out).expect("reimport");
    let sl = &q.slides[0];
    let kept = sl.shapes.iter().find(|x| x.name == "Kept").expect("shape");
    assert!(kept.locks.contains(&"noSelect".to_string()) && kept.locks.contains(&"noTextEdit".to_string()), "{:?}", kept.locks);
    assert!(matches!(&kept.click, Some(h) if h.action == Action::Macro { name: "Module1.Answer".into() }));
    let body = kept.text.as_ref().expect("text");
    let p0 = &body.paragraphs[0];
    assert_eq!((p0.props.bullet_color_text, p0.props.bullet_size_text, p0.props.bullet_font_text), (Some(true), Some(true), Some(true)));
    let r0 = &p0.runs[0].props;
    assert_eq!((r0.effect_list, r0.underline_fill_text), (Some(true), Some(true)));
    assert!(matches!(&r0.link, Some(h) if h.action == Action::ObjectAction { verb: 1 }));
    assert!(matches!(&body.paragraphs[1].runs[0].props.link, Some(h) if h.action == Action::NoAction));
    assert_eq!(body.paragraphs[1].props.bullet_size_points, Some(14.0));
    assert!(body.paragraphs[1].runs[0].props.underline_line.is_some());
    assert!(kept.kept_geom.is_some() && kept.raw_ext.as_deref().is_some_and(|r| r.contains("hiddenFill")));
    let pic = sl.shapes.iter().find(|x| x.name == "Mac picture").expect("picture");
    assert!(matches!(&pic.kind, ShapeKind::Picture { fill } if fill.mac_pdf.is_some()));
    assert_eq!(sl.controls.len(), 2);
    assert_eq!(sl.animations.len(), 1, "one by-paragraph build");
    assert_eq!(sl.animations[0].build_next, Some(deckcraft_model::AnimStart::OnClick));
}

#[test]
fn a_pptx_save_drops_the_macros_as_powerpoint_does() {
    let p = deckcraft_pptx::import(&deck()).expect("import");
    let out = deckcraft_pptx::export_as(&p, "pptx").expect("export");
    assert!(part(&out, "ppt/vbaProject.bin").is_none());
    let types = text(&out, "[Content_Types].xml");
    assert!(!types.contains("macroEnabled") && !types.contains("vbaProject"), "{types}");
    assert!(!text(&out, "ppt/_rels/presentation.xml.rels").contains("vbaProject"));
    // the ActiveX controls are not macros: a .pptx keeps them, as PowerPoint does
    assert!(part(&out, "ppt/activeX/activeX1.xml").is_some());
}

#[test]
fn a_changed_effect_or_a_deleted_control_picture_is_written_from_the_model() {
    let mut p = edited(&deck());
    let s = Arc::make_mut(&mut p.slides[0]);
    // the Zoom made longer: written as DeckCraft's Zoom
    s.animations[0].duration_ms = 900;
    // the 2010 control's picture deleted: the control goes with it
    s.shapes.retain(|x| x.name != "CheckBox1");
    let out = deckcraft_pptx::export_as(&p, "pptm").expect("export");
    let xml = text(&out, "ppt/slides/slide1.xml");
    assert!(!xml.contains("2/3*#ppt_w"), "the changed effect keeps no stale behaviours");
    assert!(xml.contains("dur=\"900\""));
    assert!(xml.contains("name=\"ShockwaveFlash1\"") && !xml.contains("name=\"CheckBox1\""), "{xml}");
}

#[test]
fn a_duplicated_slide_keeps_its_controls_and_effects_and_unlock_clears_lock_attributes() {
    use serde_json::json;
    let p = deckcraft_pptx::import(&deck()).expect("import");
    let kept = p.slides[0].shapes.iter().find(|x| x.name == "Kept").expect("shape").id;
    let mut s = deckcraft_engine::Session::new();
    s.add_document(deckcraft_engine::DocState::new(p, None, "deck".into()));
    s.execute("slide.duplicate", &json!({"index": 0})).expect("duplicate");
    let q = s.doc().expect("doc").doc.as_ref().clone();
    let copy = &q.slides[1];
    assert_eq!(copy.controls.len(), 2);
    let pic = copy.controls[1].shape.expect("the 2010 control's picture");
    assert!(copy.shapes.iter().any(|x| x.id == pic && x.name == "CheckBox1"), "the control follows its picture's new id");
    assert!(copy.animations[0].kept_behaviours().is_some(), "the copy keeps the behaviours PowerPoint wrote");
    let out = deckcraft_pptx::export_as(&q, "pptm").expect("export");
    let all: String = (1..=2).map(|i| text(&out, &format!("ppt/slides/slide{i}.xml"))).collect();
    assert_eq!(all.matches("name=\"CheckBox1\"").count(), 4, "the control and its picture on both slides");
    assert_eq!(all.matches("2/3*#ppt_w").count(), 4);

    // Lock then Unlock clears every attribute of PowerPoint's Lock, the file's lone noMove among them; noSelect, noTextEdit stay
    s.execute("slide.go", &json!({"index": 0})).expect("slide 1");
    s.execute("shape.lock", &json!({"id": kept.0, "locked": true})).expect("lock");
    s.execute("shape.lock", &json!({"id": kept.0, "locked": false})).expect("unlock");
    let sh = s.doc().expect("doc").doc.slides[0].shapes.iter().find(|x| x.id == kept).cloned().expect("shape");
    assert_eq!(sh.locks, vec!["noSelect".to_string(), "noTextEdit".to_string()]);
}

#[test]
fn comments_and_their_authors_stay_one_when_a_new_author_comments() {
    use deckcraft_model::Comment;
    let mut p = defaults::new_presentation(None);
    let first = p.slides[0].as_ref().clone();
    let mut second = first.clone();
    second.id = deckcraft_model::SlideId(p.alloc_id().expect("id"));
    p.slides.push(Arc::new(second));
    let c = |author: &str| Comment {
        author: author.into(),
        initials: author[..1].into(),
        text: format!("by {author}"),
        date: "2026-12-01T10:00:00Z".into(),
        ..Default::default()
    };
    Arc::make_mut(&mut p.slides[0]).comments.push(c("Bea"));
    Arc::make_mut(&mut p.slides[1]).comments.push(c("Cal"));
    let bytes = deckcraft_pptx::export(&p).expect("export");
    // the author ids as PowerPoint numbers them, not as DeckCraft would (legacy 5 and 7, other GUIDs)
    let bytes = {
        let mut src = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip");
        let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let mut guids: Vec<String> = vec![];
        for i in 0..src.len() {
            let mut f = src.by_index(i).expect("entry");
            let name = f.name().to_string();
            let mut d = String::new();
            if f.read_to_string(&mut d).is_err() {
                continue;
            }
            if name == "ppt/authors.xml" {
                guids = d.split("<p188:author id=\"").skip(1).filter_map(|t| t.split('"').next()).map(str::to_string).collect();
            }
            let _ = (name, d);
        }
        for i in 0..src.len() {
            let mut f = src.by_index(i).expect("entry");
            let name = f.name().to_string();
            let mut data = Vec::new();
            f.read_to_end(&mut data).expect("read");
            if name.starts_with("ppt/comments/") || name == "ppt/commentAuthors.xml" || name == "ppt/authors.xml" {
                let mut t = String::from_utf8(data).expect("utf8");
                for (k, g) in guids.iter().enumerate() {
                    t = t.replace(g.as_str(), &format!("{{AAAAAAAA-0000-0000-0000-00000000000{k}}}"));
                }
                for (from, to) in [("0", "5"), ("1", "7")] {
                    t = t.replace(&format!("<p:cmAuthor id=\"{from}\""), &format!("<p:cmAuthor id=\"{to}\""));
                    t = t.replace(&format!("<p:cm authorId=\"{from}\""), &format!("<p:cm authorId=\"{to}\""));
                }
                data = t.into_bytes();
            }
            out.start_file(name, SimpleFileOptions::default()).expect("start");
            out.write_all(&data).expect("write");
        }
        assert_eq!(guids.len(), 2, "two modern authors");
        out.finish().expect("finish").into_inner()
    };
    // a new author comments on slide 2: slide 1's comment parts, unchanged, may not keep ids the authors parts no longer have
    let mut q = deckcraft_pptx::import(&bytes).expect("import");
    Arc::make_mut(&mut q.slides[1]).comments.push(c("Ann"));
    let out = deckcraft_pptx::export(&q).expect("export");
    let names: Vec<String> = {
        let z = zip::ZipArchive::new(Cursor::new(out.clone())).expect("zip");
        z.file_names().map(str::to_string).collect()
    };
    // each comment's author id names its author: "by X" is X's
    let attr = |el: &str, a: &str| el.split(&format!("{a}=\"")).nth(1).and_then(|t| t.split('"').next()).unwrap_or("").to_string();
    let authors = |xml: &str, tag: &str| -> Vec<(String, String)> { xml.split(tag).skip(1).map(|el| (attr(el, "id"), attr(el, "name"))).collect() };
    // (point 138: a deck that did not come classic holds the modern form alone)
    assert!(!names.iter().any(|n| n == "ppt/commentAuthors.xml"), "{names:?}");
    let legacy = part(&out, "ppt/commentAuthors.xml").map(|b| authors(&String::from_utf8(b).expect("utf8"), "<p:cmAuthor ")).unwrap_or_default();
    let modern = part(&out, "ppt/authors.xml").map(|b| authors(&String::from_utf8(b).expect("utf8"), "<p188:author ")).unwrap_or_default();
    let mut checked = 0;
    for n in names.iter().filter(|n| n.starts_with("ppt/comments/") && !n.contains("/_rels/")) {
        let xml = text(&out, n);
        let (list, tag) = if n.contains("modern") { (&modern, "<p188:cm ") } else { (&legacy, "<p:cm ") };
        for cm in xml.split(tag).skip(1) {
            let id = attr(cm, "authorId");
            let who = cm.split("by ").nth(1).and_then(|t| t.split('<').next()).unwrap_or("").to_string();
            let named = list.iter().find(|(i, _)| *i == id).map(|(_, n)| n.clone());
            assert_eq!(named.as_deref(), Some(who.as_str()), "{n}: the comment by {who} names author {id} ({list:?})");
            checked += 1;
        }
    }
    assert!(checked >= 3, "every comment checked ({checked})");
}
