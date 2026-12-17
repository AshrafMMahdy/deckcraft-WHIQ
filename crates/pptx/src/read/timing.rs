//! Slide transitions (`p:transition`) and animations (`p:timing`).

use deckcraft_model::Shape;
use deckcraft_model::anim::{AnimClass, AnimStart, Animation, TextBuild, Transition};

use super::shapes::IdCtx;
use super::{Imp, Part, dml};
use crate::maps;
use crate::xml::El;

fn ms_attr(e: &El, name: &str) -> Option<u32> {
    let v = e.attr(name)?.trim();
    if v == "indefinite" {
        return None;
    }
    // (item 76: the file format's whole range, 0 to 4,294,967,295 ms (`ST_TLTime`) — it was cut to 24 hours; a value outside it, which
    // only a damaged file has, is read at the nearest end and said)
    let v = v.parse::<f64>().ok().filter(|v| v.is_finite())?;
    let max = f64::from(u32::MAX);
    if !(0.0..=max).contains(&v) {
        deckcraft_geom::limits::hit("pptx-time", || format!("a time of {v} ms in the file was read as {} ms: the format's times run 0 to 4,294,967,295 ms", v.clamp(0.0, max)));
    }
    Some(v.clamp(0.0, max) as u32)
}

pub fn transition(imp: &mut Imp, part: &Part, t: &El) -> Option<Transition> {
    let effect = t.elements().find(|e| !matches!(e.local(), "sndAc" | "extLst"));
    let mut tr = Transition { advance_on_click: t.bool("advClick").unwrap_or(true), advance_after_ms: ms_attr(t, "advTm"), ..Default::default() };
    match effect.and_then(maps::transition_from_xml) {
        Some((k, o)) => {
            tr.kind = k;
            tr.option = o;
        }
        None => match effect {
            Some(e) => {
                tr.kind = e.local().to_string();
                tr.raw = Some(part.keep(t));
            }
            None => tr.kind = "none".into(),
        },
    }
    let default_dur = deckcraft_model::anim::TRANSITIONS.iter().find(|x| x.0 == tr.kind).map(|x| x.3).unwrap_or(1000);
    // `spd` defaults to "fast" in the schema; PowerPoint omits both attributes for 0.5 s.
    tr.duration_ms = ms_attr(t, "dur").unwrap_or(match t.attr("spd") {
        Some("med") => 750,
        Some("slow") => default_dur.max(1000),
        _ => 500,
    });
    if let Some(snd) = t.path(&["sndAc", "stSnd", "snd"]) {
        tr.sound = dml::media_ref(imp, part, snd);
        tr.sound_loop = t.path(&["sndAc", "stSnd"]).and_then(|s| s.attr("loop")).is_some_and(|v| v == "1" || v == "true");
    }
    tr.stop_sound = t.path(&["sndAc", "endSnd"]).is_some();
    if tr.kind == "none" && tr.advance_on_click && tr.advance_after_ms.is_none() && tr.sound.is_none() && !tr.stop_sound {
        return None;
    }
    Some(tr)
}

struct Found<'a> {
    ctn: &'a El,
    trigger: Option<u32>,
}

// AGREED LIMIT (owner, 2026-11-28): 64 levels of a slide's timing tree read — deeper effects are left out and said — why: item 26 rule 5,
// "Timers, memory, and safety - agreed" (classified in item 76) — necessary against a hostile file (the walk recurses).
const TIMING_DEPTH: usize = 64;

fn collect<'a>(e: &'a El, trigger: Option<u32>, out: &mut Vec<Found<'a>>, depth: usize) {
    // (item 76: every effect is read — it was the first 10,000)
    if depth > TIMING_DEPTH {
        deckcraft_geom::limits::hit("pptx-timing-depth", || format!("animation effects nested deeper than {TIMING_DEPTH} levels in a slide's timing were left out (a bound against damaged files)"));
        return;
    }
    for c in e.elements() {
        if c.is("cTn") && c.has_attr("presetClass") {
            out.push(Found { ctn: c, trigger });
            continue;
        }
        let mut trig = trigger;
        if c.is("seq")
            && let Some(ctn) = c.child("cTn")
            && ctn.attr("nodeType") == Some("interactiveSeq")
        {
            trig = ctn.path(&["stCondLst", "cond", "tgtEl", "spTgt"]).and_then(|s| s.u32("spid"));
        }
        collect(c, trig, out, depth + 1);
    }
}

