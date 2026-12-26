//! Shape Format: position and size, rotation, flips, geometry, fill, outline, effects, styles,
//! names and alt text.

use deckcraft_color::{ColorTransform, Rgba, SchemeSlot};
use deckcraft_model::style::{Dash, Glow, Gradient, GradientShape, GradientStop, LineEnd, PatternFill, PictureFill, PictureMode, Reflection, Shadow};
use deckcraft_model::{ColorRef, Effects, Fill, Geom, Line, ShapeStyle};
use serde_json::{Value, json};

use super::*;
use crate::{Result, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "shape.connect",
            "Connect Shapes",
            [],
            None,
            "{from: shape id, to: shape id, fromSite?, toSite?: site index (default: the closest pair), id?: existing line to glue (else a new connector), preset?: straightConnector1|bentConnector3|curvedConnector3} → {id}",
            has_slide,
            connect
        ),
        cmd!(
            "shape.freeform",
            "Freeform",
            ["Insert", "Shapes"],
            None,
            "{points: [[x, y], …] slide pt (≥ 2), closed?: bool (filled shape), smooth?: bool (curve through the points), percentOf?: shape id (points in percent of that shape's box), relativeTo?: box|image} → {id}",
            has_slide,
            freeform
        ),
        cmd!(
            "draw.inkToShape",
            "Ink to Shape",
            ["Draw", "Convert"],
            None,
            "{} → {shapes: [ids], kept: n} turns recognisable ink strokes on the slide into lines, rectangles, ellipses and triangles",
            has_slide,
            ink_to_shape
        ),
        cmd!(query "shape.sites", "Connection Sites", [], None, "{id} → [[x, y]] connection sites in slide points", has_slide, sites),
        cmd!(
            "shape.move",
            "Move",
            [],
            None,
            "{dx?: pt (relative), dy?: pt (relative), ids?} | {x?: pt (absolute -1000000 to 1000000), y?: pt (absolute -1000000 to 1000000), ids?}",
            has_selection,
            move_by
        ),
        cmd!("shape.resize", "Size", ["Shape Format", "Size"], None, "{w?: pt (0 to 15840), h?: pt (0 to 15840), lockAspect?: bool, ids?}", has_selection, resize),
        cmd!("shape.setBounds", "Position and Size", [], None, "{x: pt (-1000000 to 1000000), y: pt (-1000000 to 1000000), w: pt (0 to 15840), h: pt (0 to 15840), ids?}", has_selection, set_bounds),
        cmd!(
            "shape.rotate",
            "Rotation",
            ["Shape Format", "Arrange", "Rotate"],
            None,
            "{deg?: absolute, by?: relative, ids?, gesture?: move|end}",
            has_selection,
            rotate
        ),
        cmd!(
            "shape.sizePosition",
            "Size and Position…",
            ["Shape Format", "Size"],
            None,
            "{x?, y?: pt (-1000000 to 1000000), w?, h?: pt (0.01-15840), rot?: deg, scaleW?, scaleH?: percent of the current size (100 = unchanged; the side made stays within 0.01-15840 pt), lockAspect?: bool, ids?} — with none of those keys, opens the dialog",
            has_selection,
            size_position
        ),
        cmd!("shape.flip", "Flip", ["Shape Format", "Arrange", "Rotate"], None, "{axis: horizontal|vertical, ids?}", has_selection, flip),
        cmd!("shape.adjust", "Adjust Shape", [], None, "{index, value (file units), ids?}", has_selection, adjust),
        cmd!("shape.change", "Change Shape", ["Shape Format", "Insert Shapes", "Edit Shape"], None, "{preset, ids?}", has_selection, change),
        cmd!(
            "shape.smoothCorners",
            "Smooth Corners",
            ["Shape Format", "Insert Shapes", "Edit Shape"],
            None,
            "{smoothing: 0..100 (%), radius?: pt (0-15840; default: the rounded rectangle's own), ids?} → rectangle outline with smoothed (squircle) corners",
            has_selection,
            smooth_corners
        ),
        cmd!(
            "shape.fill",
            "Shape Fill",
            ["Shape Format", "Shape Styles"],
            None,
            "{color? | none?: true | gradient?: {stops: [[pos 0..1, color]] (two or more), angle?, kind?: linear|radial|rectangular|path, focus?: [l, t, r, b] 0..1} | picture?: base64 | pattern?: {preset, fg, bg} | transparency?: 0..1 | reset?: true, pictureProps?: {tile?: bool, offsetX?, offsetY?: pt (-4000 to 4000), scaleX?, scaleY?: 0.01..10, align?: tl|t|tr|l|ctr|r|bl|b|br, mirror?: none|x|y|xy, stretch?: [l, t, r, b] fractions (-10 to 0.99), rotateWithShape?: bool} (adjusts a picture fill), ids?}",
            has_selection,
            fill
        ),
        cmd!(
            "shape.line",
            "Shape Outline",
            ["Shape Format", "Shape Styles"],
            None,
            "{color?, none?, width?: pt (0-1584, PowerPoint's), dash?: solid|dot|dash|lgDash|dashDot|sysDot|sysDash, cap?: flat|round|square, join?: round|bevel|miter, compound?: single|double|thickThin|thinThick|triple, head?: none|triangle|stealth|diamond|oval|arrow, tail?, headSize?: sm|med|lg, tailSize?, reset?, ids?}",
            has_selection,
            line
        ),
        cmd!(
            "shape.effects",
            "Shape Effects",
            ["Shape Format", "Shape Styles"],
            None,
            "{shadow?: none|outer|inner|perspective|bottom|center|{color, blur: pt 0-100, dist: pt 0-200, dir: deg}, glow?: none|radius pt|{color, radius: pt 0-150}, softEdges?: pt (0-100; 0 = none), reflection?: none|tight|half|full, bevel?: none|circle|…, threeD?: {camera?: preset, rotX?, rotY?, rotZ?: deg, z?: pt (-1584 to 1584), bevelTop?, bevelBottom?: none|circle|…, bevelTopW?, bevelTopH?, bevelBottomW?, bevelBottomH?, depth?, contour?: pt (0 to 1584), material?, lighting?, reset?: true}, shadowProps?: {color?, transparency?: 0..1, blur?: pt 0-100, dist?: pt 0-200, dir?: deg}, glowProps?: {color?, transparency?: 0..1, radius?: pt 0-150}, reflectionProps?: {transparency?: 0..1, size?: 0..1, dist?: pt 0-100, blur?: pt 0-100}, reset?, ids?} (PowerPoint's ranges; the *Props keys adjust the current effect, adding a default one when there is none)",
            has_selection,
            effects
        ),
        cmd!(
            "shape.quickStyle",
            "Quick Styles",
            ["Home", "Drawing"],
            None,
            "{index: 0..41 (theme style row×accent), ids?}",
            has_selection,
            quick_style
        ),
        cmd!("shape.rename", "Rename", ["Selection Pane"], None, "{name, id?}", has_selection, rename),
        cmd!("shape.altText", "Alt Text", ["Shape Format", "Accessibility"], None, "{text, decorative?: bool, ids?}", has_selection, alt_text),
        cmd!("shape.visible", "Show/Hide", ["Selection Pane"], None, "{visible?: bool, ids?}", has_selection, visible),
        cmd!(
            "shape.lock",
            "Lock",
            ["Selection Pane"],
            None,
            "{locked?: bool (default: toggle), ids?} (a group locks or unlocks with everything in it)",
            has_selection,
            lock
        ),
        cmd!("shape.setDefault", "Set as Default Shape", [], None, "{}", has_selection, set_default),
        cmd!(
            "picture.crop",
            "Crop",
            ["Picture Format", "Size"],
            None,
            "{left?, top?, right?, bottom?: fraction cut from that side (-10 to 0.95; negative adds space outside it), ids?}",
            has_selection,
            crop
        ),
        cmd!(
            "picture.adjust",
            "Corrections",
            ["Picture Format", "Adjust"],
            None,
            "{brightness?: -1..1, contrast?: -1..1, saturation?: 0..4 (0-400 %, PowerPoint's), grayscale?: bool, transparency?: 0..1, reset?: bool, ids?}",
            has_selection,
            picture_adjust
        ),
        cmd!("picture.reset", "Reset Picture", ["Picture Format", "Adjust"], None, "{ids?}", has_selection, picture_reset),
        cmd!(
            "picture.change",
            "Change Picture",
            ["Picture Format", "Adjust"],
            None,
            "{path? | data: base64, name?, ids?}",
            has_selection,
            picture_change
        ),
        cmd!(
            "media.options",
            "Playback",
            ["Playback"],
            None,
            "{autoplay?, loop?, rewind?, acrossSlides?, hide?, fullScreen?, volume?: 0..1, trimStart?: ms, trimEnd?: ms, fadeIn?: ms, fadeOut?: ms, ids?}",
            has_selection,
            media_options
        ),
    ]
}

// (item 76 review: the siblings of shape.sizePosition take the same ranges, refused in words — a negative side was made 0, a
// position had no bound and a value that is not a number was ignored)
fn move_by(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "shape.move";
    let span = 2.0 * POS_LIMIT;
    let (dx, dy) = (super::num_in(p, "dx", CMD, -span, span)?, super::num_in(p, "dy", CMD, -span, span)?);
    let (ax, ay) = (super::num_in(p, "x", CMD, -POS_LIMIT, POS_LIMIT)?, super::num_in(p, "y", CMD, -POS_LIMIT, POS_LIMIT)?);
    edit_geometry(s, p, CMD, |sh| {
        if let Some(x) = sh.xfrm.as_mut() {
            let nx = ax.unwrap_or(x.x) + dx.unwrap_or(0.0);
            let ny = ay.unwrap_or(x.y) + dy.unwrap_or(0.0);
            for (key, v) in [("x", nx), ("y", ny)] {
                if !(-POS_LIMIT..=POS_LIMIT).contains(&v) {
                    return Err(bad(CMD, format!("the {key} this makes is {v} pt, outside -{POS_LIMIT} to {POS_LIMIT} pt; nothing was changed")));
                }
            }
            x.x = nx;
            x.y = ny;
        }
        Ok(())
    })
}

fn resize(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "shape.resize";
    let (w, h) = (super::num_in(p, "w", CMD, 0.0, MAX_PT)?, super::num_in(p, "h", CMD, 0.0, MAX_PT)?);
    let lock = bool_or(p, "lockAspect", false);
    edit_geometry(s, p, "shape.resize", |sh| {
        if let Some(x) = sh.xfrm.as_mut() {
            let ar = if x.h > 0.0 { x.w / x.h } else { 1.0 };
            let (cx, cy) = (x.x + x.w / 2.0, x.y + x.h / 2.0);
            let (nw, nh) = match (w, h, lock) {
                (Some(w), _, true) => (w, if ar > 0.0 { w / ar } else { x.h }),
                (None, Some(h), true) => (h * ar, h),
                _ => (w.unwrap_or(x.w), h.unwrap_or(x.h)),
            };
            if lock {
                for (side, v) in [("width", nw), ("height", nh)] {
                    if !(0.0..=MAX_PT).contains(&v) {
                        return Err(bad(CMD, format!("the {side} the locked aspect ratio makes is {v:.2} pt, outside 0 to {MAX_PT} pt; nothing was changed")));
                    }
                }
            }
            x.w = nw;
            x.h = nh;
            // Rotated shapes resize about their centre; others keep the top-left.
            if x.rot != 0.0 {
                x.x = cx - x.w / 2.0;
                x.y = cy - x.h / 2.0;
            }
        }
        Ok(())
    })
}

