//! Table styles: our style ids ↔ PowerPoint's table style GUIDs, and `tableStyles.xml`.
//!
//! WHIQ (item 71): every style DeckCraft offers is one of PowerPoint's built-in table styles and is written as PowerPoint's own:
//! its GUID, with no definition of our own, as a style PowerPoint knows and draws itself (all but three were written as custom
//! styles, "DeckCraft Medium Style 2 - Accent 2", with GUIDs and a look of our own). The GUIDs are PowerPoint's, from Microsoft's
//! list ("Programmatically Working with Table Styles in PowerPoint 2010") and LibreOffice's, which agree.

use crate::opc::NS_A;
use crate::xml::{A, W};

/// PowerPoint's built-in table styles DeckCraft offers: GUID and our id (the label, PowerPoint's name, is
/// `deckcraft_model::table::table_styles`).
const KNOWN: &[(&str, &str)] = &[
    ("{2D5ABB26-0587-4C30-8999-92F81FD0307C}", "none"),
    ("{5940675A-B579-460E-94D1-54222C63F5DA}", "grid"),
    ("{9D7B26C5-4107-4FEC-AEDC-1716B250A1EF}", "light1-tx1"),
    ("{3B4B98B0-60AC-42C2-AFA5-B58CD77FA1E5}", "light1-accent1"),
    ("{0E3FDE45-AF77-4B5C-9715-49D594BDF05E}", "light1-accent2"),
    ("{C083E6E3-FA7D-4D7B-A595-EF9225AFEA82}", "light1-accent3"),
    ("{D27102A9-8310-4765-A935-A1911B00CA55}", "light1-accent4"),
    ("{5FD0F851-EC5A-4D38-B0AD-8093EC10F338}", "light1-accent5"),
    ("{68D230F3-CF80-4859-8CE7-A43EE81993B5}", "light1-accent6"),
    ("{7E9639D4-E3E2-4D34-9284-5A2195B3D0D7}", "light2-tx1"),
    ("{69012ECD-51FC-41F1-AA8D-1B2483CD663E}", "light2-accent1"),
    ("{72833802-FEF1-4C79-8D5D-14CF1EAF98D9}", "light2-accent2"),
    ("{F2DE63D5-997A-4646-A377-4702673A728D}", "light2-accent3"),
    ("{17292A2E-F333-43FB-9621-5CBBE7FDCDCB}", "light2-accent4"),
    ("{5A111915-BE36-4E01-A7E5-04B1672EAD32}", "light2-accent5"),
    ("{912C8C85-51F0-491E-9774-3900AFEF0FD7}", "light2-accent6"),
    ("{073A0DAA-6AF3-43AB-8588-CEC1D06C72B9}", "medium2-tx1"),
    ("{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}", "medium2-accent1"),
    // (…AFE0: it was …AFE8 here, so a PowerPoint file in Medium Style 2 - Accent 2 was not recognised)
    ("{21E4AEA4-8DFA-4A89-87EB-49C32662AFE0}", "medium2-accent2"),
    ("{F5AB1C69-6EDB-4FF4-983F-18BD219EF322}", "medium2-accent3"),
    ("{00A15C55-8517-42AA-B614-E9B94910E393}", "medium2-accent4"),
    ("{7DF18680-E054-41AD-8BC1-D1AEF772440D}", "medium2-accent5"),
    ("{93296810-A885-4BE3-A3E7-6D5BEEA58F35}", "medium2-accent6"),
    ("{D7AC3CCA-C797-4891-BE02-D94E43425B78}", "medium4-tx1"),
    ("{69CF1AB2-1976-4502-BF36-3FF5EA218861}", "medium4-accent1"),
    ("{8A107856-5554-42FB-B03E-39F5DBC370BA}", "medium4-accent2"),
    ("{0505E3EF-67EA-436B-97B2-0124C06EBD24}", "medium4-accent3"),
    ("{C4B1156A-380E-4F78-BDF5-A606A8083BF9}", "medium4-accent4"),
    ("{22838BEF-8BB2-4498-84A7-C5851F593DF1}", "medium4-accent5"),
    ("{16D9F66E-5EB9-4882-86FB-DCBF35E3C3E4}", "medium4-accent6"),
    ("{E8034E78-7F5D-4C2E-B375-FC64B27BC917}", "dark1-tx1"),
    ("{125E5076-3810-47DD-B79F-674D7AD40C01}", "dark1-accent1"),
    ("{37CE84F3-28C3-443E-9E96-99CF82512B78}", "dark1-accent2"),
    ("{D03447BB-5D67-496B-8E87-E561075AD55C}", "dark1-accent3"),
    ("{E929F9F4-4A8F-4326-A1B4-22849713DDAB}", "dark1-accent4"),
    ("{8FD4443E-F989-4FC4-A0C8-D5A2AF1F390B}", "dark1-accent5"),
    ("{AF606853-7671-496A-8E4F-DF71F8EC918B}", "dark1-accent6"),
];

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
