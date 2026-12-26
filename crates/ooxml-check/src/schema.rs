//! The schema tables (data/schema.json.gz, made by tools/gen_schema.py from the Open XML SDK's data, MIT): every
//! element type of ECMA-376 Transitional and Microsoft's extension namespaces, read once on first use.

use std::collections::HashMap;
use std::io::Read;
use std::sync::OnceLock;

use serde_json::Value;

static DATA: &[u8] = include_bytes!("../data/schema.json.gz");

pub const MC_NS: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

#[derive(Debug)]
pub enum Particle {
    Elem { ty: usize, lo: u64, hi: u64 },
    Any { ns: String, lo: u64, hi: u64 },
    Seq { items: Vec<Particle>, lo: u64, hi: u64 },
    Choice { items: Vec<Particle>, lo: u64, hi: u64 },
    All { items: Vec<Particle>, lo: u64, hi: u64 },
    Group { items: Vec<Particle>, lo: u64, hi: u64 },
}

impl Particle {
    pub fn occurs(&self) -> (u64, u64) {
        match self {
            Particle::Elem { lo, hi, .. }
            | Particle::Any { lo, hi, .. }
            | Particle::Seq { lo, hi, .. }
            | Particle::Choice { lo, hi, .. }
            | Particle::All { lo, hi, .. }
            | Particle::Group { lo, hi, .. } => (*lo, *hi),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Kind {
    /// Child elements by its content model; no text.
    Node,
    /// No children and no text.
    Leaf,
    /// Text only, checked by its value rule.
    Text,
}

#[derive(Debug)]
pub struct AttrDef {
    /// Namespace URI ("" for none).
    pub uri: String,
    pub local: String,
    pub rule: usize,
    pub required: bool,
}

#[derive(Debug)]
pub struct Type {
    pub uri: String,
    pub prefix: String,
    pub local: String,
    pub kind: Kind,
    pub attrs: Vec<AttrDef>,
    pub particle: Option<Particle>,
    pub text: Option<usize>,
    /// Elements the SDK allows besides the content model (a few Excel extension types).
    pub extra: Vec<usize>,
}

impl Type {
    pub fn qname(&self) -> String {
        format!("{}:{}", self.prefix, self.local)
    }
}

pub struct Schema {
    pub source: String,
    pub ns: Vec<(String, String)>,
    /// Microsoft's extension namespaces (Office 2010 and later).
    ext: std::collections::HashSet<String>,
    prefix_uri: HashMap<String, String>,
    uri_prefix: HashMap<String, String>,
    pub types: Vec<Type>,
    pub rules: Vec<Value>,
    /// content type → (root type, the SDK's part name)
    pub parts: HashMap<String, (usize, String)>,
    /// (uri, local) → the types of that element
    pub global: HashMap<(String, String), Vec<usize>>,
    /// (uri, local) of an element → the children any of its types names in its content model
    pub placed: HashMap<(String, String), std::collections::HashSet<(String, String)>>,
    /// Every element some content model names (or a type's extra elements): an extension outside it is one the
    /// data knows of, or not, but gives no place.
    pub anywhere: std::collections::HashSet<(String, String)>,
}

pub fn schema() -> &'static Schema {
    static S: OnceLock<Schema> = OnceLock::new();
    S.get_or_init(load)
}

fn load() -> Schema {
    let mut json = String::new();
    // The tables are part of the build: a failure here is a broken build, not a user's input.
    flate2::read::GzDecoder::new(DATA).read_to_string(&mut json).expect("ooxml-check: data/schema.json.gz is unreadable");
    let v: Value = serde_json::from_str(&json).expect("ooxml-check: data/schema.json.gz is not the generator's JSON");
    let ns: Vec<(String, String)> = v["ns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| Some((p[0].as_str()?.to_string(), p[1].as_str()?.to_string())))
        .collect();
    let ns_uri = |i: i64| -> String {
        match i {
            -1 => String::new(),
            -2 => crate::dom::XML_NS.to_string(),
            i => ns.get(i as usize).map(|n| n.1.clone()).unwrap_or_default(),
        }
    };
    let mut types = vec![];
    for t in v["types"].as_array().into_iter().flatten() {
        let ni = t[0].as_i64().unwrap_or(-1);
        let kind = match t[2].as_str() {
            Some("text") => Kind::Text,
            Some("leaf") => Kind::Leaf,
            _ => Kind::Node,
        };
        let attrs = t[3]
            .as_array()
            .into_iter()
            .flatten()
            .map(|a| AttrDef {
                uri: ns_uri(a[0].as_i64().unwrap_or(-1)),
                local: a[1].as_str().unwrap_or_default().to_string(),
                rule: a[2].as_u64().unwrap_or(0) as usize,
                required: a[3].as_u64() == Some(1),
            })
            .collect();
        types.push(Type {
            uri: ns_uri(ni),
            prefix: ns.get(ni as usize).map(|n| n.0.clone()).unwrap_or_default(),
            local: t[1].as_str().unwrap_or_default().to_string(),
            kind,
            attrs,
            particle: (!t[4].is_null()).then(|| particle(&t[4])),
            text: t[5].as_u64().map(|r| r as usize),
            extra: t.get(6).and_then(Value::as_array).into_iter().flatten().filter_map(|x| x.as_u64().map(|x| x as usize)).collect(),
        });
    }
    let mut global: HashMap<(String, String), Vec<usize>> = HashMap::new();
    for (i, t) in types.iter().enumerate() {
        global.entry((t.uri.clone(), t.local.clone())).or_default().push(i);
    }
    let mut placed: HashMap<(String, String), std::collections::HashSet<(String, String)>> = HashMap::new();
    for t in &types {
        let mut names = vec![];
        if let Some(p) = &t.particle {
            names_in(&types, p, &mut names);
        }
        placed.entry((t.uri.clone(), t.local.clone())).or_default().extend(names);
    }
    let mut anywhere: std::collections::HashSet<(String, String)> = placed.values().flatten().cloned().collect();
    for t in &types {
        for &x in &t.extra {
            if let Some(e) = types.get(x) {
                anywhere.insert((e.uri.clone(), e.local.clone()));
            }
        }
    }
    let parts = v["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| Some((p[0].as_str()?.to_string(), (p[1].as_u64()? as usize, p[2].as_str()?.to_string()))))
        .collect();
    let ext = v["ns"].as_array().into_iter().flatten().filter(|p| p[2].as_u64() == Some(1)).filter_map(|p| p[1].as_str().map(str::to_string)).collect();
    let prefix_uri = ns.iter().cloned().collect();
    let uri_prefix = ns.iter().map(|(p, u)| (u.clone(), p.clone())).collect();
    Schema {
        source: v["src"].as_str().unwrap_or_default().to_string(),
        rules: v["rules"].as_array().cloned().unwrap_or_default(),
        ns,
        ext,
        prefix_uri,
        uri_prefix,
        types,
        parts,
        global,
        placed,
        anywhere,
    }
}

fn names_in(types: &[Type], p: &Particle, out: &mut Vec<(String, String)>) {
    match p {
        Particle::Elem { ty, .. } => {
            if let Some(t) = types.get(*ty) {
                out.push((t.uri.clone(), t.local.clone()))
            }
        }
        Particle::Any { .. } => {}
        Particle::Seq { items, .. } | Particle::Choice { items, .. } | Particle::All { items, .. } | Particle::Group { items, .. } => {
            for i in items {
                names_in(types, i, out);
            }
        }
    }
}

fn particle(p: &Value) -> Particle {
    let lo = p[2].as_u64().unwrap_or(1);
    let hi = p[3].as_u64().unwrap_or(1);
    let items = || p[1].as_array().into_iter().flatten().map(particle).collect();
    match p[0].as_str() {
        Some("e") => Particle::Elem { ty: p[1].as_u64().unwrap_or(0) as usize, lo, hi },
        Some("any") => Particle::Any { ns: p[1].as_str().unwrap_or("##any").to_string(), lo, hi },
        Some("seq") => Particle::Seq { items: items(), lo, hi },
        Some("cho") => Particle::Choice { items: items(), lo, hi },
        Some("all") => Particle::All { items: items(), lo, hi },
        _ => Particle::Group { items: items(), lo, hi },
    }
}

impl Schema {
    /// The namespace the schemas give a prefix (`a`, `p`, `w14` …).
    pub fn uri_of(&self, prefix: &str) -> Option<String> {
        if prefix == "mc" {
            return Some(MC_NS.into());
        }
        if prefix == "xml" {
            return Some(crate::dom::XML_NS.into());
        }
        self.prefix_uri.get(prefix).cloned()
    }
    /// The schemas' prefix of a namespace, or the URI in braces when they do not know it.
    pub fn prefix_of(&self, uri: &str) -> String {
        if uri.is_empty() {
            return String::new();
        }
        if uri == MC_NS {
            return "mc".into();
        }
        self.uri_prefix.get(uri).cloned().unwrap_or_else(|| format!("{{{uri}}}"))
    }
    /// Office (the newest the data describes) reads this namespace.
    pub fn understood(&self, uri: &str) -> bool {
        uri.is_empty() || uri == MC_NS || uri == crate::dom::XML_NS || self.uri_prefix.contains_key(uri)
    }
    /// One of Microsoft's extension namespaces (w14, p14, x14, a14 …), which Office versions before it skip when
    /// a part marks it ignorable.
    pub fn is_extension(&self, uri: &str) -> bool {
        self.ext.contains(uri)
    }
    pub fn root_of(&self, content_type: &str) -> Option<usize> {
        self.parts.get(content_type).map(|p| p.0)
    }
}
