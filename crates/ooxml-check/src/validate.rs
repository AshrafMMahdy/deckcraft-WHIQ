//! The schema check of one part, as Office reads it: Markup Compatibility first (what Office ignores, which
//! alternative it takes), then each element's attributes and values and its children against its content model.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde_json::Value;

use crate::dom::{Child, Node, XML_NS};
use crate::schema::{Kind, MC_NS, Particle, Schema, Type};

/// One thing the schema does not allow: where (a path from the part's root) and what.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Issue {
    pub path: String,
    pub message: String,
}

/// The schema check of a whole part whose root must be of type `root`.
pub fn part(s: &Schema, root_node: &Node, root: usize) -> Vec<Issue> {
    let t = &s.types[root];
    let mut out = vec![];
    let path = format!("/{}", step(s, root_node, 1));
    if root_node.uri != t.uri || root_node.local != t.local {
        out.push(Issue { path, message: format!("the part's root must be `{}`, not `{}`", t.qname(), root_node.qname()) });
        return out;
    }
    let mut v = V { s, out: &mut out };
    v.element(root_node, root, &path, &Scope::root());
    // an alternative view of mc:AlternateContent meets what the first view met: each issue once
    let mut once = std::collections::HashSet::new();
    out.retain(|i| once.insert(i.clone()));
    out
}

#[derive(Clone)]
struct Scope {
    prefixes: HashMap<String, String>,
    ignorable: Vec<String>,
    process: Vec<(String, String)>,
}

impl Scope {
    fn root() -> Scope {
        Scope { prefixes: HashMap::new(), ignorable: vec![], process: vec![] }
    }
    /// This element's namespace declarations and Markup Compatibility attributes, for itself and below.
    fn enter(&self, n: &Node) -> Scope {
        let mut sc = self.clone();
        for (p, u) in &n.decls {
            sc.prefixes.insert(p.clone(), u.clone());
        }
        if let Some(list) = n.attr(MC_NS, "Ignorable") {
            for p in list.split_whitespace() {
                if let Some(u) = sc.prefixes.get(p) {
                    sc.ignorable.push(u.clone());
                }
            }
        }
        if let Some(list) = n.attr(MC_NS, "ProcessContent") {
            for q in list.split_whitespace() {
                if let Some((p, l)) = q.split_once(':')
                    && let Some(u) = sc.prefixes.get(p)
                {
                    sc.process.push((u.clone(), l.to_string()));
                }
            }
        }
        sc
    }
}

fn step(s: &Schema, n: &Node, index: usize) -> String {
    let p = s.prefix_of(&n.uri);
    let name = if p.is_empty() { n.local.clone() } else { format!("{p}:{}", n.local) };
    if index > 1 { format!("{name}[{index}]") } else { name }
}

fn name_of(s: &Schema, n: &Node) -> String {
    step(s, n, 1)
}

/// A child as Office sees it, with its path in the part.
struct Seen<'a> {
    node: &'a Node,
    path: String,
    scope: Scope,
    /// The mc:AlternateContent (its start) whose alternative gave this child.
    ac: Option<usize>,
}

struct V<'s, 'o> {
    s: &'s Schema,
    out: &'o mut Vec<Issue>,
}

impl V<'_, '_> {
    fn issue(&mut self, path: &str, message: String) {
        self.out.push(Issue { path: path.to_string(), message });
    }

