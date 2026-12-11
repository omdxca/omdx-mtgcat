// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! Annotations drawn on preview frames: the detected card outline coloured by
//! state, the title-strip box, the current guess with its vote count and the
//! last printed name. Pure drawing code (8x8 bitmap font from `font8x8`, own
//! line and rectangle routines), so it is unit tested without a camera.

use crate::vision::warp::TITLE_BOX;
use crate::vision::Quad;
use image::{Rgb, RgbImage};
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PState {
    /// No card found in the frame.
    Searching,
    /// Card found but frames are blurry / glared / too dark: not reading.
    Poor,
    /// Card found, reading, no confident result yet.
    Reading,
    /// The last read was confident.
    Confident,
}

impl PState {
    pub fn color(self) -> Rgb<u8> {
        match self {
            PState::Searching => Rgb([170, 170, 170]),
            PState::Poor => Rgb([255, 150, 0]),
            PState::Reading => Rgb([255, 225, 0]),
            PState::Confident => Rgb([0, 230, 90]),
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            PState::Searching => "SEARCHING",
            PState::Poor => "POOR PICTURE",
            PState::Reading => "READING",
            PState::Confident => "CONFIDENT",
        }
    }
}

/// One card of several (`--max-card-count K>=2`).
#[derive(Clone, Debug)]
pub struct CardMark {
    /// The card's number while it stays in view.
    pub track: u32,
    pub quad: Quad,
    pub state: PState,
    pub rot180: bool,
    /// The printed name, or the leading guess with its votes.
    pub name: Option<String>,
    pub guess: Option<(String, u32)>,
    /// `--include-price-preview`: short USD price.
    pub price: Option<String>,
    /// Set tag after the name: " (mh3 #71)", " (mh3 #71?)" or " (?)"; empty when picture
    /// matching is off (`--method text`).
    pub set_tag: String,
    pub reason: String,
}

impl CardMark {
    /// (`#N `, the name or state text): the second part is what gets cut when the label is too wide.
    pub fn label_parts(&self) -> (String, String) {
        let prefix = format!("#{} ", self.track);
        let name = match (&self.name, &self.guess) {
            (Some(n), _) => n.clone(),
            (None, Some((g, v))) => format!("{g}? x{v}"),
            (None, None) if self.state == PState::Poor && !self.reason.is_empty() => self.reason.clone(),
            (None, None) => "reading".to_string(),
        };
        (prefix, name)
    }

    /// `#1 Counterspell (mh3 #71)`, `#2 Opt? x1` (a guess and its votes), `#3 blurry`, `#4 reading`.
    pub fn label(&self) -> String {
        let (p, n) = self.label_parts();
        format!("{p}{n}{}", if self.name.is_some() || self.guess.is_some() { self.set_tag.as_str() } else { "" })
    }
}

#[derive(Clone, Debug)]
pub struct Overlay {
    /// Card outline in capture-frame pixels.
    pub quad: Option<Quad>,
    pub state: PState,
    /// Why the picture is poor ("blurry", "glare", ...).
    pub reason: String,
    /// The title was best read with the card turned 180 degrees.
    pub rot180: bool,
    /// Current leading name and its votes.
    pub guess: Option<(String, u32)>,
    pub last_printed: Option<String>,
    /// Focus position and sharpness, e.g. "focus 135 (locked) sharp 84".
    pub focus: Option<String>,
    /// `--include-price-preview`: "Fog: $0.25" for the card in view.
    pub price: Option<String>,
    /// Set tag after the leading guess (same forms as `CardMark::set_tag`).
    pub guess_set: String,
    /// Set tag after `last_printed`.
    pub printed_set: String,
    /// `--max-card-count K>=2`: every card in view (then `quad` is unused).
    pub cards: Vec<CardMark>,
    /// "Unique: N" in the top-right corner: distinct cards printed this run. None = hidden
    /// (`--no-count-preview`).
    pub unique_count: Option<usize>,
    /// A short note at the bottom of the status panel, e.g. "hi-res still 2304x1536..." while
    /// `--hires-still` takes one.
    pub notice: Option<String>,
    /// When the pipeline last updated this (the encoder drops the outline when stale).
    pub updated: Instant,
}

impl Default for Overlay {
    fn default() -> Self {
        Overlay { quad: None, state: PState::Searching, reason: String::new(), rot180: false, guess: None, last_printed: None, focus: None, price: None, guess_set: String::new(), printed_set: String::new(), cards: Vec::new(), unique_count: None, notice: None, updated: Instant::now() }
    }
}

fn glyph(c: char) -> [u8; 8] {
    let i = if (c as u32) < 128 && (c as u32) >= 32 { c as usize } else { '?' as usize };
    font8x8::legacy::BASIC_LEGACY[i]
}

pub fn text_width(s: &str, scale: u32) -> u32 {
    s.chars().count() as u32 * 8 * scale
}

/// Draw `s` with its top-left at (x, y); returns the width drawn.
pub fn draw_text(img: &mut RgbImage, x: i32, y: i32, s: &str, scale: u32, fg: Rgb<u8>) -> u32 {
    let mut cx = x;
    for c in s.chars() {
        let g = glyph(c);
        for (row, bits) in g.iter().enumerate() {
            for col in 0..8 {
                if bits >> col & 1 == 1 {
                    fill_rect(img, cx + (col * scale) as i32, y + (row as u32 * scale) as i32, scale, scale, fg);
                }
            }
        }
        cx += (8 * scale) as i32;
    }
    (cx - x) as u32
}

pub fn fill_rect(img: &mut RgbImage, x: i32, y: i32, w: u32, h: u32, c: Rgb<u8>) {
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    for yy in y.max(0)..(y + h as i32).min(ih) {
        for xx in x.max(0)..(x + w as i32).min(iw) {
            img.put_pixel(xx as u32, yy as u32, c);
        }
    }
}

