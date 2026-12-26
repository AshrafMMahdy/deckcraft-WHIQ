use crate::*;

const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn slide(shapes: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><p:sld xmlns:a="{A}" xmlns:r="{R}" xmlns:p="{P}"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{shapes}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"#
    )
}

fn shape(id: u32, rpr: &str) -> String {
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="Box {id}"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="100" cy="100"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r>{rpr}<a:t>Hi</a:t></a:r></a:p></p:txBody></p:sp>"#
    )
}

fn pkg(slide_xml: &str, rels: &str) -> Package {
    let mut p = Package::default();
    p.set_text(
        "[Content_Types].xml",
        r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/ppt/slides/slide1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/></Types>"#,
    );
    p.set_text("ppt/slides/slide1.xml", slide_xml);
    p.set_text(
        "ppt/slides/_rels/slide1.xml.rels",
        &format!(r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}</Relationships>"#),
    );
    p.set_text("ppt/media/image1.png", "png");
    p
}

fn opts() -> Options<'static> {
    Options { max_depth: 256, instead: &|k| (k == Kind::LinkedMedia).then(|| "insert the picture with insert.picture".to_string()) }
}

fn rpr_write(p: &Package, path: &str, xml: &str) -> Result<Applied, Vec<String>> {
    let r = read(p, "ppt/slides/slide1.xml", Some(path)).unwrap();
    apply(p, &[Write { part: "ppt/slides/slide1.xml".into(), path: Some(path.into()), revision: Some(r.revision), xml: xml.into() }], &opts())
}

const RPR: &str = "/p:sld/p:cSld/p:spTree/p:sp/p:txBody/a:p/a:r/a:rPr";

#[test]
fn the_schema_tables_load_and_every_pattern_compiles() {
    let s = schema::schema();
    assert!(s.types.len() > 4000 && s.parts.len() > 90, "{} types, {} parts", s.types.len(), s.parts.len());
    assert!(s.source.contains("Open-XML-SDK"));
    for r in &s.rules {
        let mut stack = vec![r.clone()];
        while let Some(v) = stack.pop() {
            if let Some(p) = v.get("pat").and_then(|p| p.as_str()) {
                assert!(regex::Regex::new(&format!("^(?:{p})$")).is_ok(), "{p}");
            }
            for g in v.get("g").and_then(|g| g.as_array()).into_iter().flatten() {
                stack.extend(g.as_array().into_iter().flatten().cloned());
            }
            if let Some(o) = v.get("of") {
                stack.push(o.clone());
            }
        }
    }
}

