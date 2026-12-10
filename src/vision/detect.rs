// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Find the card's OUTER edge in a frame.
//!
//! 1. Candidates: downscale, blur, Canny; quads from contours and from pairs of
//!    Hough lines. Besides card-shaped quads (88:63) this keeps quads shaped
//!    like a card's inner boxes: the art box, the text box and (old frame) the
//!    art-to-text frame. On real cards those inner boxes often have much
//!    stronger edges than the outer border (black or coloured border on a dark
//!    or brown table).
//! 2. Hypotheses: every inner-box candidate is extrapolated outward to the
//!    card outline it implies, using the proportions of the old (1993-2003)
//!    and modern frames (`LAYOUTS`), both ways up.
//! 3. Scoring: edge support along the outline (minus support on its
//!    extensions past the corners), plus "structure": edge support where that
//!    outline says the art box and text box should be. A real card has both;
//!    an inner box has no art box inside it at the right place, and a random
//!    rectangle in the room (a bottle label, a door) has neither. Small
//!    preferences for larger quads and for the previous frame's quad
//!    (stability) break ties.

use super::Quad;
use image::{imageops, GrayImage, RgbImage};
use imageproc::contours::{find_contours, BorderType};
use imageproc::distance_transform::Norm;
use imageproc::geometry::{approximate_polygon_dp, contour_area, convex_hull, min_area_rect};
use imageproc::point::Point;

#[derive(Debug, Clone, Copy)]
pub struct DetectConfig {
    pub work_width: u32,
    /// How many distinct outlines (best edge score first) get the full score.
    pub pool: usize,
    /// How many of the best outlines are snapped onto nearby edges and scored again.
    pub refine: usize,
    /// Penalty per unit of log side-length mismatch (keystone).
    pub skew_weight: f32,
    /// Keep tracking the previous outline while its edge and structure scores stay above these.
    pub track_min_edge: f32,
    pub track_min_struct: f32,
    /// Minimum total score for any outline to count as a card (rejects busy scenes with no card).
    pub min_total: f32,
    /// Below `sure_total`, an outline also needs this structure score (art/text box
    /// lines where a card has them): weak outlines in busy scenes lack them.
    pub min_struct: f32,
    pub sure_total: f32,
    pub min_area_frac: f32,
    pub aspect_tol: f32,
    /// Weight of the inner-structure score (art box / text box where expected).
    pub struct_weight: f32,
    /// Weight of sqrt(area fraction).
    pub area_weight: f32,
    /// Low Canny threshold for the support/line edge map (high = 3x).
    pub canny_lo: f32,
    /// Largest outline, as a fraction of the frame.
    pub max_area_frac: f32,
    /// Strongest Hough lines kept per direction.
    pub max_lines: usize,
    /// Pick the outlines to refine one region at a time (several cards), instead of the overall best.
    pub refine_spread: bool,
    /// How much shorter than 63:88 an outline may look (fraction of its height) because the
    /// card leans back from the camera, e.g. standing in a row against a wall or a sheet of
    /// paper; also allows the matching keystone (top narrower than the bottom). 0 = flat cards only.
    pub lean: f32,
    /// Low-contrast fallback: after the normal search, look again in a contrast-equalized copy
    /// of the frame (CLAHE), so a black border on a dark mat or a white border on white paper
    /// still leaves an edge, but only where the normal search found no card, and with stricter
    /// acceptance. Tracking retries on that copy when the normal edges lose a card. The
    /// detector's private copy only: OCR, picture matching and the preview see the frame as captured.
    pub clahe: bool,
    /// `lean` used by the fallback search.
    pub fallback_lean: f32,
    /// Extra total score a fallback outline needs over `min_total`; it also always needs `min_struct`.
    pub fallback_margin: f32,
}

impl Default for DetectConfig {
    fn default() -> Self {
        DetectConfig { work_width: 640, pool: 4000, refine: 40, skew_weight: 0.5, track_min_edge: 0.35, track_min_struct: 0.35, min_total: 0.8, min_struct: 0.4, sure_total: 0.9, min_area_frac: 0.03, aspect_tol: 0.10, struct_weight: 1.0, area_weight: 0.15, canny_lo: 25.0, max_area_frac: 0.95, max_lines: 20, refine_spread: false, lean: 0.1, clahe: true, fallback_lean: 0.2, fallback_margin: 0.1 }
    }
}

impl DetectConfig {
    /// Settings for `--max-card-count K>=2`: smaller cards allowed (a 3x3 binder page fills about
    /// 8% of the frame per card), more lines and refinements so every card gets its share.
    /// Following a card from frame to frame asks for a strong outline but less inner structure
    /// than the single-card follow: the outline passed the full search once already, and a
    /// card swapped in its place has to keep being followed for the swap to be seen.
    pub fn multi() -> Self {
        DetectConfig { min_area_frac: 0.015, max_area_frac: 0.6, max_lines: 32, refine: 120, refine_spread: true, track_min_edge: 0.5, track_min_struct: 0.25, ..Default::default() }
    }
}

/// Inner boxes of a card frame, as fractions of the outer card (x0, y0, x1, y1).
#[derive(Debug, Clone, Copy)]
pub struct Layout {
    #[allow(dead_code)] // label, handy when debugging
    pub name: &'static str,
    pub art: (f32, f32, f32, f32),
    pub text: (f32, f32, f32, f32),
    /// The art-to-text frame is one rectangle (old frame only).
    pub inner_frame: bool,
}

/// Measured on Essence Filter (Ice Age era) and Strix Serenade (2024).
pub const LAYOUTS: [Layout; 2] = [
    Layout { name: "old", art: (0.110, 0.075, 0.880, 0.524), text: (0.110, 0.580, 0.887, 0.896), inner_frame: true },
    Layout { name: "modern", art: (0.080, 0.110, 0.922, 0.559), text: (0.080, 0.625, 0.922, 0.925), inner_frame: false },
];

/// A box inside the card that the detector may find instead of the outline.
#[derive(Debug, Clone, Copy)]
struct Role {
    rect: (f32, f32, f32, f32),
    /// long / short side ratio of the box on a real card
    ratio: f32,
    /// the box is wider than tall on an upright card
    landscape: bool,
}

fn role_of(rect: (f32, f32, f32, f32)) -> Role {
    let w = (rect.2 - rect.0) * 63.0;
    let h = (rect.3 - rect.1) * 88.0;
    Role { rect, ratio: w.max(h) / w.min(h), landscape: w > h }
}

fn roles() -> Vec<Role> {
    let mut v = vec![role_of((0.0, 0.0, 1.0, 1.0))];
    for l in LAYOUTS {
        v.push(role_of(l.art));
        v.push(role_of(l.text));
        if l.inner_frame {
            v.push(role_of((l.art.0, l.art.1, l.art.2.max(l.text.2), l.text.3)));
        }
    }
    v
}

/// Long/short side ratio of a quad.
fn quad_ratio(q: &Quad) -> f32 {
    let a = (dist(q[0], q[1]) + dist(q[3], q[2])) / 2.0;
    let b = (dist(q[0], q[3]) + dist(q[1], q[2])) / 2.0;
    if a.min(b) <= 0.0 {
        return 0.0;
    }
    a.max(b) / a.min(b)
}

/// Point at card fractions (u, v) of quad q (TL, TR, BR, BL), bilinear; u, v may lie outside 0..1.
pub fn card_point(q: &Quad, u: f32, v: f32) -> (f32, f32) {
    let top = (q[0].0 + (q[1].0 - q[0].0) * u, q[0].1 + (q[1].1 - q[0].1) * u);
    let bot = (q[3].0 + (q[2].0 - q[3].0) * u, q[3].1 + (q[2].1 - q[3].1) * u);
    (top.0 + (bot.0 - top.0) * v, top.1 + (bot.1 - top.1) * v)
}

/// Card outlines implied by candidate `q` if it is the box `role` of a card,
/// for each way the card can be oriented around that box.
fn extrapolate(q: &Quad, role: &Role) -> Vec<Quad> {
    let base = order_portrait(*q); // long side vertical
    let mut out = Vec::new();
    for k in 0..4 {
        let p: Quad = [base[k], base[(k + 1) % 4], base[(k + 2) % 4], base[(k + 3) % 4]];
        // In p, p0->p1 runs along the card's x axis.
        let x_long = dist(p[0], p[1]) > dist(p[0], p[3]);
        if x_long != role.landscape {
            continue;
        }
        let (x0, y0, x1, y1) = role.rect;
        let u = |cx: f32| (cx - x0) / (x1 - x0);
        let v = |cy: f32| (cy - y0) / (y1 - y0);
        let o = [card_point(&p, u(0.0), v(0.0)), card_point(&p, u(1.0), v(0.0)), card_point(&p, u(1.0), v(1.0)), card_point(&p, u(0.0), v(1.0))];
        out.push(order_portrait(o));
    }
    out
}