fn set_bounds(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "shape.setBounds";
    let (bx, by) = (super::num_in(p, "x", CMD, -POS_LIMIT, POS_LIMIT)?, super::num_in(p, "y", CMD, -POS_LIMIT, POS_LIMIT)?);
    let (bw, bh) = (super::num_in(p, "w", CMD, 0.0, MAX_PT)?, super::num_in(p, "h", CMD, 0.0, MAX_PT)?);
    edit_geometry(s, p, CMD, |sh| {
        let aspect = letterboxed_aspect(sh);
        if let Some(x) = sh.xfrm.as_mut() {
            x.x = bx.unwrap_or(x.x);
            x.y = by.unwrap_or(x.y);
            x.w = bw.unwrap_or(x.w);
            x.h = bh.unwrap_or(x.h);
        }
        refit_letterbox(sh, aspect);
        Ok(())
    })
}

/// WHIQ: the picture's own aspect (width / height) when the shape is a picture letterboxed in its
/// box — padded through negative crop on one axis (`contain`, a picture fitted whole into its box) and
/// cut nowhere. `None` for any other shape, a cropped picture, or an unpadded one.
fn letterboxed_aspect(sh: &deckcraft_model::Shape) -> Option<f64> {
    let deckcraft_model::ShapeKind::Picture { fill } = &sh.kind else { return None };
    let [l, t, r, b] = fill.crop;
    if !fill.crop.iter().all(|c| c.is_finite() && *c <= 1e-9) || fill.crop.iter().all(|c| *c > -1e-9) {
        return None;
    }
    let x = sh.xfrm.as_ref()?;
    if x.w <= 0.0 || x.h <= 0.0 {
        return None;
    }
    // The visible picture is the box divided by (1 - l - r) across and (1 - t - b) down.
    let (vw, vh) = (x.w / (1.0 - l - r), x.h / (1.0 - t - b));
    (vw > 0.0 && vh > 0.0).then(|| vw / vh)
}

/// WHIQ: a letterboxed picture whose box was resized keeps its own aspect — the padding is worked
/// out again for the new box (the whole picture inside it, centred). Resizing the box to the
/// picture's own shape removes the padding. Before this, the old padding stayed and squeezed the
/// picture (a 3:1 box resized to 1.35:1 showed the figure at 44% of its width).
fn refit_letterbox(sh: &mut deckcraft_model::Shape, aspect: Option<f64>) {
    let (Some(ia), Some(x)) = (aspect, sh.xfrm.as_ref()) else { return };
    if x.w <= 0.0 || x.h <= 0.0 {
        return;
    }
    let ba = x.w / x.h;
    let crop = if (ia / ba - 1.0).abs() < 1e-6 {
        [0.0; 4]
    } else if ia > ba {
        let pad = (ia / ba - 1.0) / 2.0;
        [0.0, -pad, 0.0, -pad]
    } else {
        let pad = (ba / ia - 1.0) / 2.0;
        [-pad, 0.0, -pad, 0.0]
    };
    if let deckcraft_model::ShapeKind::Picture { fill } = &mut sh.kind {
        fill.crop = crop;
    }
}

const SIZE_POS: &str = "shape.sizePosition";
/// Smallest and largest side the dialog will write, in points (220 in): the largest is [`super::MAX_SIDE_PT`], where it is marked.
const MIN_PT: f64 = 0.01;
const MAX_PT: f64 = super::MAX_SIDE_PT;
const POS_LIMIT: f64 = deckcraft_model::MAX_COORD_PT;

#[derive(Clone, Copy)]
struct SizeSpec {
    x: Option<f64>,
    y: Option<f64>,
    w: Option<f64>,
    h: Option<f64>,
    rot: Option<f64>,
    scale_w: Option<f64>,
    scale_h: Option<f64>,
    lock: bool,
}

impl SizeSpec {
    fn width_set(self) -> bool {
        self.w.is_some() || self.scale_w.is_some()
    }
    fn height_set(self) -> bool {
        self.h.is_some() || self.scale_h.is_some()
    }
    fn any(self) -> bool {
        self.x.is_some() || self.y.is_some() || self.width_set() || self.height_set() || self.rot.is_some()
    }
}

fn finite_key(p: &Value, key: &str) -> Result<Option<f64>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match v.as_f64() {
            Some(n) if n.is_finite() => Ok(Some(n)),
            _ => Err(bad(SIZE_POS, format!("`{key}` must be a finite number"))),
        },
    }
}

/// (item 76: the refusal names the range — it said only "out of range")
fn size_in(v: Option<f64>, key: &str, lo: f64, hi: f64) -> Result<Option<f64>> {
    v.map(|n| super::in_range(SIZE_POS, key, n, lo, hi)).transpose()
}

fn size_spec(p: &Value) -> Result<SizeSpec> {
    let lock = match p.get("lockAspect") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(bad(SIZE_POS, "`lockAspect` must be true or false")),
    };
    Ok(SizeSpec {
        x: size_in(finite_key(p, "x")?, "x", -POS_LIMIT, POS_LIMIT)?,
        y: size_in(finite_key(p, "y")?, "y", -POS_LIMIT, POS_LIMIT)?,
        w: size_in(finite_key(p, "w")?, "w", MIN_PT, MAX_PT)?,
        h: size_in(finite_key(p, "h")?, "h", MIN_PT, MAX_PT)?,
        rot: finite_key(p, "rot")?,
        // (item 76: a scale's only bound is the side it makes — 0.01–15,840 pt, checked in apply_size; it was also 10,000 %)
        scale_w: positive(finite_key(p, "scaleW")?, "scaleW")?,
        scale_h: positive(finite_key(p, "scaleH")?, "scaleH")?,
        lock,
    })
}

fn norm_deg(r: f64) -> f64 {
    let r = r % 360.0;
    if r < 0.0 { r + 360.0 } else { r }
}

fn positive(v: Option<f64>, key: &str) -> Result<Option<f64>> {
    match v {
        Some(n) if n <= 0.0 => Err(bad(SIZE_POS, format!("`{key}` {n} is not a percentage above 0; nothing was changed"))),
        v => Ok(v),
    }
}

/// Width wins when both sides are set with the aspect locked, matching `shape.resize`. A side the scale or the locked aspect ratio makes
/// outside 0.01–15,840 pt is refused in words (item 76: it was moved into range, which broke the aspect ratio without a word).
fn apply_size(x: &mut deckcraft_geom::Xfrm, spec: SizeSpec) -> Result<()> {
    let ar = if x.h > 0.0 { x.w / x.h } else { 1.0 };
    let mut nw = x.w;
    let mut nh = x.h;
    if let Some(p) = spec.scale_w {
        nw = x.w * p / 100.0;
    }
    if let Some(p) = spec.scale_h {
        nh = x.h * p / 100.0;
    }
    if let Some(w) = spec.w {
        nw = w;
    }
    if let Some(h) = spec.h {
        nh = h;
    }
    if spec.lock && (spec.width_set() || spec.height_set()) {
        if spec.width_set() {
            nh = if ar > 0.0 { nw / ar } else { nh };
        } else {
            nw = nh * ar;
        }
    }
    // Only a side the call sets or derives is checked: a side left as it is stays (a line's height of 0, a shape from a file wider
    // than the range — item 76 review).
    let w_made = spec.width_set() || (spec.lock && spec.height_set());
    let h_made = spec.height_set() || (spec.lock && spec.width_set());
    for (side, v, made) in [("width", nw, w_made), ("height", nh, h_made)] {
        if made && !(MIN_PT..=MAX_PT).contains(&v) {
            return Err(bad(
                SIZE_POS,
                format!("the {side} this makes is {v:.2} pt, outside {MIN_PT} to {MAX_PT} pt (with the scale or the locked aspect ratio); nothing was changed"),
            ));
        }
    }
    x.w = nw;
    x.h = nh;
    if let Some(px) = spec.x {
        x.x = px;
    }
    if let Some(py) = spec.y {
        x.y = py;
    }
    if let Some(r) = spec.rot {
        x.rot = norm_deg(r);
    }
    Ok(())
}