    fn element(&mut self, n: &Node, ty: usize, path: &str, outer: &Scope) {
        let s = self.s;
        let t = &s.types[ty];
        let scope = outer.enter(n);
        self.attributes(n, t, path, &scope);
        // Office's view of the children: ignorable markup dropped, one alternative of each mc:AlternateContent
        let mut seen = vec![];
        let mut fallbacks = vec![];
        self.view(n, path, &scope, None, None, &mut seen, &mut fallbacks);
        let text: String = n.children.iter().filter_map(|c| if let Child::Text(t) = c { Some(t.as_str()) } else { None }).collect();
        match t.kind {
            Kind::Text => {
                for c in &seen {
                    self.issue(&c.path, format!("`{}` holds text only: no element is allowed in it", t.qname()));
                }
                if let Some(r) = t.text
                    && let Err(why) = check(&s.rules[r], &text)
                {
                    self.issue(path, format!("the text of `{}` is \"{}\": it must be {why}", t.qname(), text));
                }
            }
            Kind::Leaf => {
                for c in &seen {
                    self.issue(&c.path, format!("`{}` takes no child element", t.qname()));
                }
                if !text.trim().is_empty() {
                    self.issue(path, format!("`{}` takes no text (it has \"{}\")", t.qname(), text.trim()));
                }
            }
            Kind::Node => {
                if !text.trim().is_empty() {
                    self.issue(path, format!("`{}` takes elements, not text (it has \"{}\")", t.qname(), text.trim()));
                }
                let seen = self.unplaced(t, seen);
                self.children(t, ty, path, &seen);
                // every other alternative in its place: the fallback (Office versions without the chosen one) and each
                // further mc:Choice Office understands
                for (ac, i) in fallbacks {
                    let mut seen2 = vec![];
                    let mut ignore = vec![];
                    self.view(n, path, &scope, Some((ac, i)), None, &mut seen2, &mut ignore);
                    let seen2 = self.unplaced(t, seen2);
                    self.children_only(t, ty, path, &seen2, ac);
                }
            }
        }
    }

    fn attributes(&mut self, n: &Node, t: &Type, path: &str, scope: &Scope) {
        let s = self.s;
        for a in &n.attrs {
            if a.uri == MC_NS {
                self.compat(a, path, scope);
                continue;
            }
            let def = t.attrs.iter().find(|d| d.uri == a.uri && d.local == a.local);
            if a.uri == XML_NS && def.is_none() {
                continue;
            }
            if !s.understood(&a.uri) {
                if !scope.ignorable.contains(&a.uri) {
                    self.issue(
                        path,
                        format!(
                            "the attribute `{}:{}` is in a namespace Office does not read ({}) and is not marked ignorable (mc:Ignorable)",
                            a.prefix, a.local, a.uri
                        ),
                    );
                }
                continue;
            }
            let shown = if a.prefix.is_empty() { a.local.clone() } else { format!("{}:{}", a.prefix, a.local) };
            let Some(def) = def else {
                // Microsoft's extension markup in a namespace the part marks ignorable, where the SDK's data does not
                // place it (Word's w15/w16 attributes on numbering, for one): what Office writes itself, not refused
                if s.is_extension(&a.uri) && scope.ignorable.contains(&a.uri) {
                    continue;
                }
                let takes: Vec<String> = t.attrs.iter().map(|d| attr_name(s, &d.uri, &d.local)).collect();
                self.issue(
                    path,
                    format!(
                        "`{}` has no attribute `{shown}`; {}",
                        t.qname(),
                        if takes.is_empty() { "it takes none".to_string() } else { format!("it takes: {}", takes.join(", ")) }
                    ),
                );
                continue;
            };
            if let Err(why) = check(&s.rules[def.rule], &a.value) {
                self.issue(path, format!("`{shown}` is \"{}\": it must be {why}", a.value));
            }
        }
        for d in t.attrs.iter().filter(|d| d.required) {
            if n.attr(&d.uri, &d.local).is_none() {
                self.issue(path, format!("`{}` needs the attribute `{}`", t.qname(), attr_name(s, &d.uri, &d.local)));
            }
        }
    }

    /// A Markup Compatibility attribute, by its rules (ECMA-376 Part 3): every prefix it names is declared,
    /// mc:ProcessContent names ignorable namespaces only, and mc:MustUnderstand only namespaces Office reads.
    fn compat(&mut self, a: &crate::dom::Attr, path: &str, scope: &Scope) {
        let s = self.s;
        let prefixes: Vec<&str> = match a.local.as_str() {
            "Ignorable" | "MustUnderstand" => a.value.split_whitespace().collect(),
            "ProcessContent" | "PreserveElements" | "PreserveAttributes" => {
                a.value.split_whitespace().filter_map(|q| q.split_once(':').map(|x| x.0)).collect()
            }
            other => {
                self.issue(
                    path,
                    format!("`mc:{other}` is not a Markup Compatibility attribute (they are mc:Ignorable, mc:ProcessContent, mc:MustUnderstand, mc:PreserveElements and mc:PreserveAttributes)"),
                );
                return;
            }
        };
        for p in prefixes {
            let Some(u) = scope.prefixes.get(p) else {
                self.issue(path, format!("mc:{} names `{p}`, a prefix no xmlns declares here: Markup Compatibility (ECMA-376 Part 3) requires each prefix it names to be declared, and a file that breaks it is not conformant", a.local));
                continue;
            };
            if a.local == "MustUnderstand" && !s.understood(u) {
                self.issue(path, format!("mc:MustUnderstand names `{p}`, a namespace Office does not read: under Markup Compatibility a reader that does not understand it treats the file as an error"));
            }
            if a.local == "ProcessContent" && !scope.ignorable.contains(u) {
                self.issue(path, format!("mc:ProcessContent names `{p}`, which mc:Ignorable does not list here: Markup Compatibility (ECMA-376 Part 3) allows it for ignorable namespaces only, and a file that breaks it is not conformant"));
            }
        }
    }