/// Edge support where `layout` puts the art and text boxes inside outline `q`
/// (either way up), each line searched over small offsets.
fn structure_support(map: &GrayImage, q: &Quad, layout: &Layout) -> f32 {
    let mut best = 0f32;
    for flip in [false, true] {
        let mut sum = 0.0;
        let mut n = 0.0;
        for r in [layout.art, layout.text] {
            let (x0, y0, x1, y1) = if flip { (1.0 - r.2, 1.0 - r.3, 1.0 - r.0, 1.0 - r.1) } else { r };
            // horizontal lines (y fixed), vertical lines (x fixed)
            // A structural line is a straight edge with little edge around it;
            // text and texture light up the parallels too, so they are subtracted.
            for y in [y0, y1] {
                let seg = |d: f32| segment_support(map, card_point(q, x0 + 0.03, y + d), card_point(q, x1 - 0.03, y + d));
                let on = [-0.012, -0.006, 0.0, 0.006, 0.012].iter().map(|&d| seg(d)).fold(0.0, f32::max);
                let off = [-0.05, -0.03, 0.03, 0.05].iter().map(|&d| seg(d)).sum::<f32>() / 4.0;
                sum += on - 0.7 * off;
                n += 1.0;
            }
            for x in [x0, x1] {
                let seg = |d: f32| segment_support(map, card_point(q, x + d, y0 + 0.03), card_point(q, x + d, y1 - 0.03));
                let on = [-0.015, -0.0075, 0.0, 0.0075, 0.015].iter().map(|&d| seg(d)).fold(0.0, f32::max);
                let off = [-0.06, -0.035, 0.035, 0.06].iter().map(|&d| seg(d)).sum::<f32>() / 4.0;
                sum += on - 0.7 * off;
                n += 1.0;
            }
        }
        best = best.max(sum / n);
    }
    best
}

pub const CARD_ASPECT: f32 = 88.0 / 63.0;

fn dist(a: (f32, f32), b: (f32, f32)) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

/// Order 4 points as TL, TR, BR, BL with the long side vertical (portrait).
pub fn order_portrait(pts: [(f32, f32); 4]) -> Quad {
    // sort by angle around the centroid -> clockwise in image coords
    let cx = pts.iter().map(|p| p.0).sum::<f32>() / 4.0;
    let cy = pts.iter().map(|p| p.1).sum::<f32>() / 4.0;
    let mut v = pts.to_vec();
    v.sort_by(|a, b| {
        let aa = (a.1 - cy).atan2(a.0 - cx);
        let bb = (b.1 - cy).atan2(b.0 - cx);
        aa.partial_cmp(&bb).unwrap()
    });
    // start at the point with the smallest x+y (top-left-most)
    let start = (0..4).min_by(|&i, &j| (v[i].0 + v[i].1).partial_cmp(&(v[j].0 + v[j].1)).unwrap()).unwrap();
    let mut q: Quad = [v[start], v[(start + 1) % 4], v[(start + 2) % 4], v[(start + 3) % 4]];
    // If the top edge is the long one, the card is landscape: rotate so the
    // long side is vertical (which 90-degree way is resolved later by trying
    // 0/180 degrees on the title).
    let top = dist(q[0], q[1]);
    let left = dist(q[0], q[3]);
    if top > left {
        q = [q[3], q[0], q[1], q[2]];
    }
    q
}

fn quad_aspect(q: &Quad) -> f32 {
    let w = (dist(q[0], q[1]) + dist(q[3], q[2])) / 2.0;
    let h = (dist(q[0], q[3]) + dist(q[1], q[2])) / 2.0;
    if w <= 0.0 {
        return 0.0;
    }
    h / w
}

fn poly_area(q: &[(f32, f32)]) -> f32 {
    let mut a = 0.0;
    for i in 0..q.len() {
        let (x1, y1) = q[i];
        let (x2, y2) = q[(i + 1) % q.len()];
        a += x1 * y2 - x2 * y1;
    }
    a.abs() / 2.0
}

#[derive(Debug, Clone)]
pub struct Detection {
    pub quad: Quad,
    /// Fraction of the frame the quad covers.
    #[allow(dead_code)]
    pub area_frac: f32,
    #[cfg_attr(not(test), allow(dead_code))]
    pub aspect: f32,
}

fn candidates_from_edges(edges: &GrayImage, cfg: &DetectConfig, out: &mut Vec<(Quad, f32)>) {
    let (w, h) = edges.dimensions();
    let frame_area = (w * h) as f32;
    let contours = find_contours::<i32>(edges);
    for c in contours.iter() {
        // Holes matter too: when the card outline touches other edges (table,
        // hand), its outer contour is merged with them, but the region just
        // inside the outline is still a clean enclosed hole.
        let _ = BorderType::Outer;
        if c.points.len() < 20 {
            continue;
        }
        let hull = convex_hull(c.points.clone());
        if hull.len() < 4 {
            continue;
        }
        let harea = contour_area(&hull).abs() as f32;
        if harea < 0.25 * cfg.min_area_frac * frame_area || harea > 0.95 * frame_area {
            continue;
        }
        let peri: f64 = hull
            .iter()
            .zip(hull.iter().cycle().skip(1))
            .map(|(a, b)| (((a.x - b.x).pow(2) + (a.y - b.y).pow(2)) as f64).sqrt())
            .sum();
        let approx = approximate_polygon_dp(&hull, peri * 0.02, true);
        let pts4: Option<[(f32, f32); 4]> = if approx.len() == 4 {
            Some([0, 1, 2, 3].map(|i| (approx[i].x as f32, approx[i].y as f32)))
        } else {
            // Rounded corners or a clipped corner: use the min-area rectangle if
            // the hull fills it well.
            let r = min_area_rect(&hull);
            let rp = r.map(|p: Point<i32>| (p.x as f32, p.y as f32));
            let rarea = poly_area(&rp);
            if rarea > 0.0 && harea / rarea > 0.88 {
                Some(rp)
            } else {
                None
            }
        };
        if let Some(p) = pts4 {
            let q = order_portrait(p);
            if ratio_matches(&q, cfg) {
                out.push((q, poly_area(&q) / frame_area));
            }
        }
    }
}

/// Convex with all turns the same way and no very sharp corner.
#[cfg(test)]
fn is_convex(q: &Quad) -> bool {
    is_convex_k(q, 0.75)
}

/// Convex, no very sharp corner, and opposite sides about the same length: the top/bottom
/// ratio within `k`..1/`k`, left/right within 0.75..1.33.
fn is_convex_k(q: &Quad, k: f32) -> bool {
    let mut sign = 0.0f32;
    for i in 0..4 {
        let (a, b, c) = (q[i], q[(i + 1) % 4], q[(i + 2) % 4]);
        let (u, v) = ((b.0 - a.0, b.1 - a.1), (c.0 - b.0, c.1 - b.1));
        let cross = u.0 * v.1 - u.1 * v.0;
        let cos = (u.0 * v.0 + u.1 * v.1) / ((u.0.hypot(u.1) * v.0.hypot(v.1)).max(1e-6));
        // corner angle = 180 - turn; reject corners sharper than ~55 or flatter than ~125 degrees
        if cos.abs() > 0.34 {
            return false;
        }
        if sign == 0.0 {
            sign = cross.signum();
        } else if cross.signum() != sign {
            return false;
        }
    }
    // opposite sides of a (mildly tilted) card are about the same length
    let r1 = dist(q[0], q[1]) / dist(q[3], q[2]).max(1e-3);
    let r2 = dist(q[0], q[3]) / dist(q[1], q[2]).max(1e-3);
    (k..1.0 / k).contains(&r1) && (0.75..1.33).contains(&r2)
}

/// The quad's side ratio matches a card or one of its inner boxes.
fn ratio_matches(q: &Quad, cfg: &DetectConfig) -> bool {
    let r = quad_ratio(q);
    roles().iter().any(|role| role_ratio_ok(r, role, cfg, 1.0))
}

/// Long/short ratio `r` fits box `role`, within `cfg.aspect_tol * slack`. A card leaning back
/// (`cfg.lean`) looks shorter: a portrait box's ratio drops, a landscape box's ratio grows.
fn role_ratio_ok(r: f32, role: &Role, cfg: &DetectConfig, slack: f32) -> bool {
    let t = cfg.aspect_tol * slack;
    let x = r / role.ratio;
    if role.landscape {
        x >= 1.0 - t && x <= (1.0 + t) / (1.0 - cfg.lean)
    } else {
        x >= 1.0 - t - cfg.lean && x <= 1.0 + t
    }
}

/// Height/width of an outline fits a card (63:88), allowing for `cfg.lean`.
fn aspect_ok(q: &Quad, cfg: &DetectConfig) -> bool {
    let x = quad_aspect(q) / CARD_ASPECT;
    x >= 1.0 - cfg.aspect_tol - cfg.lean && x <= 1.0 + cfg.aspect_tol
}

/// The outline only fits a card thanks to `cfg.lean` (shorter than 63:88 allows, or more
/// keystone than a flat card shows). Such an outline must lie wholly in the frame: a card cut
/// off by the frame edge has no known height, and a short piece of it would pass for a leaning card.
fn leans(q: &Quad, cfg: &DetectConfig) -> bool {
    let r1 = dist(q[0], q[1]) / dist(q[3], q[2]).max(1e-3);
    cfg.lean > 0.0 && (quad_aspect(q) / CARD_ASPECT < 1.0 - cfg.aspect_tol || !(0.75..1.33).contains(&r1))
}

fn in_frame(q: &Quad, w: f32, h: f32) -> bool {
    q.iter().all(|p| p.0 >= 0.0 && p.1 >= 0.0 && p.0 <= w && p.1 <= h)
}

/// In the frame and clear of its edges (0.5%): a card running off the frame has a side on the edge.
fn clear_of_edges(q: &Quad, w: f32, h: f32) -> bool {
    let (mx, my) = (0.005 * w, 0.005 * h);
    q.iter().all(|p| p.0 >= mx && p.1 >= my && p.0 <= w - mx && p.1 <= h - my)
}

/// `is_convex`, with the wider top/bottom keystone of a leaning card when `cfg.lean` > 0.
fn shape_ok(q: &Quad, cfg: &DetectConfig) -> bool {
    is_convex_k(q, if cfg.lean > 0.0 { 0.68 } else { 0.75 })
}

