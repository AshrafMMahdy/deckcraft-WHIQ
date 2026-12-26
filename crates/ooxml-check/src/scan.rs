//! What an XML write may not add: anything that loads or runs by itself when the file opens — code, embedded
//! objects and content fetched from outside. A click hyperlink is allowed. And the references a write makes must
//! name relationships and parts that exist.

use crate::dom::Node;
use crate::package::{HYPERLINK, Package, R_NS, Rel};

/// What kind of thing was refused, so the engine can name its own command for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An embedded or linked OLE object, an embedded package or file.
    Object,
    /// An ActiveX control or form control with code.
    Control,
    /// Macros: a VBA project, a macro sheet, an Auto_Open name, a macro action.
    Code,
    /// A picture, video or sound linked from outside the file.
    LinkedMedia,
    /// Data fetched from outside: a link field, DDE, an external workbook, a data connection, a web query or
    /// a web function in a formula.
    ExternalData,
    /// A template or frame page loaded from outside.
    ExternalTemplate,
    /// An Office add-in (web extension) that loads with the file.
    AddIn,
}

#[derive(Clone, Debug)]
pub struct Refusal {
    pub part: String,
    pub path: String,
    pub kind: Kind,
    pub what: String,
}

const VML_O: &str = "urn:schemas-microsoft-com:office:office";
const VML_V: &str = "urn:schemas-microsoft-com:vml";
const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const X: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const AX: &str = "http://schemas.microsoft.com/office/2006/activeX";
const WE: &str = "http://schemas.microsoft.com/office/webextensions/webextension/2010/11";
const WETP: &str = "http://schemas.microsoft.com/office/webextensions/taskpanes/2010/11";

/// The refusals in one written XML part (its whole tree, every alternative of mc:AlternateContent included).
pub fn part(pkg: &Package, part: &str, root: &Node, path_of: &dyn Fn(&Node) -> String) -> Vec<Refusal> {
    let rels = pkg.rels(part);
    let mut out = vec![];
    walk(root, part, &rels, path_of, &mut out);
    out
}