fn size_position(s: &mut Session, p: &Value) -> Result<Value> {
    let spec = size_spec(p)?;
    if !spec.any() {
        let (x, y, w, h, rot) = {
            let st = s.doc()?;
            let id = targets(s, p)?.first().copied().ok_or_else(|| bad(SIZE_POS, "nothing selected"))?;
            let sh = st.shape(id).ok_or_else(|| bad(SIZE_POS, "no such shape"))?;
            let x = xfrm_of(&st.doc, &st.selection, sh);
            (x.x, x.y, x.w, x.h, x.rot)
        };
        s.ui_requests.push(crate::UiRequest::Dialog {
            id: "sizePosition".into(),
            params: json!({"x": x, "y": y, "w": w, "h": h, "rot": rot, "scaleW": 100.0, "scaleH": 100.0, "lockAspect": false}),
        });
        return Ok(Value::Null);
    }
    let changed = {
        let ids = targets(s, p)?;
        let st = s.doc()?;
        let free: Vec<_> = ids.iter().copied().filter(|id| !st.shape(*id).is_some_and(|sh| sh.locked)).collect::<Vec<_>>();
        if !ids.is_empty() && free.is_empty() {
            return Err(bad(SIZE_POS, "the object is locked"));
        }
        // every shape checked first: a side out of range on one leaves them all as they were
        let mut changed = false;
        for sh in free.iter().filter_map(|id| st.shape(*id)) {
            let mut x = xfrm_of(&st.doc, &st.selection, sh);
            let before = x;
            apply_size(&mut x, spec)?;
            changed |= x != before;
        }
        changed
    };
    if !changed {
        return Ok(Value::Null);
    }
    // WHIQ (item 78): a table's rows and columns are scaled from their drawn sizes, as dragging its frame scales them (the box was
    // changed and its rows kept their height, so the slide showed another size than the one asked)
    let drawn: std::collections::HashMap<ShapeId, Vec<f64>> = {
        let st = s.doc()?;
        targets(s, p)?
            .into_iter()
            .filter_map(|id| match &st.shape(id)?.kind {
                deckcraft_model::ShapeKind::Table(t) => Some((id, super::table_drawn_heights(&st.doc, &st.selection, t))),
                _ => None,
            })
            .collect()
    };
    // the height each table was given, to say when its text needs more (a narrower table's text wraps onto more lines too)
    let given: std::cell::RefCell<Vec<(ShapeId, f64)>> = std::cell::RefCell::new(Vec::new());
    let mut out = edit_geometry(s, p, SIZE_POS, |sh| {
        let aspect = letterboxed_aspect(sh);
        let id = sh.id;
        match (&mut sh.kind, sh.xfrm.as_mut(), drawn.get(&id)) {
            (deckcraft_model::ShapeKind::Table(t), Some(x), Some(rows)) if rows.len() == t.rows.len() => {
                let (tw, th) = (t.width().max(1e-6), rows.iter().map(|h| h.max(0.0)).sum::<f64>());
                let mut nx = *x;
                nx.w = tw;
                nx.h = th;
                apply_size(&mut nx, spec)?;
                t.cols.iter_mut().for_each(|c| *c *= nx.w / tw);
                if th > 1e-6 {
                    t.rows.iter_mut().zip(rows).for_each(|(r, h)| r.height = h.max(0.0) * nx.h / th);
                }
                given.borrow_mut().push((id, nx.h));
                *x = nx;
            }
            (_, Some(x), _) => apply_size(x, spec)?,
            _ => {}
        }
        refit_letterbox(sh, aspect);
        Ok(())
    })?;
    // a table whose text needs more height than it was given is as tall as its text, said, and when it then runs off the slide
    // (review of item 78: said for a height, a scale and a width alike — a narrower table grows as its text wraps)
    {
        let st = s.doc()?;
        let slide_h = st.doc.slide_size.height;
        let taller: Vec<String> = given
            .borrow()
            .iter()
            .filter_map(|(id, asked)| st.shape(*id).map(|sh| (id, *asked, xfrm_of(&st.doc, &st.selection, sh))))
            .filter(|(_, asked, x)| x.h > asked + 0.01)
            .map(|(id, asked, x)| {
                let off = if x.y + x.h > slide_h + 0.01 { format!("; it runs off the slide (its bottom at {:.1} pt, the slide {slide_h} pt)", x.y + x.h) } else { String::new() };
                format!("table {id} is {:.1} pt tall, not {asked:.1}: its rows' text needs that (fewer rows, wider columns or a smaller font make it shorter){off}", x.h)
            })
            .collect();
        if !taller.is_empty() {
            if !out.is_object() {
                out = json!({"result": out});
            }
            out["note"] = json!(taller.join("; "));
        }
    }
    Ok(out)
}

fn rotate(s: &mut Session, p: &Value) -> Result<Value> {
    // A trackpad twist sends many small steps. `gesture: move` keeps them as one undo;
    // `gesture: end` commits that step and does not rotate again.
    if p.get("gesture").and_then(Value::as_str) == Some("end") {
        s.commit_named("Rotation");
        return Ok(json!({}));
    }
    if p.get("gesture").and_then(Value::as_str) == Some("move") {
        s.begin("Rotation");
    }
    let (abs, by) = (f64_param(p, "deg"), f64_param(p, "by"));
    edit_geometry(s, p, "shape.rotate", |sh| {
        if let Some(x) = sh.xfrm.as_mut() {
            let r = abs.unwrap_or(x.rot) + by.unwrap_or(0.0);
            x.rot = ((r % 360.0) + 360.0) % 360.0;
        }
        Ok(())
    })
}

fn flip(s: &mut Session, p: &Value) -> Result<Value> {
    let v = str_param(p, "axis").unwrap_or("horizontal").starts_with('v');
    edit_geometry(s, p, "shape.flip", |sh| {
        if let Some(x) = sh.xfrm.as_mut() {
            if v {
                x.flip_v = !x.flip_v;
            } else {
                x.flip_h = !x.flip_h;
            }
        }
        Ok(())
    })
}

fn adjust(s: &mut Session, p: &Value) -> Result<Value> {
    let asked = opt_usize_param(p, "index", "shape.adjust")?.unwrap_or(0);
    let v = f64_param(p, "value").ok_or_else(|| bad("shape.adjust", "missing `value`"))?;
    edit_geometry(s, p, "shape.adjust", |sh| {
        if let Geom::Preset { name, adj } = &mut sh.geom {
            let info = deckcraft_geom::preset::info(name);
            // A handle the shape does not have is refused (it was set and drawn as nothing).
            if let Some(n) = info.map(|x| x.defaults.len())
                && asked >= n
            {
                return Err(super::out_of_range("shape.adjust", "index", asked, n, &format!("the handles of {name}")));
            }
            let i = asked.min(16);
            let defaults = info.map(|x| x.defaults).unwrap_or(&[]);
            while adj.len() <= i {
                let k = adj.len();
                adj.push(defaults.get(k).copied().unwrap_or(0.0));
            }
            if let Some(slot) = adj.get_mut(i) {
                *slot = v;
            }
        }
        Ok(())
    })
}

/// Rectangles and rounded rectangles become custom geometry whose corners are smoothed
/// ([`deckcraft_geom::squircle`]); the radius is the rounded rectangle's own unless `radius` says.
fn smooth_corners(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "shape.smoothCorners";
    let smoothing = num_in(p, "smoothing", CMD, 0.0, 100.0)?.ok_or_else(|| bad(CMD, "missing `smoothing` (0–100)"))? / 100.0;
    let radius = num_in(p, "radius", CMD, 0.0, MAX_PT)?;
    edit_geometry(s, p, CMD, |sh| {
        let Some(x) = sh.xfrm else { return Err(bad(CMD, "the shape has no size of its own")) };
        let ss = x.w.min(x.h).max(0.0);
        let own = match &sh.geom {
            Geom::Preset { name, adj } if name == "roundRect" => Some(ss * adj.first().copied().unwrap_or(16667.0).clamp(0.0, 50000.0) / 100000.0),
            Geom::Preset { name, .. } if name == "rect" => Some(ss * 16667.0 / 100000.0),
            _ => None,
        };
        // A custom outline qualifies only when it is a squircle this command drew with `radius`
        // (re-smoothing as the slider moves), never an arbitrary freeform.
        let custom = match (&sh.geom, radius) {
            (Geom::Custom { paths }, Some(r)) => match paths.as_slice() {
                [only] => (0..=100).any(|k| deckcraft_geom::squircle::path_d(only.w, only.h, r, f64::from(k) / 100.0) == only.d),
                _ => false,
            },
            _ => false,
        };
        let r = match (radius, own) {
            (Some(r), _) if own.is_some() || custom => r,
            (None, Some(r)) => r,
            _ => return Err(bad(CMD, "only rectangles, rounded rectangles and shapes already smoothed with this `radius` can be smoothed")),
        };
        sh.geom = Geom::Custom {
            paths: vec![deckcraft_model::CustomPath {
                w: x.w,
                h: x.h,
                d: deckcraft_geom::squircle::path_d(x.w, x.h, r, smoothing),
                ..Default::default()
            }],
        };
        Ok(())
    })
}

fn change(s: &mut Session, p: &Value) -> Result<Value> {
    let name = str_param(p, "preset").ok_or_else(|| bad("shape.change", "missing `preset`"))?;
    let info = deckcraft_geom::preset::info(name).ok_or_else(|| bad("shape.change", format!("unknown preset `{name}`")))?;
    edit_geometry(s, p, "shape.change", |sh| {
        sh.geom = Geom::preset(info.name);
        Ok(())
    })
}

/// `{stops: [[pos 0–1, color], …], kind?: linear|radial|rectangular|path, angle?: deg (linear),
/// focus?: [l, t, r, b] fractions (radial/rectangular/path: where the first stop sits),
/// rotateWithShape?}`.
/// (item 76: a stop that is not `[pos 0..1, color]`, a focus that is not four fractions or an unknown kind is refused in words — they
/// were dropped, moved into 0..1, or read as linear)
pub(crate) fn gradient_param(v: &Value, cmd: &str) -> Result<Gradient> {
    let need = || bad(cmd, "`gradient` needs `stops`: two or more [pos 0..1, color], e.g. [[0, \"#fff\"], [1, \"#000\"]]");
    let items = v.get("stops").and_then(Value::as_array).ok_or_else(need)?;
    let mut stops: Vec<GradientStop> = Vec::with_capacity(items.len());
    for (i, s) in items.iter().enumerate() {
        let a = s.as_array().filter(|a| a.len() == 2).ok_or_else(|| bad(cmd, format!("gradient stop {i} must be [pos 0..1, color]")))?;
        let pos = value_in(cmd, &format!("stops[{i}] pos"), &a[0], 0.0, 1.0)?;
        let color = color_value(&a[1]).ok_or_else(|| bad(cmd, format!("gradient stop {i}: {} is not a colour", a[1])))?;
        stops.push(GradientStop { pos, color });
    }
    if stops.len() < 2 {
        return Err(need());
    }
    let focus = match v.get("focus") {
        None | Some(Value::Null) => [0.5, 0.5, 0.5, 0.5],
        Some(Value::Array(a)) if a.len() == 4 => {
            let f = |i: usize| value_in(cmd, &format!("focus[{i}]"), &a[i], 0.0, 1.0);
            [f(0)?, f(1)?, f(2)?, f(3)?]
        }
        Some(other) => return Err(bad(cmd, format!("`focus` takes four fractions [l, t, r, b] from 0 to 1, and {other} was sent"))),
    };
    stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    let path = |p: &str| GradientShape::Path { path: p.into(), focus };
    let shape = match v.get("kind").and_then(Value::as_str) {
        Some("radial" | "circle") => path("circle"),
        Some("rectangular" | "rect") => path("rect"),
        Some("path" | "shape") => path("shape"),
        Some(k) if k != "linear" => return Err(bad(cmd, format!("gradient `kind` `{k}` is not one of linear, radial, rectangular, path"))),
        _ => GradientShape::Linear {
            angle: v.get("angle").and_then(Value::as_f64).filter(|a| a.is_finite()).unwrap_or(90.0).rem_euclid(360.0),
            scaled: false,
        },
    };
    Ok(Gradient { tile: [0.0; 4], stops, shape, rotate_with_shape: v.get("rotateWithShape").and_then(Value::as_bool).unwrap_or(true) })
}