/// Fraction of points on segment p-q that lie on an edge (0 if mostly off-frame).
fn segment_support(map: &GrayImage, p: (f32, f32), q: (f32, f32)) -> f32 {
    let (w, h) = map.dimensions();
    let n = (dist(p, q) / 2.0).max(8.0) as usize;
    let mut hit = 0;
    let mut tot = 0;
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let (x, y) = (p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t);
        if x < 0.0 || y < 0.0 || x >= w as f32 || y >= h as f32 {
            continue;
        }
        tot += 1;
        if map.get_pixel(x as u32, y as u32).0[0] > 0 {
            hit += 1;
        }
    }
    if tot < n / 2 {
        return 0.0;
    }
    hit as f32 / tot as f32
}

/// How card-like a quad's outline is. Per side: edge support along the side
/// minus part of the support on its extensions past the corners (a card edge
/// stops at the corner; a background line keeps going). The weakest side
/// counts only if positive, so a card with one hidden side still scores, but
/// below an equally good fully visible one.
fn line_inter(l1: ((f32, f32), (f32, f32)), l2: ((f32, f32), (f32, f32))) -> Option<(f32, f32)> {
    let ((x1, y1), (x2, y2)) = l1;
    let ((x3, y3), (x4, y4)) = l2;
    let den = (x1 - x2) * (y3 - y4) - (y1 - y2) * (x3 - x4);
    if den.abs() < 1e-6 {
        return None;
    }
    let t = ((x1 - x3) * (y3 - y4) - (y1 - y3) * (x3 - x4)) / den;
    Some((x1 + t * (x2 - x1), y1 + t * (y2 - y1)))
}

/// Move each side (each end independently, a few pixels along its normal) onto
/// the strongest nearby edge, then rebuild the corners from the moved sides.
fn refine(map: &GrayImage, q: &Quad) -> Quad {
    const R: i32 = 5;
    let mut q = *q;
    for _ in 0..2 {
        let mut lines = [((0.0, 0.0), (0.0, 0.0)); 4];
        for i in 0..4 {
            let (a, b) = (q[i], q[(i + 1) % 4]);
            let len = dist(a, b).max(1.0);
            let n = (-(b.1 - a.1) / len, (b.0 - a.0) / len);
            let mut best = (f32::MIN, a, b);
            for oa in -R..=R {
                for ob in -R..=R {
                    let pa = (a.0 + n.0 * oa as f32, a.1 + n.1 * oa as f32);
                    let pb = (b.0 + n.0 * ob as f32, b.1 + n.1 * ob as f32);
                    let lerp = |t: f32| (pa.0 + (pb.0 - pa.0) * t, pa.1 + (pb.1 - pa.1) * t);
                    let s = segment_support(map, lerp(0.1), lerp(0.9)) - 0.003 * (oa.abs() + ob.abs()) as f32;
                    if s > best.0 {
                        best = (s, pa, pb);
                    }
                }
            }
            lines[i] = (best.1, best.2);
        }
        let old = q;
        for i in 0..4 {
            q[i] = line_inter(lines[(i + 3) % 4], lines[i]).unwrap_or(old[i]);
        }
    }
    q
}

pub fn quad_score(map: &GrayImage, q: &Quad) -> f32 {
    let short = dist(q[0], q[1]).min(dist(q[0], q[3]));
    let (w, h) = (map.width() as f32, map.height() as f32);
    let outside = |p: (f32, f32)| p.0 < 1.0 || p.1 < 1.0 || p.0 > w - 2.0 || p.1 > h - 2.0;
    let mut sides: Vec<f32> = (0..4)
        .filter_map(|i| {
            let (a, b) = (q[i], q[(i + 1) % 4]);
            // a side cut off by the frame edge says nothing either way
            let mid = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
            if outside(mid) && (outside(a) || outside(b)) {
                return None;
            }
            let d = (b.0 - a.0, b.1 - a.1);
            let e = 0.15;
            let before = segment_support(map, (a.0 - d.0 * e, a.1 - d.1 * e), (a.0 - d.0 * 0.03, a.1 - d.1 * 0.03));
            let after = segment_support(map, (b.0 + d.0 * 0.03, b.1 + d.1 * 0.03), (b.0 + d.0 * e, b.1 + d.1 * e));
            // parallels just inside and outside: a real outline is a lone line
            let len = d.0.hypot(d.1).max(1.0);
            let (nx, ny) = (-d.1 / len, d.0 / len);
            let off: f32 = [-0.08f32, -0.045, 0.045, 0.08]
                .iter()
                .map(|&k| {
                    let o = k * short;
                    segment_support(map, (a.0 + nx * o + d.0 * 0.1, a.1 + ny * o + d.1 * 0.1), (b.0 + nx * o - d.0 * 0.1, b.1 + ny * o - d.1 * 0.1))
                })
                .sum::<f32>()
                / 4.0;
            Some(segment_support(map, a, b) - 0.6 * (before + after) / 2.0 - 0.5 * off)
        })
        .collect();
    if sides.len() < 3 {
        return 0.0;
    }
    sides.sort_by(|a, b| b.partial_cmp(a).unwrap());
    let n = sides.len();
    let s = (sides[..n - 1].iter().sum::<f32>() + sides[n - 1].max(0.0)) / n as f32;
    // one side unseen: slightly less sure than a full outline
    if n == 3 { s * 0.92 } else { s }
}

/// Line-based finder: Hough lines in two roughly perpendicular families; every
/// pair of pairs forms a quad; keep card-shaped quads whose four sides are
/// actually backed by edge pixels. Works when the card outline touches other
/// edges (table, hand, objects), where contour tracing merges everything.
fn candidates_from_lines(edges: &GrayImage, support_map: &GrayImage, cfg: &DetectConfig, out: &mut Vec<(Quad, f32)>) {
    use imageproc::hough::{detect_lines, LineDetectionOptions, PolarLine};
    let (w, h) = edges.dimensions();
    let frame_area = (w * h) as f32;
    let lines = detect_lines(edges, LineDetectionOptions { vote_threshold: (h as f32 * 0.12) as u32, suppression_radius: 6 });
    let (mut vert, mut horz): (Vec<PolarLine>, Vec<PolarLine>) = (vec![], vec![]);
    for l in lines {
        let a = l.angle_in_degrees;
        if a <= 20 || a >= 160 {
            vert.push(l);
        } else if (70..=110).contains(&a) {
            horz.push(l);
        }
    }
    // detect_lines doesn't rank by votes; rank by edge pixels along the line.
    let strength = |l: &PolarLine| -> usize {
        let t = (l.angle_in_degrees as f32).to_radians();
        let (c, s) = (t.cos(), t.sin());
        let mut n = 0;
        if s.abs() > 0.5 {
            for x in 0..w {
                let y = (l.r - x as f32 * c) / s;
                if y >= 0.0 && y < h as f32 && support_map.get_pixel(x, y as u32).0[0] > 0 {
                    n += 1;
                }
            }
        } else {
            for y in 0..h {
                let x = (l.r - y as f32 * s) / c;
                if x >= 0.0 && x < w as f32 && support_map.get_pixel(x as u32, y).0[0] > 0 {
                    n += 1;
                }
            }
        }
        n
    };
    vert.sort_by_key(|l| std::cmp::Reverse(strength(l)));
    horz.sort_by_key(|l| std::cmp::Reverse(strength(l)));
    vert.truncate(cfg.max_lines);
    horz.truncate(cfg.max_lines);
    if std::env::var("MTGCAT_DEBUG_EDGES").is_ok() {
        eprintln!("vert {:?}", vert.iter().map(|l| (l.r as i32, l.angle_in_degrees)).collect::<Vec<_>>());
        eprintln!("horz {:?}", horz.iter().map(|l| (l.r as i32, l.angle_in_degrees)).collect::<Vec<_>>());
    }
    let inter = |a: &PolarLine, b: &PolarLine| -> Option<(f32, f32)> {
        let (t1, t2) = ((a.angle_in_degrees as f32).to_radians(), (b.angle_in_degrees as f32).to_radians());
        let det = t1.cos() * t2.sin() - t1.sin() * t2.cos();
        if det.abs() < 1e-3 {
            return None;
        }
        let x = (a.r * t2.sin() - b.r * t1.sin()) / det;
        let y = (b.r * t1.cos() - a.r * t2.cos()) / det;
        Some((x, y))
    };
    let support = |p: (f32, f32), q: (f32, f32)| segment_support(support_map, p, q);
    for i in 0..vert.len() {
        for j in i + 1..vert.len() {
            for k in 0..horz.len() {
                for l in k + 1..horz.len() {
                    let (v1, v2, h1, h2) = (&vert[i], &vert[j], &horz[k], &horz[l]);
                    let pts = [inter(v1, h1), inter(v2, h1), inter(v2, h2), inter(v1, h2)];
                    let Some(pts) = pts.into_iter().collect::<Option<Vec<_>>>() else { continue };
                    if pts.iter().any(|p| p.0 < -2.0 || p.1 < -2.0 || p.0 > w as f32 + 2.0 || p.1 > h as f32 + 2.0) {
                        continue;
                    }
                    let q = order_portrait([pts[0], pts[1], pts[2], pts[3]]);
                    let area = poly_area(&q) / frame_area;
                    if area < 0.25 * cfg.min_area_frac || area > 0.9 {
                        continue;
                    }
                    if !ratio_matches(&q, cfg) {
                        continue;
                    }
                    let s: Vec<f32> = (0..4).map(|e| support(q[e], q[(e + 1) % 4])).collect();
                    let min = s.iter().cloned().fold(1.0, f32::min);
                    let mean = s.iter().sum::<f32>() / 4.0;
                    if min >= 0.45 && mean >= 0.65 {
                        out.push((q, area));
                    }
                }
            }
        }
    }
    // Three-sided cards: one short side has no usable edge (card top against a
    // dark object, bottom cut by the frame). Predict it from the card aspect
    // ratio and require only the other three sides.
    for i in 0..vert.len() {
        for j in i + 1..vert.len() {
            for h1 in horz.iter() {
                let (Some(a), Some(b)) = (inter(&vert[i], h1), inter(&vert[j], h1)) else { continue };
                let wd = dist(a, b);
                if wd < w as f32 * 0.08 {
                    continue;
                }
                for dir in [-1.0f32, 1.0] {
                    let h2 = PolarLine { r: h1.r + dir * wd * CARD_ASPECT, angle_in_degrees: h1.angle_in_degrees };
                    let (Some(c), Some(d)) = (inter(&vert[j], &h2), inter(&vert[i], &h2)) else { continue };
                    let pts = [a, b, c, d];
                    let (mx, my) = (w as f32 * 0.04, h as f32 * 0.04);
                    if pts.iter().any(|p| p.0 < -mx || p.1 < -my || p.0 > w as f32 + mx || p.1 > h as f32 + my) {
                        continue;
                    }
                    let q = order_portrait(pts);
                    let area = poly_area(&q) / frame_area;
                    if area < cfg.min_area_frac || area > 0.9 || !aspect_ok(&q, cfg) {
                        continue;
                    }
                    // sides: a-b (h1), b-c (vert j), d-a (vert i); c-d is predicted
                    let s = [support(a, b), support(b, c), support(d, a)];
                    let min = s.iter().cloned().fold(1.0, f32::min);
                    let mean = s.iter().sum::<f32>() / 3.0;
                    if min >= 0.55 && mean >= 0.7 {
                        // slight preference for fully supported quads of similar size
                        out.push((q, area));
                    }
                }
            }
        }
    }
}

