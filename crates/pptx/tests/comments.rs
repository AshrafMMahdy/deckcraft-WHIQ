//! Comment threads through PPTX: the modern part keeps replies and resolved state, the legacy
//! part stays readable, and a package with both imports every thread once.

use std::io::Read;
use std::sync::Arc;

use deckcraft_model::{Comment, Presentation, defaults};

fn deck() -> Presentation {
    let mut p = defaults::new_presentation(None);
    let s = Arc::make_mut(&mut p.slides[0]);
    s.comments = vec![
        Comment {
            author: "Ada".into(),
            initials: "AL".into(),
            text: "Top thread\nsecond line".into(),
            date: "2025-03-04T05:06:07Z".into(),
            x: 90.0,
            y: 45.0,
            resolved: true,
            replies: vec![
                Comment { author: "Bob".into(), text: "A <reply> & more".into(), date: "2025-03-04T06:00:00Z".into(), ..Default::default() },
                Comment {
                    author: "Ada".into(),
                    text: "Another reply".into(),
                    date: "2025-03-04T06:30:00Z".into(),
                    resolved: true,
                    ..Default::default()
                },
            ],
            shape: None,
        },
        Comment {
            author: "Bob".into(),
            initials: "BC".into(),
            text: "Open thread".into(),
            date: "2025-03-05T01:02:03Z".into(),
            x: 120.0,
            y: 60.0,
            resolved: false,
            replies: vec![],
            shape: None,
        },
    ];
    p
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("zip");
    let mut out = String::new();
    z.by_name(name).expect("part").read_to_string(&mut out).expect("utf8");
    out
}

#[test]
fn threads_and_resolved_round_trip() {
    let p = deck();
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let q = deckcraft_pptx::import(&bytes).expect("import");
    let (a, b) = (&p.slides[0].comments, &q.slides[0].comments);
    assert_eq!(b.len(), a.len(), "comments duplicated: {b:?}");
    assert_eq!(b[0].author, "Ada");
    assert_eq!(b[0].initials, "AL");
    assert_eq!(b[0].text, "Top thread\nsecond line");
    assert_eq!(b[0].date, "2025-03-04T05:06:07Z");
    assert!(b[0].resolved);
    assert_eq!((b[0].x, b[0].y), (90.0, 45.0));
    assert_eq!(b[0].replies.len(), 2);
    assert_eq!(b[0].replies[0].author, "Bob");
    assert_eq!(b[0].replies[0].text, "A <reply> & more");
    assert_eq!(b[0].replies[0].date, "2025-03-04T06:00:00Z");
    assert_eq!(b[0].replies[1].text, "Another reply");
    assert!(!b[0].replies[0].resolved);
    assert!(b[0].replies[1].resolved);
    assert_eq!(b[1].author, "Bob");
    assert!(!b[1].resolved);
    assert_eq!(b[1].text, "Open thread");
}