    /// Office's view of `n`'s children: elements of namespaces it does not read are dropped when marked
    /// ignorable (or replaced by their children under mc:ProcessContent), and each mc:AlternateContent gives its
    /// first understood mc:Choice — or, for `select` (the mc:AlternateContent and its child), that alternative.
    #[allow(clippy::too_many_arguments)]
    fn view<'a>(
        &mut self,
        n: &'a Node,
        path: &str,
        scope: &Scope,
        select: Option<(usize, usize)>,
        origin: Option<usize>,
        seen: &mut Vec<Seen<'a>>,
        acs: &mut Vec<(usize, usize)>,
    ) {
        let s = self.s;
        let mut counts: HashMap<(&str, &str), usize> = HashMap::new();
        for c in n.elems() {
            let k = counts.entry((c.uri.as_str(), c.local.as_str())).or_insert(0);
            *k += 1;
            let cpath = format!("{path}/{}", step(s, c, *k));
            if c.uri == MC_NS {
                if c.local != "AlternateContent" {
                    self.issue(&cpath, format!("`mc:{}` stands only inside mc:AlternateContent", c.local));
                    continue;
                }
                let inner = scope.enter(c);
                let mut chosen = None;
                let mut fallback = None;
                let mut choices = 0;
                for (i, alt) in c.elems().enumerate() {
                    let apath = format!("{cpath}/{}", step(s, alt, 1 + c.elems().take(i).filter(|x| x.local == alt.local).count()));
                    match alt.local.as_str() {
                        "Choice" if alt.uri == MC_NS => {
                            choices += 1;
                            if fallback.is_some() {
                                self.issue(&apath, "an mc:Choice stands after the mc:Fallback: every mc:Choice comes first, the one mc:Fallback last".into());
                            }
                            let sc = inner.enter(alt);
                            let req = alt.attr("", "Requires").unwrap_or("");
                            if req.trim().is_empty() {
                                self.issue(&apath, "mc:Choice needs Requires (the prefixes of the namespaces its content uses)".into());
                            }
                            for p in req.split_whitespace() {
                                if !sc.prefixes.contains_key(p) {
                                    self.issue(&apath, format!("mc:Choice Requires `{p}`, a prefix no xmlns declares here: Markup Compatibility (ECMA-376 Part 3) requires each prefix it names to be declared, and a file that breaks it is not conformant"));
                                }
                            }
                            let ok = !req.trim().is_empty() && req.split_whitespace().all(|p| sc.prefixes.get(p).is_some_and(|u| s.understood(u)));
                            if ok {
                                // Office takes the first it understands; every other one it understands is checked too, in
                                // its place, so that no alternative is kept that Office would refuse where it is taken
                                if chosen.is_none() {
                                    chosen = Some((alt, apath, sc));
                                } else if select.is_none() {
                                    acs.push((c.start, i));
                                }
                            }
                        }
                        "Fallback" if alt.uri == MC_NS => {
                            if fallback.is_some() {
                                self.issue(&apath, "mc:AlternateContent holds one mc:Fallback at most".into());
                            } else {
                                if chosen.is_some() && select.is_none() {
                                    acs.push((c.start, i));
                                }
                                fallback = Some((alt, apath, inner.enter(alt)));
                            }
                        }
                        _ => self.issue(&apath, format!("mc:AlternateContent holds mc:Choice and mc:Fallback only, not `{}`", name_of(s, alt))),
                    }
                }
                if choices == 0 {
                    self.issue(&cpath, "mc:AlternateContent needs at least one mc:Choice".into());
                }
                let take = match select {
                    Some((ac, i)) if ac == c.start => c.elems().nth(i).map(|alt| {
                        let apath = format!("{cpath}/{}", step(s, alt, 1 + c.elems().take(i).filter(|x| x.local == alt.local).count()));
                        let sc = inner.enter(alt);
                        (alt, apath, sc)
                    }),
                    _ => chosen.or(fallback),
                };
                if let Some((alt, apath, sc)) = take {
                    self.view(alt, &apath, &sc, select, Some(c.start), seen, acs);
                }
                continue;
            }
            if !s.understood(&c.uri) {
                if scope.ignorable.contains(&c.uri) {
                    if scope.process.iter().any(|(u, l)| *u == c.uri && (l == "*" || *l == c.local)) {
                        let sc = scope.enter(c);
                        self.view(c, &cpath, &sc, select, origin, seen, acs);
                    }
                } else {
                    // only an xsd:any (an extension list) may take it: the content model decides
                    seen.push(Seen { node: c, path: cpath, scope: scope.clone(), ac: origin });
                }
                continue;
            }
            seen.push(Seen { node: c, path: cpath, scope: scope.clone(), ac: origin });
        }
    }

    /// Extension elements (an ignorable Microsoft namespace) this type's content model does not name, where the
    /// SDK's data has a gap: another type of the same element names it (the data has two types for one element and
    /// gives the extension to one: w14:ligatures in the run properties of Word's document defaults), or no content
    /// model names it at all (xr:revisionPtr, which Excel writes in every workbook). They are checked by their own
    /// type, not placed. An extension the data places, but under other elements only (p14:creationId in a:rPr), is
    /// placed by the content model like any other element, and refused there.
    fn unplaced<'a>(&mut self, t: &Type, seen: Vec<Seen<'a>>) -> Vec<Seen<'a>> {
        let s = self.s;
        let mut names = vec![];
        if let Some(p) = &t.particle {
            names_in(s, p, &mut names);
        }
        let elsewhere = s.placed.get(&(t.uri.clone(), t.local.clone()));
        let (keep, extra): (Vec<Seen>, Vec<Seen>) = seen.into_iter().partition(|c| {
            let name = (c.node.uri.clone(), c.node.local.clone());
            !(s.is_extension(&c.node.uri)
                && c.scope.ignorable.contains(&c.node.uri)
                && !names.contains(&name)
                && (elsewhere.is_some_and(|e| e.contains(&name)) || !s.anywhere.contains(&name)))
        });
        for c in &extra {
            self.lax(c);
        }
        keep
    }

    fn children(&mut self, t: &Type, ty: usize, path: &str, seen: &[Seen]) {
        let assign = self.content(t, ty, path, seen);
        for (i, c) in seen.iter().enumerate() {
            match assign.get(i).copied().flatten() {
                Some(Hit::Type(ct)) => self.element(c.node, ct, &c.path, &c.scope),
                Some(Hit::Any) => self.lax(c),
                None => {}
            }
        }
    }

    /// The fallback view of one mc:AlternateContent: the content model again, and the fallback's own elements.
    fn children_only(&mut self, t: &Type, ty: usize, path: &str, seen: &[Seen], ac: usize) {
        let assign = self.content(t, ty, path, seen);
        for (i, c) in seen.iter().enumerate() {
            if c.ac != Some(ac) {
                continue;
            }
            match assign.get(i).copied().flatten() {
                Some(Hit::Type(ct)) => self.element(c.node, ct, &c.path, &c.scope),
                Some(Hit::Any) => self.lax(c),
                None => {}
            }
        }
    }

    /// An element an xsd:any let in: checked by its own type when the schemas know it.
    fn lax(&mut self, c: &Seen) {
        let s = self.s;
        let Some(cands) = s.global.get(&(c.node.uri.clone(), c.node.local.clone())) else { return };
        let mut first: Option<Vec<Issue>> = None;
        for &ct in cands {
            let mut tmp = vec![];
            V { s, out: &mut tmp }.element(c.node, ct, &c.path, &c.scope);
            if tmp.is_empty() {
                return;
            }
            first.get_or_insert(tmp);
        }
        self.out.extend(first.unwrap_or_default());
    }

    /// Matches the children with the content model; each child's type, or the issue where they part.
    fn content(&mut self, t: &Type, _ty: usize, path: &str, seen: &[Seen]) -> Vec<Option<Hit>> {
        let s = self.s;
        let nodes: Vec<&Node> = seen.iter().map(|c| c.node).collect();
        let Some(p) = &t.particle else {
            if !t.extra.is_empty() {
                return nodes
                    .iter()
                    .zip(seen)
                    .map(|(n, c)| {
                        let hit = t.extra.iter().find(|&&x| s.types[x].uri == n.uri && s.types[x].local == n.local).map(|&x| Hit::Type(x));
                        if hit.is_none() {
                            self.issue(&c.path, format!("`{}` takes no `{}`", t.qname(), name_of(s, n)));
                        }
                        hit
                    })
                    .collect();
            }
            for c in seen {
                self.issue(&c.path, format!("`{}` takes no child element", t.qname()));
            }
            return vec![None; seen.len()];
        };
        let mut m = Matcher { s, cs: &nodes, target: &t.uri, assign: vec![None; nodes.len()], far: 0, expect: vec![] };
        let end = m.occ(p, 0);
        let len = nodes.len();
        let at = match end {
            Some(e) if e == len => return m.assign,
            Some(e) => e.max(m.far),
            None => m.far,
        };
        let mut expect = if at == m.far { m.expect.clone() } else { vec![] };
        expect.sort();
        expect.dedup();
        let allowed = if expect.is_empty() { String::new() } else { format!("; the schema allows {} there", list(&expect)) };
        let after = if at == 0 { format!("first in `{}`", t.qname()) } else { format!("after `{}`", name_of(s, nodes[at - 1])) };
        if at < len && !s.understood(&nodes[at].uri) {
            self.issue(
                &seen[at].path,
                format!(
                    "`{}` is in a namespace Office does not read ({}) and is not marked ignorable (mc:Ignorable on an ancestor); only an extension list (extLst/ext) takes elements of other namespaces",
                    nodes[at].qname(),
                    nodes[at].uri
                ),
            );
        } else if at < len {
            self.issue(&seen[at].path, format!("`{}` is not allowed here ({after}){allowed}", name_of(s, nodes[at])));
        } else {
            self.issue(path, format!("`{}` is missing an element {after}{allowed}", t.qname()));
        }
        m.assign
    }
}