fn fill(s: &mut Session, p: &Value) -> Result<Value> {
    let new_fill: Option<Option<Fill>> = if bool_or(p, "reset", false) {
        Some(None)
    } else if bool_or(p, "none", false) {
        Some(Some(Fill::None))
    } else if let Some(c) = color_param(p, "color") {
        Some(Some(Fill::solid(c)))
    } else if let Some(g) = p.get("gradient") {
        Some(Some(Fill::Gradient(gradient_param(g, "shape.fill")?)))
    } else if let Some(pt) = p.get("pattern") {
        Some(Some(Fill::Pattern(PatternFill {
            preset: pt.get("preset").and_then(Value::as_str).unwrap_or("pct50").to_string(),
            fg: pt.get("fg").and_then(color_value).unwrap_or(ColorRef::scheme(SchemeSlot::Accent1)),
            bg: pt.get("bg").and_then(color_value).unwrap_or(ColorRef::scheme(SchemeSlot::Bg1)),
        })))
    } else if p.get("picture").is_some() {
        let (name, bytes) = super::insert::media_bytes(&with_param(p, "data", p.get("picture").cloned().unwrap_or_default()), "shape.fill")?;
        let ct = super::insert::content_type(&name, &bytes);
        let media = s.edit(|doc, _| doc.add_media(&name, ct, bytes).ok_or_else(|| bad("shape.fill", NO_ID_SPACE)))?;
        Some(Some(Fill::Picture(PictureFill { media, ..Default::default() })))
    } else {
        None
    };
    let transparency = num_in(p, "transparency", "shape.fill", 0.0, 1.0)?;
    let pic_props = p.get("pictureProps").filter(|v| v.is_object());
    if let Some(pp) = pic_props {
        // checked before anything changes, so a bad value leaves every shape as it was
        picture_props(&mut PictureFill::default(), pp, "shape.fill")?;
    }
    if new_fill.is_none() && transparency.is_none() && pic_props.is_none() {
        return Err(bad("shape.fill", "give `color`, `none`, `gradient`, `pattern`, `picture`, `pictureProps`, `transparency` or `reset`"));
    }
    // Transparency on an inherited (style) fill needs the effective colour.
    let st = s.doc()?;
    let ctx_fill: Vec<(deckcraft_model::ShapeId, Option<Fill>)> = {
        let ctx = super::text::ctx_for(&st.doc, &st.selection);
        targets(s, p)?
            .into_iter()
            .filter_map(|id| {
                st.shape(id).map(|sh| {
                    (
                        id,
                        ctx.as_ref().and_then(|c| {
                            let (f, ph) = deckcraft_model::resolve::fill(c, sh);
                            f.map(|f| match f {
                                Fill::Solid { color } => Fill::solid(ColorRef::rgb(c.color(&color, ph))),
                                other => other,
                            })
                        }),
                    )
                })
            })
            .collect()
    };
    edit_shapes(s, p, "shape.fill", |sh| {
        if let Some(f) = &new_fill {
            sh.fill.clone_from(f);
        }
        if let (Some(pp), Some(Fill::Picture(pf))) = (pic_props, sh.fill.as_mut()) {
            picture_props(pf, pp, "shape.fill")?;
        }
        if let (Some(t), Some(Fill::Picture(pf))) = (transparency, sh.fill.as_mut()) {
            let a = 1.0 - t;
            pf.alpha = (a < 1.0).then_some(a);
            return Ok(());
        }
        if let Some(t) = transparency {
            let base = sh.fill.clone().or_else(|| ctx_fill.iter().find(|(i, _)| *i == sh.id).and_then(|(_, f)| f.clone()));
            if let Some(Fill::Solid { mut color }) = base {
                color.mods.retain(|m| !matches!(m, ColorTransform::Alpha(_)));
                if t > 0.0 {
                    color.mods.push(ColorTransform::Alpha(((1.0 - t) * 100_000.0).round() as i32));
                }
                sh.fill = Some(Fill::Solid { color });
            }
        }
        Ok(())
    })
}

/// Applies Format Shape ▸ Picture or texture fill options to a picture fill. (item 76: a value outside its range, or a mirror or
/// alignment that is not one of the names, is refused in words — they were moved into range or ignored)
pub(crate) fn picture_props(pf: &mut PictureFill, pp: &Value, cmd: &str) -> Result<()> {
    let num = |k: &str, lo: f64, hi: f64| num_in(pp, k, cmd, lo, hi);
    let (offset_x, offset_y, scale_x, scale_y) = (num("offsetX", -4000.0, 4000.0)?, num("offsetY", -4000.0, 4000.0)?, num("scaleX", 0.01, 10.0)?, num("scaleY", 0.01, 10.0)?);
    let mirror = match pp.get("mirror").filter(|m| !m.is_null()).map(|m| m.as_str().map(str::to_string).ok_or_else(|| m.to_string())) {
        None => None,
        Some(Ok(m)) if matches!(m.as_str(), "none" | "x" | "y" | "xy") => Some(m),
        Some(Ok(m) | Err(m)) => return Err(bad(cmd, format!("`mirror` takes none, x, y or xy, and {m} was sent"))),
    };
    let anchor = match pp.get("align").filter(|m| !m.is_null()).map(|m| m.as_str().map(str::to_string).ok_or_else(|| m.to_string())) {
        None => None,
        Some(Ok(a)) if matches!(a.as_str(), "tl" | "t" | "tr" | "l" | "ctr" | "r" | "bl" | "b" | "br") => Some(a),
        Some(Ok(a) | Err(a)) => return Err(bad(cmd, format!("`align` takes tl, t, tr, l, ctr, r, bl, b or br, and {a} was sent"))),
    };
    let stretch: Option<Vec<f64>> = match pp.get("stretch") {
        None | Some(Value::Null) => None,
        Some(Value::Array(a)) if a.len() == 4 => {
            Some(a.iter().enumerate().map(|(i, v)| value_in(cmd, &format!("stretch[{i}]"), v, -10.0, 0.99)).collect::<Result<_>>()?)
        }
        Some(other) => return Err(bad(cmd, format!("`stretch` takes four fractions [l, t, r, b] from -10 to 0.99, and {other} was sent"))),
    };
    if let Some(up) = pp.get("rotateWithShape").and_then(Value::as_bool) {
        pf.upright = !up;
    }
    match pp.get("tile").and_then(Value::as_bool) {
        Some(true) if !matches!(pf.mode, PictureMode::Tile { .. }) => {
            pf.mode = PictureMode::Tile { tx: 0.0, ty: 0.0, sx: 1.0, sy: 1.0, flip: "none".into(), align: "tl".into() };
        }
        Some(false) if !matches!(pf.mode, PictureMode::Stretch { .. }) => pf.mode = PictureMode::default(),
        _ => {}
    }
    match &mut pf.mode {
        PictureMode::Tile { tx, ty, sx, sy, flip, align } => {
            if let Some(v) = offset_x {
                *tx = v;
            }
            if let Some(v) = offset_y {
                *ty = v;
            }
            if let Some(v) = scale_x {
                *sx = v;
            }
            if let Some(v) = scale_y {
                *sy = v;
            }
            if let Some(m) = mirror {
                *flip = m;
            }
            if let Some(a) = anchor {
                *align = a;
            }
        }
        PictureMode::Stretch { fill_rect } => {
            if let Some(arr) = stretch {
                for (slot, v) in fill_rect.iter_mut().zip(arr) {
                    *slot = v;
                }
            }
        }
    }
    Ok(())
}

fn line_end(v: &str) -> Option<LineEnd> {
    if v == "none" { None } else { Some(LineEnd { kind: v.to_string(), w: "med".into(), len: "med".into() }) }
}

fn line(s: &mut Session, p: &Value) -> Result<Value> {
    let reset = bool_or(p, "reset", false);
    let none = bool_or(p, "none", false);
    let color = color_param(p, "color");
    let width = num_in(p, "width", "shape.line", 0.0, 1584.0)?;
    let dash = str_param(p, "dash").map(|d| Dash::Preset { name: d.to_string() });
    let head = str_param(p, "head").map(line_end);
    let tail = str_param(p, "tail").map(line_end);
    let cap = str_param(p, "cap").map(|c| match c {
        "round" => deckcraft_model::style::LineCap::Round,
        "square" => deckcraft_model::style::LineCap::Square,
        _ => deckcraft_model::style::LineCap::Flat,
    });
    let compound = str_param(p, "compound").map(|c| match c {
        "double" => deckcraft_model::style::Compound::Double,
        "thickThin" => deckcraft_model::style::Compound::ThickThin,
        "thinThick" => deckcraft_model::style::Compound::ThinThick,
        "triple" => deckcraft_model::style::Compound::Triple,
        _ => deckcraft_model::style::Compound::Single,
    });
    let end_size = |k: &str| str_param(p, k).filter(|v| matches!(*v, "sm" | "med" | "lg")).map(str::to_string);
    let (head_size, tail_size) = (end_size("headSize"), end_size("tailSize"));
    let join = str_param(p, "join").map(|c| match c {
        "bevel" => deckcraft_model::style::LineJoin::Bevel,
        "miter" => deckcraft_model::style::LineJoin::Miter,
        _ => deckcraft_model::style::LineJoin::Round,
    });
    edit_shapes(s, p, "shape.line", |sh| {
        if reset {
            sh.line = None;
            return Ok(());
        }
        let l = sh.line.get_or_insert_with(Line::default);
        if none {
            l.fill = Some(Fill::None);
        }
        if let Some(c) = &color {
            l.fill = Some(Fill::solid(c.clone()));
        }
        if width.is_some() {
            l.width = width;
            if l.fill.is_none() || matches!(l.fill, Some(Fill::None)) && !none {
                l.fill = Some(Fill::solid(ColorRef::scheme(SchemeSlot::Tx1)));
            }
        }
        if dash.is_some() {
            l.dash.clone_from(&dash);
        }
        let keep_size = |old: &Option<LineEnd>, new: &Option<LineEnd>| {
            new.clone().map(|mut n| {
                if let Some(o) = old {
                    n.w.clone_from(&o.w);
                    n.len.clone_from(&o.len);
                }
                n
            })
        };
        if let Some(h) = &head {
            l.head = keep_size(&l.head, h);
        }
        if let Some(t) = &tail {
            l.tail = keep_size(&l.tail, t);
        }
        if cap.is_some() {
            l.cap = cap;
        }
        if join.is_some() {
            l.join = join;
        }
        if compound.is_some() {
            l.compound = compound;
        }
        // Arrowhead size (width and length together), kept when the kind changes.
        for (end, size) in [(&mut l.head, &head_size), (&mut l.tail, &tail_size)] {
            if let (Some(e), Some(sz)) = (end.as_mut(), size) {
                e.w.clone_from(sz);
                e.len.clone_from(sz);
            }
        }
        Ok(())
    })
}

