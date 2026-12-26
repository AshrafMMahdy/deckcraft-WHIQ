//! Whether the engine keeps what was written: after it reads the result and saves again, every element,
//! attribute and text of the written XML is still there (the engine may add what it always writes).

use crate::dom::{Child, Node};
use crate::schema::MC_NS;

/// `Err(what is lost)` when `saved` does not hold all of `written`.
pub fn contains(saved: &Node, written: &Node, path: &str) -> Result<(), String> {
    if saved.uri != written.uri || saved.local != written.local {
        return Err(format!("{path}: the engine writes `{}` where `{}` was written", saved.qname(), written.qname()));
    }
    for a in &written.attrs {
        if a.uri == MC_NS {
            continue;
        }
        let name = if a.prefix.is_empty() { a.local.clone() } else { format!("{}:{}", a.prefix, a.local) };
        match saved.attr(&a.uri, &a.local) {
            None => return Err(format!("{path}: the engine drops the attribute {name}=\"{}\"", a.value)),
            Some(v) if !same(v, &a.value) => return Err(format!("{path}: the engine writes {name}=\"{v}\" where \"{}\" was written", a.value)),
            _ => {}
        }
    }
    let wt: String = text(written);
    if !wt.trim().is_empty() && text(saved) != wt {
        return Err(format!("{path}: the engine writes the text \"{}\" where \"{}\" was written", text(saved), wt));
    }
    let mut it = saved.elems().peekable();
    let mut counts: std::collections::HashMap<(&str, &str), usize> = std::collections::HashMap::new();
    for w in written.elems() {
        let k = counts.entry((w.uri.as_str(), w.local.as_str())).or_insert(0);
        *k += 1;
        let wpath = format!("{path}/{}{}", w.qname(), if *k > 1 { format!("[{k}]") } else { String::new() });
        let mut found = None;
        let mut last_err = None;
        for s in it.by_ref() {
            if s.uri == w.uri && s.local == w.local {
                match contains(s, w, &wpath) {
                    Ok(()) => {
                        found = Some(());
                        break;
                    }
                    Err(e) => last_err = Some(e),
                }
            }
        }
        if found.is_none() {
            return Err(last_err.unwrap_or_else(|| format!("{wpath}: the engine drops this element")));
        }
    }
    Ok(())
}

fn text(n: &Node) -> String {
    n.children.iter().filter_map(|c| if let Child::Text(t) = c { Some(t.as_str()) } else { None }).collect()
}

/// Two attribute values that say the same: equal text, the same number, or the same boolean.
fn same(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let bool_of = |v: &str| match v {
        "1" | "true" | "on" | "t" => Some(true),
        "0" | "false" | "off" | "f" => Some(false),
        _ => None,
    };
    if let (Some(x), Some(y)) = (bool_of(a), bool_of(b)) {
        return x == y;
    }
    match (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}
