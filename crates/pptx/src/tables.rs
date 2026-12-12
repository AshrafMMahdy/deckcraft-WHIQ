//! Table styles: our style ids ↔ PowerPoint's table style GUIDs, and `tableStyles.xml`.
//!
//! WHIQ (item 71): every style DeckCraft offers is one of PowerPoint's built-in table styles and is written as PowerPoint's own:
//! its GUID, with no definition of our own, as a style PowerPoint knows and draws itself (all but three were written as custom
//! styles, "DeckCraft Medium Style 2 - Accent 2", with GUIDs and a look of our own). The GUIDs are PowerPoint's, from Microsoft's
//! list ("Programmatically Working with Table Styles in PowerPoint 2010") and LibreOffice's, which agree.

use crate::opc::NS_A;
use crate::xml::{A, W};

use deckcraft_model::table::BUILTIN_TABLE_STYLES as KNOWN;

fn fnv(s: &str, seed: u64) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64 ^ seed;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// A stable GUID derived from text (version-4 layout).
pub fn guid(text: &str) -> String {
    let a = fnv(text, 0x5163_7261_6674);
    let b = fnv(text, 0x7461_626c_6573);
    format!(
        "{{{:08X}-{:04X}-4{:03X}-8{:03X}-{:012X}}}",
        (a >> 32) as u32,
        (a >> 16) as u16,
        (a & 0x0fff) as u16,
        (b >> 48) as u16 & 0x0fff,
        b & 0xffff_ffff_ffff
    )
}

/// Table style GUID → our style id (or the GUID itself when it is not one of ours: a style the file defines, or another of
/// PowerPoint's built-ins).
pub fn style_from_guid(g: &str) -> String {
    let up = g.to_ascii_uppercase();
    if let Some((_, s)) = KNOWN.iter().find(|(k, _)| *k == up) {
        return s.to_string();
    }
    if g.is_empty() { "none".into() } else { g.to_string() }
}

/// The GUID written for a table's style: PowerPoint's for our ids, a GUID as it is; `None` for anything else (`table.style`
/// refuses any other name, so only a damaged native file holds one: the table is then written with no style id).
pub fn guid_for_style(style: &str) -> Option<String> {
    if style.starts_with('{') {
        return Some(style.to_ascii_uppercase());
    }
    KNOWN.iter().find(|(_, s)| *s == style).map(|(g, _)| g.to_string())
}

/// `ppt/tableStyles.xml`: the definitions the opened file held, written back as they were read — the styles its tables use
/// first, then the rest (a deck's styles belong to it). Our styles are PowerPoint's built-ins and need none.
pub fn table_styles_xml(used: &[String], defs: &[deckcraft_model::table::TableStyleDef]) -> Vec<u8> {
    let mut w = W::new();
    w.open("a:tblStyleLst", A::new().a("xmlns:a", NS_A).a("def", "{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}"));
    let ok = |d: &deckcraft_model::table::TableStyleDef| crate::xml::parse(d.raw.as_bytes()).is_ok_and(|x| x.root.is("tblStyle"));
    let first = defs.iter().filter(|d| used.iter().any(|s| s.eq_ignore_ascii_case(&d.id)));
    let rest = defs.iter().filter(|d| !used.iter().any(|s| s.eq_ignore_ascii_case(&d.id)));
    for d in first.chain(rest).filter(|d| ok(d)) {
        w.raw(&d.raw);
    }
    w.close("a:tblStyleLst");
    w.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_style_is_powerpoints_own() {
        let ours = deckcraft_model::table::table_styles();
        assert_eq!(ours.len(), KNOWN.len(), "each of ours is one of PowerPoint's built-ins");
        for (id, name) in &ours {
            let g = guid_for_style(id).unwrap_or_else(|| panic!("{id} has PowerPoint's GUID"));
            assert_eq!(style_from_guid(&g), *id, "{id} via {g}");
            assert_eq!(g.len(), 38, "{name}");
        }
        // PowerPoint's own GUIDs (Microsoft's list), Medium Style 2 - Accent 2 included (it was mistyped)
        assert_eq!(style_from_guid("{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}"), "medium2-accent1");
        assert_eq!(style_from_guid("{21e4aea4-8dfa-4a89-87eb-49c32662afe0}"), "medium2-accent2");
        assert_eq!(style_from_guid("{3B4B98B0-60AC-42C2-AFA5-B58CD77FA1E5}"), "light1-accent1");
        assert_eq!(style_from_guid("{ABCDEF00-0000-0000-0000-000000000000}"), "{ABCDEF00-0000-0000-0000-000000000000}");
        assert_eq!(guid_for_style("not a style"), None);
        // No definition of our own is written: the list holds only what a file defined
        let xml = String::from_utf8(table_styles_xml(&ours.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(), &[])).unwrap();
        assert!(!xml.contains("<a:tblStyle "), "{xml}");
    }
}