/// `shadow` of shape.effects: a preset name or `{color, blur, dist, dir, inner}`; `None` for a value that is neither (refused by the
/// caller). (item 76, fault 6: a blur is PowerPoint's 0–100 pt here as in `shadowProps` — it was 0–200 — and a value outside its range,
/// or an unknown preset, is refused in words: they were moved into range, or drawn as the outer shadow)
fn shadow_preset(v: &Value) -> Result<Option<Option<Shadow>>> {
    const CMD: &str = "shape.effects";
    let black = |a: i32| ColorRef::rgb(Rgba::BLACK).with(ColorTransform::Alpha(a));
    let base = |inner: bool| Shadow {
        color: black(40000),
        blur: 4.0,
        dist: 3.0,
        dir: 45.0,
        inner,
        sx: 1.0,
        sy: 1.0,
        kx: 0.0,
        ky: 0.0,
        align: "tl".into(),
        rotate_with_shape: false,
    };
    Ok(match v {
        Value::String(s) => Some(match s.as_str() {
            "none" => None,
            "outer" => Some(base(false)),
            "inner" => Some(base(true)),
            "perspective" => Some(Shadow { sy: 0.23, kx: -1200000.0 / 60000.0, dir: 90.0, dist: 0.0, blur: 6.0, align: "bl".into(), ..base(false) }),
            "bottom" => Some(Shadow { dir: 90.0, ..base(false) }),
            "center" => Some(Shadow { dist: 0.0, blur: 8.0, ..base(false) }),
            other => return Err(bad(CMD, format!("`shadow` `{other}` is not one of none, outer, inner, perspective, bottom, center, or an object"))),
        }),
        Value::Object(_) => Some(Some(Shadow {
            color: match v.get("color") {
                None | Some(Value::Null) => black(40000),
                Some(c) => color_value(c).ok_or_else(|| bad(CMD, format!("`shadow.color` {c} is not a colour")))?,
            },
            blur: num_in(v, "blur", CMD, 0.0, 100.0)?.unwrap_or(4.0),
            dist: num_in(v, "dist", CMD, 0.0, 200.0)?.unwrap_or(3.0),
            // (an angle in degrees, any number, taken round the circle as shadowProps.dir is — item 76 review)
            dir: match v.get("dir") {
                None | Some(Value::Null) => 45.0,
                Some(d) => d.as_f64().filter(|x| x.is_finite()).ok_or_else(|| bad(CMD, format!("`shadow.dir` takes an angle in degrees, and {d} was sent; nothing was changed")))?,
            }
            .rem_euclid(360.0),
            inner: v.get("inner").and_then(Value::as_bool).unwrap_or(false),
            ..base(false)
        })),
        _ => None,
    })
}

/// `glow`: none, a radius in pt (0–150) or `{color, radius}` — PowerPoint's Glow, for a shape (Shape Effects) and for text (Text
/// Effects) alike; `None` when not sent, `Some(None)` to take it off. A glow given no colour is PowerPoint's first one (accent 1 at
/// 60% transparency, 8 pt).
/// (item 76: PowerPoint's 0–150 pt glow refused in words outside — it was moved into range; any other glow value was read as none)
pub(crate) fn glow_param(p: &Value, cmd: &str) -> Result<Option<Option<Glow>>> {
    let glow_color = || ColorRef::scheme(SchemeSlot::Accent1).with(ColorTransform::Alpha(40000));
    Ok(match p.get("glow") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(n)) if n == "none" => Some(None),
        Some(g @ Value::Object(o)) => Some(Some(Glow {
            color: match o.get("color") {
                None | Some(Value::Null) => glow_color(),
                Some(c) => color_value(c).ok_or_else(|| bad(cmd, format!("`glow.color` {c} is not a colour")))?,
            },
            radius: num_in(g, "radius", cmd, 0.0, 150.0)?.unwrap_or(8.0),
        })),
        Some(n @ Value::Number(_)) => Some(Some(Glow { color: glow_color(), radius: value_in(cmd, "glow", n, 0.0, 150.0)? })),
        Some(other) => return Err(bad(cmd, format!("`glow` takes none, a radius in pt (0–150) or {{color, radius}}, and {other} was sent"))),
    })
}

/// PowerPoint's reflection variations by name (`none` takes it off).
pub(crate) fn reflection_preset(name: &str) -> Option<Reflection> {
    match name {
        "none" => None,
        "half" => Some(Reflection { blur: 0.5, start_alpha: 0.5, end_alpha: 0.0, end_pos: 0.55, dist: 4.0 }),
        "full" => Some(Reflection { blur: 0.5, start_alpha: 0.5, end_alpha: 0.0, end_pos: 0.9, dist: 4.0 }),
        _ => Some(Reflection { blur: 0.5, start_alpha: 0.5, end_alpha: 0.0, end_pos: 0.35, dist: 0.0 }),
    }
}

fn effects(s: &mut Session, p: &Value) -> Result<Value> {
    let reset = bool_or(p, "reset", false);
    const CMD: &str = "shape.effects";
    let shadow = match p.get("shadow") {
        None | Some(Value::Null) => None,
        Some(v) => Some(shadow_preset(v)?.ok_or_else(|| bad(CMD, format!("`shadow` takes a preset name or an object, and {v} was sent")))?),
    };
    let glow = glow_param(p, CMD)?;
    let soft = match p.get("softEdges") {
        Some(Value::Null) => Some(None),
        _ => num_in(p, "softEdges", CMD, 0.0, 100.0)?.map(|x| (x > 0.0).then_some(x)),
    };
    let refl = str_param(p, "reflection").map(reflection_preset);
    let three_d = p.get("threeD").filter(|v| v.is_object());
    let bevel = str_param(p, "bevel").map(|b| if b == "none" { None } else { Some(b.to_string()) });
    let shadow_props = p.get("shadowProps").filter(|v| v.is_object()).cloned();
    let glow_props = p.get("glowProps").filter(|v| v.is_object()).cloned();
    let refl_props = p.get("reflectionProps").filter(|v| v.is_object()).cloned();
    edit_shapes(s, p, "shape.effects", |sh| {
        if reset {
            sh.effects = None;
            return Ok(());
        }
        let e = sh.effects.get_or_insert_with(Effects::default);
        if let Some(sw) = &shadow {
            match sw {
                Some(x) if x.inner => {
                    e.inner_shadow = Some(x.clone());
                    e.outer_shadow = None;
                }
                Some(x) => {
                    e.outer_shadow = Some(x.clone());
                    e.inner_shadow = None;
                }
                None => {
                    e.outer_shadow = None;
                    e.inner_shadow = None;
                }
            }
        }
        if let Some(g) = &glow {
            e.glow.clone_from(g);
        }
        if let Some(sf) = soft {
            e.soft_edge = sf;
        }
        if let Some(r) = &refl {
            e.reflection.clone_from(r);
        }
        if bevel.is_some() || three_d.is_some() {
            let mut s3 = e.raw3d.as_deref().map(super::three_d::Shape3d::parse).unwrap_or_default();
            if let Some(b) = &bevel {
                s3.apply(&json!({"bevelTop": b.as_deref().unwrap_or("none")}))?;
            }
            if let Some(t) = three_d {
                if t.get("reset").and_then(Value::as_bool) == Some(true) {
                    s3 = super::three_d::Shape3d::default();
                }
                s3.apply(t)?;
            }
            super::three_d::store(e, &s3);
        }
        if let Some(v) = &shadow_props {
            let slot = if e.inner_shadow.is_some() { &mut e.inner_shadow } else { &mut e.outer_shadow };
            let mut x = match slot.take() {
                Some(x) => x,
                None => shadow_preset(&json!("outer"))?.flatten().ok_or_else(|| bad("shape.effects", "no shadow preset"))?,
            };
            if let Some(c) = v.get("color").and_then(color_value) {
                let a = x.color.alpha();
                x.color = with_alpha(c, a);
            }
            if let Some(t) = num_in(v, "transparency", CMD, 0.0, 1.0)? {
                x.color = with_alpha(x.color.clone(), 1.0 - t);
            }
            if let Some(b) = num_in(v, "blur", CMD, 0.0, 100.0)? {
                x.blur = b;
            }
            if let Some(d) = num_in(v, "dist", CMD, 0.0, 200.0)? {
                x.dist = d;
            }
            if let Some(d) = num(v, "dir") {
                x.dir = d.rem_euclid(360.0);
            }
            *slot = Some(x);
        }
        if let Some(v) = &glow_props {
            let mut g =
                e.glow.take().unwrap_or(Glow { color: ColorRef::scheme(SchemeSlot::Accent1).with(ColorTransform::Alpha(40000)), radius: 8.0 });
            if let Some(c) = v.get("color").and_then(color_value) {
                let a = g.color.alpha();
                g.color = with_alpha(c, a);
            }
            if let Some(t) = num_in(v, "transparency", CMD, 0.0, 1.0)? {
                g.color = with_alpha(g.color.clone(), 1.0 - t);
            }
            if let Some(r) = num_in(v, "radius", CMD, 0.0, 150.0)? {
                g.radius = r;
            }
            e.glow = (g.radius > 0.0).then_some(g);
        }
        if let Some(v) = &refl_props {
            let mut r = e.reflection.take().unwrap_or(Reflection { blur: 0.5, start_alpha: 0.5, end_alpha: 0.0, end_pos: 0.35, dist: 0.0 });
            if let Some(t) = num_in(v, "transparency", CMD, 0.0, 1.0)? {
                r.start_alpha = 1.0 - t;
            }
            if let Some(sz) = num_in(v, "size", CMD, 0.0, 1.0)? {
                r.end_pos = sz;
            }
            if let Some(d) = num_in(v, "dist", CMD, 0.0, 100.0)? {
                r.dist = d;
            }
            if let Some(b) = num_in(v, "blur", CMD, 0.0, 100.0)? {
                r.blur = b;
            }
            e.reflection = Some(r);
        }
        Ok(())
    })
}

/// A finite number at `key` of an effect's properties.
fn num(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(Value::as_f64).filter(|x| x.is_finite())
}

/// `c` with its alpha set to `a` (0–1); fully opaque drops the transform.
fn with_alpha(mut c: ColorRef, a: f64) -> ColorRef {
    c.mods.retain(|m| !matches!(m, ColorTransform::Alpha(_)));
    if a < 1.0 {
        c.mods.push(ColorTransform::Alpha((a.clamp(0.0, 1.0) * 100_000.0).round() as i32));
    }
    c
}

/// Theme quick styles: 7 rows (outline only, solid fill variants, intense…) × 6 accents.
pub fn quick_style_for(index: usize) -> (ShapeStyle, Option<Fill>, Option<Line>) {
    let slots = [
        SchemeSlot::Dk1,
        SchemeSlot::Accent1,
        SchemeSlot::Accent2,
        SchemeSlot::Accent3,
        SchemeSlot::Accent4,
        SchemeSlot::Accent5,
        SchemeSlot::Accent6,
    ];
    let slot = slots.get(index % 7).copied().unwrap_or(SchemeSlot::Accent1);
    let row = index / 7;
    let mut st = ShapeStyle::accent(slot);
    let c = ColorRef::scheme(slot);
    match row {
        0 => {
            // Colored outline, light fill.
            st.fill_ref = (1, ColorRef::scheme(SchemeSlot::Lt1));
            st.line_ref = (2, c);
            st.font_ref.1 = Some(ColorRef::scheme(SchemeSlot::Dk1));
            (st, None, None)
        }
        1 => (st, None, None),
        2 => {
            st.fill_ref = (1, c.clone().with(ColorTransform::LumMod(20000)).with(ColorTransform::LumOff(80000)));
            st.line_ref = (0, c.clone());
            st.font_ref.1 = Some(c.with(ColorTransform::LumMod(50000)));
            (st, None, Some(Line::none()))
        }
        3 => {
            st.fill_ref = (2, c);
            (st, None, Some(Line::none()))
        }
        4 => {
            st.fill_ref = (3, c.clone());
            st.effect_ref = (3, c);
            (st, None, Some(Line::none()))
        }
        _ => {
            st.fill_ref = (1, c.clone().with(ColorTransform::LumMod(75000)));
            st.line_ref = (1, ColorRef::scheme(SchemeSlot::Lt1));
            (st, None, None)
        }
    }
}

