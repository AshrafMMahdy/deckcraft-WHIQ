//! Picture Format ▸ Adjust ▸ Compress Pictures: downsample pictures to a target resolution for
//! the size they are shown at, and optionally delete their cropped-away areas.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use deckcraft_model::style::PictureFill;
use deckcraft_model::{MediaId, Shape, ShapeId, ShapeKind};
use serde_json::{Value, json};

use super::*;
use crate::{Result, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "picture.compress",
        "Compress Pictures",
        ["Picture Format", "Adjust"],
        None,
        "{ppi?: 330|220|150|96|\"highFidelity\" (PowerPoint's HD, Print, Web, E-mail; highFidelity keeps the pixels; left out: the presentation's default resolution, PowerPoint's High fidelity when it names none), deleteCropped?: bool (default true), all?: bool (every picture in the presentation; default the selected pictures, and those in a selected group), ids?} → {pictures, resolution, deleteCropped, bytesBefore, bytesAfter, leftAsTheyWere?, note?}",
        has_doc,
        compress
    )]
}

/// A picture compressed for one shape: new bytes, content type and the crop it now needs.
struct Packed {
    bytes: Vec<u8>,
    content_type: &'static str,
    crop: [f64; 4],
}

// AGREED LIMIT (owner, 2026-11-28): 64 million pixels and 512 MiB — the largest picture Compress Pictures decodes, and the memory
// the decoder may take for it (a 61 MP camera frame fits) — a larger one is left as it is, and the answer says so — why: item 26
// rule 5, "Timers, memory, and safety - agreed" — necessary because a picture is decoded into memory.
const MAX_PIXELS: u64 = 64_000_000;
const MAX_DECODE_BYTES: u64 = 512 << 20;

/// PowerPoint's Compress Pictures resolutions, ppi, with the names its dialog gives them.
const RESOLUTIONS: [(f64, &str); 4] = [(330.0, "HD"), (220.0, "Print"), (150.0, "Web"), (96.0, "E-mail")];

// AGREED LIMIT (owner, 2026-12-12): JPEG quality 92 — a photo Compress Pictures re-saves is a JPEG at this quality — why: PowerPoint
// does not publish its own; the same 92 as DeckCraft's agreed JPEG exports (item 26, B4), one JPEG quality across the engines
// (item 72.4) — arbitrary by agreement.
const JPEG_QUALITY: u8 = 92;

/// Decode `data` within [`MAX_PIXELS`] and [`MAX_DECODE_BYTES`]: the size is read from the header
/// first, so a picture claiming to be huge is never decoded.
fn decode(data: &[u8], format: image::ImageFormat) -> Option<image::DynamicImage> {
    let (w, h) = image::ImageReader::with_format(std::io::Cursor::new(data), format).into_dimensions().ok()?;
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return None;
    }
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(data), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(w);
    limits.max_image_height = Some(h);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    reader.decode().ok()
}