fn walk(n: &Node, part: &str, rels: &[Rel], path_of: &dyn Fn(&Node) -> String, out: &mut Vec<Refusal>) {
    let mut refuse = |kind: Kind, what: String| out.push(Refusal { part: part.to_string(), path: path_of(n), kind, what });
    let (u, l) = (n.uri.as_str(), n.local.as_str());
    match (u, l) {
        (VML_O, "OLEObject") | (P, "oleObj") | (X, "oleObject") | (X, "oleObjects") | (W, "object") | (W, "altChunk") | (W, "subDoc") => {
            refuse(Kind::Object, format!("`{}`, an embedded or linked object", n.qname()))
        }
        (W, "control") | (P, "control") | (P, "controls") | (X, "control") | (X, "controls") | (AX, _) => {
            refuse(Kind::Control, format!("`{}`, a control that runs code", n.qname()))
        }
        (W, "attachedTemplate") => refuse(Kind::ExternalTemplate, "`w:attachedTemplate`, a template Word loads when the file opens".into()),
        (W, "frameset") | (W, "frame") => refuse(Kind::ExternalTemplate, format!("`{}`, a frame page loaded from outside", n.qname())),
        (W, "mailMerge") => refuse(Kind::ExternalData, "`w:mailMerge`, a data source Word connects to when the file opens".into()),
        (X, "externalReference") | (X, "externalReferences") | (X, "connection") | (X, "queryTable") | (X, "webPublishItem") => {
            refuse(Kind::ExternalData, format!("`{}`, data fetched from outside the workbook", n.qname()))
        }
        (WE, _) | (WETP, _) => refuse(Kind::AddIn, format!("`{}`, an Office add-in that loads with the file", n.qname())),
        _ => {}
    }
    // fields that fetch or link (Word): w:fldSimple w:instr and w:instrText
    let instr = match (u, l) {
        (W, "fldSimple") => n.attr(W, "instr").map(str::to_string),
        (W, "instrText") => Some(n.text()),
        _ => None,
    };
    if let Some(i) = instr {
        let word = i.split_whitespace().next().unwrap_or("").to_ascii_uppercase();
        if matches!(word.as_str(), "INCLUDETEXT" | "INCLUDEPICTURE" | "INCLUDE" | "LINK" | "DDE" | "DDEAUTO" | "IMPORT" | "DATABASE") {
            refuse(Kind::ExternalData, format!("the field {word}, which fetches content from outside the file"));
        }
    }
    // formulas, defined names, validation and conditional-format formulas (Excel)
    if u == X && matches!(l, "f" | "formula" | "formula1" | "formula2" | "definedName") {
        if let Some(why) = formula(&n.text()) {
            refuse(Kind::ExternalData, why);
        }
        if l == "definedName"
            && let Some(name) = n.attr("", "name")
            && matches!(name.to_ascii_lowercase().as_str(), "auto_open" | "auto_close" | "auto_activate" | "auto_deactivate")
        {
            refuse(Kind::Code, format!("the name {name}, which runs a macro when the workbook opens"));
        }
    }
    // hyperlink actions that run code
    if u == A && matches!(l, "hlinkClick" | "hlinkHover" | "hlinkMouseOver") {
        let action = n.attr("", "action").unwrap_or("").to_ascii_lowercase();
        if action.starts_with("ppaction://macro") || action.starts_with("ppaction://program") || action.starts_with("ppaction://ole") {
            refuse(Kind::Code, format!("a hyperlink action ({action}) that runs a macro, a program or an object"));
        }
    }
    // VML pictures and fills by address
    if u == VML_V || u == VML_O {
        for a in &n.attrs {
            if matches!(a.local.as_str(), "src" | "href") && outside(&a.value) {
                refuse(Kind::LinkedMedia, format!("`{}` {}=\"{}\", a picture loaded from outside", n.qname(), a.local, a.value));
            }
        }
    }
    // relationship references to outside targets (r:link, r:embed, r:id … whose relationship is external)
    for a in n.attrs.iter().filter(|a| a.uri == R_NS) {
        if let Some(r) = rels.iter().find(|r| r.id == a.value)
            && r.external
            && !r.ty.eq_ignore_ascii_case(HYPERLINK)
        {
            refuse(kind_of_rel(&r.ty), format!("`{}` r:{}=\"{}\" points outside the file ({})", n.qname(), a.local, a.value, r.target));
        }
    }
    for c in n.elems() {
        walk(c, part, rels, path_of, out);
    }
}

fn outside(v: &str) -> bool {
    let v = v.trim().to_ascii_lowercase();
    v.starts_with("http:") || v.starts_with("https:") || v.starts_with("ftp:") || v.starts_with("file:") || v.starts_with("\\\\") || v.starts_with("//")
}

/// A formula that fetches from outside or calls code: DDE, an external workbook, WEBSERVICE, RTD, IMAGE, CALL,
/// REGISTER, EXEC.
fn formula(f: &str) -> Option<String> {
    // outside string literals only
    let mut code = String::new();
    let mut in_str = false;
    for ch in f.chars() {
        if ch == '"' {
            in_str = !in_str;
            continue;
        }
        if !in_str {
            code.push(ch);
        }
    }
    let up = code.to_ascii_uppercase();
    for func in ["WEBSERVICE(", "RTD(", "IMAGE(", "CALL(", "REGISTER(", "REGISTER.ID(", "EXEC(", "FILTERXML(WEBSERVICE"] {
        let hit = up.match_indices(func).any(|(i, _)| i == 0 || !up[..i].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '.' || c == '_'));
        if hit {
            return Some(format!("the formula function {}, which fetches from outside or calls code", func.trim_end_matches('(')));
        }
    }
    // DDE: app|topic!item
    if regex_dde().is_match(&code) {
        return Some("a DDE link in a formula (app|topic!item), which runs or fetches from another program".into());
    }
    // an external workbook: [1]Sheet!A1 or '[book.xlsx]Sheet'!A1 or 'C:\path\[book]Sheet'!A1
    if code.contains('[') && (code.contains("]!") || code.contains("]'") || regex_ext().is_match(&code)) {
        return Some("a reference to another workbook, which Excel fetches when the file opens".into());
    }
    None
}