fn quick_style(s: &mut Session, p: &Value) -> Result<Value> {
    // The Shape Styles gallery's 42 (six rows of seven), from 0: another number is refused (it was taken as the last).
    let i = opt_usize_param(p, "index", "shape.quickStyle")?.unwrap_or(1);
    if i > 41 {
        return Err(super::out_of_range("shape.quickStyle", "index", i, 42, "shape styles"));
    }
    let (st, f, l) = quick_style_for(i);
    edit_shapes(s, p, "shape.quickStyle", |sh| {
        sh.style = Some(st.clone());
        sh.fill.clone_from(&f);
        sh.line.clone_from(&l);
        sh.effects = None;
        if let Some(t) = sh.text.as_mut() {
            deckcraft_model::edit::format_all(t, &|r| r.fill = None);
        }
        Ok(())
    })
}

fn rename(s: &mut Session, p: &Value) -> Result<Value> {
    let name = str_param(p, "name").ok_or_else(|| bad("shape.rename", "missing `name`"))?.to_string();
    edit_shapes(s, p, "shape.rename", |sh| {
        sh.name = name.clone();
        Ok(())
    })
}

fn alt_text(s: &mut Session, p: &Value) -> Result<Value> {
    let text = str_param(p, "text").unwrap_or("").to_string();
    let deco = bool_param(p, "decorative");
    edit_shapes(s, p, "shape.altText", |sh| {
        sh.descr = text.clone();
        if let Some(d) = deco {
            sh.decorative = d;
        }
        Ok(())
    })
}

fn visible(s: &mut Session, p: &Value) -> Result<Value> {
    let v = bool_param(p, "visible");
    edit_shapes(s, p, "shape.visible", |sh| {
        sh.hidden = !v.unwrap_or(sh.hidden);
        Ok(())
    })
}

/// Lock: a locked object can be selected, formatted and typed in, but not moved, sized, rotated,
/// flipped, reshaped or cropped. Locking or unlocking a group does the same to everything in it
/// (a child can still be unlocked on its own afterwards), as PowerPoint does.
fn lock(s: &mut Session, p: &Value) -> Result<Value> {
    let v = bool_param(p, "locked");
    edit_shapes(s, p, "shape.lock", |sh| {
        let to = v.unwrap_or(!sh.locked);
        set_locked(sh, to, 0);
        Ok(())
    })
}

fn set_locked(sh: &mut deckcraft_model::Shape, to: bool, depth: usize) {
    sh.locked = to;
    // (item 29.8.2) Lock sets, and Unlock clears, every attribute of PowerPoint's Lock, a file's own (a lone noMove) among them;
    // the file's other locks (noSelect, noTextEdit) stay
    const LOCK: &[&str] = &[
        "noGrp",
        "noUngrp",
        "noRot",
        "noMove",
        "noResize",
        "noEditPoints",
        "noAdjustHandles",
        "noChangeArrowheads",
        "noChangeShapeType",
        "noDrilldown",
        "noCrop",
    ];
    sh.locks.retain(|k| !LOCK.contains(&k.as_str()));
    if depth > deckcraft_model::MAX_GROUP_DEPTH {
        return;
    }
    if let Some(children) = sh.children_mut() {
        for c in children {
            set_locked(c, to, depth + 1);
        }
    }
}

fn set_default(s: &mut Session, _p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let Some(sh) = st.selected_shapes().first().map(|x| (*x).clone()) else { return ok() };
    // New shapes drawn in this session take this look (Set as Default Shape).
    s.default_look = Some(super::format::Painted {
        run: sh.text.as_ref().and_then(|t| t.paragraphs.first()).and_then(|p| p.runs.first()).map(|r| r.props.clone()),
        para: None,
        fill: sh.fill.clone(),
        line: sh.line.clone(),
        effects: sh.effects.clone(),
        style: sh.style.clone(),
    });
    ok()
}

fn crop(s: &mut Session, p: &Value) -> Result<Value> {
    // (item 76: outside -10 to 0.95 refused in words — it was moved into range)
    let side = |k: &str| num_in(p, k, "picture.crop", -10.0, 0.95);
    let c = [side("left")?, side("top")?, side("right")?, side("bottom")?];
    edit_geometry(s, p, "picture.crop", |sh| {
        if let deckcraft_model::ShapeKind::Picture { fill } = &mut sh.kind {
            for (i, v) in c.iter().enumerate() {
                if let (Some(v), Some(slot)) = (v, fill.crop.get_mut(i)) {
                    *slot = *v;
                }
            }
        }
        Ok(())
    })
}

fn picture_adjust(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "picture.adjust";
    // (item 76: outside its range refused in words — it was moved into range)
    let (brightness, contrast, saturation, transparency) =
        (num_in(p, "brightness", CMD, -1.0, 1.0)?, num_in(p, "contrast", CMD, -1.0, 1.0)?, num_in(p, "saturation", CMD, 0.0, 4.0)?, num_in(p, "transparency", CMD, 0.0, 1.0)?);
    edit_shapes(s, p, CMD, |sh| {
        if let deckcraft_model::ShapeKind::Picture { fill } = &mut sh.kind {
            let a = &mut fill.adjust;
            if bool_or(p, "reset", false) {
                *a = Default::default();
            }
            if let Some(v) = brightness {
                a.brightness = v;
            }
            if let Some(v) = contrast {
                a.contrast = v;
            }
            if let Some(v) = saturation {
                a.saturation = Some(v);
            }
            if let Some(v) = bool_param(p, "grayscale") {
                a.grayscale = v;
            }
            if let Some(v) = transparency {
                fill.alpha = Some(1.0 - v);
            }
        }
        Ok(())
    })
}

fn picture_reset(s: &mut Session, p: &Value) -> Result<Value> {
    edit_shapes(s, p, "picture.reset", |sh| {
        if let deckcraft_model::ShapeKind::Picture { fill } = &mut sh.kind {
            fill.adjust = Default::default();
            fill.crop = [0.0; 4];
            fill.alpha = None;
            if let Some(a) = fill.artistic.take() {
                fill.media = a.original;
            }
        }
        sh.effects = None;
        sh.line = None;
        Ok(())
    })
}

fn picture_change(s: &mut Session, p: &Value) -> Result<Value> {
    let (name, bytes) = super::insert::media_bytes(p, "picture.change")?;
    let ct = super::insert::content_type(&name, &bytes);
    let media = s.edit(|doc, _| doc.add_media(&name, ct, bytes).ok_or_else(|| bad("picture.change", NO_ID_SPACE)))?;
    edit_shapes(s, p, "picture.change", |sh| {
        if let deckcraft_model::ShapeKind::Picture { fill } = &mut sh.kind {
            fill.media = media;
            fill.crop = [0.0; 4];
            fill.artistic = None;
            // (item 29.8.2) the Mac PDF was of the picture replaced
            fill.mac_pdf = None;
        }
        Ok(())
    })
}

fn media_options(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "media.options";
    // (item 76: a volume outside 0..1, or a time that is not a whole number of ms, is refused in words — it was moved into range or
    // read as absent)
    let volume = num_in(p, "volume", CMD, 0.0, 1.0)?;
    let ms = |k: &str| whole_in(p, k, CMD, 0, u64::from(u32::MAX)).map(|v| v.map(|v| v as u32));
    let (trim_start, trim_end, fade_in, fade_out) = (ms("trimStart")?, ms("trimEnd")?, ms("fadeIn")?, ms("fadeOut")?);
    edit_shapes(s, p, CMD, |sh| {
        if let deckcraft_model::ShapeKind::Media(m) = &mut sh.kind {
            if let Some(v) = bool_param(p, "autoplay") {
                m.autoplay = v;
            }
            if let Some(v) = bool_param(p, "loop") {
                m.loop_play = v;
            }
            if let Some(v) = bool_param(p, "rewind") {
                m.rewind = v;
            }
            if let Some(v) = bool_param(p, "acrossSlides") {
                m.play_across_slides = v;
            }
            if let Some(v) = bool_param(p, "hide") {
                m.hide_while_not_playing = v;
            }
            if let Some(v) = bool_param(p, "fullScreen") {
                m.full_screen = v;
            }
            if let Some(v) = volume {
                m.volume = v;
            }
            if let Some(v) = trim_start {
                m.trim_start_ms = v;
            }
            if let Some(v) = trim_end {
                m.trim_end_ms = v;
            }
            if let Some(v) = fade_in {
                m.fade_in_ms = v;
            }
            if let Some(v) = fade_out {
                m.fade_out_ms = v;
            }
        }
        Ok(())
    })?;
    Ok(json!({}))
}

fn sites(s: &mut Session, p: &Value) -> Result<Value> {
    let id = id_param(p, "id", "shape.sites")?.ok_or_else(|| bad("shape.sites", "missing `id`"))?;
    let st = s.doc()?;
    let sh = st.shape(id).ok_or_else(|| bad("shape.sites", "no such shape"))?;
    Ok(json!(crate::connect::sites(&st.doc, &st.selection, sh).iter().map(|q| [q.x, q.y]).collect::<Vec<_>>()))
}

