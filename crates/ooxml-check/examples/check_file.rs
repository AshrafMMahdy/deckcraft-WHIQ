//! Checks every XML part of an Office file against the schemas: `cargo run --example check_file -- file.pptx`.
fn main() {
    let s = ooxml_check::schema::schema();
    for f in std::env::args().skip(1) {
        let bytes = std::fs::read(&f).unwrap_or_default();
        let Ok(pkg) = ooxml_check::Package::from_zip(&bytes) else {
            println!("{f}: not a package");
            continue;
        };
        let mut total = 0;
        let mut unknown = vec![];
        for (part, ct) in ooxml_check::parts(&pkg) {
            let ct = ct.unwrap_or_default();
            if part == "[Content_Types].xml" {
                continue;
            }
            let Some(root_ty) = s.root_of(&ct) else {
                if !part.ends_with(".rels") && part != "[Content_Types].xml" {
                    unknown.push(format!("{part} ({ct})"));
                }
                continue;
            };
            let Some(t) = pkg.text(&part) else { continue };
            let root = match ooxml_check::dom::parse(&t, &[]) {
                Ok(r) => r,
                Err(e) => {
                    println!("  {part}: {e}");
                    continue;
                }
            };
            let issues = ooxml_check::validate::part(s, &root, root_ty);
            total += issues.len();
            for i in issues.iter().take(6) {
                println!("  {part} {}: {}", i.path, i.message);
            }
            if issues.len() > 6 {
                println!("  {part}: … {} more", issues.len() - 6);
            }
        }
        println!("{f}: {total} issues; no schema for: {}", unknown.join(", "));
    }
}