/// Edge maps of one frame at the working resolution, shared by the single-card and
/// multi-card searches.
struct Maps {
    /// working pixels per frame pixel
    scale: f32,
    sw: f32,
    sh: f32,
    frame_area: f32,
    blurred: GrayImage,
    raw: GrayImage,
    support: GrayImage,
    /// grayscale working image, for the low-contrast maps
    gray: GrayImage,
    /// low-contrast maps, made on first use (fallback search, tracking retry)
    lc: std::cell::OnceCell<LcMaps>,
}

/// Edge maps of the contrast-equalized frame: CLAHE edges added to the normal ones.
struct LcMaps {
    eq: GrayImage,
    raw: GrayImage,
    support: GrayImage,
}

impl Maps {
    fn lc(&self, cfg: &DetectConfig) -> &LcMaps {
        self.lc.get_or_init(|| {
            let eq = imageproc::filter::gaussian_blur_f32(&clahe(&self.gray, 8, 3.0), 1.2);
            let mut raw = imageproc::edges::canny(&eq, cfg.canny_lo, cfg.canny_lo * 3.0);
            for (a, b) in raw.pixels_mut().zip(self.raw.pixels()) {
                a.0[0] = a.0[0].max(b.0[0]);
            }
            let support = imageproc::morphology::dilate(&raw, Norm::LInf, 2);
            if let Ok(d) = std::env::var("MTGCAT_DEBUG_EDGES") {
                let _ = eq.save(format!("{d}/clahe.png"));
                let _ = support.save(format!("{d}/support-lc.png"));
            }
            LcMaps { eq, raw, support }
        })
    }
}

/// The edge maps one search runs on.
struct EdgeSet<'a> {
    /// images traced for contours, with their Canny thresholds
    contour: Vec<(&'a GrayImage, f32, f32)>,
    raw: &'a GrayImage,
    support: &'a GrayImage,
    /// outlines (working pixels) blanked from the contour and line inputs
    mask: Vec<Quad>,
}

/// Contrast-limited adaptive histogram equalization: each of `tiles` x `tiles` regions gets
/// its own histogram equalization (each bin clipped at `clip` times the mean bin, the excess
/// spread over all bins), blended bilinearly between tile centres. Dark-on-dark and
/// light-on-light steps are stretched; flat regions stay flat (the clip limits noise gain).
pub fn clahe(g: &GrayImage, tiles: u32, clip: f32) -> GrayImage {
    let (w, h) = g.dimensions();
    let (tw, th) = (w.div_ceil(tiles), h.div_ceil(tiles));
    let mut luts = vec![[0u8; 256]; (tiles * tiles) as usize];
    for ty in 0..tiles {
        for tx in 0..tiles {
            let mut hist = [0u32; 256];
            let (x0, y0) = (tx * tw, ty * th);
            let (x1, y1) = ((x0 + tw).min(w), (y0 + th).min(h));
            for y in y0..y1 {
                for x in x0..x1 {
                    hist[g.get_pixel(x, y).0[0] as usize] += 1;
                }
            }
            let n = ((x1.saturating_sub(x0)) * (y1.saturating_sub(y0))).max(1);
            let limit = ((clip * n as f32 / 256.0) as u32).max(1);
            let mut excess = 0;
            for b in hist.iter_mut() {
                if *b > limit {
                    excess += *b - limit;
                    *b = limit;
                }
            }
            let add = excess / 256;
            let mut cdf = 0u32;
            let lut = &mut luts[(ty * tiles + tx) as usize];
            for (i, b) in hist.iter().enumerate() {
                cdf += b + add;
                lut[i] = ((cdf as f32 * 255.0 / n as f32).round()).min(255.0) as u8;
            }
        }
    }
    let mut out = GrayImage::new(w, h);
    for y in 0..h {
        let fy = (y as f32 + 0.5) / th as f32 - 0.5;
        let ty0 = fy.floor().clamp(0.0, (tiles - 1) as f32) as u32;
        let ty1 = (ty0 + 1).min(tiles - 1);
        let ay = (fy - ty0 as f32).clamp(0.0, 1.0);
        for x in 0..w {
            let fx = (x as f32 + 0.5) / tw as f32 - 0.5;
            let tx0 = fx.floor().clamp(0.0, (tiles - 1) as f32) as u32;
            let tx1 = (tx0 + 1).min(tiles - 1);
            let ax = (fx - tx0 as f32).clamp(0.0, 1.0);
            let v = g.get_pixel(x, y).0[0] as usize;
            let l = |tx: u32, ty: u32| luts[(ty * tiles + tx) as usize][v] as f32;
            let top = l(tx0, ty0) * (1.0 - ax) + l(tx1, ty0) * ax;
            let bot = l(tx0, ty1) * (1.0 - ax) + l(tx1, ty1) * ax;
            out.put_pixel(x, y, image::Luma([(top * (1.0 - ay) + bot * ay).round() as u8]));
        }
    }
    out
}

fn maps(frame: &RgbImage, cfg: &DetectConfig) -> Maps {
    let (fw, fh) = frame.dimensions();
    let scale = cfg.work_width as f32 / fw as f32;
    let small = if fw > cfg.work_width {
        imageops::resize(frame, cfg.work_width, (fh as f32 * scale).round() as u32, imageops::FilterType::Triangle)
    } else {
        frame.clone()
    };
    let scale = small.width() as f32 / fw as f32;
    let gray = imageops::grayscale(&small);
    let blurred = imageproc::filter::gaussian_blur_f32(&gray, 1.2);
    // Edges for support and lines: luminance plus two colour-opponent channels,
    // so a dark green border on brown cardboard (same brightness, different
    // colour) still has an edge.
    let mut rg = GrayImage::new(small.width(), small.height());
    let mut by = GrayImage::new(small.width(), small.height());
    for (x, y, p) in small.enumerate_pixels() {
        let (r, g, b) = (p.0[0] as i32, p.0[1] as i32, p.0[2] as i32);
        rg.put_pixel(x, y, image::Luma([(128 + (r - g)).clamp(0, 255) as u8]));
        by.put_pixel(x, y, image::Luma([(128 + (b - (r + g) / 2)).clamp(0, 255) as u8]));
    }
    let mut raw = imageproc::edges::canny(&blurred, cfg.canny_lo, cfg.canny_lo * 3.0);
    for ch in [rg, by] {
        let e = imageproc::edges::canny(&imageproc::filter::gaussian_blur_f32(&ch, 1.2), cfg.canny_lo * 0.6, cfg.canny_lo * 1.8);
        for (a, b) in raw.pixels_mut().zip(e.pixels()) {
            a.0[0] = a.0[0].max(b.0[0]);
        }
    }
    let support = imageproc::morphology::dilate(&raw, Norm::LInf, 2);
    if let Ok(d) = std::env::var("MTGCAT_DEBUG_EDGES") {
        let _ = support.save(format!("{d}/support.png"));
    }
    let (sw, sh) = (small.width() as f32, small.height() as f32);
    Maps { scale, sw, sh, frame_area: sw * sh, blurred, raw, support, gray, lc: std::cell::OnceCell::new() }
}

/// Tracking: the outline `p` (frame pixels) from the previous frame, snapped onto this
/// frame's edges, when it still looks like a card. Returns the outline (working pixels),
/// its area fraction and its score.
fn track_one(m: &Maps, cfg: &DetectConfig, p: &Quad) -> Option<(Quad, f32, f32)> {
    track_on(m, &m.support, cfg, p).or_else(|| {
        // a low-contrast card: its outline may only show in the equalized edges
        if cfg.clahe {
            let c = DetectConfig { lean: cfg.lean.max(cfg.fallback_lean), ..*cfg };
            track_on(m, &m.lc(cfg).support, &c, p).filter(|t| in_frame(&t.0, m.sw, m.sh))
        } else {
            None
        }
    })
}