fn names_in(s: &Schema, p: &Particle, out: &mut Vec<(String, String)>) {
    match p {
        Particle::Elem { ty, .. } => out.push((s.types[*ty].uri.clone(), s.types[*ty].local.clone())),
        Particle::Any { .. } => {}
        Particle::Seq { items, .. } | Particle::Choice { items, .. } | Particle::All { items, .. } | Particle::Group { items, .. } => {
            for i in items {
                names_in(s, i, out);
            }
        }
    }
}

fn attr_name(s: &Schema, uri: &str, local: &str) -> String {
    let p = s.prefix_of(uri);
    if p.is_empty() {
        local.to_string()
    } else if uri == XML_NS {
        format!("xml:{local}")
    } else {
        format!("{p}:{local}")
    }
}

fn list(xs: &[String]) -> String {
    match xs.len() {
        0 => String::new(),
        1 => format!("`{}`", xs[0]),
        _ => {
            let (last, rest) = xs.split_last().unwrap_or((&xs[0], &[]));
            format!("{} or `{last}`", rest.iter().map(|x| format!("`{x}`")).collect::<Vec<_>>().join(", "))
        }
    }
}


#[derive(Clone, Copy, Debug)]
enum Hit {
    Type(usize),
    Any,
}

struct Matcher<'a> {
    s: &'a Schema,
    cs: &'a [&'a Node],
    target: &'a str,
    assign: Vec<Option<Hit>>,
    far: usize,
    expect: Vec<String>,
}