fn connect(s: &mut Session, p: &Value) -> Result<Value> {
    let (Some(from), Some(to)) = (id_param(p, "from", "shape.connect")?, id_param(p, "to", "shape.connect")?) else {
        return Err(bad("shape.connect", "missing `from` / `to`"));
    };
    let st = s.doc()?;
    let site_list = |id| st.shape(id).map(|sh| crate::connect::sites(&st.doc, &st.selection, sh)).unwrap_or_default();
    let (a, b) = (site_list(from), site_list(to));
    if a.is_empty() || b.is_empty() {
        return Err(bad("shape.connect", "both shapes need connection sites (lines and groups have none)"));
    }
    // A site the shape does not have is refused (it was dropped and the nearest site taken instead).
    let pick = |v: &[deckcraft_geom::Point], key: &str| super::index_param(p, key, "shape.connect", v.len(), "connection sites");
    let (ia, ib) = match (pick(&a, "fromSite")?, pick(&b, "toSite")?) {
        (Some(i), Some(j)) => (i, j),
        (fi, fj) => {
            let mut best = (f64::MAX, 0, 0);
            for (i, pa) in a.iter().enumerate().filter(|(i, _)| fi.is_none_or(|f| f == *i)) {
                for (j, pb) in b.iter().enumerate().filter(|(j, _)| fj.is_none_or(|f| f == *j)) {
                    let d = (*pa - *pb).hypot();
                    if d < best.0 {
                        best = (d, i, j);
                    }
                }
            }
            (best.1, best.2)
        }
    };
    let (p0, p1) = (a[ia], b[ib]);
    let id = match id_param(p, "id", "shape.connect")? {
        Some(id) => id,
        None => {
            let preset = str_param(p, "preset").unwrap_or("straightConnector1");
            let r = s.execute("shape.insert", &json!({"preset": preset, "rect": [p0.x, p0.y, 1.0, 1.0]}))?;
            deckcraft_model::ShapeId(r.get("id").and_then(Value::as_u64).ok_or_else(|| bad("shape.connect", "insert failed"))? as u32)
        }
    };
    s.edit(|doc, sel| {
        let list = crate::shapes_mut(doc, sel).ok_or_else(|| bad("shape.connect", "no slide"))?;
        let sh = deckcraft_model::find_shape_mut(list, id).ok_or_else(|| bad("shape.connect", "no such line"))?;
        if !sh.is_line() {
            return Err(bad("shape.connect", "`id` is not a line or connector"));
        }
        sh.xfrm = Some(crate::tools::line_xfrm(p0, p1, 0.0));
        sh.kind = deckcraft_model::ShapeKind::Connector { start: Some((from, ia as u32)), end: Some((to, ib as u32)) };
        Ok(())
    })?;
    Ok(json!({"id": id.0, "fromSite": ia, "toSite": ib}))
}

/// Path data through `pts` (shape-local): straight segments, or a Catmull-Rom curve as cubics.
pub fn freeform_path(pts: &[deckcraft_geom::Point], closed: bool, smooth: bool) -> String {
    let f = |v: f64| {
        let s = format!("{:.2}", v);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    let mut d = format!("M {} {}", f(pts[0].x), f(pts[0].y));
    let n = pts.len();
    if smooth && n > 2 {
        let at = |i: isize| -> deckcraft_geom::Point {
            if closed { pts[i.rem_euclid(n as isize) as usize] } else { pts[i.clamp(0, n as isize - 1) as usize] }
        };
        let segs = if closed { n } else { n - 1 };
        for i in 0..segs as isize {
            let (p0, p1, p2, p3) = (at(i - 1), at(i), at(i + 1), at(i + 2));
            let c1 = p1 + (p2 - p0) / 6.0;
            let c2 = p2 - (p3 - p1) / 6.0;
            d += &format!(" C {} {} {} {} {} {}", f(c1.x), f(c1.y), f(c2.x), f(c2.y), f(p2.x), f(p2.y));
        }
    } else {
        for q in &pts[1..] {
            d += &format!(" L {} {}", f(q.x), f(q.y));
        }
    }
    if closed {
        d += " Z";
    }
    d
}

fn freeform(s: &mut Session, p: &Value) -> Result<Value> {
    // Each point is a pair of numbers; one that is not is refused in words, never skipped (item 64: a stray point was dropped
    // without a word, and a path past 20,000 points cut at 20,000 by a limit nobody agreed).
    let raw = p.get("points").and_then(Value::as_array).ok_or_else(|| bad("shape.freeform", "`points` takes a list of [x, y] pairs (at least two)"))?;
    let mut pts: Vec<deckcraft_geom::Point> = Vec::with_capacity(raw.len());
    for (i, v) in raw.iter().enumerate() {
        let xy = v.as_array().filter(|a| a.len() == 2).and_then(|a| Some((a[0].as_f64()?, a[1].as_f64()?))).filter(|(x, y)| x.is_finite() && y.is_finite());
        let (x, y) = xy.ok_or_else(|| bad("shape.freeform", format!("point {i} is {v}: each point is [x, y], two numbers")))?;
        pts.push(deckcraft_geom::Point::new(x, y));
    }
    if pts.len() < 2 {
        return Err(bad("shape.freeform", "need at least two points"));
    }
    if let Some(bx) = super::insert::percent_box(s, p, "shape.freeform")? {
        for q in &mut pts {
            *q = deckcraft_geom::Point::new(bx.x + q.x / 100.0 * bx.w, bx.y + q.y / 100.0 * bx.h);
        }
    }
    let closed = bool_or(p, "closed", false) && pts.len() > 2;
    let smooth = bool_or(p, "smooth", false);
    let mut bb = deckcraft_geom::Rect::from_points(pts[0], pts[0]);
    for q in &pts {
        bb = bb.union_pt(*q);
    }
    let (w, h) = (bb.width().max(1.0), bb.height().max(1.0));
    let local: Vec<deckcraft_geom::Point> = pts.iter().map(|q| deckcraft_geom::Point::new(q.x - bb.x0, q.y - bb.y0)).collect();
    let d = freeform_path(&local, closed, smooth);
    // Closed shapes take the default shape style, open paths the line style.
    let r = s.execute("shape.insert", &json!({"preset": if closed { "rect" } else { "line" }, "rect": [bb.x0, bb.y0, w, h]}))?;
    let id = deckcraft_model::ShapeId(r.get("id").and_then(Value::as_u64).ok_or_else(|| bad("shape.freeform", "insert failed"))? as u32);
    s.edit(|doc, sel| {
        let list = crate::shapes_mut(doc, sel).ok_or_else(|| bad("shape.freeform", "no slide"))?;
        let sh = deckcraft_model::find_shape_mut(list, id).ok_or_else(|| bad("shape.freeform", "insert failed"))?;
        sh.geom = Geom::Custom {
            paths: vec![deckcraft_model::CustomPath {
                w,
                h,
                d: d.clone(),
                fill: if closed { deckcraft_geom::preset::FillMode::Norm } else { deckcraft_geom::preset::FillMode::None },
                stroke: true,
            }],
        };
        sh.xfrm = Some(deckcraft_geom::Xfrm::new(bb.x0, bb.y0, w, h));
        sh.kind = deckcraft_model::ShapeKind::Shape;
        sh.name = format!("Freeform {}", id.0);
        Ok(())
    })?;
    Ok(json!({"id": id.0}))
}

#[cfg(test)]
mod whiq_letterbox_tests {
    use deckcraft_model::style::PictureFill;
    use deckcraft_model::{Shape, ShapeKind, Xfrm};

    use super::{letterboxed_aspect, refit_letterbox};

    fn pic(w: f64, h: f64, crop: [f64; 4]) -> Shape {
        Shape {
            xfrm: Some(Xfrm::new(43.2, 118.0, w, h)),
            kind: ShapeKind::Picture { fill: PictureFill { crop, ..Default::default() } },
            ..Default::default()
        }
    }
    /// The picture's crop; a shape that is not a picture has none (the tests only build pictures).
    fn crop(sh: &Shape) -> Option<[f64; 4]> {
        match &sh.kind {
            ShapeKind::Picture { fill } => Some(fill.crop),
            _ => None,
        }
    }

    /// The pilot's deck: a 1.35:1 figure placed `contain` in an 873.6 x 288 slot (3.03:1, padded left
    /// and right), then the box resized to 457.5 x 340. The old padding squeezed it to 44% of its width.
    #[test]
    fn a_letterboxed_picture_resized_keeps_its_own_aspect() {
        let ia = 798.0 / 593.0;
        let pad = (873.6 / 288.0 / ia - 1.0) / 2.0;
        let mut sh = pic(873.6, 288.0, [-pad, 0.0, -pad, 0.0]);
        let a = letterboxed_aspect(&sh).unwrap();
        assert!((a - ia).abs() < 1e-9, "{a} vs {ia}");
        sh.xfrm.as_mut().unwrap().w = 457.5;
        sh.xfrm.as_mut().unwrap().h = 340.0;
        refit_letterbox(&mut sh, Some(a));
        // shown = box / (1 - l - r) across, / (1 - t - b) down: the picture's own aspect again
        let [l, t, r, b] = crop(&sh).expect("a picture");
        let shown = (457.5 / (1.0 - l - r)) / (340.0 / (1.0 - t - b));
        assert!((shown - ia).abs() < 1e-9, "shown {shown} vs {ia}");
        // the box resized to the picture's own shape: no padding at all
        sh.xfrm.as_mut().unwrap().w = 340.0 * ia;
        refit_letterbox(&mut sh, Some(ia));
        assert_eq!(crop(&sh), Some([0.0; 4]));
    }

    #[test]
    fn a_cropped_or_unpadded_picture_is_left_alone() {
        assert!(letterboxed_aspect(&pic(100.0, 50.0, [0.1, 0.0, 0.0, 0.0])).is_none());
        assert!(letterboxed_aspect(&pic(100.0, 50.0, [0.0; 4])).is_none());
        assert!(letterboxed_aspect(&pic(100.0, 50.0, [-0.2, 0.1, -0.2, 0.0])).is_none());
    }
}

#[cfg(test)]
mod size_position_tests {
    use serde_json::json;

    use crate::Session;

    fn deck() -> (Session, u32) {
        let mut s = Session::with_new();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [40.0, 50.0, 200.0, 100.0]})).unwrap()["id"].as_u64().unwrap() as u32;
        (s, id)
    }

    fn geom(s: &mut Session, id: u32) -> (f64, f64, f64, f64, f64) {
        let v = s.execute("shape.inspect", &json!({"id": id})).unwrap();
        let b = &v["box"];
        (b["x"].as_f64().unwrap(), b["y"].as_f64().unwrap(), b["w"].as_f64().unwrap(), b["h"].as_f64().unwrap(), b["rot"].as_f64().unwrap_or(0.0))
    }

    fn undos(s: &Session) -> usize {
        s.doc().unwrap().history.undo.len()
    }

    #[test]
    fn sets_position_size_and_rotation_in_one_undo() {
        let (mut s, id) = deck();
        let n = undos(&s);
        s.execute("shape.sizePosition", &json!({"x": 80.0, "y": 90.0, "w": 240.0, "h": 60.0, "rot": 370.0})).unwrap();
        assert_eq!(geom(&mut s, id), (80.0, 90.0, 240.0, 60.0, 10.0));
        assert_eq!(undos(&s), n + 1);
        assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Size and Position…");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(geom(&mut s, id), (40.0, 50.0, 200.0, 100.0, 0.0));
    }

    #[test]
    fn lock_aspect_and_scale_share_one_step() {
        let (mut s, id) = deck();
        s.execute("shape.sizePosition", &json!({"w": 300.0, "lockAspect": true})).unwrap();
        assert_eq!(geom(&mut s, id), (40.0, 50.0, 300.0, 150.0, 0.0));
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("shape.sizePosition", &json!({"h": 50.0, "lockAspect": true})).unwrap();
        assert_eq!(geom(&mut s, id), (40.0, 50.0, 100.0, 50.0, 0.0));
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("shape.sizePosition", &json!({"scaleW": 25.0, "scaleH": 150.0})).unwrap();
        assert_eq!(geom(&mut s, id), (40.0, 50.0, 50.0, 150.0, 0.0));
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("shape.sizePosition", &json!({"scaleH": 50.0, "lockAspect": true})).unwrap();
        assert_eq!(geom(&mut s, id), (40.0, 50.0, 100.0, 50.0, 0.0));
        // An explicit width wins over a scale on the same axis.
        s.execute("shape.sizePosition", &json!({"w": 80.0, "scaleW": 50.0})).unwrap();
        assert_eq!(geom(&mut s, id).2, 80.0);
    }

    #[test]
    fn partial_fields_leave_the_rest_and_a_repeat_does_not_undo() {
        let (mut s, id) = deck();
        let n = undos(&s);
        s.execute("shape.sizePosition", &json!({"y": 12.0, "rot": -90.0})).unwrap();
        assert_eq!(geom(&mut s, id), (40.0, 12.0, 200.0, 100.0, 270.0));
        assert_eq!(undos(&s), n + 1);
        let n = undos(&s);
        s.execute("shape.sizePosition", &json!({"x": 40.0, "y": 12.0, "w": 200.0, "h": 100.0, "rot": 270.0})).unwrap();
        assert_eq!(undos(&s), n, "identical geometry is not an undo step");
    }

    #[test]
    fn no_fields_opens_the_dialog_without_editing() {
        let (mut s, id) = deck();
        let n = undos(&s);
        s.execute("shape.sizePosition", &json!({})).unwrap();
        assert_eq!(geom(&mut s, id), (40.0, 50.0, 200.0, 100.0, 0.0));
        assert_eq!(undos(&s), n);
        let req = s.ui_requests.last().unwrap();
        match req {
            crate::UiRequest::Dialog { id, params } => {
                assert_eq!(id, "sizePosition");
                assert_eq!(params["w"], 200.0);
                assert_eq!(params["h"], 100.0);
                assert_eq!(params["x"], 40.0);
                assert_eq!(params["rot"], 0.0);
                assert_eq!(params["scaleW"], 100.0);
                assert_eq!(params["lockAspect"], false);
            }
            other => panic!("expected a dialog, got {other:?}"),
        }
    }

    #[test]
    fn bad_fields_do_not_edit() {
        let (mut s, id) = deck();
        let n = undos(&s);
        for p in [
            json!({"w": "wide"}),
            json!({"h": -5.0}),
            json!({"scaleW": 0.0}),
            json!({"x": 1e9}),
            json!({"rot": "spin"}),
            json!({"lockAspect": "yes"}),
        ] {
            let err = s.execute("shape.sizePosition", &p).unwrap_err();
            assert!(err.to_string().contains("sizePosition"), "{err}");
            assert_eq!(geom(&mut s, id), (40.0, 50.0, 200.0, 100.0, 0.0));
            assert_eq!(undos(&s), n);
        }
    }

    #[test]
    fn scale_is_per_shape_and_nothing_selected_is_disabled() {
        let (mut s, a) = deck();
        let b = s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [10.0, 10.0, 40.0, 80.0]})).unwrap()["id"].as_u64().unwrap() as u32;
        s.execute("shape.sizePosition", &json!({"ids": [a, b], "scaleW": 200.0})).unwrap();
        assert_eq!(geom(&mut s, a).2, 400.0);
        assert_eq!(geom(&mut s, a).3, 100.0);
        assert_eq!(geom(&mut s, b).2, 80.0);
        assert_eq!(geom(&mut s, b).3, 80.0);
        assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Size and Position…");
        s.execute("edit.select", &json!({"ids": []})).unwrap();
        let err = s.execute("shape.sizePosition", &json!({})).unwrap_err();
        assert!(err.to_string().contains("nothing selected"), "{err}");
    }
}