fn regex_dde() -> &'static regex::Regex {
    static R: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    R.get_or_init(|| regex::Regex::new(r"[A-Za-z_][\w.]*\|'?[^'!]*'?!").expect("ooxml-check: the DDE pattern"))
}

fn regex_ext() -> &'static regex::Regex {
    static R: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    R.get_or_init(|| regex::Regex::new(r"\[\d+\][^\s,()]*!").expect("ooxml-check: the external-reference pattern"))
}

fn kind_of_rel(ty: &str) -> Kind {
    let t = ty.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    match t.as_str() {
        "image" | "video" | "audio" | "media" => Kind::LinkedMedia,
        "oleobject" | "package" => Kind::Object,
        "attachedtemplate" | "frame" | "subdocument" => Kind::ExternalTemplate,
        "control" | "activexcontrol" => Kind::Control,
        _ => Kind::ExternalData,
    }
}

/// The refusals in a written relationships part: an outside target other than a hyperlink, and any relationship
/// to code, controls or embedded objects.
pub fn rels_part(rels_name: &str, root: &Node) -> Vec<Refusal> {
    let mut out = vec![];
    for (i, e) in root.elems().filter(|e| e.local == "Relationship").enumerate() {
        let ty = e.attr("", "Type").unwrap_or("");
        let short = ty.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
        let external = e.attr("", "TargetMode") == Some("External");
        let path = format!("/Relationships/Relationship[{}]", i + 1);
        let id = e.attr("", "Id").unwrap_or("");
        let kind = match short.as_str() {
            "vbaproject" | "wordvbadata" | "keymapcustomizations" | "attachedtoolbars" | "xlmacrosheet" | "xlintlmacrosheet" | "dialogsheet" => Some(Kind::Code),
            "control" | "activexcontrol" | "activexcontrolbinary" | "ctrlprop" => Some(Kind::Control),
            "oleobject" | "package" | "afchunk" | "subdocument" => Some(Kind::Object),
            "webextension" | "webextensiontaskpanes" => Some(Kind::AddIn),
            "externallink" | "externallinkpath" | "connections" | "querytable" => Some(Kind::ExternalData),
            _ if external && !ty.eq_ignore_ascii_case(HYPERLINK) => Some(kind_of_rel(ty)),
            _ => None,
        };
        if let Some(kind) = kind {
            out.push(Refusal {
                part: rels_name.to_string(),
                path,
                kind,
                what: format!("the relationship {id} ({short}{})", if external { ", to a target outside the file" } else { "" }),
            });
        }
    }
    out
}

/// A relationship id the part uses that its relationships part does not have, or an internal target that is
/// not a part of the package.
pub fn references(pkg: &Package, part: &str, root: &Node, path_of: &dyn Fn(&Node) -> String) -> Vec<(String, String)> {
    let rels = pkg.rels(part);
    let mut out = vec![];
    fn walk(n: &Node, rels: &[Rel], path_of: &dyn Fn(&Node) -> String, out: &mut Vec<(String, String)>) {
        for a in n.attrs.iter().filter(|a| a.uri == R_NS) {
            if !a.value.is_empty() && !rels.iter().any(|r| r.id == a.value) {
                let ids: Vec<&str> = rels.iter().map(|r| r.id.as_str()).collect();
                out.push((
                    path_of(n),
                    format!(
                        "`{}` r:{}=\"{}\" names no relationship of this part ({})",
                        n.qname(),
                        a.local,
                        a.value,
                        if ids.is_empty() { "it has none".to_string() } else { format!("it has {}", ids.join(", ")) }
                    ),
                ));
            }
        }
        for c in n.elems() {
            walk(c, rels, path_of, out);
        }
    }
    walk(root, &rels, path_of, &mut out);
    for r in rels.iter().filter(|r| !r.external) {
        let t = Package::resolve(part, &r.target);
        if !pkg.has(&t) {
            out.push((Package::rels_name(part), format!("the relationship {} points at {t}, which is not a part of the file", r.id)));
        }
    }
    out
}