fn max_dur(e: &El, depth: usize) -> Option<u32> {
    if depth > TIMING_DEPTH {
        return None;
    }
    let mut best: Option<u32> = None;
    for c in e.elements() {
        if c.is("cTn")
            && let Some(d) = ms_attr(c, "dur")
            && d > 1
        {
            best = Some(best.map_or(d, |b: u32| b.max(d)));
        }
        if let Some(d) = max_dur(c, depth + 1) {
            best = Some(best.map_or(d, |b| b.max(d)));
        }
    }
    best
}

/// WHIQ (item 29.8.2): the effect node `c`'s behaviours as written, its timing nodes' ids `WHIQ_CTN` and its shape's id
/// `WHIQ_SPID`; None when they link a part (a sound) or animate another shape.
fn kept_behaviours(part: &Part, c: &El, file_id: u32) -> Option<String> {
    fn walk(e: &mut El, file_id: u32, depth: usize) -> bool {
        if depth > crate::xml::MAX_DEPTH {
            return false;
        }
        if e.is("cTn") && e.has_attr("id") {
            e.set_attr("id", "WHIQ_CTN");
        }
        if e.has_attr("spid") {
            if e.u32("spid") != Some(file_id) {
                return false;
            }
            e.set_attr("spid", "WHIQ_SPID");
        }
        e.elements_mut().all(|c| walk(c, file_id, depth + 1))
    }
    let list = c.child("childTnLst")?;
    if !super::rel_refs(list).is_empty() {
        return None;
    }
    let mut l = list.clone();
    walk(&mut l, file_id, 0).then(|| l.elements().map(|e| part.keep(e)).collect())
}

