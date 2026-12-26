//! An Office package in memory: its parts by name, their content types and relationships.

use std::io::{Read, Write};

pub const REL_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
pub const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub const CT_NS: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
pub const HYPERLINK: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink";
pub const X_NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
pub const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
pub const P_NS: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";

#[derive(Clone, Debug, Default)]
pub struct Package {
    /// Part names as the zip holds them (no leading slash), in the zip's order.
    pub names: Vec<String>,
    pub data: std::collections::HashMap<String, Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rel {
    pub id: String,
    pub ty: String,
    pub target: String,
    pub external: bool,
}

impl Package {
    pub fn from_zip(bytes: &[u8]) -> Result<Package, String> {
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| format!("not a zip package: {e}"))?;
        let mut p = Package::default();
        for i in 0..z.len() {
            let mut f = z.by_index(i).map_err(|e| format!("the package's entry {i} is unreadable: {e}"))?;
            if f.is_dir() {
                continue;
            }
            let name = f.name().trim_start_matches('/').to_string();
            let mut buf = vec![];
            f.read_to_end(&mut buf).map_err(|e| format!("the part {name} is unreadable: {e}"))?;
            p.names.push(name.clone());
            p.data.insert(name, buf);
        }
        Ok(p)
    }

    pub fn to_zip(&self) -> Result<Vec<u8>, String> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let mut names: Vec<&String> = self.names.iter().collect();
        // [Content_Types].xml first, as Office writes it
        names.sort_by_key(|n| *n != "[Content_Types].xml");
        for n in names {
            let Some(d) = self.data.get(n) else { continue };
            w.start_file(n.as_str(), opt).map_err(|e| e.to_string())?;
            w.write_all(d).map_err(|e| e.to_string())?;
        }
        Ok(w.finish().map_err(|e| e.to_string())?.into_inner())
    }

    pub fn has(&self, part: &str) -> bool {
        self.data.contains_key(part.trim_start_matches('/'))
    }

    /// A part's text (UTF-8, or UTF-16 by its byte-order mark), without a byte-order mark.
    pub fn text(&self, part: &str) -> Option<String> {
        let b = self.data.get(part.trim_start_matches('/'))?;
        Some(decode(b))
    }

    pub fn set_text(&mut self, part: &str, text: &str) {
        let name = part.trim_start_matches('/').to_string();
        if !self.data.contains_key(&name) {
            self.names.push(name.clone());
        }
        // written as UTF-8, its declaration saying so
        let t = match text.strip_prefix("<?xml").and_then(|r| r.find("?>").map(|i| (i, r))) {
            Some((i, r)) if r[..i].contains("UTF-16") || r[..i].contains("utf-16") => {
                format!("<?xml{}?>{}", r[..i].replace("UTF-16", "UTF-8").replace("utf-16", "UTF-8"), &r[i + 2..])
            }
            _ => text.to_string(),
        };
        self.data.insert(name, t.into_bytes());
    }

    /// The content type of a part, by its override or its extension's default.
    pub fn content_type(&self, part: &str) -> Option<String> {
        let name = format!("/{}", part.trim_start_matches('/'));
        let ct = self.text("[Content_Types].xml")?;
        let root = crate::dom::parse(&ct, &[]).ok()?;
        for e in root.elems() {
            if e.local == "Override" && e.attr("", "PartName").is_some_and(|p| p.eq_ignore_ascii_case(&name)) {
                return e.attr("", "ContentType").map(str::to_string);
            }
        }
        let ext = name.rsplit_once('.').map(|x| x.1.to_ascii_lowercase())?;
        root.elems()
            .find(|e| e.local == "Default" && e.attr("", "Extension").is_some_and(|x| x.eq_ignore_ascii_case(&ext)))
            .and_then(|e| e.attr("", "ContentType").map(str::to_string))
    }

    /// The name of the relationships part of `part` ("" for the package's own).
    pub fn rels_name(part: &str) -> String {
        let part = part.trim_start_matches('/');
        if part.is_empty() {
            return "_rels/.rels".into();
        }
        match part.rsplit_once('/') {
            Some((dir, file)) => format!("{dir}/_rels/{file}.rels"),
            None => format!("_rels/{part}.rels"),
        }
    }

    /// The part a relationships part belongs to.
    pub fn owner_of_rels(rels: &str) -> Option<String> {
        let rels = rels.trim_start_matches('/');
        let file = rels.strip_suffix(".rels")?;
        let (dir, name) = file.rsplit_once("_rels/")?;
        Some(format!("{dir}{name}"))
    }

    pub fn rels(&self, part: &str) -> Vec<Rel> {
        let Some(t) = self.text(&Self::rels_name(part)) else { return vec![] };
        let Ok(root) = crate::dom::parse(&t, &[]) else { return vec![] };
        root.elems()
            .filter(|e| e.local == "Relationship")
            .map(|e| Rel {
                id: e.attr("", "Id").unwrap_or_default().to_string(),
                ty: e.attr("", "Type").unwrap_or_default().to_string(),
                target: e.attr("", "Target").unwrap_or_default().to_string(),
                external: e.attr("", "TargetMode") == Some("External"),
            })
            .collect()
    }

    /// The part an internal relationship of `part` points at.
    pub fn resolve(part: &str, target: &str) -> String {
        if let Some(abs) = target.strip_prefix('/') {
            return normalize(abs);
        }
        let dir = part.trim_start_matches('/').rsplit_once('/').map(|x| x.0).unwrap_or("");
        normalize(&if dir.is_empty() { target.to_string() } else { format!("{dir}/{target}") })
    }

    /// The parts `part` points at by relationships of the given type, in the order of its relationships part.
    pub fn targets(&self, part: &str, ty_suffix: &str) -> Vec<(String, String)> {
        self.rels(part)
            .into_iter()
            .filter(|r| !r.external && r.ty.ends_with(ty_suffix))
            .map(|r| (r.id.clone(), Self::resolve(part, &r.target)))
            .collect()
    }
}

fn normalize(p: &str) -> String {
    let mut out: Vec<&str> = vec![];
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    out.join("/")
}

pub fn decode(b: &[u8]) -> String {
    if let Some(r) = b.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(r).into_owned();
    }
    if b.starts_with(&[0xFF, 0xFE]) || b.starts_with(&[0xFE, 0xFF]) {
        let le = b[0] == 0xFF;
        let units: Vec<u16> = b[2..].chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
        return String::from_utf16_lossy(&units);
    }
    String::from_utf8_lossy(b).into_owned()
}

/// A short, stable fingerprint of a part's bytes: a write names the one it read, so it cannot land on a part
/// that has changed since.
pub fn revision(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}