impl Matcher<'_> {
    fn miss(&mut self, pos: usize, what: String) {
        if pos > self.far {
            self.far = pos;
            self.expect.clear();
        }
        if pos == self.far {
            self.expect.push(what);
        }
    }

    fn occ(&mut self, p: &Particle, pos: usize) -> Option<usize> {
        let (lo, hi) = p.occurs();
        let mut at = pos;
        let mut n = 0u64;
        while hi == 0 || n < hi {
            match self.once(p, at) {
                Some(q) if q > at => {
                    at = q;
                    n += 1;
                }
                _ => break,
            }
        }
        if n < lo && !self.nullable(p) { None } else { Some(at) }
    }

    fn once(&mut self, p: &Particle, pos: usize) -> Option<usize> {
        match p {
            Particle::Elem { ty, .. } => {
                let t = &self.s.types[*ty];
                match self.cs.get(pos) {
                    Some(c) if c.uri == t.uri && c.local == t.local => {
                        self.assign[pos] = Some(Hit::Type(*ty));
                        Some(pos + 1)
                    }
                    _ => {
                        self.miss(pos, t.qname());
                        None
                    }
                }
            }
            Particle::Any { ns, .. } => match self.cs.get(pos) {
                Some(c) if any_ok(ns, &c.uri, self.target) => {
                    self.assign[pos] = Some(Hit::Any);
                    Some(pos + 1)
                }
                _ => {
                    self.miss(pos, "an element of another namespace".into());
                    None
                }
            },
            Particle::Seq { items, .. } | Particle::Group { items, .. } => {
                let mut at = pos;
                for it in items {
                    at = self.occ(it, at)?;
                }
                Some(at)
            }
            Particle::Choice { items, .. } => {
                for it in items {
                    if let Some(q) = self.occ(it, pos)
                        && q > pos
                    {
                        return Some(q);
                    }
                }
                if items.iter().any(|i| self.nullable(i)) { Some(pos) } else { None }
            }
            Particle::All { items, .. } => {
                let mut used = vec![false; items.len()];
                let mut at = pos;
                loop {
                    let mut hit = false;
                    for (i, it) in items.iter().enumerate() {
                        if used[i] {
                            continue;
                        }
                        if let Some(q) = self.once(it, at) {
                            used[i] = true;
                            at = q;
                            hit = true;
                            break;
                        }
                    }
                    if !hit {
                        break;
                    }
                }
                for (i, it) in items.iter().enumerate() {
                    if !used[i] && !self.nullable(it) {
                        if let Particle::Elem { ty, .. } = it {
                            let q = self.s.types[*ty].qname();
                            self.miss(at, q);
                        }
                        return None;
                    }
                }
                Some(at)
            }
        }
    }

    fn nullable(&self, p: &Particle) -> bool {
        if p.occurs().0 == 0 {
            return true;
        }
        match p {
            Particle::Elem { .. } | Particle::Any { .. } => false,
            Particle::Seq { items, .. } | Particle::Group { items, .. } | Particle::All { items, .. } => items.iter().all(|i| self.nullable(i)),
            Particle::Choice { items, .. } => items.iter().any(|i| self.nullable(i)),
        }
    }
}