#[test]
fn a_valid_slide_passes_and_its_faults_are_named() {
    let s = schema::schema();
    let ty = s.root_of("application/vnd.openxmlformats-officedocument.presentationml.slide+xml").unwrap();
    let ok = dom::parse(&slide(&shape(2, r#"<a:rPr lang="en-US" sz="1800" b="1"/>"#)), &[]).unwrap();
    assert_eq!(validate::part(s, &ok, ty), vec![]);
    // order: a:effectLst before a:solidFill is wrong (fill comes first)
    let bad = dom::parse(
        &slide(&shape(2, r#"<a:rPr lang="en-US"><a:effectLst/><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></a:rPr>"#)),
        &[],
    )
    .unwrap();
    let i = validate::part(s, &bad, ty);
    assert_eq!(i.len(), 1, "{i:?}");
    assert!(i[0].path.ends_with("a:rPr/a:solidFill") && i[0].message.contains("is not allowed here (after `a:effectLst`)"), "{i:?}");
    // a value out of its range, an attribute the element does not take, a required one missing
    let bad = dom::parse(&slide(&shape(2, r#"<a:rPr sz="99" foo="1"/>"#)), &[]).unwrap();
    let i: Vec<String> = validate::part(s, &bad, ty).into_iter().map(|i| i.message).collect();
    assert!(i.iter().any(|m| m.contains("`sz` is \"99\": it must be") && m.contains("100")), "{i:?}");
    assert!(i.iter().any(|m| m.contains("has no attribute `foo`")), "{i:?}");
    let bad = dom::parse(&slide(r#"<p:sp><p:nvSpPr><p:cNvPr name="x"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/></p:sp>"#), &[]).unwrap();
    let i: Vec<String> = validate::part(s, &bad, ty).into_iter().map(|i| i.message).collect();
    assert!(i.iter().any(|m| m.contains("needs the attribute `id`")), "{i:?}");
}

#[test]
fn markup_compatibility_is_read_as_office_reads_it() {
    let s = schema::schema();
    let ty = s.root_of("application/vnd.openxmlformats-officedocument.presentationml.slide+xml").unwrap();
    // an unknown namespace marked ignorable is skipped; not marked, it is named
    let ign = slide(&shape(2, r#"<a:rPr lang="en-US" xmlns:zz="urn:zz" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" mc:Ignorable="zz" zz:x="1"/>"#));
    assert_eq!(validate::part(s, &dom::parse(&ign, &[]).unwrap(), ty), vec![]);
    let not = slide(&shape(2, r#"<a:rPr lang="en-US" xmlns:zz="urn:zz" zz:x="1"/>"#));
    let i = validate::part(s, &dom::parse(&not, &[]).unwrap(), ty);
    assert!(i.iter().any(|i| i.message.contains("not marked ignorable")), "{i:?}");
    // an extension list takes any namespace
    let ext = slide(&shape(2, r#"<a:rPr lang="en-US"><a:extLst><a:ext uri="{X}"><zz:y xmlns:zz="urn:zz"/></a:ext></a:extLst></a:rPr>"#));
    assert_eq!(validate::part(s, &dom::parse(&ext, &[]).unwrap(), ty), vec![]);
    // mc:AlternateContent: the understood choice is checked, and its fallback in its place
    let ac = |fallback: &str| {
        slide(&format!(
            r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice xmlns:a14="http://schemas.microsoft.com/office/drawing/2010/main" Requires="a14">{}</mc:Choice><mc:Fallback>{fallback}</mc:Fallback></mc:AlternateContent>"#,
            shape(2, "")
        ))
    };
    assert_eq!(validate::part(s, &dom::parse(&ac(&shape(3, "")), &[]).unwrap(), ty), vec![]);
    let i = validate::part(s, &dom::parse(&ac("<a:t>x</a:t>"), &[]).unwrap(), ty);
    assert!(i.iter().any(|i| i.path.contains("mc:Fallback") && i.message.contains("`a:t` is not allowed here")), "{i:?}");
}

#[test]
fn a_write_replaces_one_element_and_refuses_in_words() {
    let p = pkg(&slide(&shape(2, r#"<a:rPr lang="en-US"/>"#)), "");
    let r = read(&p, "ppt/slides/slide1.xml", Some(RPR)).unwrap();
    assert_eq!(r.xml, r#"<a:rPr lang="en-US"/>"#);
    assert_eq!(r.path.as_deref(), Some(RPR));
    // a glow: well-formed, valid, kept
    let glow = r#"<a:rPr lang="en-US"><a:effectLst><a:glow rad="101600"><a:srgbClr val="FFC000"/></a:glow></a:effectLst></a:rPr>"#;
    let done = rpr_write(&p, RPR, glow).unwrap();
    assert!(done.package.text("ppt/slides/slide1.xml").unwrap().contains("<a:glow rad=\"101600\">"));
    assert!(kept(&done, &done.package).is_ok());
    // what the engine would drop on its next save is named
    let saved = pkg(&slide(&shape(2, r#"<a:rPr lang="en-US"/>"#)), "");
    let e = kept(&done, &saved).unwrap_err();
    assert!(e[0].contains("a:effectLst: the engine drops this element"), "{e:?}");
    // not well-formed, out of order, a stale revision: refused, nothing applied
    let e = rpr_write(&p, RPR, "<a:rPr lang=\"en-US\">").unwrap_err();
    assert!(e[0].contains("never closed"), "{e:?}");
    let e = rpr_write(&p, RPR, r#"<a:rPr><a:effectLst/><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></a:rPr>"#).unwrap_err();
    assert!(e[0].contains("`a:solidFill` is not allowed here"), "{e:?}");
    let e = apply(&p, &[Write { part: "ppt/slides/slide1.xml".into(), path: Some(RPR.into()), revision: Some("0".into()), xml: glow.into() }], &opts())
        .unwrap_err();
    assert!(e[0].contains("has changed since it was read"), "{e:?}");
    let e = apply(&p, &[Write { part: "ppt/slides/slide1.xml".into(), path: Some("/p:sld/p:cSld/p:spTree/p:sp[4]".into()), revision: Some(r.revision.clone()), xml: "".into() }], &opts())
        .unwrap_err();
    assert!(e[0].contains("no element at /p:sld/p:cSld/p:spTree/p:sp[4]"), "{e:?}");
}

#[test]
fn what_loads_or_runs_by_itself_is_refused_and_a_hyperlink_is_not() {
    let rels = r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="http://example.com/a.png" TargetMode="External"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com" TargetMode="External"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.png"/>"#;
    let p = pkg(&slide(&shape(2, r#"<a:rPr lang="en-US"/>"#)), rels);
    let link = r#"<a:rPr lang="en-US"><a:hlinkClick r:id="rId2"/></a:rPr>"#;
    assert!(rpr_write(&p, RPR, link).is_ok(), "a click hyperlink is allowed");
    let run = r#"<a:rPr lang="en-US"><a:hlinkClick r:id="" action="ppaction://program"/></a:rPr>"#;
    let e = rpr_write(&p, RPR, run).unwrap_err();
    assert!(e.iter().any(|m| m.contains("runs a macro, a program") && m.contains("refused in an XML write: it runs code")), "{e:?}");
    let pic = |rid: &str| {
        format!(
            r#"<a:rPr lang="en-US"><a:blipFill><a:blip r:{rid}/><a:stretch><a:fillRect/></a:stretch></a:blipFill></a:rPr>"#
        )
    };
    let e = rpr_write(&p, RPR, &pic("link=\"rId1\"")).unwrap_err();
    assert!(e.iter().any(|m| m.contains("points outside the file") && m.contains("insert the picture with insert.picture")), "{e:?}");
    assert!(rpr_write(&p, RPR, &pic("embed=\"rId3\"")).is_ok(), "an embedded picture of the file");
    let e = rpr_write(&p, RPR, &pic("embed=\"rId9\"")).unwrap_err();
    assert!(e.iter().any(|m| m.contains("r:embed=\"rId9\" names no relationship of this part (it has rId1, rId2, rId3)")), "{e:?}");
    // a relationships part: an outside image refused, a hyperlink allowed, a target that is not a part named
    let rr = read(&p, "ppt/slides/_rels/slide1.xml.rels", None).unwrap();
    let w = |x: &str| {
        apply(
            &p,
            &[Write {
                part: "ppt/slides/_rels/slide1.xml.rels".into(),
                path: None,
                revision: Some(rr.revision.clone()),
                xml: format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{x}</Relationships>"#),
            }],
            &opts(),
        )
    };
    let e = w(r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/oleObject" Target="../embeddings/x.bin"/>"#).unwrap_err();
    assert!(e.iter().any(|m| m.contains("oleobject") && m.contains("embedded or linked object")), "{e:?}");
    let e = w(r#"<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/none.png"/>"#).unwrap_err();
    assert!(e.iter().any(|m| m.contains("points at ppt/media/none.png, which is not a part of the file")), "{e:?}");
}

#[test]
fn formulas_and_fields_that_fetch_are_refused() {
    use scan::*;
    let x = |f: &str| format!(r#"<f xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">{f}</f>"#);
    let p = Package::default();
    let scan_of = |xml: &str| part(&p, "xl/worksheets/sheet1.xml", &dom::parse(xml, &[]).unwrap(), &|_| String::new());
    assert!(scan_of(&x("SUM(A1:A3)")).is_empty());
    assert!(scan_of(&x("\"WEBSERVICE(\"&amp;A1")).is_empty(), "inside a string it is text");
    assert!(!scan_of(&x("WEBSERVICE(\"http://x\")")).is_empty());
    assert!(!scan_of(&x("cmd|'/c calc'!A0")).is_empty(), "DDE");
    assert!(!scan_of(&x("[1]Sheet1!A1")).is_empty(), "another workbook");
    let w = r#"<w:fldSimple xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" w:instr=" INCLUDEPICTURE &quot;http://x/a.png&quot; "/>"#;
    assert!(scan_of(w).iter().any(|r| r.kind == Kind::ExternalData));
}

#[test]
fn a_change_the_engine_makes_elsewhere_in_the_written_part_is_named() {
    let p = pkg(&slide(&format!("{}{}", shape(2, r#"<a:rPr lang="en-US"/>"#), shape(3, r#"<a:rPr lang="en-US"/>"#))), "");
    let glow = r#"<a:rPr lang="en-US"><a:effectLst><a:glow rad="101600"><a:srgbClr val="FFC000"/></a:glow></a:effectLst></a:rPr>"#;
    let done = rpr_write(&p, RPR, glow).unwrap();
    // the engine keeps the glow and adds what it always writes: fine
    let mut saved = done.package.clone();
    let t = saved.text("ppt/slides/slide1.xml").unwrap().replacen(r#"<a:glow rad="101600">"#, r#"<a:glow rad="101600">"#, 1).replacen(r#"<a:rPr lang="en-US"><a:effectLst>"#, r#"<a:rPr lang="en-US" dirty="0"><a:effectLst>"#, 1);
    saved.set_text("ppt/slides/slide1.xml", &t);
    assert!(kept(&done, &saved).is_ok());
    // but it changes the other shape's run: named, though the write did not touch it
    let t = saved.text("ppt/slides/slide1.xml").unwrap().replace(r#"<a:rPr lang="en-US"/>"#, r#"<a:rPr lang="fr-FR"/>"#);
    saved.set_text("ppt/slides/slide1.xml", &t);
    let e = kept(&done, &saved).unwrap_err();
    assert!(e[0].contains("p:sp[2]") && e[0].contains("the engine changes this element too"), "{e:?}");
}
