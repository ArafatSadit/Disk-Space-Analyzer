//! Rings (sunburst) and treemap charts, Baobab style.
//! Layout and hit-testing are pure functions over a `ScanTree`; drawing uses cairo.

use crate::scanner::ScanTree;
use gtk::cairo::{Context, FontSlant, FontWeight};
use gtk4 as gtk;
use rustc_hash::FxHashMap;
use std::f64::consts::{FRAC_PI_2, PI};
use std::rc::Rc;

pub const MAX_DEPTH: usize = 5;
const MIN_ANGLE: f64 = 0.016;
const MIN_RECURSE: f64 = 0.024;
const TM_DEPTH: usize = 3;
const TM_HEADER: f64 = 16.0;

const STOPS: &[(f64, (f64, f64, f64))] = &[
    (0.00, (0.37, 0.43, 0.84)), // indigo-blue
    (0.14, (0.61, 0.30, 0.79)), // purple / plum
    (0.27, (0.78, 0.22, 0.56)), // magenta
    (0.41, (0.85, 0.15, 0.15)), // scarlet red
    (0.56, (0.90, 0.49, 0.13)), // warm orange
    (0.68, (0.84, 0.72, 0.09)), // golden yellow
    (0.80, (0.31, 0.72, 0.24)), // leaf green
    (0.91, (0.18, 0.60, 0.68)), // teal / sky blue
    (1.00, (0.37, 0.43, 0.84)), // wrap back to indigo-blue
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ChartKind {
    Rings,
    Treemap,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Center,
    Node(u32),
}

/// Children of a node sorted by size (largest first), cached between redraws.
#[derive(Default)]
pub struct KidsCache {
    map: FxHashMap<u32, Rc<Vec<u32>>>,
}

impl KidsCache {
    pub fn clear(&mut self) {
        self.map.clear();
    }

    pub fn kids(&mut self, t: &ScanTree, idx: u32) -> Rc<Vec<u32>> {
        if let Some(v) = self.map.get(&idx) {
            return Rc::clone(v);
        }
        let mut v: Vec<u32> = t.children(idx).collect();
        v.sort_unstable_by(|&a, &b| t.node(b).size.cmp(&t.node(a).size));
        let rc = Rc::new(v);
        self.map.insert(idx, Rc::clone(&rc));
        rc
    }
}

fn palette_rgb(t: f64) -> (f64, f64, f64) {
    let t = t.rem_euclid(1.0);
    for w in STOPS.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if t >= t0 && t <= t1 {
            let f = (t - t0) / (t1 - t0);
            return (
                c0.0 + (c1.0 - c0.0) * f,
                c0.1 + (c1.1 - c0.1) * f,
                c0.2 + (c1.2 - c0.2) * f,
            );
        }
    }
    STOPS[0].1
}

fn shade(base: (f64, f64, f64), depth: usize, hovered: bool) -> (f64, f64, f64) {
    let lift = (depth as f64 * 0.032).min(0.14) + if hovered { 0.18 } else { 0.0 };
    (
        base.0 + (1.0 - base.0) * lift,
        base.1 + (1.0 - base.1) * lift,
        base.2 + (1.0 - base.2) * lift,
    )
}

fn is_dark_theme(fg: (f64, f64, f64)) -> bool {
    (fg.0 + fg.1 + fg.2) / 3.0 > 0.5
}

fn border_rgba(dark: bool) -> (f64, f64, f64, f64) {
    if dark {
        (0.09, 0.09, 0.11, 0.80)
    } else {
        (1.0, 1.0, 1.0, 0.72)
    }
}

// ───────────────────────────── rings ─────────────────────────────

pub struct ArcSeg {
    pub idx: u32,
    pub depth: usize,
    pub a0: f64,
    pub a1: f64,
}

pub struct RingGeo {
    pub cx: f64,
    pub cy: f64,
    pub r0: f64,
    pub rw: f64,
}

/// Number of rings actually used by `arcs` (at least 2, at most `MAX_DEPTH`).
pub fn levels(arcs: &[ArcSeg]) -> usize {
    arcs.iter().map(|a| a.depth + 1).max().unwrap_or(1).clamp(2, MAX_DEPTH)
}

pub fn ring_geo(w: f64, h: f64, levels: usize) -> RingGeo {
    let r = (w.min(h) / 2.0 - 8.0).max(40.0);
    let r0 = r * 0.19;
    RingGeo {
        cx: w / 2.0,
        cy: h / 2.0,
        r0,
        rw: ((r - r0) / levels as f64).min(96.0),
    }
}

pub fn layout_rings(t: &ScanTree, cache: &mut KidsCache, root: u32) -> Vec<ArcSeg> {
    let mut out = Vec::new();
    rings_rec(t, cache, root, 0.0, 2.0 * PI, 0, &mut out);
    out
}

