//! WHIQ: theme adoption from a company template, with its masters and layouts (Design ▸ Themes ▸ Browse for Themes).

use std::sync::Arc;

use deckcraft_model::{LayoutId, LayoutType, Presentation, Shape};
use serde_json::{Value, json};

use super::*;
use crate::{EngineError, Result, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "design.adoptTemplate",
        "Use Company Template",
        ["Design", "Themes"],
        None,
        "{path} — take the theme (colours, fonts), masters and layouts of a .pptx/.potx; each slide moves to the template layout of the same kind",
        has_doc,
        adopt_template
    )]
}

// ── design.adoptTemplate ────────────────────────────────────────────────────────────────────

fn adopt_template(s: &mut Session, p: &Value) -> Result<Value> {
    let path = str_param(p, "path").ok_or_else(|| bad("design.adoptTemplate", "missing `path` (a .pptx or .potx)"))?;
    let bytes = crate::io::read_file(path).map_err(EngineError::Other)?;
    if !deckcraft_pptx::sniff(&bytes) {
        return Err(bad("design.adoptTemplate", format!("{path}: not a .pptx or .potx file")));
    }
    let tpl = super::file::open_presentation(path, &bytes)?;
    if tpl.masters.is_empty() {
        return Err(bad("design.adoptTemplate", format!("{path} has no slide master")));
    }
    let mut moved = 0usize;
    s.edit(|doc, _| {
        // Ids from the template are moved past the deck's so nothing collides.
        let mut tpl = tpl;
        let offset = doc.next_id.max(1);
        renumber(&mut tpl, offset).ok_or_else(|| bad("design.adoptTemplate", NO_ID_SPACE))?;
        // Media the template's masters use come along (its slides' do not).
        tpl.slides.clear();
        let used = crate::media_refs::presentation_media(&tpl);
        let mut media_map: Vec<(deckcraft_model::MediaId, deckcraft_model::MediaId)> = vec![];
        for m in tpl.media.iter().filter(|m| used.contains(&m.id)) {
            if let Some(id) = doc.adopt_media(m) {
                media_map.push((m.id, id));
            }
        }
        for master in &mut tpl.masters {
            crate::media_refs::visit_mut::master(Arc::make_mut(master), &mut |id: &mut deckcraft_model::MediaId| {
                if let Some((_, n)) = media_map.iter().find(|(o, _)| o == id) {
                    *id = *n;
                }
            });
        }
        let new_layouts: Vec<(LayoutId, LayoutType, String)> =
            tpl.masters.iter().flat_map(|m| m.layouts.iter().map(|l| (l.id, l.kind, l.name.clone()))).collect();
        let old_kinds: std::collections::HashMap<LayoutId, (LayoutType, String)> =
            doc.masters.iter().flat_map(|m| m.layouts.iter().map(|l| (l.id, (l.kind, l.name.clone())))).collect();
        let pick = |kind: LayoutType, name: &str| -> LayoutId {
            new_layouts
                .iter()
                .find(|(_, k, _)| *k == kind && kind != LayoutType::Custom)
                .or_else(|| new_layouts.iter().find(|(_, _, n)| n.eq_ignore_ascii_case(name)))
                .or_else(|| new_layouts.iter().find(|(_, k, _)| *k == LayoutType::TitleAndContent))
                .or_else(|| new_layouts.first())
                .map(|(id, _, _)| *id)
                .unwrap_or_default()
        };
        for sl in &mut doc.slides {
            let (kind, name) = old_kinds.get(&sl.layout).cloned().unwrap_or((LayoutType::TitleAndContent, String::new()));
            Arc::make_mut(sl).layout = pick(kind, &name);
            moved += 1;
        }
        doc.masters = tpl.masters;
        doc.next_id = doc.next_id.max(tpl.next_id);
        doc.fix_next_id();
        Ok(())
    })?;
    let st = s.doc()?;
    Ok(json!({
        "slides": moved,
        "theme": st.doc.masters.first().map(|m| m.theme.name.clone()),
        "layouts": st.doc.masters.iter().flat_map(|m| m.layouts.iter().map(|l| l.name.clone())).collect::<Vec<_>>(),
    }))
}

/// Shift every id of `p`'s masters and layouts (and media) by `offset`. `None` when ids overflow.
fn renumber(p: &mut Presentation, offset: u32) -> Option<()> {
    let bump = |v: &mut u32| -> Option<()> {
        *v = v.checked_add(offset)?;
        Some(())
    };
    let mut layout_map = std::collections::HashMap::new();
    for m in &mut p.masters {
        let m = Arc::make_mut(m);
        bump(&mut m.id.0)?;
        for l in &mut m.layouts {
            let old = l.id;
            bump(&mut l.id.0)?;
            layout_map.insert(old, l.id);
            renumber_shapes(&mut l.shapes, offset)?;
        }
        renumber_shapes(&mut m.shapes, offset)?;
    }
    p.next_id = p.next_id.checked_add(offset)?;
    Some(())
}

fn renumber_shapes(shapes: &mut [Shape], offset: u32) -> Option<()> {
    for s in shapes {
        s.id.0 = s.id.0.checked_add(offset)?;
        if let Some(kids) = s.children_mut() {
            renumber_shapes(kids, offset)?;
        }
    }
    Some(())
}