/// Compress `data` for a picture shown `w_pt` × `h_pt` with `crop`, at `ppi` (`None`: High fidelity, the pixels kept). `Err`
/// says why it is left as it is: a format not re-encoded (SVG, EMF, GIF…), too large to decode, or nothing would get smaller.
fn pack(data: &[u8], crop: [f64; 4], w_pt: f64, h_pt: f64, ppi: Option<f64>, delete_cropped: bool) -> std::result::Result<Packed, &'static str> {
    use image::ImageFormat as F;
    let unread = "its picture data could not be read";
    let format = image::guess_format(data).map_err(|_| "not a picture format that is compressed (a metafile or vector picture)")?;
    if !matches!(format, F::Png | F::Jpeg | F::Bmp | F::Tiff | F::WebP) {
        return Err("not a picture format that is compressed (a metafile, vector or GIF picture)");
    }
    if let Ok((w, h)) = image::ImageReader::with_format(std::io::Cursor::new(data), format).into_dimensions()
        && u64::from(w) * u64::from(h) > MAX_PIXELS
    {
        return Err("larger than 64 million pixels, which is more than a picture is decoded at");
    }
    let mut img = decode(data, format).ok_or(unread)?;
    let (iw, ih) = (img.width() as f64, img.height() as f64);
    if iw < 1.0 || ih < 1.0 {
        return Err(unread);
    }
    // WHIQ (item 72): the parts cut away (sides cropped in) are deleted, a side cropped outward stays as space around the
    // picture, re-based on the kept part — as WordCraft does (a picture cropped in on one side and out on another kept its cut).
    if !crop.iter().all(|v| v.is_finite()) {
        return Err(unread);
    }
    let inward = crop.map(|v| v.clamp(0.0, 1.0));
    let cropped = inward.iter().any(|v| *v > 0.0);
    let cut = delete_cropped && cropped && inward[0] + inward[2] < 1.0 && inward[1] + inward[3] < 1.0;
    let mut new_crop = crop;
    if cut {
        let (kw, kh) = (1.0 - inward[0] - inward[2], 1.0 - inward[1] - inward[3]);
        let x = ((inward[0] * iw).floor() as u32).min(img.width() - 1);
        let y = ((inward[1] * ih).floor() as u32).min(img.height() - 1);
        let w = ((kw * iw).round() as u32).clamp(1, img.width() - x);
        let h = ((kh * ih).round() as u32).clamp(1, img.height() - y);
        img = img.crop_imm(x, y, w, h);
        new_crop = [crop[0].min(0.0) / kw, crop[1].min(0.0) / kh, crop[2].min(0.0) / kw, crop[3].min(0.0) / kh];
    }
    // The share of the (kept) picture that is shown across and down; the whole picture needs its pixels for that.
    let (fx, fy) = (1.0 - new_crop[0] - new_crop[2], 1.0 - new_crop[1] - new_crop[3]);
    if fx <= 0.0 || fy <= 0.0 {
        return Err("its crop leaves nothing of it shown");
    }
    // Pixels needed for the whole (possibly still cropped) image at `ppi`.
    let mut resized = false;
    if let Some(ppi) = ppi {
        let need_w = (w_pt.abs() / 72.0 * ppi / fx).ceil().max(1.0);
        let need_h = (h_pt.abs() / 72.0 * ppi / fy).ceil().max(1.0);
        let k = (need_w / img.width() as f64).max(need_h / img.height() as f64);
        resized = k < 1.0;
        if resized {
            let w = ((img.width() as f64 * k).round() as u32).max(1);
            let h = ((img.height() as f64 * k).round() as u32).max(1);
            img = img.resize_exact(w, h, image::imageops::FilterType::Lanczos3);
        }
    }
    if !resized && !cut {
        return Err(match (ppi.is_some(), cropped && !delete_cropped) {
            (true, _) => "already at or under that resolution for the size it is shown at",
            (false, true) => "nothing to do at High fidelity with deleteCropped false",
            (false, false) => "nothing to do at High fidelity: nothing is cropped away",
        });
    }
    let alpha = img.color().has_alpha() && img.to_rgba8().pixels().any(|p| p.0[3] < 255);
    let mut out = std::io::Cursor::new(Vec::new());
    let content_type = if format == F::Jpeg && !alpha {
        let rgb = img.to_rgb8();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY).encode_image(&rgb).map_err(|_| "it could not be saved again")?;
        "image/jpeg"
    } else {
        img.write_to(&mut out, F::Png).map_err(|_| "it could not be saved again")?;
        "image/png"
    };
    let bytes = out.into_inner();
    // Never make a picture bigger just to resample it; deleting a crop is worth it regardless.
    if bytes.len() >= data.len() && !cut {
        return Err("it would not get smaller");
    }
    Ok(Packed { bytes, content_type, crop: new_crop })
}

/// Picture shapes in `shapes` (groups included) that `want` accepts — every picture inside a group it accepts too — each with
/// the scale its groups show it at (across, down): a group stretches its child space over its own box.
fn pictures_mut<'a>(
    shapes: &'a mut [Shape],
    want: &dyn Fn(ShapeId) -> bool,
    in_wanted: bool,
    k: (f64, f64),
    out: &mut Vec<(&'a mut Shape, (f64, f64))>,
) {
    for sh in shapes {
        if matches!(sh.kind, ShapeKind::Picture { .. }) && (in_wanted || want(sh.id)) {
            out.push((sh, k));
        } else if let ShapeKind::Group { child, .. } = &sh.kind {
            let (gw, gh) = sh.xfrm.map(|x| (x.w, x.h)).unwrap_or((child.w, child.h));
            let sx = if child.w.abs() > 1e-9 { gw / child.w } else { 1.0 };
            let sy = if child.h.abs() > 1e-9 { gh / child.h } else { 1.0 };
            let wanted = in_wanted || want(sh.id);
            if let Some(ch) = sh.children_mut() {
                pictures_mut(ch, want, wanted, (k.0 * sx, k.1 * sy), out);
            }
        }
    }
}

