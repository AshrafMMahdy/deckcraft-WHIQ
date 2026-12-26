//! A small XML tree with namespaces resolved and each element's byte span in its source, so an element can be
//! found by a path, read, and replaced in the part's text without rewriting the rest of it.

use std::collections::HashMap;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

pub const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
pub const XMLNS_NS: &str = "http://www.w3.org/2000/xmlns/";

#[derive(Clone, Debug, PartialEq)]
pub struct Attr {
    pub uri: String,
    pub prefix: String,
    pub local: String,
    pub value: String,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub uri: String,
    pub prefix: String,
    pub local: String,
    pub attrs: Vec<Attr>,
    /// Namespace declarations made on this element (prefix → uri; "" for the default namespace).
    pub decls: Vec<(String, String)>,
    pub children: Vec<Child>,
    /// Byte span of the whole element (start tag to end tag) in the source text.
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug)]
pub enum Child {
    Elem(Node),
    Text(String),
}

impl Node {
    pub fn elems(&self) -> impl Iterator<Item = &Node> {
        self.children.iter().filter_map(|c| match c {
            Child::Elem(n) => Some(n),
            Child::Text(_) => None,
        })
    }
    pub fn attr(&self, uri: &str, local: &str) -> Option<&str> {
        self.attrs.iter().find(|a| a.uri == uri && a.local == local).map(|a| a.value.as_str())
    }
    pub fn qname(&self) -> String {
        if self.prefix.is_empty() { self.local.clone() } else { format!("{}:{}", self.prefix, self.local) }
    }
    pub fn text(&self) -> String {
        self.children
            .iter()
            .filter_map(|c| match c {
                Child::Text(t) => Some(t.as_str()),
                Child::Elem(_) => None,
            })
            .collect()
    }
}

/// Parses `src` as one XML document (a part) or one element (a fragment); `scope` gives the namespace
/// declarations in force around a fragment (its ancestors' in the part). A document that is not well-formed is
/// refused with the reason and where.
pub fn parse(src: &str, scope: &[(String, String)]) -> Result<Node, String> {
    parse_in(src, scope, None)
}

/// What a write gives: a whole part (an XML declaration only at its very start) or an element to splice into one
/// (no declaration); a processing instruction in neither.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Written {
    Part,
    Element,
}

/// [`parse`] for XML a write gives, with the rules of where it goes.
pub fn parse_written(src: &str, scope: &[(String, String)], what: Written) -> Result<Node, String> {
    parse_in(src, scope, Some(what))
}

fn parse_in(src: &str, scope: &[(String, String)], written: Option<Written>) -> Result<Node, String> {
    let mut r = Reader::from_str(src);
    let c = r.config_mut();
    c.trim_text(false);
    c.check_end_names = true;
    c.expand_empty_elements = false;
    let mut stack: Vec<(Node, HashMap<String, String>)> = vec![];
    let mut base: HashMap<String, String> = scope.iter().cloned().collect();
    base.insert("xml".into(), XML_NS.into());
    let mut root: Option<Node> = None;
    loop {
        let before = r.buffer_position() as usize;
        let ev = r.read_event().map_err(|e| format!("not well-formed XML at byte {}: {e}", r.error_position()))?;
        let after = r.buffer_position() as usize;
        match ev {
            Event::Start(b) | Event::Empty(b) if root.is_some() || (stack.is_empty() && root.is_some()) => {
                let _ = b;
                return Err(format!("not well-formed XML at byte {before}: more than one root element"));
            }
            Event::Start(b) => {
                let scope = stack.last().map(|s| s.1.clone()).unwrap_or_else(|| base.clone());
                let (n, sc) = start(&b, &r, scope, before, after)?;
                stack.push((n, sc));
            }
            Event::Empty(b) => {
                let scope = stack.last().map(|s| s.1.clone()).unwrap_or_else(|| base.clone());
                let (n, _) = start(&b, &r, scope, before, after)?;
                match stack.last_mut() {
                    Some(p) => p.0.children.push(Child::Elem(n)),
                    None => root = Some(n),
                }
            }
            Event::End(_) => {
                let Some((mut n, _)) = stack.pop() else {
                    return Err(format!("not well-formed XML at byte {before}: an end tag with no start tag"));
                };
                n.end = after;
                match stack.last_mut() {
                    Some(p) => p.0.children.push(Child::Elem(n)),
                    None => root = Some(n),
                }
            }
            Event::Text(t) => {
                let s = t.decode().map_err(|e| format!("not well-formed XML at byte {before}: {e}"))?.into_owned();
                text(&mut stack, &s, root.is_some(), before)?;
            }
            Event::CData(t) => {
                let s = String::from_utf8_lossy(&t).into_owned();
                text(&mut stack, &s, root.is_some(), before)?;
            }
            Event::GeneralRef(g) => {
                let s = if g.is_char_ref() {
                    match g.resolve_char_ref() {
                        Ok(Some(c)) => c.to_string(),
                        _ => return Err(format!("not well-formed XML at byte {before}: a character reference that names no character")),
                    }
                } else {
                    match g.decode().map(|c| c.into_owned()).unwrap_or_default().as_str() {
                        "amp" => "&".into(),
                        "lt" => "<".into(),
                        "gt" => ">".into(),
                        "quot" => "\"".into(),
                        "apos" => "'".into(),
                        other => return Err(format!("not well-formed XML at byte {before}: the entity `&{other};` is not one of XML's five")),
                    }
                };
                text(&mut stack, &s, root.is_some(), before)?;
            }
            Event::DocType(_) => return Err("a document type declaration (<!DOCTYPE …>) is not allowed in an Office part".into()),
            Event::Decl(_) if written == Some(Written::Element) => {
                return Err("an XML declaration (<?xml …?>) heads a whole part only, not an element written into one".into());
            }
            Event::Decl(_) if written == Some(Written::Part) && before != 0 => {
                return Err(format!("not well-formed XML at byte {before}: the XML declaration (<?xml …?>) stands only at the very start"));
            }
            Event::PI(_) if written.is_some() => return Err(format!("a processing instruction (<?…?>, at byte {before}) is not allowed in an Office part")),
            Event::Eof => break,
            _ => {}
        }
    }
    if let Some((n, _)) = stack.pop() {
        return Err(format!("not well-formed XML: `<{}>` is never closed", n.qname()));
    }
    root.ok_or_else(|| "no element: the XML is empty".to_string())
}