#[test]
fn a_deck_carries_one_form_of_comments_and_the_slide_anchor() {
    // WHIQ (point 138): one form of comments a file, as PowerPoint keeps it — a deck that did not come classic is saved with the
    // modern part alone (with both, PowerPoint showed every comment twice)
    let bytes = deckcraft_pptx::export(&deck()).expect("export");
    let modern = part(&bytes, "ppt/comments/modernComment1.xml");
    assert!(modern.contains("p188:cmLst"), "{modern}");
    // The thread and the second reply are resolved; the first reply is not.
    assert_eq!(modern.matches(r#"status="resolved""#).count(), 2, "{modern}");
    assert!(modern.contains("p188:replyLst") && modern.contains("A &lt;reply&gt; &amp; more"), "{modern}");
    assert!(modern.contains(r#"<a:t>second line</a:t>"#), "{modern}");
    let names = entries(&bytes);
    assert!(!names.iter().any(|n| n.starts_with("ppt/comments/comment")), "no classic part beside the modern one: {names:?}");
    assert!(!names.iter().any(|n| n == "ppt/commentAuthors.xml"), "{names:?}");
    let authors = part(&bytes, "ppt/authors.xml");
    assert!(authors.contains("p188:authorLst") && authors.contains("Ada"), "{authors}");
    let rels = part(&bytes, "ppt/slides/_rels/slide1.xml.rels");
    assert!(rels.contains("2018/10/relationships/comments"), "{rels}");
    assert!(!rels.contains("2006/relationships/comments\""), "{rels}");
    // The slide's commentRel anchor names the relationship that points at THIS modern part —
    // the wiring PowerPoint needs and DeckCraft's own reader does not check.
    let slide = part(&bytes, "ppt/slides/slide1.xml");
    assert!(slide.contains("commentRel") && slide.contains("{6950BFC3-D8DA-4A85-94F7-54DA5524770B}"), "{slide}");
    let anchor_at = slide.find("commentRel").expect("anchor");
    let rid = slide[anchor_at..].split(r#"r:id=""#).nth(1).and_then(|s| s.split('"').next()).expect("anchor r:id");
    let rel = rels.split("<Relationship ").find(|r| r.contains(&format!(r#"Id="{rid}""#))).expect("anchor rel");
    assert!(rel.contains("2018/10/relationships/comments") && rel.contains("../comments/modernComment1.xml"), "{rel}");
    let ct = part(&bytes, "[Content_Types].xml");
    assert!(ct.contains("application/vnd.ms-powerpoint.comments+xml") && ct.contains("application/vnd.ms-powerpoint.authors+xml"), "{ct}");
}

fn entries(bytes: &[u8]) -> Vec<String> {
    let z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("zip");
    z.file_names().map(str::to_string).collect()
}

/// A classic-comments package as PowerPoint 2013-2019 writes it: the deck of [`deck`] with no comments, plus a legacy part whose
/// replies name their parent (p15:threadingInfo) and the legacy authors part.
fn classic_package() -> Vec<u8> {
    let mut plain = deck();
    Arc::make_mut(&mut plain.slides[0]).comments.clear();
    let bytes = deckcraft_pptx::export(&plain).expect("export");
    let thread = |pa: u32, pi: u32| {
        format!(
            r#"<p:extLst><p:ext uri="{{C676402C-5697-4E1C-873F-D02D1690AC5C}}"><p15:threadingInfo xmlns:p15="http://schemas.microsoft.com/office/powerpoint/2012/main" timeZoneBias="0"><p15:parentCm authorId="{pa}" idx="{pi}"/></p15:threadingInfo></p:ext></p:extLst>"#
        )
    };
    let comments = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:cmLst xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cm authorId="0" dt="2025-03-04T05:06:07.000" idx="1"><p:pos x="720" y="360"/><p:text>Top thread</p:text></p:cm><p:cm authorId="1" dt="2025-03-04T06:00:00.000" idx="1"><p:pos x="720" y="360"/><p:text>A reply</p:text>{}</p:cm><p:cm authorId="0" dt="2025-03-04T06:30:00.000" idx="2"><p:pos x="720" y="360"/><p:text>Another reply</p:text>{}</p:cm><p:cm authorId="1" dt="2025-03-05T01:02:03.000" idx="2"><p:pos x="960" y="480"/><p:text>Open thread</p:text></p:cm></p:cmLst>"#,
        thread(0, 1),
        thread(0, 1)
    );
    let authors = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:cmAuthorLst xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cmAuthor id="0" name="Ada" initials="AL" lastIdx="2" clrIdx="0"/><p:cmAuthor id="1" name="Bob" initials="BC" lastIdx="2" clrIdx="1"/></p:cmAuthorLst>"#;
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).expect("zip");
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default();
    for i in 0..z.len() {
        let mut f = z.by_index(i).expect("entry");
        let name = f.name().to_string();
        let mut text = String::new();
        let mut raw = Vec::new();
        if name.ends_with(".xml") || name.ends_with(".rels") {
            f.read_to_string(&mut text).expect("utf8");
        } else {
            f.read_to_end(&mut raw).expect("bytes");
        }
        out.start_file(&name, opts).expect("start");
        let rel = |t: &str, target: &str| {
            format!(
                r#"<Relationship Id="rIdCm9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{t}" Target="{target}"/></Relationships>"#
            )
        };
        let text = match name.as_str() {
            "ppt/slides/_rels/slide1.xml.rels" => text.replace("</Relationships>", &rel("comments", "../comments/comment1.xml")),
            "ppt/_rels/presentation.xml.rels" => text.replace("</Relationships>", &rel("commentAuthors", "commentAuthors.xml")),
            "[Content_Types].xml" => text.replace(
                "</Types>",
                r#"<Override PartName="/ppt/comments/comment1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.comments+xml"/><Override PartName="/ppt/commentAuthors.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.commentAuthors+xml"/></Types>"#,
            ),
            _ => text,
        };
        if raw.is_empty() {
            std::io::Write::write_all(&mut out, text.as_bytes()).expect("write");
        } else {
            std::io::Write::write_all(&mut out, &raw).expect("write");
        }
    }
    out.start_file("ppt/comments/comment1.xml", opts).expect("start");
    std::io::Write::write_all(&mut out, comments.as_bytes()).expect("write");
    out.start_file("ppt/commentAuthors.xml", opts).expect("start");
    std::io::Write::write_all(&mut out, authors.as_bytes()).expect("write");
    out.finish().expect("finish").into_inner()
}

/// WHIQ (point 138): a deck whose comments are classic, changed and saved, keeps them classic — one part, no modern one beside it
/// (with both, PowerPoint counted every comment twice) — and its threads: replies name their parent as PowerPoint 2013+ writes them.
#[test]
fn a_classic_deck_is_saved_classic_with_its_threads() {
    let q = deckcraft_pptx::import(&classic_package()).expect("import");
    assert!(q.classic_comments());
    let b = &q.slides[0].comments;
    assert_eq!(b.len(), 2, "two threads: {b:?}");
    assert_eq!(b[0].replies.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["A reply", "Another reply"]);
    assert_eq!((b[0].author.as_str(), b[0].replies[0].author.as_str()), ("Ada", "Bob"));
    assert_eq!((b[1].x, b[1].y), (120.0, 60.0), "legacy positions are 1/8 pt");
    // a change elsewhere (the local session's case: one text.set): the comments stay one classic set
    let mut t = q.clone();
    let layout = t.slides[0].layout;
    let extra = defaults::new_slide(&mut t, layout).expect("slide");
    t.slides.push(Arc::new(extra));
    let other = deckcraft_pptx::export(&t).expect("export");
    assert!(!entries(&other).iter().any(|n| n.contains("modernComment")), "{:?}", entries(&other));
    assert_eq!(part(&other, "ppt/comments/comment1.xml").matches("<p:cm ").count(), 4);
    // a change to the comments, so they are written from the model, not kept as they were
    let mut q = q;
    Arc::make_mut(&mut q.slides[0]).comments[1].replies.push(Comment {
        author: "Cara".into(),
        text: "Done".into(),
        date: "2025-03-06T00:00:00Z".into(),
        ..Default::default()
    });
    let saved = deckcraft_pptx::export(&q).expect("export");
    let names = entries(&saved);
    assert!(!names.iter().any(|n| n.contains("modernComment") || n == "ppt/authors.xml"), "{names:?}");
    let legacy = part(&saved, "ppt/comments/comment1.xml");
    assert_eq!(legacy.matches("<p:cm ").count(), 5, "every comment once: {legacy}");
    assert_eq!(legacy.matches("p15:parentCm").count(), 3, "{legacy}");
    let slide = part(&saved, "ppt/slides/slide1.xml");
    assert!(!slide.contains("commentRel"), "{slide}");
    let r = deckcraft_pptx::import(&saved).expect("import again");
    assert!(r.classic_comments());
    let c = &r.slides[0].comments;
    assert_eq!((c.len(), c[0].replies.len(), c[1].replies.len()), (2, 2, 1), "{c:?}");
    assert_eq!(c[1].replies[0].text, "Done");
}

/// Comments on several slides: every comment slide gets its own numbered pair of parts and its
/// own anchor; comment-free slides get none.
#[test]
fn comments_on_several_slides_round_trip() {
    let mut p = deck();
    let layout = p.slides[0].layout;
    while p.slides.len() < 3 {
        let s = defaults::new_slide(&mut p, layout).expect("slide");
        p.slides.push(Arc::new(s));
    }
    let s = Arc::make_mut(&mut p.slides[2]);
    s.comments = vec![Comment { author: "Cara".into(), text: "Slide three".into(), date: "2025-03-06T00:00:00Z".into(), ..Default::default() }];
    let bytes = deckcraft_pptx::export(&p).expect("export");
    assert!(part(&bytes, "ppt/comments/modernComment1.xml").contains("Top thread"));
    // The parts are numbered by comment slide: the comment-free middle slide is skipped.
    assert!(part(&bytes, "ppt/comments/modernComment2.xml").contains("Slide three"));
    let rels2 = part(&bytes, "ppt/slides/_rels/slide2.xml.rels");
    assert!(!rels2.contains("relationships/comments"), "{rels2}");
    let q = deckcraft_pptx::import(&bytes).expect("import");
    assert_eq!(q.slides[0].comments.len(), 2);
    assert!(q.slides[1].comments.is_empty());
    assert_eq!(q.slides[2].comments.len(), 1);
    assert_eq!(q.slides[2].comments[0].text, "Slide three");
}

/// A modern-only package (no legacy part) imports threads and EMU positions.
#[test]
fn modern_only_package_imports() {
    let bytes = deckcraft_pptx::export(&deck()).expect("export");
    let q = deckcraft_pptx::import(&bytes).expect("import");
    assert!(!q.classic_comments());
    let b = &q.slides[0].comments;
    assert_eq!(b.len(), 2, "{b:?}");
    assert_eq!(b[0].replies.len(), 2);
    assert!(b[0].resolved);
    assert_eq!((b[0].x, b[0].y), (90.0, 45.0), "modern positions are EMU");
}

/// Every prefix an exported part uses is bound: PowerPoint refuses a package whose part is not
/// namespace-well-formed (issue #974, the modern comments part used `a:` without declaring it).
#[test]
fn every_written_xml_part_binds_its_prefixes() {
    use quick_xml::events::Event;
    use quick_xml::name::ResolveResult;

    let bytes = deckcraft_pptx::export(&deck()).expect("export");
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).expect("zip");
    let mut modern = 0;
    for i in 0..z.len() {
        let mut f = z.by_index(i).expect("entry");
        let name = f.name().to_string();
        if !(name.ends_with(".xml") || name.ends_with(".rels")) {
            continue;
        }
        let mut data = vec![];
        f.read_to_end(&mut data).expect("read");
        modern += usize::from(name.contains("modernComment"));
        let mut r = quick_xml::NsReader::from_reader(data.as_slice());
        loop {
            match r.read_resolved_event() {
                Ok((ns, Event::Start(e) | Event::Empty(e))) => {
                    assert!(!matches!(ns, ResolveResult::Unknown(_)), "{name}: unbound prefix on <{}>", String::from_utf8_lossy(e.name().as_ref()));
                    for attr in e.attributes() {
                        let attr = attr.unwrap_or_else(|err| panic!("{name}: bad attribute: {err}"));
                        let (ns, _) = r.resolver().resolve_attribute(attr.key);
                        assert!(
                            !matches!(ns, ResolveResult::Unknown(_)),
                            "{name}: unbound prefix on attribute {}",
                            String::from_utf8_lossy(attr.key.as_ref())
                        );
                    }
                }
                Ok((_, Event::Eof)) => break,
                Ok(_) => {}
                Err(e) => panic!("{name}: not well-formed: {e}"),
            }
        }
    }
    assert!(modern > 0, "the deck should write a modern comments part");
}