fn any_ok(ns: &str, uri: &str, target: &str) -> bool {
    match ns {
        "##any" | "" => true,
        "##other" => !uri.is_empty() && uri != target,
        "##local" => uri.is_empty(),
        "##targetNamespace" => uri == target,
        list => list.split_whitespace().any(|x| x == uri || (x == "##targetNamespace" && uri == target) || (x == "##local" && uri.is_empty())),
    }
}

// ---- values ----

/// Checks a value against a rule; on failure, what it must be.
pub fn check(rule: &Value, v: &str) -> Result<(), String> {
    let t = rule["t"].as_str().unwrap_or("s");
    if !kind_ok(rule, t, v) || !checks_ok(rule, t, v) {
        return Err(describe(rule));
    }
    if let Some(groups) = rule["g"].as_array() {
        for g in groups {
            let alts = g.as_array().map(Vec::as_slice).unwrap_or(&[]);
            if !alts.iter().any(|a| check(a, v).is_ok()) {
                return Err(alts.iter().map(describe).collect::<Vec<_>>().join(", or "));
            }
        }
    }
    Ok(())
}

fn int_bound(v: &Value) -> Option<i128> {
    v.as_i64().map(i128::from).or_else(|| v.as_u64().map(i128::from)).or_else(|| v.as_f64().map(|f| f as i128))
}