fn text(stack: &mut [(Node, HashMap<String, String>)], s: &str, after_root: bool, at: usize) -> Result<(), String> {
    match stack.last_mut() {
        Some(p) => {
            if let Some(Child::Text(t)) = p.0.children.last_mut() {
                t.push_str(s);
            } else {
                p.0.children.push(Child::Text(s.to_string()));
            }
            Ok(())
        }
        None if s.trim().is_empty() => Ok(()),
        None => Err(format!(
            "not well-formed XML at byte {at}: text {} the root element",
            if after_root { "after" } else { "before" }
        )),
    }
}

fn start(
    b: &BytesStart,
    r: &Reader<&[u8]>,
    mut scope: HashMap<String, String>,
    from: usize,
    to: usize,
) -> Result<(Node, HashMap<String, String>), String> {
    let mut raw = vec![];
    let mut decls = vec![];
    for a in b.attributes().with_checks(true) {
        let a = a.map_err(|e| format!("not well-formed XML at byte {from}: {e}"))?;
        let k = String::from_utf8_lossy(a.key.as_ref()).into_owned();
        let v = a
            .decoded_and_normalized_value(quick_xml::XmlVersion::Implicit1_0, r.decoder())
            .map_err(|e| format!("not well-formed XML at byte {from}: {e}"))?
            .into_owned();
        if k == "xmlns" {
            decls.push((String::new(), v.clone()));
            scope.insert(String::new(), v);
        } else if let Some(p) = k.strip_prefix("xmlns:") {
            decls.push((p.to_string(), v.clone()));
            scope.insert(p.to_string(), v);
        } else {
            raw.push((k, v));
        }
    }
    let name = String::from_utf8_lossy(b.name().as_ref()).into_owned();
    let (prefix, local) = split(&name);
    let uri = match scope.get(prefix) {
        Some(u) => u.clone(),
        None if prefix.is_empty() => String::new(),
        None => return Err(format!("the prefix `{prefix}` of `<{name}>` is not declared (add xmlns:{prefix}=\"…\")")),
    };
    let mut attrs = vec![];
    for (k, v) in raw {
        let (p, l) = split(&k);
        let u = if p.is_empty() {
            String::new()
        } else {
            match scope.get(p) {
                Some(u) => u.clone(),
                None => return Err(format!("the prefix `{p}` of the attribute `{k}` on `<{name}>` is not declared")),
            }
        };
        if attrs.iter().any(|a: &Attr| a.uri == u && a.local == l) {
            return Err(format!("`<{name}>` has the attribute `{l}` twice"));
        }
        attrs.push(Attr { uri: u, prefix: p.to_string(), local: l.to_string(), value: v });
    }
    let node = Node {
        uri,
        prefix: prefix.to_string(),
        local: local.to_string(),
        attrs,
        decls,
        children: vec![],
        start: from,
        end: to,
    };
    Ok((node, scope))
}

