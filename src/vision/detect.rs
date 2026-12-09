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
        DetectConfig { work_width: 640, min_area_frac: 0.03, aspect_tol: 0.16 }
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
    pub area_frac: f32,
    #[cfg_attr(not(test), allow(dead_code))]
    pub aspect: f32,
}

fn candidates_from_edges(edges: &GrayImage, cfg: &DetectConfig, out: &mut Vec<(Quad, f32)>) {
    let (w, h) = edges.dimensions();
    let frame_area = (w * h) as f32;
    let contours = find_contours::<i32>(edges);
    for c in contours.iter() {
        if c.border_type != BorderType::Outer || c.points.len() < 20 {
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

/// Return the largest card-shaped quad, in full-frame coordinates.
pub fn detect(frame: &RgbImage, cfg: &DetectConfig) -> Option<Detection> {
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
        candidates_from_edges(&edges, cfg, &mut cands);
    }
    cands.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
    let (q, area) = cands.into_iter().next()?;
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
        let d = detect(&synthetic_card_frame(), &DetectConfig::default()).expect("card");
        assert!((d.aspect - CARD_ASPECT).abs() < 0.12, "{d:?}");
        let (x, y) = d.quad[0];
        assert!((x - 200.0).abs() < 16.0 && (y - 60.0).abs() < 16.0, "{d:?}");
    }

    #[test]
    fn empty_frame_has_no_card() {
        let img = RgbImage::from_pixel(640, 480, Rgb([128, 128, 128]));
        assert!(detect(&img, &DetectConfig::default()).is_none());
    }

    #[test]
    fn landscape_points_become_portrait() {
        let q = order_portrait([(0.0, 0.0), (88.0, 0.0), (88.0, 63.0), (0.0, 63.0)]);
        assert!(quad_aspect(&q) > 1.0);
    }
}