fn track_on(m: &Maps, support: &GrayImage, cfg: &DetectConfig, p: &Quad) -> Option<(Quad, f32, f32)> {
    let q = refine(support, &p.map(|(x, y)| (x * m.scale, y * m.scale)));
    if shape_ok(&q, cfg) && aspect_ok(&q, cfg) {
        let e = quad_score(support, &q);
        let st = LAYOUTS.iter().map(|l| structure_support(support, &q, l)).fold(0.0, f32::max);
        if std::env::var_os("MTGCAT_DEBUG_TRACK").is_some() {
            eprintln!("track_one: edge {e:.3} struct {st:.3} total {:.3} at {:?}", e + cfg.struct_weight * st, q.map(|p| ((p.0 / m.scale) as i32, (p.1 / m.scale) as i32)));
        }
        if e >= cfg.track_min_edge && st >= cfg.track_min_struct && e + cfg.struct_weight * st >= cfg.min_total {
            return Some((q, poly_area(&q) / m.frame_area, e + cfg.struct_weight * st));
        }
    }
    None
}

/// Full search: every plausible card outline (working pixels) that passes the score
/// thresholds, best first, as (outline, area fraction, total score).
fn search(m: &Maps, cfg: &DetectConfig, prev: Option<&Quad>) -> Vec<(Quad, f32, f32)> {
    let es = EdgeSet { contour: vec![(&m.blurred, 20.0, 60.0), (&m.blurred, 40.0, 120.0)], raw: &m.raw, support: &m.support, mask: vec![] };
    search_in(m, &es, cfg, prev, &[])
}

/// Clear `img` inside outline `q`, grown by 4% about its centre.
fn blank(img: &mut GrayImage, q: &Quad) {
    let (cx, cy) = (q.iter().map(|p| p.0).sum::<f32>() / 4.0, q.iter().map(|p| p.1).sum::<f32>() / 4.0);
    let g = q.map(|p| (cx + (p.0 - cx) * 1.04, cy + (p.1 - cy) * 1.04));
    let b = bbox(&g);
    let (w, h) = img.dimensions();
    let inside = |x: f32, y: f32| {
        let mut sign = 0.0f32;
        for i in 0..4 {
            let (a, c) = (g[i], g[(i + 1) % 4]);
            let s = ((c.0 - a.0) * (y - a.1) - (c.1 - a.1) * (x - a.0)).signum();
            if sign == 0.0 {
                sign = s;
            } else if s != sign {
                return false;
            }
        }
        true
    };
    for y in (b.1.max(0.0) as u32)..(b.3.max(0.0) as u32).min(h) {
        for x in (b.0.max(0.0) as u32)..(b.2.max(0.0) as u32).min(w) {
            if inside(x as f32, y as f32) {
                img.put_pixel(x, y, image::Luma([0]));
            }
        }
    }
}

/// Low-contrast fallback search (`cfg.clahe`): the equalized edges, `fallback_lean`, only
/// outside `taken` (outlines of cards already found, working pixels, blanked from the edges
/// the candidates come from), stricter acceptance.
fn search_fallback(m: &Maps, cfg: &DetectConfig, prev: Option<&Quad>, taken: &[Quad]) -> Vec<(Quad, f32, f32)> {
    let lc = m.lc(cfg);
    let es = EdgeSet { contour: vec![(&lc.eq, 40.0, 120.0)], raw: &lc.raw, support: &lc.support, mask: taken.to_vec() };
    let c = DetectConfig { lean: cfg.lean.max(cfg.fallback_lean), min_total: cfg.min_total + cfg.fallback_margin, sure_total: f32::INFINITY, ..*cfg };
    let boxes: Vec<_> = taken.iter().map(bbox).collect();
    // A low-contrast card counts only when it is wholly in view: with one side cut off by the
    // frame edge, texture (wood grain, cloth) equalized into strong lines can pass for one.
    search_in(m, &es, &c, prev, &boxes).into_iter().filter(|f| in_frame(&f.0, m.sw, m.sh)).collect()
}

fn search_in(m: &Maps, es: &EdgeSet, cfg: &DetectConfig, prev: Option<&Quad>, taken: &[(f32, f32, f32, f32)]) -> Vec<(Quad, f32, f32)> {
    let (scale, sw, sh, frame_area) = (m.scale, m.sw, m.sh, m.frame_area);
    let support_map = es.support;
    let prof = std::env::var_os("MTGCAT_PROFILE").is_some();
    let tp = std::time::Instant::now();
    let mut cands = Vec::new();
    for &(img, lo, hi) in &es.contour {
        let mut edges = imageproc::edges::canny(img, lo, hi);
        for q in &es.mask {
            blank(&mut edges, q);
        }
        let edges = imageproc::morphology::dilate(&edges, Norm::LInf, 1);
        if let Ok(d) = std::env::var("MTGCAT_DEBUG_EDGES") {
            let _ = edges.save(format!("{d}/edges-{lo}.png"));
        }
        candidates_from_edges(&edges, cfg, &mut cands);
    }
    let t_contours = tp.elapsed();
    if es.mask.is_empty() {
        candidates_from_lines(es.raw, support_map, cfg, &mut cands);
    } else {
        let mut raw = es.raw.clone();
        for q in &es.mask {
            blank(&mut raw, q);
        }
        candidates_from_lines(&raw, support_map, cfg, &mut cands);
    }
    let t_lines = tp.elapsed();
    // Expand inner-box candidates to the outlines they imply.
    let all_roles = roles();
    let mut hyps: Vec<Quad> = Vec::new();
    for (q, _) in &cands {
        let r = quad_ratio(q);
        for (i, role) in all_roles.iter().enumerate() {
            if !role_ratio_ok(r, role, cfg, 1.2) {
                continue;
            }
            if i == 0 {
                hyps.push(*q);
            } else {
                hyps.extend(extrapolate(q, role));
            }
        }
    }
    // Plausible outlines only: card-shaped, big enough, mostly in the frame
    // (a card may run off the bottom or a side a little).
    hyps.retain(|o| {
        let a = poly_area(o) / frame_area;
        shape_ok(o, cfg)
            && a >= cfg.min_area_frac
            && a <= cfg.max_area_frac
            && aspect_ok(o, cfg)
            && o.iter().all(|p| p.0 > -0.12 * sw && p.0 < 1.12 * sw && p.1 > -0.12 * sh && p.1 < 1.2 * sh)
            && taken.iter().all(|t| overlap_small(t, &bbox(o)) <= 0.25)
            && (!leans(o, cfg) || clear_of_edges(o, sw, sh))
    });
    // Edge score, then de-duplicate near-identical outlines.
    let t0 = std::time::Instant::now();
    let mut edge: Vec<(Quad, f32)> = hyps.into_iter().map(|o| (o, quad_score(support_map, &o))).collect();
    edge.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
    let tol = sw * 0.012;
    let mut seen = std::collections::HashSet::new();
    let uniq: Vec<(Quad, f32)> = edge
        .into_iter()
        .filter(|(o, _)| seen.insert(o.map(|p| ((p.0 / tol).round() as i32, (p.1 / tol).round() as i32))))
        .take(cfg.pool)
        .collect();
    // A card held upright is portrait in the frame; landscape quads get a small penalty.
    // (q[0]->q[1] is the card's short top edge; vertical in frame = landscape.)
    let landscape = |q: &Quad| (q[1].1 - q[0].1).abs() > (q[1].0 - q[0].0).abs();
    let total_of = |q: &Quad, e: f32| -> (f32, f32) {
        let a = poly_area(q) / frame_area;
        let st = LAYOUTS.iter().map(|l| structure_support(support_map, q, l)).fold(0.0, f32::max);
        let near_prev = prev.map_or(false, |p| (0..4).all(|i| dist((p[i].0 * scale, p[i].1 * scale), q[i]) < sw * 0.035));
        // keystone: opposite sides of a card facing the camera are nearly equal
        // (a leaning card's top is narrower: that much keystone is free when cfg.lean > 0)
        let tb = (dist(q[0], q[1]) / dist(q[3], q[2]).max(1e-3)).ln().abs();
        let skew = (tb - if cfg.lean > 0.0 { 0.15 } else { 0.0 }).max(0.0) + (dist(q[0], q[3]) / dist(q[1], q[2]).max(1e-3)).ln().abs();
        let total = e + cfg.struct_weight * st + cfg.area_weight * a.min(1.0).sqrt() - cfg.skew_weight * skew - if landscape(q) { 0.1 } else { 0.0 } + if near_prev { 0.05 } else { 0.0 };
        (total, st)
    };
    let n_uniq = uniq.len();
    let mut scored: Vec<(Quad, f32, f32, f32, f32)> = uniq
        .into_iter()
        .map(|(q, e)| {
            let (total, st) = total_of(&q, e);
            (q, poly_area(&q) / frame_area, total, e, st)
        })
        .collect();
    scored.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap());
    // Outlines extrapolated from an inner box are a few pixels off; snap the
    // best few onto the edges nearby and score them again. With several cards the
    // best few may all sit on one card, so they are picked one per region first.
    let to_refine: Vec<Quad> = if cfg.refine_spread {
        let mut picked: Vec<Quad> = Vec::new();
        let per_region = 6;
        let mut count: Vec<usize> = Vec::new();
        for c in &scored {
            if picked.len() >= cfg.refine {
                break;
            }
            let bb = bbox(&c.0);
            match picked.iter().position(|p| overlap_small(&bbox(p), &bb) > 0.5) {
                Some(i) if count[i] >= per_region => continue,
                Some(i) => {
                    count[i] += 1;
                    picked.push(c.0);
                    count.push(per_region); // only the first of a region counts as its head
                }
                None => {
                    picked.push(c.0);
                    count.push(1);
                }
            }
        }
        picked
    } else {
        scored.iter().take(cfg.refine).map(|c| c.0).collect()
    };
    let refined: Vec<(Quad, f32, f32, f32, f32)> = to_refine
        .iter()
        .map(|q| refine(support_map, q))
        .filter(|q| shape_ok(q, cfg) && aspect_ok(q, cfg) && taken.iter().all(|t| overlap_small(t, &bbox(q)) <= 0.25) && (!leans(q, cfg) || clear_of_edges(q, sw, sh)))
        .map(|q| {
            let e = quad_score(support_map, &q);
            let (total, st) = total_of(&q, e);
            (q, poly_area(&q) / frame_area, total, e, st)
        })
        .collect();
    scored.extend(refined);
    if prof {
        eprintln!("profile: contours {:?} lines {:?} score+refine {:?} cands {} taken {}", t_contours, t_lines - t_contours, tp.elapsed() - t_lines, cands.len(), taken.len());
    }
    scored.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap());
    if std::env::var("MTGCAT_DEBUG_EDGES").is_ok() {
        eprintln!("scored {} distinct outlines in {:?}", n_uniq, t0.elapsed());
        for c in scored.iter().take(8) {
            eprintln!("cand {:?} area {:.3} total {:.3} edge {:.3} struct {:.3}", c.0.map(|p| ((p.0 / scale) as i32, (p.1 / scale) as i32)), c.1, c.2, c.3, c.4);
        }
    }
    scored.into_iter().filter(|c| c.3 >= 0.3 && c.2 >= cfg.min_total && (c.4 >= cfg.min_struct || c.2 >= cfg.sure_total)).map(|c| (c.0, c.1, c.2)).collect()
}