/// Darken a rectangle so text on top stays readable on any background.
pub fn shade_rect(img: &mut RgbImage, x: i32, y: i32, w: u32, h: u32) {
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    for yy in y.max(0)..(y + h as i32).min(ih) {
        for xx in x.max(0)..(x + w as i32).min(iw) {
            let p = img.get_pixel_mut(xx as u32, yy as u32);
            for c in p.0.iter_mut() {
                *c = (*c as u32 * 35 / 100) as u8;
            }
        }
    }
}

/// Line with thickness `t` (pixels), clipped to the image.
pub fn draw_line(img: &mut RgbImage, a: (f32, f32), b: (f32, f32), t: u32, c: Rgb<u8>) {
    let n = ((b.0 - a.0).abs().max((b.1 - a.1).abs())).ceil().max(1.0) as i32;
    // Cap the work for lines whose endpoints are far outside the frame.
    let n = n.min(8000);
    let r = (t as i32) / 2;
    for i in 0..=n {
        let f = i as f32 / n as f32;
        let (x, y) = (a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f);
        fill_rect(img, x.round() as i32 - r, y.round() as i32 - r, t, t, c);
    }
}

pub fn draw_poly(img: &mut RgbImage, pts: &[(f32, f32)], t: u32, c: Rgb<u8>) {
    for i in 0..pts.len() {
        draw_line(img, pts[i], pts[(i + 1) % pts.len()], t, c);
    }
}

/// Point on the card at fractions (u, v) of its width/height, mapped into the
/// frame by bilinear interpolation of the quad corners (TL, TR, BR, BL).
pub fn card_point(q: &Quad, u: f32, v: f32) -> (f32, f32) {
    let top = (q[0].0 + (q[1].0 - q[0].0) * u, q[0].1 + (q[1].1 - q[0].1) * u);
    let bot = (q[3].0 + (q[2].0 - q[3].0) * u, q[3].1 + (q[2].1 - q[3].1) * u);
    (top.0 + (bot.0 - top.0) * v, top.1 + (bot.1 - top.1) * v)
}

/// Where the title strip is on the frame (upright, or with the card turned 180 degrees).
pub fn title_poly(q: &Quad, rot180: bool) -> [(f32, f32); 4] {
    let (x0, y0, x1, y1) = TITLE_BOX;
    let (x0, y0, x1, y1) = if rot180 { (1.0 - x1, 1.0 - y1, 1.0 - x0, 1.0 - y0) } else { (x0, y0, x1, y1) };
    [card_point(q, x0, y0), card_point(q, x1, y0), card_point(q, x1, y1), card_point(q, x0, y1)]
}

fn fit(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        t.push('~');
        t
    }
}

/// The set tag shown after a card name on the preview, in the same forms as the text output
/// (`SetInfo::suffix`): " (mh3 #71)" when the printing is known exactly, " (mh3 #71?)" when the
/// best printing is a guess (ambiguous: other printings share the art; unknown: the index does not
/// list every printing). `None` (picture matching found no printing) gives " (?)".
pub fn set_tag(set: Option<&crate::art::SetInfo>) -> String {
    match set {
        Some(s) => format!(" ({})", crate::link::set_terms(&s.set, &s.collector_number, s.set_confidence != "exact")),
        None => " (?)".to_string(),
    }
}

/// The status panel's own line(s) under the `printed:` (or `guess:`) line: the full Scryfall
/// search for that printing, ready to copy, `!"Hymn to Tourach" s:fem cn:"38c"`, with no prefix.
/// `tag` is the set tag from `set_tag` (" (s:fem cn:"38c")", " (s:mh3 cn:"71"?)", " (?)"); an empty
/// tag (picture matching off, `--method text`) gives no line. A guessed printing gets " ?" after
/// the query (the query text itself is unchanged); no printing found gives "?".
/// Never cut: a query wider than `max_chars` is wrapped onto more lines, broken after a space
/// (the space stays at the end of the line, so the lines joined give the query back).
pub fn query_lines(name: &str, tag: &str, max_chars: usize) -> Vec<String> {
    let inner = tag.trim();
    let inner = inner.strip_prefix('(').unwrap_or(inner);
    let inner = inner.strip_suffix(')').unwrap_or(inner).trim();
    if inner.is_empty() {
        return Vec::new();
    }
    if inner == "?" {
        return vec!["?".to_string()];
    }
    let (terms, guess) = match inner.strip_suffix('?') {
        Some(t) => (t.trim_end(), true),
        None => (inner, false),
    };
    let q = format!("!{} {terms}{}", crate::link::quoted(name), if guess { " ?" } else { "" });
    wrap_keep_spaces(&q, max_chars.max(1))
}

/// Split `s` into lines of at most `max_chars` characters, breaking after a space when there is
/// one; a single word longer than a line is broken at `max_chars`.
pub fn wrap_keep_spaces(s: &str, max_chars: usize) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut start = 0;
    while chars.len() - start > max_chars {
        let end = start + max_chars;
        // last space within (start, end] followed by more text
        let brk = (start + 1..=end).rev().find(|&i| chars[i - 1] == ' ' && i < chars.len()).unwrap_or(end);
        out.push(chars[start..brk].iter().collect());
        start = brk;
    }
    out.push(chars[start..].iter().collect());
    out
}