/// Flatten the timing tree into the Animation Pane list.
pub fn animations(imp: &mut Imp, part: &Part, ctx: &IdCtx, timing: &El, _shapes: &[Shape]) -> Vec<Animation> {
    let _ = (imp, part);
    let Some(tn) = timing.child("tnLst") else { return vec![] };
    let mut found = vec![];
    collect(tn, None, &mut found, 0);
    // Paragraph builds (`bldP build="p"`) by (spid, grpId).
    let by_para: Vec<(u32, String)> = timing
        .child("bldLst")
        .map(|b| {
            b.children_named("bldP")
                .filter(|p| p.attr("build") == Some("p"))
                .filter_map(|p| Some((p.u32("spid")?, p.attr("grpId").unwrap_or("0").to_string())))
                .collect()
        })
        .unwrap_or_default();
    let mut out: Vec<(Animation, u32, String)> = vec![];
    let mut kept: Vec<Option<Vec<(Option<u32>, String)>>> = vec![];
    // the second paragraph of the build being read was seen (its start is the build's later paragraphs')
    let mut seen_next = false;
    for f in found {
        let c = f.ctn;
        let class = AnimClass::from_xml(c.attr("presetClass").unwrap_or("entr"));
        let preset = c.u32("presetID").unwrap_or(0);
        let sub = c.u32("presetSubtype").unwrap_or(0);
        let Some(tgt) = c.find("spTgt") else { continue };
        let Some(file_id) = tgt.u32("spid") else { continue };
        let Some(shape) = ctx.lookup(file_id) else { continue };
        let paragraph = tgt.path(&["txEl", "pRg"]).and_then(|p| p.u32("st"));
        let effect = maps::effect_for_preset(class, preset).unwrap_or_else(|| maps::fallback_effect(class));
        // PowerPoint writes Float Down as its own preset (47), not as Float with a direction.
        let (effect, option) = match (class, preset) {
            (AnimClass::Entrance, 47) => ("float", "d".to_string()),
            (AnimClass::Exit, 47) => ("floatOut", "d".to_string()),
            _ => (effect, maps::option_from_subtype(effect, sub)),
        };
        let start = match c.attr("nodeType") {
            Some("clickEffect") => AnimStart::OnClick,
            Some("afterEffect") => AnimStart::AfterPrevious,
            _ => AnimStart::WithPrevious,
        };
        let mut a = Animation {
            shape,
            class,
            effect: effect.to_string(),
            option,
            start,
            duration_ms: max_dur(c, 0).unwrap_or(0),
            delay_ms: c.path(&["stCondLst", "cond"]).and_then(|d| ms_attr(d, "delay")).unwrap_or(0),
            paragraph,
            trigger: f.trigger.and_then(|t| ctx.lookup(t)),
            preset_id: Some(preset),
            preset_subtype: Some(sub),
            auto_reverse: c.bool("autoRev").unwrap_or(false),
            // PowerPoint's "Rewind when done playing" is `fill="remove"` on the effect node.
            rewind: c.attr("fill") == Some("remove"),
            smooth_start: c.f64("accel").map(|v| v / 100_000.0).unwrap_or(0.0),
            smooth_end: c.f64("decel").map(|v| v / 100_000.0).unwrap_or(0.0),
            bounce_end: c.f64("bounceEnd").map(|v| (v / 100_000.0).clamp(0.0, 1.0)).unwrap_or(0.0),
            ..Default::default()
        };
        a.repeat = match c.attr("repeatCount") {
            Some("indefinite") => u32::MAX,
            // (item 76: the file's own count, at least 1 — it was cut to 10,000; the format stores it in thousandths of a 32-bit number)
            // (item 76 review: a count outside it, or not a number, is read at the nearest end, said)
            Some(v) => {
                let n = v.parse::<f64>().ok().filter(|v| v.is_finite()).map_or(f64::NAN, |v| (v / 1000.0).round());
                let k = if n.is_nan() { 1.0 } else { n.clamp(1.0, f64::from(u32::MAX / 1000)) };
                if k != n {
                    deckcraft_geom::limits::hit("pptx-repeat", || format!("an animation's repeat count {v:?} in the file was read as {k}"));
                }
                k as u32
            }
            None => 1,
        };
        if let Some(m) = c.find("animMotion") {
            a.path = m.attr("path").map(String::from);
        }
        if let Some(r) = c.find("animRot") {
            a.amount = r.f64("by").map(|v| v / 60_000.0);
            if a.effect == "spin" && a.amount.is_some_and(|v| v < 0.0) {
                a.option = "counterClockwise".into();
            }
        } else if let Some(s) = c.find("animScale").and_then(|s| s.child("by")) {
            a.amount = s.f64("x").map(|v| v / 100_000.0);
        }
        if let Some(clr) = c.find("animClr").and_then(|x| x.child("to")) {
            a.color = dml::color(clr);
        }
        let grp = c.attr("grpId").unwrap_or("0").to_string();
        // WHIQ (item 29.8.2): the behaviours as PowerPoint wrote them, each paragraph's of a build
        let xml = kept_behaviours(part, c, file_id);
        // Collapse a paragraph-by-paragraph build into one animation.
        if paragraph.is_some() && by_para.iter().any(|(s, g)| *s == file_id && *g == grp) {
            if out.last().is_some_and(|(l, lf, lg)| *lf == file_id && *lg == grp && l.text_build == TextBuild::ByParagraph) {
                // (item 29.8.2) how the paragraphs after the first start
                // (kept only where it differs from what DeckCraft writes otherwise: on click after a build started on click, else
                // after the previous)
                if let Some((l, _, _)) = out.last_mut()
                    && l.build_next.is_none()
                    && !seen_next
                {
                    let usual = if l.start == AnimStart::OnClick { AnimStart::OnClick } else { AnimStart::AfterPrevious };
                    l.build_next = (start != usual).then_some(start);
                }
                seen_next = true;
                if let Some(k) = kept.last_mut() {
                    match (k.as_mut(), xml) {
                        (Some(v), Some(x)) => v.push((paragraph, x)),
                        _ => *k = None,
                    }
                }
                continue;
            }
            a.text_build = TextBuild::ByParagraph;
            a.paragraph = None;
            seen_next = false;
        }
        kept.push(xml.map(|x| vec![(paragraph, x)]));
        out.push((a, file_id, grp));
    }
    out.into_iter()
        .zip(kept)
        .map(|((mut a, _, _), k)| {
            if let Some(effects) = k {
                a.kept = Some(deckcraft_model::anim::KeptBehaviours { effects, basis: Box::new(a.clone()) });
            }
            a
        })
        .collect()
}