/// Draw › Ink to Shape: each recognisable stroke of the slide's ink becomes a preset shape
/// outlined in the stroke's colour and width; the rest stays ink. One undo step.
fn ink_to_shape(s: &mut Session, _p: &Value) -> Result<Value> {
    use crate::inkshape::{Recognized, recognize};
    use deckcraft_model::{Shape, ShapeId, ShapeKind};
    let shapes = s.doc()?.shapes();
    let Some(ink) = shapes.iter().find(|sh| matches!(sh.kind, ShapeKind::Ink { .. })) else {
        return Ok(json!({"shapes": [], "kept": 0}));
    };
    let (ink_id, off) = (ink.id, ink.xfrm.map(|x| (x.x, x.y)).unwrap_or((0.0, 0.0)));
    let ShapeKind::Ink { strokes } = &ink.kind else { return Ok(json!({"shapes": [], "kept": 0})) };
    let found: Vec<Option<Recognized>> = strokes
        .iter()
        .map(|st| if st.highlighter { None } else { recognize(&st.points.iter().map(|(x, y, _)| (x + off.0, y + off.1)).collect::<Vec<_>>()) })
        .collect();
    if found.iter().all(Option::is_none) {
        return Ok(json!({"shapes": [], "kept": strokes.len()}));
    }
    s.edit(|doc, sel| {
        let mut new = vec![];
        let list = crate::shapes_mut(doc, sel).ok_or_else(|| bad("draw.inkToShape", "no slide"))?;
        let Some(pos) = list.iter().position(|sh| sh.id == ink_id) else { return Err(bad("draw.inkToShape", "ink gone")) };
        let ShapeKind::Ink { strokes } = &mut list[pos].kind else { return Err(bad("draw.inkToShape", "not ink")) };
        let all = std::mem::take(strokes);
        let mut kept = vec![];
        let mut made = vec![];
        for (st, r) in all.into_iter().zip(found.iter()) {
            let Some(r) = r else {
                kept.push(st);
                continue;
            };
            let (preset, xfrm) = match *r {
                Recognized::Line { x0, y0, x1, y1 } => {
                    ("line", crate::tools::line_xfrm(deckcraft_geom::Point::new(x0, y0), deckcraft_geom::Point::new(x1, y1), 0.0))
                }
                Recognized::Rect { x, y, w, h } => ("rect", deckcraft_geom::Xfrm::new(x, y, w, h)),
                Recognized::Ellipse { x, y, w, h } => ("ellipse", deckcraft_geom::Xfrm::new(x, y, w, h)),
                Recognized::Triangle { x, y, w, h, flip_v } => ("triangle", deckcraft_geom::Xfrm { flip_v, ..deckcraft_geom::Xfrm::new(x, y, w, h) }),
            };
            made.push((preset, xfrm, st.color, st.width));
        }
        let remaining = kept.len();
        *strokes = kept;
        if remaining == 0 {
            list.remove(pos);
        }
        for (preset, xfrm, color, width) in made {
            let id = ShapeId(doc.alloc_id().ok_or_else(|| bad("draw.inkToShape", NO_ID_SPACE))?);
            let name = format!(
                "{} {}",
                match preset {
                    "line" => "Straight Connector",
                    "rect" => "Rectangle",
                    "ellipse" => "Oval",
                    _ => "Isosceles Triangle",
                },
                id.0
            );
            let list = crate::shapes_mut(doc, sel).ok_or_else(|| bad("draw.inkToShape", "no slide"))?;
            list.push(Shape {
                id,
                name,
                xfrm: Some(xfrm),
                geom: Geom::preset(preset),
                fill: Some(Fill::None),
                // (item 76: the stroke's own width, within PowerPoint's 0–1584 pt lines — it was moved into 0.25–100 pt without a word)
                line: Some(Line::solid(ColorRef::rgb(color), ink_line_width(width))),
                kind: ShapeKind::Shape,
                ..Default::default()
            });
            new.push(id);
        }
        sel.shapes = new.clone();
        Ok(json!({"shapes": new.iter().map(|i| i.0).collect::<Vec<_>>(), "kept": remaining}))
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use serde_json::json;

    fn rotation(s: &Session) -> f64 {
        let st = s.active().unwrap();
        let id = st.selection.shapes[0];
        st.shape(id).unwrap().xfrm.unwrap().rot
    }

    #[test]
    fn a_twist_is_one_undo_and_wraps_past_a_full_turn() {
        let mut s = Session::with_new();
        s.execute("edit.select", &json!({"ids": []})).unwrap();
        let id = s.execute("shape.insert", &json!({"preset": "rect", "rect": [40.0, 40.0, 80.0, 40.0]})).unwrap();
        let id = id.get("id").and_then(Value::as_u64).unwrap();
        s.execute("edit.select", &json!({"ids": [id]})).unwrap();
        assert!((rotation(&s) - 0.0).abs() < 0.01);

        s.execute("shape.rotate", &json!({"by": 10.0, "gesture": "move"})).unwrap();
        s.execute("shape.rotate", &json!({"by": 350.0, "gesture": "move"})).unwrap();
        assert!((rotation(&s) - 0.0).abs() < 0.01, "10 + 350 wraps to 0, got {}", rotation(&s));
        s.execute("shape.rotate", &json!({"by": 20.0, "gesture": "move"})).unwrap();
        s.execute("shape.rotate", &json!({"gesture": "end", "ids": []})).unwrap();
        assert!((rotation(&s) - 20.0).abs() < 0.01);
        assert_eq!(s.active().unwrap().history.undo.last().unwrap().label, "Rotation");
        assert!(s.active().unwrap().interaction.is_none());

        s.execute("edit.undo", &json!({})).unwrap();
        assert!((rotation(&s) - 0.0).abs() < 0.01, "one undo undoes the whole twist");
        s.execute("edit.redo", &json!({})).unwrap();
        assert!((rotation(&s) - 20.0).abs() < 0.01);
    }

    #[test]
    fn ending_a_twist_does_not_commit_a_drag() {
        let mut s = Session::with_new();
        s.execute("shape.insert", &json!({"preset": "ellipse", "rect": [10.0, 10.0, 30.0, 30.0]})).unwrap();
        let st = s.active_mut().unwrap();
        st.interaction = Some(crate::Interaction { label: "Move".into(), doc: st.doc.clone(), selection: st.selection.clone() });
        s.execute("shape.rotate", &json!({"gesture": "end", "ids": []})).unwrap();
        assert_eq!(s.active().unwrap().interaction.as_ref().unwrap().label, "Move");
    }
}

/// An ink stroke's width as a shape's outline: PowerPoint's lines are 0–1584 pt; a stroke outside (only a damaged file has one) is
/// drawn at the nearest and said.
fn ink_line_width(w: f64) -> f64 {
    if w.is_finite() && (0.0..=1584.0).contains(&w) {
        return w;
    }
    let to = if w.is_finite() { w.clamp(0.0, 1584.0) } else { 1.0 };
    deckcraft_geom::limits::hit("ink-width", || format!("an ink stroke {w} pt wide was outlined at {to} pt: a line is 0–1584 pt (PowerPoint's)"));
    to
}
