//! Find a card-shaped quadrilateral in a frame.
//!
//! Downscale, blur, Canny, dilate, contours; keep convex quads whose side ratio
//! is close to a card (88/63 = 1.397) and that cover enough of the frame.
//! Either the black outer border or the inner frame edge may be found; both
//! have nearly the same aspect ratio, and the title crop tolerates either.

use super::Quad;
use image::{imageops, GrayImage, RgbImage};
use imageproc::contours::{find_contours, BorderType};
use imageproc::distance_transform::Norm;
use imageproc::geometry::{approximate_polygon_dp, contour_area, convex_hull, min_area_rect};
use imageproc::point::Point;

#[derive(Debug, Clone, Copy)]
pub struct DetectConfig {
    pub work_width: u32,
    pub min_area_frac: f32,
    pub aspect_tol: f32,
}

impl Default for DetectConfig {
    fn default() -> Self {
        DetectConfig { work_width: 640, min_area_frac: 0.03, aspect_tol: 0.10 }
    }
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
        if harea < cfg.min_area_frac * frame_area || harea > 0.95 * frame_area {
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
            let ar = quad_aspect(&q);
            if (ar / CARD_ASPECT - 1.0).abs() <= cfg.aspect_tol {
                out.push((q, poly_area(&q) / frame_area));
            }
        }
    }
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
pub fn quad_score(map: &GrayImage, q: &Quad) -> f32 {
    let mut sides: Vec<f32> = (0..4)
        .map(|i| {
            let (a, b) = (q[i], q[(i + 1) % 4]);
            let d = (b.0 - a.0, b.1 - a.1);
            let e = 0.15;
            let before = segment_support(map, (a.0 - d.0 * e, a.1 - d.1 * e), (a.0 - d.0 * 0.03, a.1 - d.1 * 0.03));
            let after = segment_support(map, (b.0 + d.0 * 0.03, b.1 + d.1 * 0.03), (b.0 + d.0 * e, b.1 + d.1 * e));
            segment_support(map, a, b) - 0.6 * (before + after) / 2.0
        })
        .collect();
    sides.sort_by(|a, b| b.partial_cmp(a).unwrap());
    (sides[0] + sides[1] + sides[2] + sides[3].max(0.0)) / 4.0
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
    vert.truncate(20);
    horz.truncate(20);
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
                    if area < cfg.min_area_frac || area > 0.9 {
                        continue;
                    }
                    if (quad_aspect(&q) / CARD_ASPECT - 1.0).abs() > cfg.aspect_tol {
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
                    if area < cfg.min_area_frac || area > 0.9 || (quad_aspect(&q) / CARD_ASPECT - 1.0).abs() > cfg.aspect_tol {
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

/// Return the best card-shaped quad, in full-frame coordinates. `prev` is the
/// quad found in the previous frame: candidates close to it get a bonus so the
/// choice doesn't flip between similar hypotheses from frame to frame.
pub fn detect(frame: &RgbImage, cfg: &DetectConfig, prev: Option<&Quad>) -> Option<Detection> {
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
    let mut cands = Vec::new();
    for (lo, hi) in [(20.0, 60.0), (40.0, 120.0)] {
        let edges = imageproc::edges::canny(&blurred, lo, hi);
        let edges = imageproc::morphology::dilate(&edges, Norm::LInf, 1);
        if let Ok(d) = std::env::var("MTGCAT_DEBUG_EDGES") {
            let _ = edges.save(format!("{d}/edges-{lo}.png"));
        }
        candidates_from_edges(&edges, cfg, &mut cands);
    }
    let raw = imageproc::edges::canny(&blurred, 30.0, 90.0);
    let support_map = imageproc::morphology::dilate(&raw, Norm::LInf, 2);
    candidates_from_lines(&raw, &support_map, cfg, &mut cands);
    // Rank by outline quality, with a mild preference for larger quads.
    // A card held upright is portrait in the frame; the lower half of a card
    // (type line to bottom) is landscape with nearly the same aspect, so
    // landscape quads get a small penalty.
    // (q[0]->q[1] is the card's short top edge; vertical in frame = landscape.)
    let landscape = |q: &Quad| (q[1].1 - q[0].1).abs() > (q[1].0 - q[0].0).abs();
    let mut scored: Vec<(Quad, f32, f32)> = cands
        .into_iter()
        .map(|(q, a)| {
            let near_prev = prev.map_or(false, |p| (0..4).all(|i| dist((p[i].0 * scale, p[i].1 * scale), q[i]) < small.width() as f32 * 0.035));
            (q, a, quad_score(&support_map, &q) + 0.15 * a.sqrt() - if landscape(&q) { 0.1 } else { 0.0 } + if near_prev { 0.05 } else { 0.0 })
        })
        .collect();
    scored.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap());
    if std::env::var("MTGCAT_DEBUG_EDGES").is_ok() {
        for c in scored.iter().take(5) {
            eprintln!("cand {:?} area {:.3} score {:.3}", c.0.map(|p| (p.0 as i32, p.1 as i32)), c.1, c.2);
        }
    }
    let (q, area, _) = scored.into_iter().next()?;
    let quad = q.map(|(x, y)| (x / scale, y / scale));
    Some(Detection { aspect: quad_aspect(&quad), quad, area_frac: area })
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

    #[test]
    fn landscape_points_become_portrait() {
        let q = order_portrait([(0.0, 0.0), (88.0, 0.0), (88.0, 63.0), (0.0, 63.0)]);
        assert!(quad_aspect(&q) > 1.0);
    }
}