fn split(name: &str) -> (&str, &str) {
    match name.split_once(':') {
        Some((p, l)) => (p, l),
        None => ("", name),
    }
}

/// One step of a path: the element's namespace, local name, and its place among same-named siblings (from 1).
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub uri: String,
    pub local: String,
    pub index: usize,
}

/// The element at `path` (`/p:sld/p:cSld/p:spTree/p:sp[2]`), prefixes read with `prefixes` (the schema's own,
/// whatever the part writes), with its ancestors (root first).
pub fn find<'a>(root: &'a Node, path: &str, prefixes: &dyn Fn(&str) -> Option<String>) -> Result<Vec<&'a Node>, String> {
    let steps = parse_path(path, prefixes)?;
    let Some((first, rest)) = steps.split_first() else { return Err("the path is empty: start it at the part's root, e.g. /p:sld".into()) };
    if first.uri != root.uri || first.local != root.local || first.index != 1 {
        return Err(format!("the path starts at `{}`, and the part's root is `{}`", path.split('/').nth(1).unwrap_or(""), root.qname()));
    }
    let mut chain = vec![root];
    let mut cur = root;
    for (i, s) in rest.iter().enumerate() {
        let same: Vec<&Node> = cur.elems().filter(|n| n.uri == s.uri && n.local == s.local).collect();
        let Some(n) = same.get(s.index - 1) else {
            let done: Vec<&str> = path.split('/').skip(1).take(i + 2).collect();
            return Err(format!(
                "no element at /{}: `{}` has {} such element{} there",
                done.join("/"),
                cur.qname(),
                same.len(),
                if same.len() == 1 { "" } else { "s" }
            ));
        };
        chain.push(n);
        cur = n;
    }
    Ok(chain)
}

pub fn parse_path(path: &str, prefixes: &dyn Fn(&str) -> Option<String>) -> Result<Vec<Step>, String> {
    let body = path.strip_prefix('/').ok_or_else(|| format!("a path starts with `/` at the part's root (got `{path}`)"))?;
    body.split('/')
        .map(|seg| {
            let (name, index) = match seg.strip_suffix(']').and_then(|s| s.split_once('[')) {
                Some((n, i)) => (n, i.parse::<usize>().ok().filter(|i| *i >= 1).ok_or_else(|| format!("`{seg}`: an index is a whole number from 1"))?),
                None => (seg, 1),
            };
            let (p, l) = split(name);
            let uri = if p.is_empty() { String::new() } else { prefixes(p).ok_or_else(|| format!("`{seg}`: the prefix `{p}` is not one the schemas name"))? };
            Ok(Step { uri, local: l.to_string(), index })
        })
        .collect()
}

/// The path of `target` (found by its span) from `root`, with the prefixes `prefix_of` gives each namespace.
pub fn path_of(root: &Node, target_start: usize, prefix_of: &dyn Fn(&str) -> String) -> Option<String> {
    fn walk(n: &Node, at: usize, prefix_of: &dyn Fn(&str) -> String, out: &mut Vec<String>) -> bool {
        if n.start == at {
            return true;
        }
        let mut counts: HashMap<(&str, &str), usize> = HashMap::new();
        for c in n.elems() {
            let k = counts.entry((c.uri.as_str(), c.local.as_str())).or_insert(0);
            *k += 1;
            if c.start <= at && at < c.end {
                out.push(step_name(c, *k, prefix_of));
                return walk(c, at, prefix_of, out);
            }
        }
        false
    }
    let mut out = vec![step_name(root, 1, prefix_of)];
    walk(root, target_start, prefix_of, &mut out).then(|| format!("/{}", out.join("/")))
}

fn step_name(n: &Node, index: usize, prefix_of: &dyn Fn(&str) -> String) -> String {
    let p = prefix_of(&n.uri);
    let name = if p.is_empty() { n.local.clone() } else { format!("{p}:{}", n.local) };
    if index > 1 { format!("{name}[{index}]") } else { name }
}

/// The namespace declarations in force at `chain`'s last element (its ancestors' and its own), for parsing a
/// fragment that replaces it.
pub fn scope_of(chain: &[&Node]) -> Vec<(String, String)> {
    let mut m: Vec<(String, String)> = vec![];
    for n in chain {
        for (p, u) in &n.decls {
            m.retain(|(q, _)| q != p);
            m.push((p.clone(), u.clone()));
        }
    }
    m
}
