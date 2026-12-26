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

const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

fn issues(xml: &str) -> Vec<String> {
    let s = schema::schema();
    let ty = s.root_of("application/vnd.openxmlformats-officedocument.presentationml.slide+xml").unwrap();
    validate::part(s, &dom::parse(xml, &[]).unwrap(), ty).into_iter().map(|i| i.message).collect()
}

#[test]
fn markup_compatibility_follows_its_rules() {
    // prefixes named by mc:Ignorable and Requires must be declared
    let i = issues(&slide(&shape(2, &format!(r#"<a:rPr lang="en-US" xmlns:mc="{MC}" mc:Ignorable="zz"/>"#))));
    assert!(i.iter().any(|m| m.contains("mc:Ignorable names `zz`, a prefix no xmlns declares")), "{i:?}");
    let ac = |inner: &str| slide(&format!(r#"<mc:AlternateContent xmlns:mc="{MC}">{inner}</mc:AlternateContent>"#));
    let i = issues(&ac(&format!(r#"<mc:Choice Requires="zz">{}</mc:Choice>"#, shape(2, ""))));
    assert!(i.iter().any(|m| m.contains("Requires `zz`, a prefix no xmlns declares")), "{i:?}");
    // no Choice; a Fallback before a Choice; an attribute MC does not define
    let i = issues(&ac(&format!("<mc:Fallback>{}</mc:Fallback>", shape(2, ""))));
    assert!(i.iter().any(|m| m.contains("needs at least one mc:Choice")), "{i:?}");
    let a14 = r#"xmlns:a14="http://schemas.microsoft.com/office/drawing/2010/main""#;
    let i = issues(&ac(&format!(r#"<mc:Fallback>{}</mc:Fallback><mc:Choice {a14} Requires="a14">{}</mc:Choice>"#, shape(2, ""), shape(3, ""))));
    assert!(i.iter().any(|m| m.contains("an mc:Choice stands after the mc:Fallback")), "{i:?}");
    let i = issues(&slide(&shape(2, &format!(r#"<a:rPr lang="en-US" xmlns:mc="{MC}" mc:Foo="x"/>"#))));
    assert!(i.iter().any(|m| m.contains("`mc:Foo` is not a Markup Compatibility attribute")), "{i:?}");
    // a second understood Choice is checked too
    let p14 = r#"xmlns:p14="http://schemas.microsoft.com/office/powerpoint/2010/main""#;
    let i = issues(&ac(&format!(
        r#"<mc:Choice {a14} Requires="a14">{}</mc:Choice><mc:Choice {p14} Requires="p14"><a:t>x</a:t></mc:Choice><mc:Fallback>{}</mc:Fallback>"#,
        shape(2, ""),
        shape(3, "")
    )));
    assert!(i.iter().any(|m| m.contains("`a:t` is not allowed here")), "{i:?}");
    // an extension the data places elsewhere only is placed like any element: refused in a run's properties
    let i = issues(&slide(&shape(2, &format!(r#"<a:rPr lang="en-US" xmlns:mc="{MC}" {p14} mc:Ignorable="p14"><p14:creationId val="1"/></a:rPr>"#))));
    assert!(i.iter().any(|m| m.contains("`p14:creationId` is not allowed here")), "{i:?}");
}

#[test]
fn an_extension_the_data_gives_no_place_is_not_refused() {
    let s = schema::schema();
    let ty = s.root_of("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml").unwrap();
    // Excel writes xr:revisionPtr in every workbook; the SDK's data knows the element but places it nowhere
    let wb = format!(
        r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="{R}" xmlns:mc="{MC}" xmlns:xr="http://schemas.microsoft.com/office/spreadsheetml/2014/revision" xmlns:xr6="http://schemas.microsoft.com/office/spreadsheetml/2016/revision6" xmlns:xr10="http://schemas.microsoft.com/office/spreadsheetml/2016/revision10" mc:Ignorable="xr xr6 xr10"><workbookPr/><xr:revisionPtr revIDLastSave="0" documentId="8_{{00000000-0000-0000-0000-000000000000}}" xr6:coauthVersionLast="47" xr6:coauthVersionMax="47" xr10:uidLastSave="{{00000000-0000-0000-0000-000000000000}}"/><sheets><sheet name="A" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let i = validate::part(s, &dom::parse(&wb, &[]).unwrap(), ty);
    assert!(i.is_empty(), "{i:?}");
}

#[test]
fn formulas_in_their_stored_spelling_and_every_formula_element_are_scanned() {
    use scan::*;
    let p = Package::default();
    let scan_of = |xml: &str| part(&p, "xl/worksheets/sheet1.xml", &dom::parse(xml, &[]).unwrap(), &|_| String::new());
    let x = |f: &str| format!(r#"<f xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">{f}</f>"#);
    for f in ["_xlfn.WEBSERVICE(\"https://e.com\")", "_xlfn.IMAGE(\"https://e.com/a.png\")", "_xlfn.STOCKHISTORY(\"MSFT\",A1)"] {
        assert!(!scan_of(&x(f)).is_empty(), "{f}");
    }
    let xm = r#"<xm:f xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main">AND(LEN(_xlfn.WEBSERVICE("https://e.com/x"))>0)</xm:f>"#;
    assert!(!scan_of(xm).is_empty(), "x14 conditional format");
    let col = r#"<calculatedColumnFormula xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">WEBSERVICE("https://e.com")</calculatedColumnFormula>"#;
    assert!(!scan_of(col).is_empty(), "a table's column formula");
    let cfvo = r#"<cfvo xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" type="formula" val="WEBSERVICE(&quot;https://e.com&quot;)"/>"#;
    assert!(!scan_of(cfvo).is_empty(), "a conditional format's value");
}

#[test]
fn a_complex_field_is_read_whole_across_its_runs() {
    use scan::*;
    let p = Package::default();
    let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let doc = |runs: &str| format!(r#"<w:document xmlns:w="{w}"><w:body><w:p>{runs}</w:p></w:body></w:document>"#);
    let fc = |t: &str| format!(r#"<w:r><w:fldChar w:fldCharType="{t}"/></w:r>"#);
    let it = |t: &str| format!(r#"<w:r><w:instrText xml:space="preserve">{t}</w:instrText></w:r>"#);
    let scan_of = |xml: &str| part(&p, "word/document.xml", &dom::parse(xml, &[]).unwrap(), &|_| String::new());
    // a field type split across runs
    let split = doc(&format!("{}{}{}{}{}", fc("begin"), it(" INCLUDEPIC"), it("TURE \"http://x/a.png\" "), fc("separate"), fc("end")));
    assert!(scan_of(&split).iter().any(|r| r.what.contains("INCLUDEPICTURE")), "split type");
    // DDEAUTO spelled by a nested QUOTE at the field's start
    let nested = doc(&format!(
        "{}{}{}{}{}{}{}{}",
        fc("begin"),
        fc("begin"),
        it(" QUOTE 68 68 69 65 85 84 79 "),
        fc("separate"),
        fc("end"),
        it(r#" c:\\windows\\system32\\cmd.exe "/k calc" "#),
        fc("separate"),
        fc("end")
    ));
    assert!(scan_of(&nested).iter().any(|r| r.what.contains("nested at its start")), "nested type");
    // an ordinary field with a nested field later in its code is not refused
    let ok = doc(&format!("{}{}{}{}{}{}{}{}", fc("begin"), it(" IF "), fc("begin"), it(" PAGE "), fc("separate"), fc("end"), it(" = 1 \"a\" \"b\" "), fc("end")));
    assert!(scan_of(&ok).is_empty());
}

fn sheet_pkg(sheet: &str) -> Package {
    let mut p = Package::default();
    p.set_text(
        "[Content_Types].xml",
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#,
    );
    p.set_text("xl/worksheets/sheet1.xml", sheet);
    p
}

fn ws(body: &str) -> String {
    format!(r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{body}</sheetData>PROT</worksheet>"#)
}

#[test]
fn a_protection_in_force_stays_as_it_is() {
    let prot = r#"<sheetProtection algorithmName="SHA-512" hashValue="aGFzaA==" saltValue="c2FsdA==" spinCount="100000" sheet="1"/>"#;
    let p = sheet_pkg(&ws(r#"<row r="1"><c r="A1"><v>1</v></c></row>"#).replace("PROT", prot));
    let rev = read(&p, "xl/worksheets/sheet1.xml", None).unwrap().revision;
    let w = |xml: String| apply(&p, &[Write { part: "xl/worksheets/sheet1.xml".into(), path: None, revision: Some(rev.clone()), xml }], &opts());
    let e = w(ws(r#"<row r="1"><c r="A1"><v>1</v></c></row>"#).replace("PROT", "")).unwrap_err();
    assert!(e.iter().any(|m| m.contains("`sheetProtection`, a protection in force, removed or changed") && m.contains("without its password")), "{e:?}");
    // the same protection kept: the rest of the write goes through
    assert!(w(ws(r#"<row r="1"><c r="A1"><v>2</v></c></row>"#).replace("PROT", prot)).is_ok());
    // an unprotected sheet may be protected by a write
    let q = sheet_pkg(&ws("").replace("PROT", ""));
    let rq = read(&q, "xl/worksheets/sheet1.xml", None).unwrap().revision;
    assert!(apply(&q, &[Write { part: "xl/worksheets/sheet1.xml".into(), path: None, revision: Some(rq), xml: ws("").replace("PROT", prot) }], &opts()).is_ok());
}

#[test]
fn what_a_part_already_holds_is_not_the_writes_to_answer_for() {
    // a slide with an OLE object already in it: writing another shape is not refused for the object
    let ole = r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="9" name="Object 9"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="0" y="0"/><a:ext cx="1" cy="1"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/presentationml/2006/ole"><p:oleObj name="x" progId="Package" r:id=""><p:embed/></p:oleObj></a:graphicData></a:graphic></p:graphicFrame>"#;
    let p = pkg(&slide(&format!("{}{ole}", shape(2, r#"<a:rPr lang="en-US"/>"#))), "");
    let glow = r#"<a:rPr lang="en-US"><a:effectLst><a:glow rad="101600"><a:srgbClr val="FFC000"/></a:glow></a:effectLst></a:rPr>"#;
    assert!(rpr_write(&p, RPR, glow).is_ok());
    // but a second copy of it is the write's
    let r = read(&p, "ppt/slides/slide1.xml", None).unwrap();
    let two = r.xml.replace("</p:spTree>", &format!("{}</p:spTree>", ole.replace("id=\"9\"", "id=\"10\"")));
    let e = apply(&p, &[Write { part: "ppt/slides/slide1.xml".into(), path: None, revision: Some(r.revision), xml: two }], &opts()).unwrap_err();
    assert!(e.iter().any(|m| m.contains("p:oleObj")), "{e:?}");
}

#[test]
fn several_targets_in_one_part_land_where_they_were_written() {
    let p = pkg(&slide(&format!("{}{}", shape(2, r#"<a:rPr lang="en-US"/>"#), shape(3, r#"<a:rPr lang="en-US"/>"#))), "");
    let rev = read(&p, "ppt/slides/slide1.xml", None).unwrap().revision;
    let second = "/p:sld/p:cSld/p:spTree/p:sp[2]/p:txBody/a:p/a:r/a:rPr";
    let long = r#"<a:rPr lang="en-US"><a:effectLst><a:glow rad="101600"><a:srgbClr val="FFC000"/></a:glow></a:effectLst></a:rPr>"#;
    let done = apply(
        &p,
        &[
            Write { part: "ppt/slides/slide1.xml".into(), path: Some(RPR.into()), revision: Some(rev.clone()), xml: long.into() },
            Write { part: "ppt/slides/slide1.xml".into(), path: Some(second.into()), revision: Some(rev), xml: r#"<a:rPr lang="fr-FR"/>"#.into() },
        ],
        &opts(),
    )
    .unwrap();
    let paths: Vec<String> = done.landed.iter().filter_map(|l| if let Landed::Element { path, .. } = l { Some(path.clone()) } else { None }).collect();
    assert!(paths.contains(&RPR.to_string()) && paths.contains(&second.to_string()), "{paths:?}");
    assert!(kept(&done, &done.package).is_ok());
}

#[test]
fn an_xml_declaration_heads_a_whole_part_only() {
    let p = pkg(&slide(&shape(2, r#"<a:rPr lang="en-US"/>"#)), "");
    let e = rpr_write(&p, RPR, r#"<?xml version="1.0"?><a:rPr lang="en-US"/>"#).unwrap_err();
    assert!(e[0].contains("heads a whole part only"), "{e:?}");
    let e = rpr_write(&p, RPR, r#"<a:rPr lang="en-US"><?pi x?></a:rPr>"#).unwrap_err();
    assert!(e[0].contains("processing instruction"), "{e:?}");
}

#[test]
fn a_relationship_turned_outside_is_refused_where_a_picture_names_it() {
    let rels = r#"<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.png"/>"#;
    let pic = r#"<a:rPr lang="en-US"><a:blipFill><a:blip r:embed="rId3"/><a:stretch><a:fillRect/></a:stretch></a:blipFill></a:rPr>"#;
    let p = pkg(&slide(&shape(2, pic)), rels);
    let rr = read(&p, "ppt/slides/_rels/slide1.xml.rels", None).unwrap();
    let e = apply(
        &p,
        &[Write {
            part: "ppt/slides/_rels/slide1.xml.rels".into(),
            path: None,
            revision: Some(rr.revision),
            xml: r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/a.png" TargetMode="External"/></Relationships>"#.into(),
        }],
        &opts(),
    )
    .unwrap_err();
    assert!(e.iter().any(|m| m.contains("a:blip") && m.contains("points outside the file")), "{e:?}");
}

#[test]
fn what_every_save_derives_is_no_change() {
    // a picture's part and relationship gone with the shape that showed it, and its content type
    let rels = r#"<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.png"/>"#;
    let a = pkg(&slide(&shape(2, r#"<a:rPr lang="en-US"/>"#)), rels);
    let mut b = pkg(&slide(""), "");
    b.data.remove("ppt/media/image1.png");
    b.names.retain(|n| n != "ppt/media/image1.png");
    assert_eq!(differing(&a, &b, &["ppt/slides/slide1.xml".to_string()]), Vec::<String>::new());
    // but a relationship the written part still names, dropped, is a difference
    let mut c = pkg(&slide(&shape(2, r#"<a:rPr lang="en-US"><a:blipFill><a:blip r:embed="rId3"/></a:blipFill></a:rPr>"#)), "");
    c.data.remove("ppt/media/image1.png");
    c.names.retain(|n| n != "ppt/media/image1.png");
    let a2 = pkg(&slide(&shape(2, r#"<a:rPr lang="en-US"><a:blipFill><a:blip r:embed="rId3"/></a:blipFill></a:rPr>"#)), rels);
    let d = differing(&a2, &c, &["ppt/slides/slide1.xml".to_string()]);
    assert!(d.contains(&"ppt/slides/_rels/slide1.xml.rels".to_string()), "{d:?}");
    // shared strings numbered afresh, a used range recomputed: the cells show the same
    let book = |sst: &str, cells: &str, dim: &str| {
        let mut p = Package::default();
        p.set_text(
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/></Types>"#,
        );
        p.set_text("xl/sharedStrings.xml", &format!(r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">{sst}</sst>"#));
        p.set_text(
            "xl/worksheets/sheet2.xml",
            &format!(r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><dimension ref="{dim}"/><sheetData><row r="1">{cells}</row></sheetData></worksheet>"#),
        );
        p
    };
    let x = book("<si><t>a</t></si><si><t>b</t></si>", r#"<c r="A1" t="s"><v>1</v></c>"#, "A1");
    let y = book("<si><t>b</t></si>", r#"<c r="A1" t="s"><v>0</v></c>"#, "A1:B2");
    assert_eq!(differing(&x, &y, &[]), Vec::<String>::new());
    let z = book("<si><t>c</t></si>", r#"<c r="A1" t="s"><v>0</v></c>"#, "A1");
    assert_eq!(differing(&x, &z, &[]), vec!["xl/worksheets/sheet2.xml".to_string()]);
}

#[test]
fn what_iso_transitional_allows_and_the_sdk_data_left_out_passes() {
    let s = schema::schema();
    let x = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    // Excel reads a font's children in any order (ISO: a repeated choice); the SDK's data fixed one
    let styles = format!(r#"<styleSheet xmlns="{x}"><fonts count="1"><font><name val="Calibri"/><sz val="11"/><b/></font></fonts></styleSheet>"#);
    let ty = s.root_of("application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml").unwrap();
    let i = validate::part(s, &dom::parse(&styles, &[]).unwrap(), ty);
    assert!(i.is_empty(), "{i:?}");
    // Word 2007 and 2010 write w:doNotEmbedSmartTags after w:shapeDefaults
    let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let settings = format!(r#"<w:settings xmlns:w="{w}"><w:zoom w:percent="100"/><w:doNotEmbedSmartTags/><w:decimalSymbol w:val="."/><w:listSeparator w:val=","/></w:settings>"#);
    let ty = s.root_of("application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml").unwrap();
    let i = validate::part(s, &dom::parse(&settings, &[]).unwrap(), ty);
    assert!(i.is_empty(), "{i:?}");
}