/// The sizes of the pictures on `slide` that have no box of their own: a picture in a placeholder takes its layout's or master's.
fn inherited_sizes(doc: &deckcraft_model::Presentation, slide: &deckcraft_model::Slide) -> HashMap<ShapeId, (f64, f64)> {
    fn walk(ctx: &deckcraft_model::resolve::Ctx, shapes: &[Shape], out: &mut HashMap<ShapeId, (f64, f64)>) {
        for sh in shapes {
            if matches!(sh.kind, ShapeKind::Picture { .. }) && sh.xfrm.is_none() {
                let (lp, mp) = deckcraft_model::resolve::parents(ctx, sh);
                if let Some(x) = lp.and_then(|s| s.xfrm).or_else(|| mp.and_then(|s| s.xfrm)) {
                    out.insert(sh.id, (x.w, x.h));
                }
            } else {
                walk(ctx, sh.children(), out);
            }
        }
    }
    let mut out = HashMap::new();
    if let Some(ctx) = deckcraft_model::resolve::Ctx::for_slide(doc, slide) {
        walk(&ctx, &slide.shapes, &mut out);
    }
    out
}

/// Whether `shapes` hold a picture, in a group too.
fn has_picture(shapes: &[Shape]) -> bool {
    shapes.iter().any(|sh| matches!(sh.kind, ShapeKind::Picture { .. }) || has_picture(sh.children()))
}