/// Return the best card-shaped quad, in full-frame coordinates. `prev` is the
/// quad found in the previous frame: candidates close to it get a bonus so the
/// choice doesn't flip between similar hypotheses from frame to frame.
pub fn detect(frame: &RgbImage, cfg: &DetectConfig, prev: Option<&Quad>) -> Option<Detection> {
    let m = maps(frame, cfg);
    if let Some(p) = prev {
        if let Some((q, area, _)) = track_one(&m, cfg, p) {
            let quad = q.map(|(x, y)| (x / m.scale, y / m.scale));
            return Some(Detection { aspect: quad_aspect(&quad), quad, area_frac: area });
        }
    }
    let best = search(&m, cfg, prev).into_iter().next();
    let best = if best.is_none() && cfg.clahe { search_fallback(&m, cfg, prev, &[]).into_iter().next() } else { best };
    let (q, area, _) = best?;
    let quad = q.map(|(x, y)| (x / m.scale, y / m.scale));
    Some(Detection { aspect: quad_aspect(&quad), quad, area_frac: area })
}

/// Axis-aligned bounding box (x0, y0, x1, y1).
pub fn bbox(q: &Quad) -> (f32, f32, f32, f32) {
    let xs = q.iter().map(|p| p.0);
    let ys = q.iter().map(|p| p.1);
    (xs.clone().fold(f32::MAX, f32::min), ys.clone().fold(f32::MAX, f32::min), xs.fold(f32::MIN, f32::max), ys.fold(f32::MIN, f32::max))
}

fn bb_area(b: &(f32, f32, f32, f32)) -> f32 {
    (b.2 - b.0).max(0.0) * (b.3 - b.1).max(0.0)
}

/// Intersection of two boxes as a share of the smaller one.
pub fn overlap_small(a: &(f32, f32, f32, f32), b: &(f32, f32, f32, f32)) -> f32 {
    let i = (a.0.max(b.0), a.1.max(b.1), a.2.min(b.2), a.3.min(b.3));
    let small = bb_area(a).min(bb_area(b));
    if small <= 0.0 {
        return 0.0;
    }
    bb_area(&i) / small
}

/// Cards from scored outlines (best first): non-max suppression and overlap rejection.
/// 1. An outline that holds two or more smaller, similar-sized, non-overlapping card outlines is
///    a group of cards (a 2x2 block has the card's shape too), not a card: dropped.
/// 2. Greedy, best first: an outline overlapping an accepted card by more than 25% of the
///    smaller one is dropped. This removes near-duplicates and outlines extrapolated from the
///    art or text box of a card already accepted (physical cards cannot overlap much).
/// Returns indices into `cands`, at most `max`.
pub fn select_cards(cands: &[(Quad, f32)], max: usize) -> Vec<usize> {
    let boxes: Vec<_> = cands.iter().map(|c| bbox(&c.0)).collect();
    let areas: Vec<f32> = boxes.iter().map(bb_area).collect();
    let centre = |b: &(f32, f32, f32, f32)| ((b.0 + b.2) / 2.0, (b.1 + b.3) / 2.0);
    let inside = |p: (f32, f32), b: &(f32, f32, f32, f32)| p.0 > b.0 && p.0 < b.2 && p.1 > b.1 && p.1 < b.3;
    let mut group = vec![false; cands.len()];
    for x in 0..cands.len() {
        let mut members: Vec<usize> = Vec::new();
        let mut ys: Vec<usize> = (0..cands.len()).filter(|&y| y != x && areas[y] * 2.2 <= areas[x] && inside(centre(&boxes[y]), &boxes[x])).collect();
        ys.sort_by(|a, b| cands[*b].1.partial_cmp(&cands[*a].1).unwrap());
        for y in ys {
            let similar = members.first().map_or(true, |&m| (areas[y] / areas[m]).max(areas[m] / areas[y]) < 1.6);
            if similar && members.iter().all(|&m| overlap_small(&boxes[m], &boxes[y]) <= 0.25) {
                members.push(y);
            }
        }
        group[x] = members.len() >= 2;
    }
    let mut order: Vec<usize> = (0..cands.len()).filter(|&i| !group[i]).collect();
    order.sort_by(|a, b| cands[*b].1.partial_cmp(&cands[*a].1).unwrap());
    let mut out: Vec<usize> = Vec::new();
    for i in order {
        if out.len() >= max {
            break;
        }
        if out.iter().all(|&a| overlap_small(&boxes[a], &boxes[i]) <= 0.25) {
            out.push(i);
        }
    }
    out
}