/// Cut `name` with "..." so that `prefix + name + suffix` is at most `max_chars` characters of the
/// 8 px overlay font. The suffix (a set tag, a price) is kept whole; only when `prefix + suffix`
/// alone does not fit is the suffix cut too (with "..." as well). The font is 8x8 ASCII, so the
/// ellipsis is three dots.
pub fn fit_name(prefix: &str, name: &str, suffix: &str, max_chars: usize) -> String {
    let n = |s: &str| s.chars().count();
    if n(prefix) + n(name) + n(suffix) <= max_chars {
        return format!("{prefix}{name}{suffix}");
    }
    let fixed = n(prefix) + n(suffix);
    if fixed + 3 <= max_chars {
        let keep = max_chars - fixed - 3;
        let cut: String = name.chars().take(keep).collect();
        return format!("{prefix}{}...{suffix}", cut.trim_end());
    }
    // Not even an empty name with "..." fits: keep the prefix, cut the rest from the end.
    let mut t = format!("{prefix}...{suffix}");
    if n(&t) > max_chars {
        if max_chars <= 3 {
            return ".".repeat(max_chars);
        }
        t = t.chars().take(max_chars - 3).collect::<String>() + "...";
    }
    t
}

/// Draw the overlay. `scale` converts capture-frame coordinates to this image.
pub fn draw_overlay(img: &mut RgbImage, ov: &Overlay, scale: f32) {
    let col = ov.state.color();
    let sc = |p: (f32, f32)| (p.0 * scale, p.1 * scale);
    let thick = (img.width() / 320).max(2);
    if let Some(q) = &ov.quad {
        let pts: Vec<(f32, f32)> = q.iter().map(|&p| sc(p)).collect();
        draw_poly(img, &pts, thick, col);
        let tp: Vec<(f32, f32)> = title_poly(q, ov.rot180).iter().map(|&p| sc(p)).collect();
        draw_poly(img, &tp, (thick / 2).max(1), Rgb([0, 220, 255]));
    }
    // Text panel, bottom-left (the top-right corner has "Unique: N").
    let ts = (img.width() / 480).max(1);
    let max_chars = (img.width() / (8 * ts)).saturating_sub(2) as usize;
    // Several cards: each outline in its state's colour and its title strip first; the status
    // panel next; the labels above the cards last, so the panel never hides a card's label.
    for c in &ov.cards {
        let pts: Vec<(f32, f32)> = c.quad.iter().map(|&p| sc(p)).collect();
        draw_poly(img, &pts, thick, c.state.color());
        let tp: Vec<(f32, f32)> = title_poly(&c.quad, c.rot180).iter().map(|&p| sc(p)).collect();
        draw_poly(img, &tp, (thick / 2).max(1), Rgb([0, 220, 255]));
    }
    let mut head = ov.state.label().to_string();
    if ov.state == PState::Poor && !ov.reason.is_empty() {
        head = format!("{head}: {}", ov.reason);
    }
    if !ov.cards.is_empty() {
        let named = ov.cards.iter().filter(|c| c.name.is_some()).count();
        head = format!("{} CARD{}: {named} NAMED", ov.cards.len(), if ov.cards.len() == 1 { "" } else { "S" });
    }
    let mut lines: Vec<(String, Rgb<u8>)> = vec![(fit(&head, max_chars), col)];
    if let Some((name, votes)) = &ov.guess {
        lines.push((fit_name("guess: ", name, &format!(" x{votes}"), max_chars), Rgb([255, 255, 255])));
        // Before the card is printed, its set goes under the guess.
        if ov.last_printed.is_none() {
            for l in query_lines(name, &ov.guess_set, max_chars) {
                lines.push((l, Rgb([255, 255, 255])));
            }
        }
    }
    if let Some(name) = &ov.last_printed {
        lines.push((fit_name("printed: ", name, "", max_chars), Rgb([120, 255, 160])));
        for l in query_lines(name, &ov.printed_set, max_chars) {
            lines.push((l, Rgb([120, 255, 160])));
        }
    }
    if let Some(p) = &ov.price {
        // "Name: $0.25": the price stays whole, a long name is cut.
        match p.split_once(": ") {
            Some((name, price)) => lines.push((fit_name("price: ", name, &format!(": {price}"), max_chars), Rgb([255, 215, 120]))),
            None => lines.push((fit(&format!("price: {p}"), max_chars), Rgb([255, 215, 120]))),
        }
    }
    if let Some(f) = &ov.focus {
        lines.push((fit(f, max_chars), Rgb([140, 200, 255])));
    }
    if let Some(n) = &ov.notice {
        lines.push((fit(n, max_chars), Rgb([255, 240, 90])));
    }
    draw_status_panel(img, &lines, ts);
    // Labels above the cards (name, then the price on its own line), in smaller letters when the
    // name is wider than the card.
    // Geometry of every card label first, so a label can stop before the next label to its right.
    let geo: Vec<(f32, f32, f32)> = ov
        .cards
        .iter()
        .map(|c| {
            let pts: Vec<(f32, f32)> = c.quad.iter().map(|&p| sc(p)).collect();
            let x0 = pts.iter().fold(f32::MAX, |a, p| a.min(p.0));
            let x1 = pts.iter().fold(f32::MIN, |a, p| a.max(p.0));
            let y0 = pts.iter().fold(f32::MAX, |a, p| a.min(p.1));
            (x0, x1, y0)
        })
        .collect();
    for (ci, c) in ov.cards.iter().enumerate() {
        let (x0, x1, y0) = geo[ci];
        let label = c.label();
        let width = (x1 - x0).max(1.0);
        // Smaller letters when the label is wider than its card (as before), but not when that
        // would be needed only because of a neighbour: see the room below.
        let mut cs = if ts > 1 && text_width(&label, ts) as f32 > width { ts - 1 } else { ts };
        // Room from the label's anchor (the card's left edge) to the right edge of the frame,
        // less the shaded box's padding (2 letters' worth).
        let x = (x0 as i32).max(0);
        // ...and before the anchor of the nearest other label to the right whose rows overlap
        // this label's rows (cards side by side), so labels do not run into each other.
        let mut right = img.width() as f32;
        let rows_n = 1 + c.price.is_some() as i32;
        let lh0 = 10.0 * cs as f32;
        let (top0, bot0) = (y0 - lh0 * rows_n as f32 - 2.0, y0);
        for (oi, &(ox0, _, oy0)) in geo.iter().enumerate() {
            if oi == ci || ox0 <= x0 {
                continue;
            }
            let (otop, obot) = (oy0 - lh0 * 2.0 - 2.0, oy0);
            if otop < bot0 && top0 < obot {
                right = right.min(ox0);
            }
        }
        let room = (right as i32 - x - 4 * cs as i32).max(0) as u32;
        let mut chars = (room / (8 * cs)) as usize;
        let (prefix, name) = c.label_parts();
        // If the whole label does not fit in the room at this size, try smaller letters before
        // cutting the name.
        while cs > 1 && prefix.chars().count() + name.chars().count() + c.set_tag.chars().count() > chars {
            cs -= 1;
            let mut right = img.width() as f32;
            let lh0 = 10.0 * cs as f32;
            let (top0, bot0) = (y0 - lh0 * rows_n as f32 - 2.0, y0);
            for (oi, &(ox0, _, oy0)) in geo.iter().enumerate() {
                if oi == ci || ox0 <= x0 {
                    continue;
                }
                let (otop, obot) = (oy0 - lh0 * 2.0 - 2.0, oy0);
                if otop < bot0 && top0 < obot {
                    right = right.min(ox0);
                }
            }
            chars = ((right as i32 - x - 4 * cs as i32).max(0) as u32 / (8 * cs)) as usize;
        }
        let fg = if c.name.is_some() { Rgb([120, 255, 160]) } else { Rgb([255, 255, 255]) };
        let mut rows = vec![(fit_name(&prefix, &name, &c.set_tag, chars), fg)];
        if let Some(p) = &c.price {
            rows.push((fit_name("", "", p, chars), Rgb([255, 215, 120])));
        }
        let lh = 10 * cs as i32;
        let top = (y0 as i32 - lh * rows.len() as i32 - 2).max(0);
        for (i, (s, col)) in rows.iter().enumerate() {
            let y = top + lh * i as i32;
            shade_rect(img, x, y, text_width(s, cs) + 4 * cs, lh as u32);
            draw_text(img, x + 2 * cs as i32, y + cs as i32, s, cs, *col);
        }
    }
    // "Unique: N", top-right corner, drawn last so it stays readable over a card label there.
    if let Some(n) = ov.unique_count {
        draw_unique_count(img, n);
    }
}