fn compress(s: &mut Session, p: &Value) -> Result<Value> {
    // WHIQ (item 72): PowerPoint's resolutions only (any number from 36 to 1200 was taken), High fidelity, and the
    // presentation's default resolution when none is sent (it was 220 ppi).
    let (ppi, named) = match p.get("ppi") {
        None => match s.doc()?.doc.default_image_dpi {
            // The value Office writes for High fidelity.
            Some(32_767) => (None, "the presentation's default resolution, High fidelity".to_string()),
            Some(d) => (Some(f64::from(d)), format!("the presentation's default resolution, {d} ppi")),
            None => (None, "PowerPoint's default resolution, High fidelity (the presentation names none)".to_string()),
        },
        Some(Value::String(t)) if t == "highFidelity" => (None, "High fidelity".to_string()),
        Some(x) => match x.as_f64().and_then(|n| RESOLUTIONS.iter().find(|(r, _)| *r == n)) {
            Some((r, name)) => (Some(*r), format!("{name}, {r} ppi")),
            None => {
                return Err(bad(
                    "picture.compress",
                    &format!(
                        "`ppi` is one of PowerPoint's resolutions, 330 (HD), 220 (Print), 150 (Web), 96 (E-mail), or \"highFidelity\" (or left out for the presentation's default); it was sent as {x}, so nothing was done"
                    ),
                ));
            }
        },
    };
    let delete_cropped = bool_or(p, "deleteCropped", true);
    let all = bool_or(p, "all", false);
    let ids: HashSet<ShapeId> = if all { HashSet::new() } else { targets(s, p)?.into_iter().collect() };
    if !all && ids.is_empty() {
        return Err(bad("picture.compress", "select a picture, or pass all: true"));
    }
    if !all {
        let d = s.doc()?;
        let picked: Vec<Shape> = ids.iter().filter_map(|id| d.shape(*id).cloned()).collect();
        if !has_picture(&picked) {
            return Err(bad(
                "picture.compress",
                "the selection holds no picture, so nothing was done; select a picture (or a group holding pictures), or send all: true",
            ));
        }
    }
    let current = s.doc()?.selection.slide;
    s.edit(|doc, _| {
        let want = |id: ShapeId| all || ids.contains(&id);
        let mut before = 0usize;
        let mut after = 0usize;
        let mut count = 0usize;
        let mut changed: Vec<MediaId> = vec![];
        let mut left: Vec<Value> = vec![];
        // The same picture at the same size and crop compresses once (or is left once, for the same reason).
        let mut cache: HashMap<(u32, [u64; 4], u64, u64), std::result::Result<(MediaId, [f64; 4], usize), &'static str>> = HashMap::new();
        let range: Vec<usize> = if all { (0..doc.slides.len()).collect() } else { vec![current] };
        for i in range {
            let Some(slide) = doc.slides.get(i).cloned() else { continue };
            let inherited = inherited_sizes(doc, &slide);
            let mut slide = slide.as_ref().clone();
            let mut pics = vec![];
            pictures_mut(&mut slide.shapes, &want, false, (1.0, 1.0), &mut pics);
            let mut touched = false;
            for (sh, (kx, ky)) in pics {
                let shape = sh.id;
                // The size it is shown at: its own (a placeholder's from its layout), stretched by its groups.
                let Some((w, h)) = sh.xfrm.map(|x| (x.w, x.h)).or_else(|| inherited.get(&shape).copied()).map(|(w, h)| (w * kx, h * ky)) else {
                    left.push(json!({"slide": i + 1, "shape": shape.0, "why": "its size on the slide could not be found"}));
                    continue;
                };
                let ShapeKind::Picture { fill } = &mut sh.kind else { continue };
                let PictureFill { media, crop, .. } = fill.clone();
                let key = (media.0, crop.map(f64::to_bits), w.to_bits(), h.to_bits());
                let hit = match cache.get(&key) {
                    Some(v) => *v,
                    None => {
                        let packed = match doc.media(media).filter(|m| !m.data.is_empty()) {
                            Some(m) => {
                                let old = m.data.len();
                                pack(&m.data, crop, w, h, ppi, delete_cropped).map(|pk| (pk, old, m.name.clone()))
                            }
                            None => Err("its picture data is missing"),
                        };
                        let v = match packed {
                            Ok((pk, old, name)) => {
                                before += old;
                                after += pk.bytes.len();
                                let stem = std::path::Path::new(&name).file_stem().map(|x| x.to_string_lossy().to_string()).unwrap_or(name);
                                let ext = if pk.content_type == "image/jpeg" { "jpg" } else { "png" };
                                let id = doc
                                    .add_media(&format!("{stem}.{ext}"), pk.content_type, pk.bytes)
                                    .ok_or_else(|| bad("picture.compress", NO_ID_SPACE))?;
                                Ok((id, pk.crop, old))
                            }
                            Err(why) => Err(why),
                        };
                        cache.insert(key, v);
                        v
                    }
                };
                if let Err(why) = hit {
                    left.push(json!({"slide": i + 1, "shape": shape.0, "why": why}));
                }
                if let Ok((id, new_crop, _)) = hit {
                    changed.push(media);
                    fill.media = id;
                    fill.crop = new_crop;
                    count += 1;
                    touched = true;
                }
            }
            if touched && let Some(sl) = doc.slides.get_mut(i) {
                *sl = Arc::new(slide);
            }
        }
        // Drop the originals nothing uses any more, so the saved file actually shrinks.
        if !changed.is_empty() {
            // Typed walk of every reference (artistic originals, fills, posters, sounds, fonts…).
            let used: HashSet<MediaId> = crate::media_refs::presentation_media(doc).into_iter().collect();
            doc.media.retain(|m| !changed.contains(&m.id) || used.contains(&m.id));
        }
        let mut out = json!({"pictures": count, "resolution": named, "deleteCropped": delete_cropped, "bytesBefore": before, "bytesAfter": after});
        if !left.is_empty() {
            out["leftAsTheyWere"] = Value::Array(left);
        }
        if after > before {
            out["note"] =
                json!("the compressed pictures take more room than before: deleting a cropped area saved a picture again, at more bytes than it had");
        }
        Ok(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 7 % 256) as u8, (y * 5 % 256) as u8, ((x ^ y) % 256) as u8]));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn pack_downsamples_to_the_shown_size() {
        // 2000 px shown at 1 inch: 150 ppi needs 150 px.
        let pk = pack(&png(2000, 1000), [0.0; 4], 72.0, 36.0, Some(150.0), true).unwrap();
        let img = image::load_from_memory(&pk.bytes).unwrap();
        assert_eq!((img.width(), img.height()), (150, 75));
        assert_eq!(pk.content_type, "image/png");
        // Already small enough: nothing to do.
        assert!(pack(&png(100, 50), [0.0; 4], 72.0, 36.0, Some(150.0), true).is_err());
        // Not a raster we re-encode.
        assert!(pack(b"<svg xmlns='http://www.w3.org/2000/svg'/>", [0.0; 4], 72.0, 72.0, Some(150.0), true).is_err());
    }

    #[test]
    fn pack_deletes_cropped_areas_or_keeps_them() {
        let src = png(400, 400);
        // Left half cropped away, shown 2 in wide at 100 ppi → 200 px of the visible half.
        let pk = pack(&src, [0.5, 0.0, 0.0, 0.0], 144.0, 288.0, Some(100.0), true).unwrap();
        assert_eq!(pk.crop, [0.0; 4]);
        let img = image::load_from_memory(&pk.bytes).unwrap();
        assert_eq!((img.width(), img.height()), (200, 400));
        // Keeping the crop: the whole image stays, scaled so the visible half has its pixels.
        let pk = pack(&src, [0.5, 0.0, 0.0, 0.0], 72.0, 72.0, Some(100.0), false).unwrap();
        assert_eq!(pk.crop, [0.5, 0.0, 0.0, 0.0]);
        let img = image::load_from_memory(&pk.bytes).unwrap();
        assert_eq!(img.width(), 200);
    }

    /// A PNG whose header claims `w` × `h` (no pixel data): enough for the size check.
    fn png_header(w: u32, h: u32) -> Vec<u8> {
        fn crc(bytes: &[u8]) -> u32 {
            let mut c = 0xFFFF_FFFFu32;
            for b in bytes {
                c ^= u32::from(*b);
                for _ in 0..8 {
                    c = if c & 1 == 1 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
                }
            }
            !c
        }
        fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
            let body: Vec<u8> = kind.iter().chain(data).copied().collect();
            out.extend((data.len() as u32).to_be_bytes());
            out.extend(&body);
            out.extend(crc(&body).to_be_bytes());
        }
        let mut ihdr = w.to_be_bytes().to_vec();
        ihdr.extend(h.to_be_bytes());
        ihdr.extend([8, 2, 0, 0, 0]);
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        chunk(&mut out, b"IHDR", &ihdr);
        chunk(&mut out, b"IDAT", &[]);
        chunk(&mut out, b"IEND", &[]);
        out
    }

    #[test]
    fn huge_pictures_are_not_decoded() {
        // 72 MP: over the cap, though within what the decoder would allocate by default.
        let data = png_header(9_000, 8_000);
        assert_eq!(
            image::ImageReader::with_format(std::io::Cursor::new(&data), image::ImageFormat::Png).into_dimensions().ok(),
            Some((9_000, 8_000))
        );
        assert!(decode(&data, image::ImageFormat::Png).is_none());
        assert!(pack(&data, [0.0; 4], 72.0, 72.0, Some(96.0), true).is_err());
    }

    /// Compressing a picture whose media is also another picture's artistic-effect original must
    /// keep that media: the effect needs it to be changed or removed.
    #[test]
    fn media_still_used_as_an_artistic_original_is_kept() {
        use deckcraft_model::style::Artistic;
        let mut s = Session::with_new();
        let big = png(1200, 600);
        let processed = png(1100, 600);
        s.edit(|doc, _| {
            let original = doc.add_media("original.png", "image/png", big.clone()).expect("media");
            let shown = doc.add_media("processed.png", "image/png", processed.clone()).expect("media");
            let slide = Arc::make_mut(doc.slides.first_mut().ok_or_else(|| bad("test", "no slide"))?);
            let xfrm = Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 72.0, 36.0));
            let with_effect =
                PictureFill { media: shown, artistic: Some(Artistic { effect: "artisticBlur".into(), original }), ..Default::default() };
            slide.shapes.push(Shape { id: ShapeId(70_001), xfrm, kind: ShapeKind::Picture { fill: with_effect }, ..Default::default() });
            slide.shapes.push(Shape {
                id: ShapeId(70_002),
                xfrm,
                kind: ShapeKind::Picture { fill: PictureFill { media: original, ..Default::default() } },
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        let r = s.execute("picture.compress", &json!({"all": true, "ppi": 96})).unwrap();
        assert_eq!(r["pictures"], 2, "{r}");
        let doc = &s.doc().unwrap().doc;
        // Every reference left in the deck resolves to media that is still there.
        for id in crate::media_refs::presentation_media(doc) {
            assert!(doc.media(id).is_some(), "{id:?} was deleted while still referenced");
        }
        assert!(doc.media.iter().any(|m| m.data.as_slice() == big.as_slice()), "the artistic original was deleted");
        assert!(!doc.media.iter().any(|m| m.data.as_slice() == processed.as_slice()), "the replaced processed picture is dropped");
    }

    /// Item 72: PowerPoint's resolutions only; left out, the presentation's default resolution, else PowerPoint's High fidelity;
    /// a picture in a scaled group is compressed for the size it is shown at; each picture left as it was is named with why.
    #[test]
    fn powerpoints_resolutions_and_the_size_shown() {
        let mut s = Session::with_new();
        s.edit(|doc, _| {
            let media = doc.add_media("big.png", "image/png", png(1440, 720)).expect("media");
            let slide = Arc::make_mut(doc.slides.first_mut().ok_or_else(|| bad("test", "no slide"))?);
            let pic = |id, x| Shape {
                id: ShapeId(id),
                xfrm: Some(deckcraft_geom::Xfrm::new(x, 0.0, 144.0, 72.0)),
                kind: ShapeKind::Picture { fill: PictureFill { media, ..Default::default() } },
                ..Default::default()
            };
            slide.shapes.push(pic(80_001, 0.0));
            // A group showing its child space at half size: the picture inside is shown 72 pt wide.
            slide.shapes.push(Shape {
                id: ShapeId(80_002),
                xfrm: Some(deckcraft_geom::Xfrm::new(200.0, 0.0, 144.0, 72.0)),
                kind: ShapeKind::Group { children: vec![pic(80_003, 0.0)], child: deckcraft_geom::Xfrm::new(0.0, 0.0, 288.0, 144.0) },
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        // Nothing sent and no default in the file: High fidelity, nothing cropped, so each is left, with the reason.
        let r = s.execute("picture.compress", &json!({"all": true})).unwrap();
        assert_eq!(r["pictures"], 0, "{r}");
        assert!(r["resolution"].as_str().unwrap().contains("High fidelity"), "{r}");
        assert!(r["leftAsTheyWere"][0]["why"].as_str().unwrap().contains("High fidelity"), "{r}");
        // A resolution PowerPoint does not offer is refused.
        let e = s.execute("picture.compress", &json!({"all": true, "ppi": 200})).unwrap_err().to_string();
        assert!(e.contains("330 (HD), 220 (Print), 150 (Web), 96 (E-mail)"), "{e}");
        // The presentation's default: 96 ppi. 144 pt (2 in) needs 192 px; the grouped one, shown 1 in, 96 px.
        s.edit(|doc, _| {
            doc.default_image_dpi = Some(96);
            Ok(())
        })
        .unwrap();
        let r = s.execute("picture.compress", &json!({"all": true})).unwrap();
        assert_eq!((r["pictures"].as_u64(), r["resolution"].as_str()), (Some(2), Some("the presentation's default resolution, 96 ppi")), "{r}");
        let doc = &s.doc().unwrap().doc;
        let mut widths: Vec<u32> = doc.media.iter().filter_map(|m| image::load_from_memory(&m.data).ok()).map(|i| i.width()).collect();
        widths.sort();
        assert_eq!(widths, [96, 192]);
    }

    /// Item 72 review: a picture in a placeholder (no box of its own) is compressed for the box its layout gives it; a selected
    /// group's pictures are compressed; a selection with no picture is refused; the answer's fields are WordCraft's.
    #[test]
    fn placeholders_groups_and_the_answer() {
        let mut s = Session::with_new();
        // The title slide's layout gives its title placeholder a box; a picture placed in it takes that box.
        let (lw, lh) = {
            let d = &s.doc().unwrap().doc;
            let slide = d.slides[0].clone();
            let ctx = deckcraft_model::resolve::Ctx::for_slide(d, &slide).expect("ctx");
            let title = slide.shapes.iter().find(|sh| sh.ph.is_some()).expect("a placeholder").clone();
            let x = deckcraft_model::resolve::xfrm(&ctx, &Shape { xfrm: None, ..title });
            (x.w, x.h)
        };
        let ph = s.doc().unwrap().doc.slides[0].shapes.iter().find(|sh| sh.ph.is_some()).unwrap().ph.clone();
        s.edit(|doc, _| {
            let media = doc.add_media("big.png", "image/png", png(3000, 3000)).expect("media");
            let slide = Arc::make_mut(doc.slides.first_mut().ok_or_else(|| bad("test", "no slide"))?);
            slide.shapes.push(Shape {
                id: ShapeId(90_001),
                xfrm: None,
                ph: ph.clone(),
                kind: ShapeKind::Picture { fill: PictureFill { media, ..Default::default() } },
                ..Default::default()
            });
            slide.shapes.push(Shape {
                id: ShapeId(90_002),
                xfrm: Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 72.0, 72.0)),
                kind: ShapeKind::Group {
                    children: vec![Shape {
                        id: ShapeId(90_003),
                        xfrm: Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 72.0, 72.0)),
                        kind: ShapeKind::Picture { fill: PictureFill { media, ..Default::default() } },
                        ..Default::default()
                    }],
                    child: deckcraft_geom::Xfrm::new(0.0, 0.0, 72.0, 72.0),
                },
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        let r = s.execute("picture.compress", &json!({"ids": [90_001], "ppi": 96})).unwrap();
        assert_eq!((r["pictures"].as_u64(), r["deleteCropped"].as_bool()), (Some(1), Some(true)), "{r}");
        assert!(r["bytesBefore"].as_u64().unwrap() > r["bytesAfter"].as_u64().unwrap(), "{r}");
        let need = ((lw / 72.0 * 96.0).ceil()).max((lh / 72.0 * 96.0).ceil()) as u32;
        let doc = &s.doc().unwrap().doc;
        let pic = doc.slides[0].shapes.iter().find(|sh| sh.id == ShapeId(90_001)).unwrap();
        let ShapeKind::Picture { fill } = &pic.kind else { panic!() };
        let img = image::load_from_memory(&doc.media(fill.media).unwrap().data).unwrap();
        assert_eq!(img.width().max(img.height()), need, "the placeholder's {lw} × {lh} pt at 96 ppi, not 1 px");
        // A selected group: its pictures.
        let r = s.execute("picture.compress", &json!({"ids": [90_002], "ppi": 96})).unwrap();
        assert_eq!(r["pictures"], 1, "{r}");
        // A selection with no picture: refused, nothing done.
        let title = s.doc().unwrap().doc.slides[0].shapes.iter().find(|sh| sh.ph.is_some() && sh.id != ShapeId(90_001)).unwrap().id;
        let e = s.execute("picture.compress", &json!({"ids": [title.0], "ppi": 96})).unwrap_err().to_string();
        assert!(e.contains("holds no picture"), "{e}");
        // High fidelity as Office writes it (32767) is High fidelity, not 32,767 ppi.
        s.edit(|doc, _| {
            doc.default_image_dpi = Some(32_767);
            Ok(())
        })
        .unwrap();
        let r = s.execute("picture.compress", &json!({"all": true})).unwrap();
        assert_eq!(r["resolution"], "the presentation's default resolution, High fidelity", "{r}");
    }

    #[test]
    fn inward_crops_go_outward_stay_and_the_reasons_are_true() {
        let src = png(400, 400);
        // Cropped in on the left, out on the top: the left half goes, the space above stays (re-based on the kept part).
        let pk = pack(&src, [0.5, -0.1, 0.0, 0.0], 72.0, 72.0, None, true).unwrap();
        let img = image::load_from_memory(&pk.bytes).unwrap();
        assert_eq!((img.width(), img.height()), (200, 400));
        assert!((pk.crop[1] + 0.1).abs() < 1e-9 && pk.crop[0] == 0.0, "{:?}", pk.crop);
        // Cropped, but deleteCropped false at High fidelity: the reason says so.
        let Err(why) = pack(&src, [0.5, 0.0, 0.0, 0.0], 72.0, 72.0, None, false) else { panic!() };
        assert!(why.contains("deleteCropped false"), "{why}");
    }
}