/// Every card in the frame (`--max-card-count K>=2`), in full-frame coordinates.
/// `prevs`: the outlines of the cards tracked in the previous frame. Unless `full` (or there is
/// nothing to track), only those are followed (about 50 ms at 1080p); the full search (0.4-0.7 s)
/// finds new cards and cards tracking lost, and the caller asks for it every few frames.
pub fn detect_multi(frame: &RgbImage, cfg: &DetectConfig, prevs: &[Quad], full: bool, max: usize) -> Vec<Detection> {
    let m = maps(frame, cfg);
    // Tracked outlines first (a bonus keeps them ahead of new hypotheses for the same card).
    let tracked: Vec<(Quad, f32, f32)> = prevs.iter().filter_map(|p| track_one(&m, cfg, p)).map(|(q, a, s)| (q, a, s + 1.0)).collect();
    let mut all = tracked.clone();
    if full || prevs.is_empty() {
        all.extend(search(&m, cfg, None));
        if cfg.clahe {
            // low-contrast fallback, only where no card was found
            let cands: Vec<(Quad, f32)> = all.iter().map(|c| (c.0, c.2)).collect();
            let taken: Vec<Quad> = select_cards(&cands, max).into_iter().map(|i| all[i].0).collect();
            if taken.len() < max {
                all.extend(search_fallback(&m, cfg, None, &taken).into_iter().map(|(q, a, s)| (q, a, s - 1.0)));
            }
        }
    }
    let cands: Vec<(Quad, f32)> = all.iter().map(|c| (c.0, c.2)).collect();
    select_cards(&cands, max)
        .into_iter()
        .map(|i| {
            let quad = all[i].0.map(|(x, y)| (x / m.scale, y / m.scale));
            Detection { aspect: quad_aspect(&quad), quad, area_frac: all[i].1 }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    pub fn synthetic_card_frame() -> RgbImage {
        // light background, dark card 252x352 at (200,60)
        let mut img = RgbImage::from_pixel(640, 480, Rgb([200, 200, 190]));
        for y in 60..412 {
            for x in 200..452 {
                img.put_pixel(x, y, Rgb([20, 20, 25]));
            }
        }
        // inner lighter frame
        for y in 72..400 {
            for x in 212..440 {
                img.put_pixel(x, y, Rgb([90, 120, 170]));
            }
        }
        img
    }

    #[test]
    fn finds_upright_card() {
        let d = detect(&synthetic_card_frame(), &DetectConfig::default(), None).expect("card");
        assert!((d.aspect - CARD_ASPECT).abs() < 0.12, "{d:?}");
        let (x, y) = d.quad[0];
        assert!((x - 200.0).abs() < 16.0 && (y - 60.0).abs() < 16.0, "{d:?}");
    }

    #[test]
    fn empty_frame_has_no_card() {
        let img = RgbImage::from_pixel(640, 480, Rgb([128, 128, 128]));
        assert!(detect(&img, &DetectConfig::default(), None).is_none());
    }

    fn inside(q: &Quad, x: f32, y: f32) -> bool {
        // convex, clockwise or counter-clockwise
        let mut sign = 0.0f32;
        for i in 0..4 {
            let (a, b) = (q[i], q[(i + 1) % 4]);
            let c = (b.0 - a.0) * (y - a.1) - (b.1 - a.1) * (x - a.0);
            if c != 0.0 {
                if sign == 0.0 {
                    sign = c.signum();
                } else if c.signum() != sign {
                    return false;
                }
            }
        }
        true
    }

    /// Intersection over union of two quads, clipped to a w x h frame.
    pub fn iou(a: &Quad, b: &Quad, w: f32, h: f32) -> f32 {
        let (mut i, mut u) = (0u32, 0u32);
        let step = (w / 400.0).max(1.0);
        let mut y = 0.0;
        while y < h {
            let mut x = 0.0;
            while x < w {
                let (ia, ib) = (inside(a, x, y), inside(b, x, y));
                i += (ia && ib) as u32;
                u += (ia || ib) as u32;
                x += step;
            }
            y += step;
        }
        if u == 0 {
            0.0
        } else {
            i as f32 / u as f32
        }
    }

    #[test]
    fn iou_basics() {
        let a: Quad = [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)];
        let b: Quad = [(50.0, 0.0), (150.0, 0.0), (150.0, 100.0), (50.0, 100.0)];
        assert!((iou(&a, &a, 200.0, 200.0) - 1.0).abs() < 0.01);
        assert!((iou(&a, &b, 200.0, 200.0) - 1.0 / 3.0).abs() < 0.03);
    }

    /// Ground-truth outer corners of real camera frames (tests/detect-regression.tsv).
    /// The frames are local (samples/ is not in git); missing files are skipped.
    #[test]
    fn regression_set_finds_outer_edges() {
        let root = env!("CARGO_MANIFEST_DIR");
        let tsv = std::fs::read_to_string(format!("{root}/tests/detect-regression.tsv")).unwrap();
        let (mut run, mut failed) = (0, Vec::new());
        for line in tsv.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
            let f: Vec<&str> = line.split('\t').collect();
            let Ok(img) = image::open(format!("{root}/{}", f[0])) else {
                eprintln!("skip {} (not present)", f[0]);
                continue;
            };
            let img = img.to_rgb8();
            let (w, h) = (img.width() as f32, img.height() as f32);
            run += 1;
            // cold (no previous quad) and then 3 frames of tracking
            let mut prev: Option<Quad> = None;
            for round in 0..4 {
                let d = detect(&img, &DetectConfig::default(), prev.as_ref());
                if f[1] == "none" {
                    if let Some(d) = &d {
                        failed.push(format!("{} round {round}: found {:?} but there is no card", f[0], d.quad));
                    }
                    break;
                }
                let gt: Vec<(f32, f32)> = f[1..5].iter().map(|c| {
                    let (x, y) = c.split_once(',').unwrap();
                    (x.parse().unwrap(), y.parse().unwrap())
                }).collect();
                let gt: Quad = [gt[0], gt[1], gt[2], gt[3]];
                let score = d.as_ref().map_or(0.0, |d| iou(&d.quad, &gt, w, h));
                eprintln!("{} round {round}: IoU {score:.3} {:?}", f[0], d.as_ref().map(|d| d.quad.map(|p| (p.0 as i32, p.1 as i32))));
                if score < 0.85 {
                    failed.push(format!("{} round {round}: IoU {score:.3}", f[0]));
                    break;
                }
                prev = d.map(|d| d.quad);
            }
        }
        eprintln!("regression frames run: {run}");
        assert!(failed.is_empty(), "{failed:#?}");
    }

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Quad {
        [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
    }

    #[test]
    fn select_cards_drops_duplicates_inner_boxes_and_groups() {
        let a = rect(0.0, 0.0, 63.0, 88.0);
        let a2 = rect(2.0, 1.0, 64.0, 89.0); // near-duplicate of a
        let art = rect(8.0, 10.0, 55.0, 45.0); // art box inside a (card-shaped hypotheses can sit there)
        let b = rect(80.0, 0.0, 143.0, 88.0);
        let c = rect(0.0, 100.0, 63.0, 188.0);
        let d = rect(80.0, 100.0, 143.0, 188.0);
        let group = rect(0.0, 0.0, 143.0, 188.0); // the 2x2 block has a card's shape too
        let cands = vec![(group, 3.0), (a, 2.0), (a2, 1.9), (art, 1.8), (b, 1.7), (c, 1.6), (d, 1.5)];
        let mut got = select_cards(&cands, 12);
        got.sort();
        assert_eq!(got, vec![1, 4, 5, 6]);
        assert_eq!(select_cards(&cands, 2).len(), 2, "capped at max");
        // a single card with only an inner hypothesis inside it stays
        assert_eq!(select_cards(&[(a, 1.0), (art, 0.9)], 12), vec![0]);
    }

    /// Synthetic multi-card scenes (scripts/multicard.py -> samples/multi/, not in git;
    /// skipped when missing): every card found (IoU >= 0.7 with its true corners: a pocket outline or a black border's inner
    /// edge may be taken for the outline, which still reads fine), nothing else.
    #[test]
    fn multi_scenes_find_every_card_and_nothing_else() {
        let root = env!("CARGO_MANIFEST_DIR");
        let Ok(tsv) = std::fs::read_to_string(format!("{root}/samples/multi/expected.tsv")) else {
            eprintln!("skip: samples/multi not present (run scripts/multicard.py)");
            return;
        };
        let cfg = DetectConfig::multi();
        let mut failed = Vec::new();
        let (mut cards, mut found) = (0, 0);
        for line in tsv.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
            let f: Vec<&str> = line.split('\t').collect();
            if f[0].contains('/') && !f[0].ends_with("000.jpg") {
                continue; // sequences: first frame only here
            }
            let img = image::open(format!("{root}/samples/multi/{}", f[0])).unwrap().to_rgb8();
            let (w, h) = (img.width() as f32, img.height() as f32);
            let truth: Vec<Quad> = f.get(2).filter(|s| !s.is_empty()).map_or(vec![], |s| {
                s.split('|')
                    .map(|c| {
                        let p: Vec<(f32, f32)> = c.split(' ').map(|xy| {
                            let (x, y) = xy.split_once(',').unwrap();
                            (x.parse().unwrap(), y.parse().unwrap())
                        }).collect();
                        [p[0], p[1], p[2], p[3]]
                    })
                    .collect()
            });
            let t0 = std::time::Instant::now();
            let got = detect_multi(&img, &cfg, &[], true, 12);
            let ms = t0.elapsed().as_millis();
            let t1 = std::time::Instant::now();
            let _ = detect(&img, &DetectConfig::default(), None);
            let single_ms = t1.elapsed().as_millis();
            let t2 = std::time::Instant::now();
            let prevs: Vec<Quad> = got.iter().map(|d| d.quad).collect();
            let tracked = detect_multi(&img, &cfg, &prevs, false, 12);
            let track_ms = t2.elapsed().as_millis();
            eprintln!("{}: tracking kept {}/{}", f[0], tracked.len(), got.len());
            cards += truth.len();
            let mut used = vec![false; got.len()];
            for (i, t) in truth.iter().enumerate() {
                let best = got.iter().enumerate().filter(|(j, _)| !used[*j]).map(|(j, d)| (j, iou(&d.quad, t, w, h))).max_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
                match best {
                    Some((j, v)) if v >= 0.7 => {
                        used[j] = true;
                        found += 1;
                    }
                    other => failed.push(format!("{}: card {i} not found (best IoU {:?})", f[0], other.map(|o| o.1))),
                }
            }
            let extra = used.iter().filter(|u| !**u).count();
            if extra > 0 {
                failed.push(format!("{}: {extra} extra detection(s): {:?}", f[0], got.iter().zip(&used).filter(|(_, u)| !**u).map(|(d, _)| d.quad.map(|p| (p.0 as i32, p.1 as i32))).collect::<Vec<_>>()));
            }
            eprintln!("{}: {} cards, {} detections, {ms} ms full search, {track_ms} ms tracking (single-card search {single_ms} ms)", f[0], truth.len(), got.len());
        }
        eprintln!("multi scenes: {found}/{cards} cards found");
        assert!(failed.is_empty(), "{failed:#?}");
    }

    /// Low-contrast mock scenes in tests/fixtures/lowcontrast (scripts/lowcontrast.py --mock):
    /// dark cards on a dark mat, white-bordered and white-framed cards on white paper, standing in
    /// a row (foreshortened) or flat, and two empty backgrounds. The default multi settings find
    /// at least 10 of the 11 cards (IoU >= 0.7) and nothing else; without `lean` and the CLAHE
    /// fallback (the 0.0.9 detector) several are missed.
    #[test]
    fn lowcontrast_fixtures_found_with_fallback_not_without() {
        let dir = format!("{}/tests/fixtures/lowcontrast", env!("CARGO_MANIFEST_DIR"));
        let tsv = std::fs::read_to_string(format!("{dir}/expected.tsv")).unwrap();
        let count = |cfg: &DetectConfig| {
            let (mut cards, mut found, mut extras) = (0, 0, Vec::new());
            for line in tsv.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
                let f: Vec<&str> = line.split('\t').collect();
                let img = image::open(format!("{dir}/{}", f[0])).unwrap().to_rgb8();
                let (w, h) = (img.width() as f32, img.height() as f32);
                let truth: Vec<Quad> = f.get(2).filter(|s| !s.trim().is_empty()).map_or(vec![], |s| {
                    s.split('|')
                        .map(|c| {
                            let p: Vec<(f32, f32)> = c.split(' ').map(|xy| {
                                let (x, y) = xy.split_once(',').unwrap();
                                (x.parse().unwrap(), y.parse().unwrap())
                            }).collect();
                            [p[0], p[1], p[2], p[3]]
                        })
                        .collect()
                });
                let got = detect_multi(&img, cfg, &[], true, 12);
                let mut used = vec![false; got.len()];
                for t in &truth {
                    let best = got.iter().enumerate().filter(|(j, _)| !used[*j]).map(|(j, d)| (j, iou(&d.quad, t, w, h))).max_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
                    if let Some((j, _)) = best.filter(|b| b.1 >= 0.7) {
                        used[j] = true;
                        found += 1;
                    }
                }
                cards += truth.len();
                extras.extend(got.iter().zip(&used).filter(|(_, u)| !**u).map(|(d, _)| format!("{}: {:?}", f[0], d.quad.map(|p| (p.0 as i32, p.1 as i32)))));
            }
            (cards, found, extras)
        };
        let (cards, found, extras) = count(&DetectConfig::multi());
        eprintln!("low-contrast fixtures: {found}/{cards} found, extras {extras:?}");
        assert_eq!(cards, 11);
        assert!(found >= 10, "only {found}/{cards} low-contrast cards found");
        assert!(extras.is_empty(), "{extras:#?}");
        let old = DetectConfig { lean: 0.0, clahe: false, ..DetectConfig::multi() };
        let (_, found_old, extras_old) = count(&old);
        eprintln!("without lean and fallback: {found_old}/{cards} found");
        assert!(found_old + 3 <= found, "fallback should add cards: {found_old} -> {found}");
        assert!(extras_old.is_empty());
    }

    /// The no-card frames of the real regression set give no card in multi mode either.
    #[test]
    fn multi_finds_nothing_in_real_no_card_frames() {
        let root = env!("CARGO_MANIFEST_DIR");
        let tsv = std::fs::read_to_string(format!("{root}/tests/detect-regression.tsv")).unwrap();
        let mut bad = Vec::new();
        for line in tsv.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
            let f: Vec<&str> = line.split('\t').collect();
            if f.get(1) != Some(&"none") {
                continue;
            }
            let Ok(img) = image::open(format!("{root}/{}", f[0])) else { continue };
            let got = detect_multi(&img.to_rgb8(), &DetectConfig::multi(), &[], true, 12);
            if !got.is_empty() {
                bad.push(format!("{}: {:?}", f[0], got.iter().map(|d| d.quad.map(|p| (p.0 as i32, p.1 as i32))).collect::<Vec<_>>()));
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
    }

    /// Detector evaluation on any scene list (same format as samples/multi/expected.tsv, plus an
    /// optional 4th column of per-card categories, `|` separated). Not a pass/fail test:
    ///   MTGCAT_EVAL_TSV=a.tsv[,b.tsv] [MTGCAT_EVAL_OUT=out.tsv] cargo test --release eval_detector -- --ignored --nocapture
    /// Image paths are relative to the TSV's directory. MTGCAT_EVAL_LEAN=<f> and MTGCAT_EVAL_CLAHE=0|1
    /// override those settings (0 and 0 = the v0.0.9 detector) for before/after comparisons.
    #[test]
    #[ignore]
    fn eval_detector() {
        let Ok(list) = std::env::var("MTGCAT_EVAL_TSV") else { return };
        let mut cfg = DetectConfig::multi();
        if let Ok(v) = std::env::var("MTGCAT_EVAL_LEAN") {
            cfg.lean = v.parse().unwrap();
        }
        if let Ok(v) = std::env::var("MTGCAT_EVAL_CLAHE") {
            cfg.clahe = v != "0";
        }
        if let Ok(v) = std::env::var("MTGCAT_EVAL_FB_LEAN") {
            cfg.fallback_lean = v.parse().unwrap();
        }
        if let Ok(v) = std::env::var("MTGCAT_EVAL_FB_MARGIN") {
            cfg.fallback_margin = v.parse().unwrap();
        }
        let mut out = String::from("scene\tcard\tcategory\tiou\tfull_ms\ttrack_ms\ttracked\n");
        let mut fp_lines = String::new();
        use std::collections::BTreeMap;
        let mut per: BTreeMap<String, (usize, usize, f32)> = BTreeMap::new();
        let (mut extras, mut scenes, mut full_tot, mut track_tot, mut kept, mut kept_of) = (0usize, 0usize, 0u128, 0u128, 0usize, 0usize);
        for tsv in list.split(',') {
            let dir = std::path::Path::new(tsv).parent().unwrap().to_path_buf();
            let text = std::fs::read_to_string(tsv).unwrap();
            for line in text.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
                let f: Vec<&str> = line.split('\t').collect();
                let img = image::open(dir.join(f[0])).unwrap().to_rgb8();
                let (w, h) = (img.width() as f32, img.height() as f32);
                let truth: Vec<Quad> = f.get(2).filter(|s| !s.trim().is_empty()).map_or(vec![], |s| {
                    s.split('|').map(|c| {
                        let p: Vec<(f32, f32)> = c.split(' ').map(|xy| { let (x, y) = xy.split_once(',').unwrap(); (x.parse().unwrap(), y.parse().unwrap()) }).collect();
                        [p[0], p[1], p[2], p[3]]
                    }).collect()
                });
                let cats: Vec<&str> = f.get(3).map_or(vec![], |s| s.split('|').collect());
                if std::env::var_os("MTGCAT_EVAL_EXPLAIN").is_some() {
                    let m = maps(&img, &cfg);
                    for (i, t) in truth.iter().enumerate() {
                        let q = t.map(|(x, y)| (x * m.scale, y * m.scale));
                        let r = refine(&m.support, &q);
                        let st: Vec<f32> = LAYOUTS.iter().map(|l| structure_support(&m.support, &q, l)).collect();
                        let sides: Vec<f32> = (0..4).map(|k| segment_support(&m.support, q[k], q[(k + 1) % 4])).collect();
                        eprintln!(
                            "  truth {i}: convex {} aspect {:.3} edge {:.3} sides {:?} struct {:?} | refined edge {:.3} struct {:.3} convex {}",
                            is_convex(&q), quad_aspect(&q), quad_score(&m.support, &q), sides.iter().map(|v| (v * 100.0).round() / 100.0).collect::<Vec<_>>(), st.iter().map(|v| (v * 100.0).round() / 100.0).collect::<Vec<_>>(),
                            quad_score(&m.support, &r), LAYOUTS.iter().map(|l| structure_support(&m.support, &r, l)).fold(0.0, f32::max), is_convex(&r)
                        );
                        if cfg.clahe {
                            let lc = m.lc(&cfg);
                            let sides: Vec<f32> = (0..4).map(|k| segment_support(&lc.support, q[k], q[(k + 1) % 4])).collect();
                            let r = refine(&lc.support, &q);
                            eprintln!("    lc: edge {:.3} sides {:?} struct {:.3} | refined edge {:.3} struct {:.3} shape {} aspect {}", quad_score(&lc.support, &q), sides.iter().map(|v| (v * 100.0).round() / 100.0).collect::<Vec<_>>(), LAYOUTS.iter().map(|l| structure_support(&lc.support, &q, l)).fold(0.0, f32::max), quad_score(&lc.support, &r), LAYOUTS.iter().map(|l| structure_support(&lc.support, &r, l)).fold(0.0, f32::max), shape_ok(&r, &cfg), aspect_ok(&r, &cfg));
                        }
                    }
                }
                let t0 = std::time::Instant::now();
                let got = detect_multi(&img, &cfg, &[], true, 9);
                let full_ms = t0.elapsed().as_millis();
                let t1 = std::time::Instant::now();
                let prevs: Vec<Quad> = got.iter().map(|d| d.quad).collect();
                let tracked = detect_multi(&img, &cfg, &prevs, false, 9);
                let track_ms = t1.elapsed().as_millis();
                scenes += 1;
                full_tot += full_ms;
                track_tot += track_ms;
                kept += tracked.len();
                kept_of += got.len();
                let mut used = vec![false; got.len()];
                for (i, t) in truth.iter().enumerate() {
                    let best = got.iter().enumerate().filter(|(j, _)| !used[*j]).map(|(j, d)| (j, iou(&d.quad, t, w, h))).max_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
                    let v = match best { Some((j, v)) if v >= 0.5 => { used[j] = true; v } Some((_, v)) => v, None => 0.0 };
                    let cat = cats.get(i).copied().unwrap_or("normal").to_string();
                    let e = per.entry(cat.clone()).or_default();
                    e.0 += 1;
                    if v >= 0.7 { e.1 += 1; e.2 += v; }
                    out.push_str(&format!("{}\t{i}\t{cat}\t{v:.3}\t{full_ms}\t{track_ms}\t{}\n", f[0], tracked.len()));
                }
                for (d, _) in got.iter().zip(&used).filter(|(_, u)| !**u) {
                    extras += 1;
                    fp_lines.push_str(&format!("# extra\t{}\t{:?}\n", f[0], d.quad.map(|p| (p.0 as i32, p.1 as i32))));
                }
                eprintln!("{}: {} truth, {} found, {full_ms} ms full, {track_ms} ms track", f[0], truth.len(), got.len());
            }
        }
        out.push_str(&fp_lines);
        for (cat, (n, ok, s)) in &per {
            let line = format!("# {cat}: {ok}/{n} found (IoU>=0.7), mean IoU of found {:.3}\n", if *ok > 0 { s / *ok as f32 } else { 0.0 });
            eprint!("{line}");
            out.push_str(&line);
        }
        let line = format!("# extras (false positives): {extras}; scenes {scenes}; mean full {} ms, mean track {} ms; tracking kept {kept}/{kept_of}; lean={} clahe={} fb_lean={} fb_margin={}\n", full_tot / scenes.max(1) as u128, track_tot / scenes.max(1) as u128, cfg.lean, cfg.clahe, cfg.fallback_lean, cfg.fallback_margin);
        eprint!("{line}");
        out.push_str(&line);
        if let Ok(p) = std::env::var("MTGCAT_EVAL_OUT") {
            std::fs::write(p, out).unwrap();
        }
    }

    #[test]
    fn landscape_points_become_portrait() {
        let q = order_portrait([(0.0, 0.0), (88.0, 0.0), (88.0, 63.0), (0.0, 63.0)]);
        assert!(quad_aspect(&q) > 1.0);
    }
}