fn kind_ok(rule: &Value, t: &str, v: &str) -> bool {
    match t {
        "s" => true,
        "bool" => matches!(v, "true" | "false" | "1" | "0"),
        "onoff" => matches!(v, "true" | "false" | "on" | "off" | "1" | "0"),
        "tf" => matches!(v, "t" | "f" | "true" | "false"),
        "tfb" => matches!(v, "t" | "f" | "true" | "false" | ""),
        "e" => rule["v"].as_array().is_some_and(|vs| vs.iter().any(|x| x.as_str() == Some(v))),
        "i" => {
            let Some(n) = parse_int(v) else { return false };
            rule.get("lo").and_then(int_bound).is_none_or(|lo| n >= lo) && rule.get("hi").and_then(int_bound).is_none_or(|hi| n <= hi)
        }
        "f" => parse_f64(v).is_some_and(|x| {
            rule.get("lo").and_then(Value::as_f64).is_none_or(|lo| x >= lo) && rule.get("hi").and_then(Value::as_f64).is_none_or(|hi| x <= hi)
        }),
        "dec" => re(r"^[+-]?(\d+(\.\d*)?|\.\d+)$").is_match(v.trim()),
        "dt" => re(r"^-?\d{4,}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})?$").is_match(v.trim()),
        "hex" => v.len() % 2 == 0 && v.chars().all(|c| c.is_ascii_hexdigit()),
        "b64" => {
            let s: String = v.chars().filter(|c| !c.is_whitespace()).collect();
            s.len() % 4 == 0 && re(r"^[A-Za-z0-9+/]*={0,2}$").is_match(&s)
        }
        "list" => v.split_whitespace().all(|x| check(&rule["of"], x).is_ok()),
        _ => true,
    }
}

fn parse_int(v: &str) -> Option<i128> {
    let s = v.trim();
    let s = s.strip_prefix('+').unwrap_or(s);
    if s.is_empty() || !s.trim_start_matches('-').chars().all(|c| c.is_ascii_digit()) || s.trim_start_matches('-').is_empty() {
        return None;
    }
    s.parse::<i128>().ok()
}

fn parse_f64(v: &str) -> Option<f64> {
    match v.trim() {
        "INF" => Some(f64::INFINITY),
        "-INF" => Some(f64::NEG_INFINITY),
        "NaN" => Some(f64::NAN),
        s if re(r"^[+-]?(\d+(\.\d*)?|\.\d+)([eE][+-]?\d+)?$").is_match(s) => s.parse().ok(),
        _ => None,
    }
}

fn length(t: &str, v: &str) -> usize {
    match t {
        "hex" => v.len() / 2,
        "b64" => {
            let s: String = v.chars().filter(|c| !c.is_whitespace()).collect();
            (s.len() / 4) * 3 - s.chars().rev().take_while(|c| *c == '=').count()
        }
        _ => v.chars().count(),
    }
}

fn checks_ok(rule: &Value, t: &str, v: &str) -> bool {
    let num = || parse_f64(v).or_else(|| parse_int(v).map(|i| i as f64));
    let n = |k: &str| rule.get(k).and_then(Value::as_f64);
    let u = |k: &str| rule.get(k).and_then(Value::as_u64).map(|x| x as usize);
    if u("len").is_some_and(|l| length(t, v) != l) {
        return false;
    }
    if u("minlen").is_some_and(|l| length(t, v) < l) || u("maxlen").is_some_and(|l| length(t, v) > l) {
        return false;
    }
    if let Some(p) = rule.get("pat").and_then(Value::as_str)
        && !pattern(p).is_match(v)
    {
        return false;
    }
    if rule["tok"] == true && (v.starts_with(' ') || v.ends_with(' ') || v.contains("  ") || v.contains(['\t', '\n', '\r'])) {
        return false;
    }
    if (rule["nc"] == true || rule["id"] == true) && !re(r"^[\p{L}_][\p{L}\p{N}._\-\p{M}]*$").is_match(v) {
        return false;
    }
    if rule["qn"] == true && !re(r"^([\p{L}_][\p{L}\p{N}._\-\p{M}]*:)?[\p{L}_][\p{L}\p{N}._\-\p{M}]*$").is_match(v) {
        return false;
    }
    for (k, ok) in [("min", 0), ("max", 1), ("xmin", 2), ("xmax", 3)] {
        if let Some(b) = n(k) {
            let Some(x) = num() else { return false };
            let pass = match ok {
                0 => x >= b,
                1 => x <= b,
                2 => x > b,
                _ => x < b,
            };
            if !pass {
                return false;
            }
        }
    }
    if rule["pos"] == true && num().is_none_or(|x| x <= 0.0) {
        return false;
    }
    if rule["nonneg"] == true && num().is_none_or(|x| x < 0.0) {
        return false;
    }
    true
}