fn rings_rec(t: &ScanTree, cache: &mut KidsCache, idx: u32, a0: f64, a1: f64, depth: usize, out: &mut Vec<ArcSeg>) {
    if depth >= MAX_DEPTH {
        return;
    }
    let parent_size = t.node(idx).size.max(1) as f64;
    let kids = cache.kids(t, idx);
    let mut a = a0;
    for &k in kids.iter() {
        let sz = t.node(k).size;
        if sz == 0 {
            break;
        }
        let span = (a1 - a0) * sz as f64 / parent_size;
        if span < MIN_ANGLE {
            break;
        }
        out.push(ArcSeg { idx: k, depth, a0: a, a1: a + span });
        if t.node(k).is_dir && span >= MIN_RECURSE {
            rings_rec(t, cache, k, a, a + span, depth + 1, out);
        }
        a += span;
    }
}

pub fn hit_rings(geo: &RingGeo, arcs: &[ArcSeg], x: f64, y: f64) -> Option<Hit> {
    let (dx, dy) = (x - geo.cx, y - geo.cy);
    let r = (dx * dx + dy * dy).sqrt();
    if r < geo.r0 {
        return Some(Hit::Center);
    }
    let depth = ((r - geo.r0) / geo.rw) as usize;
    let mut th = dy.atan2(dx) + FRAC_PI_2;
    if th < 0.0 {
        th += 2.0 * PI;
    }
    arcs.iter()
        .find(|a| a.depth == depth && th >= a.a0 && th < a.a1)
        .map(|a| Hit::Node(a.idx))
}

pub fn draw_rings(cr: &Context, geo: &RingGeo, arcs: &[ArcSeg], hover: Option<Hit>, selected: u32, fg: (f64, f64, f64)) {
    let dark = is_dark_theme(fg);
    let bd = border_rgba(dark);

    // Center disc
    cr.new_path();
    cr.arc(geo.cx, geo.cy, geo.r0 - 0.5, 0.0, 2.0 * PI);
    let hov_center = hover == Some(Hit::Center);
    if dark {
        cr.set_source_rgba(0.11, 0.11, 0.13, if hov_center { 0.96 } else { 0.88 });
    } else {
        cr.set_source_rgba(0.94, 0.94, 0.96, if hov_center { 1.0 } else { 0.92 });
    }
    let _ = cr.fill_preserve();
    cr.set_source_rgba(bd.0, bd.1, bd.2, bd.3);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    let mut sel: Option<&ArcSeg> = None;
    for a in arcs {
        let r_in = geo.r0 + a.depth as f64 * geo.rw;
        let r_out = r_in + geo.rw;
        let (s, e) = (a.a0 - FRAC_PI_2, a.a1 - FRAC_PI_2);
        cr.new_path();
        cr.arc(geo.cx, geo.cy, r_out, s, e);
        cr.arc_negative(geo.cx, geo.cy, r_in, e, s);
        cr.close_path();

        let hue_t = (a.a0 + a.a1) * 0.5 / (2.0 * PI);
        let (r, g, b) = shade(palette_rgb(hue_t), a.depth, hover == Some(Hit::Node(a.idx)));
        cr.set_source_rgb(r, g, b);
        let _ = cr.fill_preserve();
        cr.set_source_rgba(bd.0, bd.1, bd.2, bd.3);
        cr.set_line_width(1.0);
        let _ = cr.stroke();

        if a.idx == selected {
            sel = Some(a);
        }
    }

    if let Some(a) = sel {
        let r_in = geo.r0 + a.depth as f64 * geo.rw;
        let (s, e) = (a.a0 - FRAC_PI_2, a.a1 - FRAC_PI_2);
        cr.new_path();
        cr.arc(geo.cx, geo.cy, r_in + geo.rw - 0.8, s, e);
        cr.arc_negative(geo.cx, geo.cy, r_in + 0.8, e, s);
        cr.close_path();
        cr.set_source_rgba(fg.0, fg.1, fg.2, 0.88);
        cr.set_line_width(2.0);
        let _ = cr.stroke();
    }
}

// ───────────────────────────── treemap ─────────────────────────────

pub struct TRect {
    pub idx: u32,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub depth: usize,
    pub hue: f64,
}

fn worst(row: &[(u32, f64)], sum: f64, side: f64) -> f64 {
    let mn = row.iter().map(|r| r.1).fold(f64::MAX, f64::min);
    let mx = row.iter().map(|r| r.1).fold(0.0, f64::max);
    let s2 = side * side;
    ((s2 * mx) / (sum * sum)).max((sum * sum) / (s2 * mn))
}