/// The status panel (state, guess, printed, price, focus lines) on a shaded box in the
/// bottom-left corner, letters `ts` times 8 px.
pub fn draw_status_panel(img: &mut RgbImage, lines: &[(String, Rgb<u8>)], ts: u32) {
    let pad = 4 * ts as i32;
    let w = lines.iter().map(|l| text_width(&l.0, ts)).max().unwrap_or(0) + 2 * pad as u32;
    let lh = 10 * ts;
    let h = lines.len() as u32 * lh + 2 * pad as u32;
    let y0 = img.height().saturating_sub(h) as i32;
    shade_rect(img, 0, y0, w, h);
    for (i, (s, c)) in lines.iter().enumerate() {
        draw_text(img, pad, y0 + pad + (i as u32 * lh) as i32, s, ts, *c);
    }
}

/// "Unique: N" on a shaded box in the top-right corner, the same letter size as the status panel.
pub fn draw_unique_count(img: &mut RgbImage, n: usize) {
    let ts = (img.width() / 480).max(1);
    let pad = 4 * ts as i32;
    let s = format!("Unique: {n}");
    let bw = text_width(&s, ts) + 2 * pad as u32;
    let x = img.width().saturating_sub(bw) as i32;
    shade_rect(img, x, 0, bw, 10 * ts + 2 * pad as u32);
    draw_text(img, x + pad, pad, &s, ts, Rgb([255, 255, 255]));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad() -> Quad {
        [(100.0, 60.0), (300.0, 60.0), (300.0, 340.0), (100.0, 340.0)]
    }

    #[test]
    fn quad_outline_uses_state_colour() {
        for st in [PState::Poor, PState::Reading, PState::Confident] {
            let mut img = RgbImage::from_pixel(400, 400, Rgb([0, 0, 0]));
            let ov = Overlay { quad: Some(quad()), state: st, ..Default::default() };
            draw_overlay(&mut img, &ov, 1.0);
            assert_eq!(*img.get_pixel(200, 60), st.color(), "top edge, {st:?}");
            assert_eq!(*img.get_pixel(100, 200), st.color(), "left edge, {st:?}");
            assert_eq!(*img.get_pixel(200, 200), Rgb([0, 0, 0]), "inside untouched");
        }
    }

    #[test]
    fn outline_scales_with_the_image() {
        let mut img = RgbImage::from_pixel(200, 200, Rgb([0, 0, 0]));
        let ov = Overlay { quad: Some(quad()), state: PState::Confident, ..Default::default() };
        draw_overlay(&mut img, &ov, 0.5);
        assert_eq!(*img.get_pixel(100, 30), PState::Confident.color());
    }

    #[test]
    fn title_box_sits_in_the_top_of_the_card() {
        let t = title_poly(&quad(), false);
        let (x0, y0, x1, y1) = TITLE_BOX;
        assert!((t[0].0 - (100.0 + 200.0 * x0)).abs() < 0.01);
        assert!((t[0].1 - (60.0 + 280.0 * y0)).abs() < 0.01);
        assert!((t[2].0 - (100.0 + 200.0 * x1)).abs() < 0.01);
        assert!((t[2].1 - (60.0 + 280.0 * y1)).abs() < 0.01);
        let r = title_poly(&quad(), true);
        assert!(r[0].1 > 60.0 + 280.0 * 0.8, "rotated title is at the bottom: {r:?}");
    }

    #[test]
    fn no_quad_still_shows_state_text() {
        let mut img = RgbImage::from_pixel(640, 360, Rgb([0, 0, 0]));
        draw_overlay(&mut img, &Overlay::default(), 1.0);
        let lit = img.pixels().filter(|p| **p == PState::Searching.color()).count();
        assert!(lit > 30, "SEARCHING text drawn ({lit} px)");
    }

    #[test]
    fn guess_and_printed_lines_are_drawn() {
        let mut a = RgbImage::from_pixel(640, 360, Rgb([0, 0, 0]));
        draw_overlay(&mut a, &Overlay::default(), 1.0);
        let mut b = RgbImage::from_pixel(640, 360, Rgb([0, 0, 0]));
        let ov = Overlay { guess: Some(("Strix Serenade".into(), 2)), last_printed: Some("Fog".into()), ..Default::default() };
        draw_overlay(&mut b, &ov, 1.0);
        assert!(b.pixels().filter(|p| **p == Rgb([255, 255, 255])).count() > 50, "guess text is white");
        assert!(b.pixels().filter(|p| **p == Rgb([120, 255, 160])).count() > 20, "printed text is green");
    }

    #[test]
    fn text_is_clipped_and_truncated_not_panicking() {
        let mut img = RgbImage::new(100, 40);
        draw_text(&mut img, 90, 30, "Long text off the edge", 2, Rgb([255, 255, 255]));
        draw_text(&mut img, -50, -5, "left", 2, Rgb([255, 255, 255]));
        assert_eq!(fit("abcdefghij", 5), "abcd~");
        assert_eq!(fit("abc", 5), "abc");
        let ov = Overlay { quad: Some([(-5000.0, -5000.0), (9000.0, 0.0), (9000.0, 9000.0), (0.0, 9000.0)]), ..Default::default() };
        draw_overlay(&mut img, &ov, 1.0);
    }

    #[test]
    fn notice_line_is_drawn_under_the_panel() {
        let mut a = RgbImage::from_pixel(960, 540, Rgb([0, 0, 0]));
        let mut b = a.clone();
        draw_overlay(&mut a, &Overlay::default(), 1.0);
        draw_overlay(&mut b, &Overlay { notice: Some("hi-res still 2304x1536...".into()), ..Default::default() }, 1.0);
        let yellow = |img: &RgbImage| img.pixels().filter(|p| p.0 == [255, 240, 90]).count();
        assert_eq!(yellow(&a), 0);
        assert!(yellow(&b) > 100, "notice text drawn in yellow");
    }

    #[test]
    fn focus_line_is_drawn() {
        let mut img = RgbImage::from_pixel(640, 360, Rgb([0, 0, 0]));
        let ov = Overlay { focus: Some("focus 135 (locked) sharp 84".into()), ..Default::default() };
        draw_overlay(&mut img, &ov, 1.0);
        assert!(img.pixels().filter(|p| **p == Rgb([140, 200, 255])).count() > 40);
    }

    fn si(set: &str, num: &str, conf: &'static str) -> crate::art::SetInfo {
        crate::art::SetInfo { set: set.into(), collector_number: num.into(), set_exact: conf == "exact", set_confidence: conf, set_candidates: vec![], set_resolved_by: None }
    }

    /// Before/after pictures of the overlay for the set label and truncation, in
    /// scratch/set-label/ (MTGCAT_LABEL_PNG=before|after; skipped otherwise). "before" draws the
    /// old labels: no set tag, and the old end-truncation with "~".
    #[test]
    fn label_pngs() {
        let Ok(tag) = std::env::var("MTGCAT_LABEL_PNG") else { return };
        let root = env!("CARGO_MANIFEST_DIR");
        let dir = format!("{root}/scratch/set-label");
        std::fs::create_dir_all(&dir).unwrap();
        let before = tag == "before";
        let load = |f: &str| {
            let img = image::open(format!("{root}/samples/multi/{f}")).unwrap().to_rgb8();
            image::imageops::resize(&img, 960, 540, image::imageops::FilterType::Triangle)
        };
        let k = 0.5;
        let q = |x0: f32, y0: f32, x1: f32, y1: f32| -> Quad { [(x0 * k, y0 * k), (x1 * k, y0 * k), (x1 * k, y1 * k), (x0 * k, y1 * k)] };
        // single card: status panel
        let mut img = load("side2.jpg");
        let ov = Overlay {
            quad: Some(q(425.0, 213.0, 933.0, 912.0)),
            state: PState::Confident,
            guess: Some(("Asmoranomardicadaistinaculdacar".into(), 2)),
            last_printed: Some("Asmoranomardicadaistinaculdacar".into()),
            price: Some("Asmoranomardicadaistinaculdacar: $12.34 (foil $20.00)".into()),
            guess_set: if before { String::new() } else { " (mh3 #71?)".into() },
            printed_set: if before { String::new() } else { " (mh3 #71)".into() },
            ..Default::default()
        };
        draw_overlay(&mut img, &ov, 1.0);
        img.save(format!("{dir}/{tag}-single.png")).unwrap();
        // several cards
        let mut img = load("scatter4.jpg");
        let mk = |track, quad, name: &str, set: &str, price: Option<&str>| CardMark {
            track, quad, state: PState::Confident, rot180: false, name: Some(name.into()), guess: None,
            price: price.map(String::from), set_tag: if before { String::new() } else { set.into() }, reason: String::new(),
        };
        let ov = Overlay {
            cards: vec![
                mk(1, q(73.0, 217.0, 455.0, 684.0), "Path to Exile", " (con #12)", None),
                mk(2, q(567.0, 231.0, 902.0, 700.0), "Lightning Bolt", " (msc #806?)", Some("$0.25")),
                mk(3, q(1000.0, 231.0, 1400.0, 700.0), "Asmoranomardicadaistinaculdacar", " (mh3 #71)", Some("$3.50")),
                mk(4, q(1450.0, 231.0, 1900.0, 700.0), "Thoughtseize", " (?)", None),
            ],
            last_printed: Some("Thoughtseize".into()),
            printed_set: if before { String::new() } else { " (?)".into() },
            ..Default::default()
        };
        draw_overlay(&mut img, &ov, 1.0);
        img.save(format!("{dir}/{tag}-multi.png")).unwrap();
    }

    /// Before/after pictures of the status panel's set line, in scratch/overlay-set/
    /// (MTGCAT_PANEL_SET_PNG=before|after; skipped otherwise). Cases: single card settled, guess
    /// (not yet printed), unknown, two cards, long name; at --preview-width 960 and 1920.
    #[test]
    fn panel_set_pngs() {
        let Ok(tag) = std::env::var("MTGCAT_PANEL_SCRY_PNG") else { return };
        let root = std::env::var("MTGCAT_SAMPLES_ROOT").unwrap_or_else(|_| env!("CARGO_MANIFEST_DIR").to_string());
        let dir = std::env::var("MTGCAT_PANEL_SET_DIR").unwrap_or_else(|_| format!("{}/scratch/overlay-scryfall", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&dir).unwrap();
        let single = |w: u32| {
            let img = image::open(format!("{root}/samples/multi/side2.jpg")).unwrap().to_rgb8();
            image::imageops::resize(&img, w, w * 9 / 16, image::imageops::FilterType::Triangle)
        };
        let multi = |w: u32| {
            let img = image::open(format!("{root}/samples/multi/scatter4.jpg")).unwrap().to_rgb8();
            image::imageops::resize(&img, w, w * 9 / 16, image::imageops::FilterType::Triangle)
        };
        let k = |w: u32| w as f32 / 1920.0;
        let q = |w: u32, x0: f32, y0: f32, x1: f32, y1: f32| -> Quad {
            let k = k(w);
            [(x0 * k, y0 * k), (x1 * k, y0 * k), (x1 * k, y1 * k), (x0 * k, y1 * k)]
        };
        let mark = |w: u32, track, r: (f32, f32, f32, f32), name: Option<&str>, guess: Option<(&str, u32)>, set: &str| CardMark {
            track, quad: q(w, r.0, r.1, r.2, r.3), state: if name.is_some() { PState::Confident } else { PState::Reading }, rot180: false,
            name: name.map(String::from), guess: guess.map(|(g, v)| (g.to_string(), v)), price: None, set_tag: set.into(), reason: String::new(),
        };
        for w in [960u32, 1920] {
            let one = q(w, 425.0, 213.0, 933.0, 912.0);
            let cases: Vec<(&str, RgbImage, Overlay)> = vec![
                ("single-settled", single(w), Overlay {
                    quad: Some(one), state: PState::Confident, last_printed: Some("Hymn to Tourach".into()), printed_set: " (s:fem cn:\"38c\")".into(),
                    focus: Some("focus 135 (locked) sharp 84".into()), unique_count: Some(1), ..Default::default()
                }),
                ("single-guess", single(w), Overlay {
                    quad: Some(one), state: PState::Reading, guess: Some(("Strix Serenade".into(), 2)), guess_set: " (s:mh3 cn:\"71\"?)".into(),
                    focus: Some("focus 135 (locked) sharp 84".into()), ..Default::default()
                }),
                ("single-unknown", single(w), Overlay {
                    quad: Some(one), state: PState::Confident, last_printed: Some("Thoughtseize".into()), printed_set: " (?)".into(),
                    focus: Some("focus 135 (locked) sharp 84".into()), ..Default::default()
                }),
                ("two-cards", multi(w), Overlay {
                    cards: vec![
                        mark(w, 1, (73.0, 217.0, 455.0, 684.0), Some("Path to Exile"), None, " (s:con cn:\"12\")"),
                        mark(w, 2, (567.0, 231.0, 902.0, 700.0), None, Some(("Lightning Bolt", 1)), " (msc #806?)"),
                    ],
                    last_printed: Some("Path to Exile".into()), printed_set: " (s:con cn:\"12\")".into(),
                    focus: Some("focus 135 (locked) sharp 84".into()), unique_count: Some(1), ..Default::default()
                }),
                ("long-name", single(w), Overlay {
                    quad: Some(one), state: PState::Confident,
                    guess: Some(("Asmoranomardicadaistinaculdacar".into(), 2)), guess_set: " (s:mh3 cn:\"71\"?)".into(),
                    last_printed: Some("Asmoranomardicadaistinaculdacar".into()), printed_set: " (s:mh3 cn:\"71\")".into(),
                    price: Some("Asmoranomardicadaistinaculdacar: $12.34 (foil $20.00)".into()),
                    focus: Some("focus 135 (locked) sharp 84".into()), ..Default::default()
                }),
            ];
            for (name, mut img, ov) in cases {
                draw_overlay(&mut img, &ov, 1.0);
                img.save(format!("{dir}/{tag}-{name}-{w}.png")).unwrap();
            }
        }
    }

    #[test]
    fn panel_query_lines() {
        assert_eq!(query_lines("Hymn to Tourach", " (s:fem cn:\"38c\")", 58), vec!["!\"Hymn to Tourach\" s:fem cn:\"38c\""]);
        assert_eq!(query_lines("Strix Serenade", " (s:mh3 cn:\"71\")", 58), vec!["!\"Strix Serenade\" s:mh3 cn:\"71\""]);
        // a guess: " ?" after the query, query text unchanged
        assert_eq!(query_lines("Strix Serenade", " (s:mh3 cn:\"71\"?)", 58), vec!["!\"Strix Serenade\" s:mh3 cn:\"71\" ?"]);
        // no printing / picture matching off
        assert_eq!(query_lines("Thoughtseize", " (?)", 58), vec!["?"]);
        assert!(query_lines("Thoughtseize", "", 58).is_empty());
        // too wide: wrapped after a space, nothing lost
        let q = "!\"Hymn to Tourach\" s:fem cn:\"38c\"";
        let w = query_lines("Hymn to Tourach", " (s:fem cn:\"38c\")", 20);
        assert!(w.len() > 1);
        assert!(w.iter().all(|l| l.chars().count() <= 20), "{w:?}");
        assert_eq!(w.concat(), q);
        let long = "Okiri, Otiba, Otelino, Okaya, Okinec, Zareth, Cathar's Voice";
        let w = query_lines(long, " (s:plst cn:\"XLN-217\")", 58);
        assert_eq!(w.concat(), format!("!\"{long}\" s:plst cn:\"XLN-217\""));
        assert!(w.iter().all(|l| l.chars().count() <= 58));
        // a word longer than the line is broken, still nothing lost
        let w = wrap_keep_spaces("abcdefghijklmnopqrstuvwxyz", 10);
        assert_eq!(w, vec!["abcdefghij", "klmnopqrst", "uvwxyz"]);
    }

    #[test]
    fn set_tags_known_ambiguous_and_none() {
        assert_eq!(set_tag(Some(&si("mh3", "71", "exact"))), " (s:mh3 cn:\"71\")");
        assert_eq!(set_tag(Some(&si("mh3", "71", "ambiguous"))), " (s:mh3 cn:\"71\"?)");
        assert_eq!(set_tag(Some(&si("mh3", "71", "unknown"))), " (s:mh3 cn:\"71\"?)");
        assert_eq!(set_tag(Some(&si("fem", "38c", "exact"))), " (s:fem cn:\"38c\")");
        assert_eq!(set_tag(None), " (?)");
        let c = CardMark { track: 2, quad: quad(), state: PState::Confident, rot180: false, name: Some("Strix Serenade".into()), guess: None, price: None, set_tag: " (s:mh3 cn:\"71\")".into(), reason: String::new() };
        assert_eq!(c.label(), "#2 Strix Serenade (s:mh3 cn:\"71\")");
    }

    #[test]
    fn long_name_is_cut_but_set_and_price_stay() {
        // default preview width 960: letters are 8 * (960 / 480) = 16 px, so 60 characters fit
        let ts = (960 / 480u32).max(1);
        let chars = (960 / (8 * ts)) as usize;
        assert_eq!(chars, 60);
        let long = "Asmoranomardicadaistinaculdacar";
        let set = " (mh3 #71?)";
        // fits without truncation
        let s = fit_name("printed: ", "Strix Serenade", " (mh3 #71)", chars);
        assert_eq!(s, "printed: Strix Serenade (mh3 #71)");
        // name + set too long for a narrow room: name cut, set kept
        let s = fit_name("#1 ", long, set, 30);
        assert!(s.starts_with("#1 Asmo"), "{s}");
        assert!(s.ends_with("... (mh3 #71?)"), "{s}");
        assert!(s.chars().count() <= 30, "{s}");
        let s = fit_name("#3 ", "Okiri, Otiba, Otelino, Okaya, Okinec, Zareth, Cathar's Voice", " (mh3 #71)", 40);
        assert!(s.ends_with("... (mh3 #71)"), "{s}");
        assert!(s.chars().count() <= 40, "{s}");
        // price line: price kept
        let s = fit_name("price: ", long, ": $12.34 (foil $20.00)", 40);
        assert!(s.ends_with(": $12.34 (foil $20.00)"), "{s}");
        // not even an empty name fits: the suffix is cut too
        let s = fit_name("#1 ", long, " (mh3 #71?)", 8);
        assert!(s.chars().count() <= 8, "{s}");
    }

    #[test]
    fn several_cards_get_outlines_labels_and_prices() {
        let mut img = RgbImage::from_pixel(800, 450, Rgb([0, 0, 0]));
        let a = CardMark { track: 1, quad: [(50.0, 80.0), (250.0, 80.0), (250.0, 360.0), (50.0, 360.0)], state: PState::Confident, rot180: false, name: Some("Fog".into()), guess: None, price: Some("$0.25".into()), set_tag: String::new(), reason: String::new() };
        let b = CardMark { track: 2, quad: [(400.0, 80.0), (600.0, 80.0), (600.0, 360.0), (400.0, 360.0)], state: PState::Reading, rot180: false, name: None, guess: Some(("Opt".into(), 1)), price: None, set_tag: String::new(), reason: String::new() };
        assert_eq!(a.label(), "#1 Fog");
        assert_eq!(b.label(), "#2 Opt? x1");
        let ov = Overlay { cards: vec![a, b], ..Default::default() };
        draw_overlay(&mut img, &ov, 1.0);
        assert_eq!(*img.get_pixel(150, 360), PState::Confident.color(), "card 1 bottom edge");
        assert_eq!(*img.get_pixel(500, 360), PState::Reading.color(), "card 2 bottom edge");
        let green = (50..300).flat_map(|x| (55..80).map(move |y| (x, y))).filter(|&(x, y)| *img.get_pixel(x, y) == Rgb([120, 255, 160])).count();
        assert!(green > 20, "label above card 1 ({green} px)");
        let gold = (50..300).flat_map(|x| (55..80).map(move |y| (x, y))).filter(|&(x, y)| *img.get_pixel(x, y) == Rgb([255, 215, 120])).count();
        assert!(gold > 10, "price above card 1 ({gold} px)");
        let white = (400..650).flat_map(|x| (55..80).map(move |y| (x, y))).filter(|&(x, y)| *img.get_pixel(x, y) == Rgb([255, 255, 255])).count();
        assert!(white > 20, "label above card 2 ({white} px)");
    }

    #[test]
    fn price_line_is_drawn() {
        let mut img = RgbImage::from_pixel(640, 360, Rgb([0, 0, 0]));
        let ov = Overlay { price: Some("Fog: $0.25".into()), ..Default::default() };
        draw_overlay(&mut img, &ov, 1.0);
        assert!(img.pixels().filter(|p| **p == Rgb([255, 215, 120])).count() > 40);
    }

    #[test]
    fn unique_count_is_drawn_top_right_and_can_be_hidden() {
        let count = |img: &RgbImage| {
            let w = img.width();
            (w / 2..w).flat_map(|x| (0..30).map(move |y| (x, y))).filter(|&(x, y)| *img.get_pixel(x, y) == Rgb([255, 255, 255])).count()
        };
        let mut a = RgbImage::from_pixel(960, 540, Rgb([0, 0, 0]));
        draw_overlay(&mut a, &Overlay::default(), 1.0);
        assert_eq!(count(&a), 0, "hidden: nothing top-right");
        let mut b = RgbImage::from_pixel(960, 540, Rgb([0, 0, 0]));
        draw_overlay(&mut b, &Overlay { unique_count: Some(12), ..Default::default() }, 1.0);
        assert!(count(&b) > 40, "Unique: 12 top-right ({} px)", count(&b));
        // the bottom-left status panel is unchanged by the count
        let left = |img: &RgbImage| (0..200).flat_map(|x| (500..540).map(move |y| (x, y))).filter(|&(x, y)| *img.get_pixel(x, y) == PState::Searching.color()).count();
        assert!(left(&a) > 30);
        assert_eq!(left(&a), left(&b));
    }

    #[test]
    fn status_panel_sits_bottom_left_under_card_labels() {
        let (w, h) = (960u32, 540u32);
        let searching = PState::Searching.color();
        let mut img = RgbImage::from_pixel(w, h, Rgb([0, 0, 0]));
        let ov = Overlay { focus: Some("focus 135 (locked) sharp 84".into()), ..Default::default() };
        draw_overlay(&mut img, &ov, 1.0);
        let lit = |img: &RgbImage, ys: std::ops::Range<u32>, c: Rgb<u8>| (0..w / 2).flat_map(|x| ys.clone().map(move |y| (x, y))).filter(|&(x, y)| *img.get_pixel(x, y) == c).count();
        assert_eq!(lit(&img, 0..h / 2, searching), 0, "nothing of the panel in the top half");
        assert!(lit(&img, h / 2..h, searching) > 30, "SEARCHING bottom-left");
        assert!(lit(&img, h / 2..h, Rgb([140, 200, 255])) > 40, "focus line bottom-left");
        // a card low in the frame: its label (drawn after the panel) stays readable over it
        let card = CardMark { track: 3, quad: [(10.0, 520.0), (300.0, 520.0), (300.0, 900.0), (10.0, 900.0)], state: PState::Confident, rot180: false, name: Some("Fog".into()), guess: None, price: None, set_tag: String::new(), reason: String::new() };
        let mut img = RgbImage::from_pixel(w, h, Rgb([0, 0, 0]));
        draw_overlay(&mut img, &Overlay { cards: vec![card], ..Default::default() }, 1.0);
        let green = (10..300).flat_map(|x| (495..520).map(move |y| (x, y))).filter(|&(x, y)| *img.get_pixel(x, y) == Rgb([120, 255, 160])).count();
        assert!(green > 20, "label over the panel ({green} px)");
    }

    /// Sample render for the docs and review: MTGCAT_OVERLAY_SAMPLE=out.png [MTGCAT_OVERLAY_FRAME=frame.jpg]
    /// cargo test render_overlay_sample -- --ignored
    #[test]
    #[ignore]
    fn render_overlay_sample() {
        let Ok(out) = std::env::var("MTGCAT_OVERLAY_SAMPLE") else { return };
        let mut img = std::env::var("MTGCAT_OVERLAY_FRAME").ok().and_then(|f| image::open(f).ok()).map(|i| i.to_rgb8()).unwrap_or_else(|| RgbImage::from_pixel(1920, 1080, Rgb([40, 40, 44])));
        let s = img.width() as f32 / 1920.0;
        let q = |x0: f32, y0: f32, x1: f32, y1: f32| [(x0 * s, y0 * s), (x1 * s, y0 * s), (x1 * s, y1 * s), (x0 * s, y1 * s)];
        let mark = |track, quad, state, name: Option<&str>, guess: Option<(&str, u32)>, price: Option<&str>| CardMark { track, quad, state, rot180: false, name: name.map(String::from), guess: guess.map(|(n, v)| (n.to_string(), v)), price: price.map(String::from), set_tag: String::new(), reason: String::new() };
        let ov = Overlay {
            state: PState::Reading,
            cards: vec![
                mark(1, q(28.0, 340.0, 512.0, 808.0), PState::Confident, Some("Resurrection"), None, Some("$0.25-$14.99")),
                mark(2, q(530.0, 338.0, 942.0, 800.0), PState::Confident, Some("Crowd of True Believers"), None, Some("$0.10")),
                mark(3, q(978.0, 344.0, 1352.0, 806.0), PState::Reading, None, Some(("Take Vengeance", 1)), None),
                mark(4, q(1393.0, 342.0, 1855.0, 808.0), PState::Confident, Some("Walking Ballista"), None, Some("$4.12")),
            ],
            last_printed: Some("Walking Ballista".into()),
            focus: Some("focus 10 (fine-tune) sharp 57".into()),
            unique_count: Some(3),
            ..Default::default()
        };
        // the live preview draws on a 960-wide copy
        if img.width() > 960 {
            img = image::imageops::resize(&img, 960, img.height() * 960 / img.width(), image::imageops::FilterType::Triangle);
        }
        let k = img.width() as f32 / 1920.0 / s;
        draw_overlay(&mut img, &ov, k);
        img.save(out).unwrap();
    }

    #[test]
    fn glyph_for_non_ascii_is_question_mark() {
        assert_eq!(glyph('é'), glyph('?'));
        assert_ne!(glyph('A'), glyph('B'));
    }
}