/// What a value of this rule must be, in words.
pub fn describe(rule: &Value) -> String {
    let t = rule["t"].as_str().unwrap_or("s");
    let mut base = match t {
        "bool" => "true or false (1 or 0)".to_string(),
        "onoff" => "on, off, true, false, 1 or 0".to_string(),
        "tf" => "t, f, true or false".to_string(),
        "tfb" => "t, f, true, false or empty".to_string(),
        "e" => {
            let vs: Vec<&str> = rule["v"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            format!("one of: {}", vs.join(", "))
        }
        "i" => match (rule.get("lo").and_then(int_bound), rule.get("hi").and_then(int_bound)) {
            (Some(lo), Some(hi)) => format!("a whole number from {lo} to {hi}"),
            (Some(lo), None) => format!("a whole number of at least {lo}"),
            (None, Some(hi)) => format!("a whole number of at most {hi}"),
            _ => "a whole number".to_string(),
        },
        "f" => "a number".to_string(),
        "dec" => "a decimal number".to_string(),
        "dt" => "a date and time (2026-12-26T10:00:00Z)".to_string(),
        "hex" => "hexadecimal (pairs of 0-9, A-F)".to_string(),
        "b64" => "base64".to_string(),
        "list" => format!("a space-separated list of {}", describe(&rule["of"])),
        _ => "text".to_string(),
    };
    let mut more = vec![];
    if let Some(l) = rule.get("len").and_then(Value::as_u64) {
        more.push(format!("{l} {} long", if t == "hex" || t == "b64" { "bytes" } else { "characters" }));
    }
    if let Some(l) = rule.get("minlen").and_then(Value::as_u64).filter(|l| *l > 0) {
        more.push(format!("at least {l} characters"));
    }
    if let Some(l) = rule.get("maxlen").and_then(Value::as_u64) {
        more.push(format!("at most {l} characters"));
    }
    if let Some(p) = rule.get("pat").and_then(Value::as_str) {
        more.push(format!("matching {p}"));
    }
    for (k, w) in [("min", "at least"), ("max", "at most"), ("xmin", "more than"), ("xmax", "less than")] {
        if let Some(b) = rule.get(k).and_then(|x| x.as_i64().map(|i| i.to_string()).or_else(|| x.as_f64().map(|f| f.to_string()))) {
            more.push(format!("{w} {b}"));
        }
    }
    if rule["pos"] == true {
        more.push("above 0".into());
    }
    if rule["nonneg"] == true {
        more.push("0 or more".into());
    }
    if rule["tok"] == true {
        more.push("with no leading, trailing or double spaces".into());
    }
    if rule["nc"] == true || rule["id"] == true {
        more.push("a name (a letter or _ first, no spaces or colons)".into());
    }
    if !more.is_empty() {
        base = format!("{base}, {}", more.join(", "));
    }
    base
}

fn re(p: &'static str) -> &'static regex::Regex {
    pattern_cached(p, false)
}

/// An XSD pattern, anchored as XSD reads it (the whole value).
fn pattern(p: &str) -> &'static regex::Regex {
    pattern_cached(p, true)
}

fn pattern_cached(p: &str, anchor: bool) -> &'static regex::Regex {
    static CACHE: OnceLock<std::sync::Mutex<HashMap<(String, bool), &'static regex::Regex>>> = OnceLock::new();
    let m = CACHE.get_or_init(Default::default);
    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
    g.entry((p.to_string(), anchor)).or_insert_with(|| {
        let src = if anchor { format!("^(?:{p})$") } else { p.to_string() };
        // every pattern is the crate's own or the schema data's, and the tests compile each one
        Box::leak(Box::new(regex::Regex::new(&src).expect("ooxml-check: a schema pattern that does not compile")))
    })
}