/// Squarified treemap: returns (id, x, y, w, h) per input item.
fn squarify(sizes: &[(u32, f64)], x: f64, y: f64, w: f64, h: f64) -> Vec<(u32, f64, f64, f64, f64)> {
    let total: f64 = sizes.iter().map(|s| s.1).sum();
    if total <= 0.0 || w <= 1.0 || h <= 1.0 {
        return Vec::new();
    }
    let scale = w * h / total;
    let items: Vec<(u32, f64)> = sizes.iter().map(|&(i, s)| (i, s * scale)).collect();
    let (mut x, mut y, mut w, mut h) = (x, y, w, h);
    let mut out = Vec::with_capacity(items.len());
    let mut start = 0;
    while start < items.len() {
        let side = w.min(h);
        let mut end = start + 1;
        let mut sum = items[start].1;
        let mut best = worst(&items[start..end], sum, side);
        while end < items.len() {
            let ns = sum + items[end].1;
            let nw = worst(&items[start..=end], ns, side);
            if nw <= best {
                sum = ns;
                best = nw;
                end += 1;
            } else {
                break;
            }
        }
        let thick = sum / side;
        if w >= h {
            let mut cy = y;
            for it in &items[start..end] {
                let ih = it.1 / thick;
                out.push((it.0, x, cy, thick, ih));
                cy += ih;
            }
            x += thick;
            w -= thick;
        } else {
            let mut cx = x;
            for it in &items[start..end] {
                let iw = it.1 / thick;
                out.push((it.0, cx, y, iw, thick));
                cx += iw;
            }
            y += thick;
            h -= thick;
        }
        start = end;
    }
    out
}

pub fn layout_treemap(t: &ScanTree, cache: &mut KidsCache, root: u32, w: f64, h: f64) -> Vec<TRect> {
    let mut out = Vec::new();
    tm_rec(t, cache, root, (6.0, 6.0, w - 12.0, h - 12.0), 0, None, &mut out);
    out
}

fn tm_rec(t: &ScanTree, cache: &mut KidsCache, idx: u32, area: (f64, f64, f64, f64), depth: usize, hue: Option<f64>, out: &mut Vec<TRect>) {
    let kids = cache.kids(t, idx);
    let items: Vec<(u32, f64)> = kids
        .iter()
        .take(400)
        .map(|&k| (k, t.node(k).size as f64))
        .filter(|s| s.1 > 0.0)
        .collect();
    for (rank, (k, rx, ry, rw, rh)) in squarify(&items, area.0, area.1, area.2, area.3).into_iter().enumerate() {
        let hue = hue.unwrap_or_else(|| (rank as f64 * 0.618_033_988_75).fract());
        out.push(TRect { idx: k, x: rx, y: ry, w: rw, h: rh, depth, hue });
        if t.node(k).is_dir && depth + 1 < TM_DEPTH && rw > 60.0 && rh > 44.0 {
            tm_rec(t, cache, k, (rx + 3.0, ry + TM_HEADER, rw - 6.0, rh - TM_HEADER - 3.0), depth + 1, Some(hue), out);
        }
    }
}

pub fn hit_treemap(rects: &[TRect], x: f64, y: f64) -> Option<Hit> {
    rects
        .iter()
        .rev()
        .find(|r| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h)
        .map(|r| Hit::Node(r.idx))
}

fn draw_label(cr: &Context, text: &str, x: f64, y: f64, max_w: f64) {
    let mut s = text.to_string();
    let mut cut = false;
    loop {
        let probe = if cut { format!("{s}…") } else { s.clone() };
        let fits = cr.text_extents(&probe).map(|e| e.width() <= max_w).unwrap_or(true);
        if fits {
            break;
        }
        if s.pop().is_none() {
            return;
        }
        cut = true;
    }
    if cut {
        s.push('…');
    }
    cr.move_to(x, y);
    let _ = cr.show_text(&s);
}

pub fn draw_treemap(cr: &Context, rects: &[TRect], t: &ScanTree, hover: Option<Hit>, selected: u32, fg: (f64, f64, f64), font_family: &str) {
    let bd = border_rgba(is_dark_theme(fg));
    cr.select_font_face(font_family, FontSlant::Normal, FontWeight::Normal);
    cr.set_font_size(11.0);
    for r in rects {
        let (cr_, cg, cb) = shade(palette_rgb(r.hue), r.depth, hover == Some(Hit::Node(r.idx)));
        cr.rectangle(r.x, r.y, r.w, r.h);
        cr.set_source_rgb(cr_, cg, cb);
        let _ = cr.fill_preserve();
        cr.set_source_rgba(bd.0, bd.1, bd.2, bd.3);
        cr.set_line_width(1.0);
        let _ = cr.stroke();
        if r.w > 48.0 && r.h > 18.0 {
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.80);
            draw_label(cr, t.name(r.idx), r.x + 5.0, r.y + 12.5, r.w - 10.0);
        }
    }
    if let Some(r) = rects.iter().find(|r| r.idx == selected) {
        cr.rectangle(r.x + 1.0, r.y + 1.0, r.w - 2.0, r.h - 2.0);
        cr.set_source_rgba(fg.0, fg.1, fg.2, 0.88);
        cr.set_line_width(2.0);
        let _ = cr.stroke();
    }
}
