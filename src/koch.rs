//! Koch snowflake as a dense image at unlimited depth. The snowflake is an equilateral triangle
//! with a Koch "bump region" on each edge. In an edge's local frame (segment 0 → 1, outward =
//! Im > 0) the region lies inside the triangle T = (0, 0), (1, 0), (½, √3/6); its core is the
//! level-1 bump C = (⅓, 0), (⅔, 0), (½, √3/6), and the rest is covered by four children, the
//! images of T under fᵢ(z) = aᵢ + bᵢ·z (|bᵢ| = ⅓, rotations 0, +60°, −60°, 0). Points of T
//! in no child and not in C lie in the notches (outside the snowflake).
//!
//! Deep views follow the view centre down this hierarchy in arbitrary precision (rotations
//! included), then classify each sample from its nearest enclosing ancestor in f64.
use crate::big::Big;
use crate::detail::{Frame, Request};
use eframe::egui::{Color32, ColorImage};
use num_complex::Complex64 as C;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const R3: f64 = 1.732_050_807_568_877_2;
/// Snowflake triangle, clockwise so each edge's left (Im > 0 in its frame) is outward.
pub const VERTICES: [[f64; 2]; 3] = [[0., 0.], [0.5, R3 / 2.], [1., 0.]];

fn maps() -> [(C, C); 4] {
    let third = 1. / 3.;
    let up = C::new(0.5, R3 / 2.) * third;
    let down = C::new(0.5, -R3 / 2.) * third;
    [(C::new(0., 0.), C::new(third, 0.)), (C::new(third, 0.), up), (C::new(0.5, R3 / 6.), down), (C::new(2. * third, 0.), C::new(third, 0.))]
}
fn in_t(z: C) -> bool {
    z.im >= 0. && z.im <= R3 / 3. * z.re.min(1. - z.re)
}
/// As `in_t` with a little slack, for following the centre (points on edges must not drop out
/// through rounding).
fn in_t_loose(z: C) -> bool {
    let e = 1e-12;
    z.im >= -e && z.im <= R3 / 3. * z.re.min(1. - z.re) + e
}
fn in_core(z: C) -> bool {
    z.im >= 0. && z.im <= R3 * (z.re - 1. / 3.) && z.im <= R3 * (2. / 3. - z.re)
}
/// Classify a point of an edge frame from `base` levels down: (inside, level). Inside points
/// in a bump core report that bump's level; undecided points (depth exhausted) count inside.
fn classify_local(mut z: C, base: usize, depth: usize) -> (bool, usize) {
    let m = maps();
    for j in 0..depth {
        if !in_t(z) {
            return (false, base + j);
        }
        if in_core(z) {
            return (true, base + j + 1);
        }
        match m.iter().map(|(a, b)| (z - a) / b).find(|w| in_t(*w)) {
            Some(w) => z = w,
            None => return (false, base + j),
        }
    }
    (true, base + depth)
}
fn edge_frame(e: usize) -> (C, C) {
    let a = VERTICES[e];
    let b = VERTICES[(e + 1) % 3];
    (C::new(a[0], a[1]), C::new(b[0] - a[0], b[1] - a[1]))
}
fn in_triangle(p: C) -> bool {
    // Inside = to the right of every clockwise edge (Im ≤ 0 in each edge frame).
    (0..3).all(|e| {
        let (a, d) = edge_frame(e);
        ((p - a) / d).im <= 0.
    })
}
/// Whole-snowflake classification of a plane point (f64): (inside, level), level 0 = triangle.
pub fn classify(p: [f64; 2], depth: usize) -> (bool, usize) {
    let p = C::new(p[0], p[1]);
    if in_triangle(p) {
        return (true, 0);
    }
    for e in 0..3 {
        let (a, d) = edge_frame(e);
        let z = (p - a) / d;
        if in_t(z) {
            return classify_local(z, 0, depth);
        }
    }
    (false, 0)
}

/// Big complex helpers.
#[derive(Clone)]
struct Bc(Big, Big);
impl Bc {
    fn sub(&self, o: &Bc, n: usize) -> Bc {
        Bc(self.0.sub(&o.0, n), self.1.sub(&o.1, n))
    }
    fn mul(&self, o: &Bc, n: usize) -> Bc {
        Bc(self.0.mul(&o.0, n).sub(&self.1.mul(&o.1, n), n), self.0.mul(&o.1, n).add(&self.1.mul(&o.0, n), n))
    }
    fn to_c(&self) -> C {
        C::new(self.0.to_f64(), self.1.to_f64())
    }
}

/// Centre path: for each level, the centre in that cell's frame (f64) and the cell's
/// rotation (unit complex, cumulative). Starts in the frame of the edge whose bump region
/// contains the centre; empty if the centre is not in any bump region.
fn centre_path(center: &[String; 2], levels: usize) -> Result<(usize, Vec<(C, C)>), String> {
    let n = ((levels as f64 * 3f64.log2() + 128.) / 64.).ceil() as usize;
    let n = n.clamp(3, 20_000);
    let p = Bc(Big::parse(&center[0], n)?, Big::parse(&center[1], n)?);
    let r3 = crate::bigfn::sqrt(&Big::from_i64(3, n), n);
    let half = Big::from_f64(0.5, n);
    let zero = Big::zero();
    let third = Big::from_i64(1, n).div(&Big::from_i64(3, n), n);
    // Inverse maps g(z) = (z − a)·(1/b): 1/b = 3·conj(rotation).
    let three = Big::from_i64(3, n);
    let inv = [
        (Bc(zero.clone(), zero.clone()), Bc(three.clone(), zero.clone())),
        (Bc(third.clone(), zero.clone()), Bc(three.mul(&half, n), three.mul(&r3, n).mul(&half, n).neg())),
        (Bc(half.clone(), r3.mul(&third, n).mul(&half, n)), Bc(three.mul(&half, n), three.mul(&r3, n).mul(&half, n))),
        (Bc(third.add(&third, n), zero.clone()), Bc(three.clone(), zero.clone())),
    ];
    let rot = [C::new(1., 0.), C::new(0.5, R3 / 2.), C::new(0.5, -R3 / 2.), C::new(1., 0.)];
    // Edge frames in Big: z = (p − a) / d with d = b − a (|d| = 1, so 1/d = conj d).
    let pc = p.to_c();
    let Some(e) = (0..3).find(|&e| {
        let (a, d) = edge_frame(e);
        in_t_loose((pc - a) / d)
    }) else {
        return Ok((0, vec![]));
    };
    let (a, d) = edge_frame(e);
    let ab = Bc(Big::from_f64(a.re, n), Big::from_f64(a.im, n));
    // Vertices involve √3/2: rebuild a and d exactly.
    let exact = |v: [f64; 2]| -> Bc { Bc(Big::from_f64(v[0], n), if v[1] == 0. { Big::zero() } else { r3.mul(&half, n) }) };
    let va = exact(VERTICES[e]);
    let vb = exact(VERTICES[(e + 1) % 3]);
    let _ = ab;
    let dd = vb.sub(&va, n);
    let dconj = Bc(dd.0.clone(), dd.1.neg());
    let mut z = p.sub(&va, n).mul(&dconj, n);
    let mut out = vec![(z.to_c(), d)];
    let mut cum = d;
    for _ in 0..levels {
        let zc = z.to_c();
        if !in_t_loose(zc) || in_core(zc) {
            break;
        }
        let Some(i) = (0..4).find(|&i| in_t_loose((zc - maps()[i].0) / maps()[i].1)) else { break };
        z = z.sub(&inv[i].0, n).mul(&inv[i].1, n);
        cum *= rot[i];
        out.push((z.to_c(), cum));
    }
    Ok((e, out))
}

pub fn render(request: Request, cancel: &AtomicBool, progress: &AtomicUsize) -> Result<Frame, String> {
    let started = std::time::Instant::now();
    let [w, h] = request.size;
    let samples = request.samples;
    let cfg = &request.config;
    let log10_span = cfg.log10_span();
    let levels = ((-log10_span * std::f64::consts::LN_10 - 8f64.ln()) / 3f64.ln()).floor().max(0.) as usize;
    let (_, path) = centre_path(&cfg.center, levels.min(200_000))?;
    let k = path.len().saturating_sub(1);
    // View width in level-k cell units (edge length 1 at level 0).
    let cell_span = 10f64.powf(log10_span + k as f64 * 3f64.log10());
    let pixel_levels = ((w as f64 * samples as f64 / cell_span).ln() / 3f64.ln()).ceil().max(0.) as usize + 3;
    let stage_limit = cfg.iterations;
    let centre_f = [cfg.center[0].parse::<f64>().unwrap_or(0.), cfg.center[1].parse::<f64>().unwrap_or(0.)];
    let bg = Color32::from_rgb(7, 8, 19);
    let colour = |inside: bool, level: usize| -> Color32 {
        if !inside {
            return bg;
        }
        if level == 0 {
            return crate::detail::shade(12, 16., true, cfg);
        }
        let t = crate::detail::shade(level * 3 + 18, 16., true, cfg);
        Color32::from_rgb((t.r() as u32 * 8 / 10) as u8, (t.g() as u32 * 8 / 10) as u8, (t.b() as u32 * 8 / 10) as u8)
    };
    // Rows in parallel; each thread takes the next unfinished row.
    let next = AtomicUsize::new(0);
    let rows: std::sync::Mutex<Vec<(usize, Vec<Color32>)>> = std::sync::Mutex::new(Vec::with_capacity(h));
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(h.max(1));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let y = next.fetch_add(1, Ordering::Relaxed);
                if y >= h || cancel.load(Ordering::Relaxed) {
                    break;
                }
                let mut row = Vec::with_capacity(w);
                for x in 0..w {
                    let mut rgb = [0u32; 3];
                    for sy in 0..samples {
                        for sx in 0..samples {
                            let o = request.offset(x as f64 + (sx as f64 + 0.5) / samples as f64, y as f64 + (sy as f64 + 0.5) / samples as f64);
                            let (inside, level) = if path.is_empty() {
                                classify([centre_f[0] + o[0] * cfg.span, centre_f[1] + o[1] * cfg.span], stage_limit.min(pixel_levels + 2))
                            } else {
                                // Offset in level-k cell coordinates: Δplane / (rotation · 3^-k).
                                let dk = C::new(o[0], o[1]) * cell_span / path[k].1;
                                let mut m = 0;
                                let mut z = path[k].0 + dk;
                                while !in_t(z) && m < k {
                                    m += 1;
                                    // Ancestor frame: undo one map (scale ⅓, rotation of that step).
                                            z = path[k - m].0 + dk * (path[k].1 / path[k - m].1) * 3f64.powi(-(m as i32));
                                }
                                if in_t(z) {
                                    classify_local(z, k - m, stage_limit.saturating_sub(k - m).min(pixel_levels + m))
                                } else {
                                    // Outside the edge region at the top: classify globally (shallow views only).
                                    let (a, d) = edge_frame((0..3).find(|&e| { let (a, d) = edge_frame(e); in_t((C::new(centre_f[0], centre_f[1]) - a) / d) }).unwrap_or(0));
                                    let p = a + d * z;
                                    classify([p.re, p.im], stage_limit.min(pixel_levels + 2))
                                }
                            };
                            let c = colour(inside, level);
                            rgb[0] += c.r() as u32;
                            rgb[1] += c.g() as u32;
                            rgb[2] += c.b() as u32;
                        }
                    }
                    let count = (samples * samples) as u32;
                    row.push(Color32::from_rgb((rgb[0] / count) as u8, (rgb[1] / count) as u8, (rgb[2] / count) as u8));
                }
                rows.lock().unwrap().push((y, row));
                progress.fetch_add(1, Ordering::Relaxed);
            });
        }
    });
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled".into());
    }
    let mut pixels = vec![Color32::BLACK; w * h];
    for (y, row) in rows.into_inner().unwrap() {
        pixels[y * w..(y + 1) * w].copy_from_slice(&row);
    }
    Ok(Frame { ifs_backend: None, request, image: ColorImage::new([w, h], pixels), unresolved: 0, escaped_iterations: None, field: None, key: None, skipped: 0, elapsed: started.elapsed().as_secs_f64() })
}
/// Points on the snowflake boundary (chaos game on the 4 maps per edge), for point views.
pub fn points(count: usize, depth: usize) -> Vec<[f64; 2]> {
    let mut seed = 11u64;
    let mut random = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 33) as usize
    };
    let m = maps();
    (0..count)
        .map(|_| {
            let mut z = C::new((random() % 1000) as f64 / 1000., 0.);
            for _ in 0..depth {
                let (a, b) = m[random() % 4];
                z = a + b * z;
            }
            let (a, d) = edge_frame(random() % 3);
            let p = a + d * z;
            [p.re, p.im]
        })
        .collect()
}
/// Home view: the whole snowflake.
pub fn home(c: &mut crate::detail::Config) {
    c.center = ["0.5".into(), "0.2886751345948129".into()];
    c.span = 1.7;
    c.span_decades = 0;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snowflake_geometry() {
        // Triangle centre inside; a level-1 bump tip inside; a notch and far points outside.
        assert_eq!(classify([0.5, 0.3], 20), (true, 0));
        let (a, d) = edge_frame(2); // bottom edge (1,0) → (0,0): outward is downward
        let tip = a + d * C::new(0.5, R3 / 6. - 1e-6);
        assert!(classify([tip.re, tip.im], 20).0);
        assert!(!classify([0.5, -0.4], 20).0);
        assert!(!classify([3., 3.], 20).0);
        // Area: the snowflake is 8/5 of the triangle (√3/4).
        let n = 600;
        let mut inside = 0;
        for i in 0..n {
            for j in 0..n {
                let p = [-0.2 + 1.4 * (i as f64 + 0.5) / n as f64, -0.3 + 1.4 * (j as f64 + 0.5) / n as f64];
                inside += classify(p, 12).0 as usize;
            }
        }
        let area = inside as f64 * (1.4 / n as f64).powi(2);
        assert!((area / (R3 / 4. * 1.6) - 1.).abs() < 0.01, "area {area}");
    }
    #[test]
    fn deep_view_matches_self_similar_shallow_view() {
        // Fixed point of f1 on edge 0 (scale ⅓, rotation 60°): views 3^12 apart (720°) match.
        let target = target_point(60);
        let mut cfg = crate::detail::Config { enabled: true, iterations: 400, ..Default::default() };
        cfg.center = target;
        let render_at = |l: f64| {
            let mut c = cfg.clone();
            c.set_log10_span(l);
            let r = crate::detail::request(&c, [64, 48], crate::Source::KochSnowflake, [0.; 2], 1);
            render(r, &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap().image
        };
        let bg = Color32::from_rgb(7, 8, 19);
        let mask = |img: &ColorImage| img.pixels.iter().map(|p| *p == bg).collect::<Vec<_>>();
        let a = render_at(-1.5);
        let b = render_at(-1.5 - 24. * 3f64.log10());
        if let Some(d) = std::env::var_os("RM_DUMP") {
            let d = std::path::PathBuf::from(d);
            crate::bookmarks::save_png(&a, &d.join("koch-a.png")).unwrap();
            crate::bookmarks::save_png(&b, &d.join("koch-b.png")).unwrap();
        }
        let same = mask(&a).iter().zip(mask(&b).iter()).filter(|(x, y)| x == y).count();
        assert!(same as f64 > 0.95 * 3072., "{same}/3072");
        assert!(mask(&b).iter().any(|x| *x) && mask(&b).iter().any(|x| !*x), "deep view flat");
    }
}
/// The boundary point fixed by f1 on the first edge (scale ⅓, rotation +60°): zooming toward
/// it spins the snowflake 60° per 3× zoom. Exact decimals with `digits` places.
pub fn target_point(digits: usize) -> [String; 2] {
    let n = ((digits as f64 * 3.33 + 128.) / 64.).ceil() as usize;
    let r3 = crate::bigfn::sqrt(&Big::from_i64(3, n), n);
    let one = Big::from_i64(1, n);
    let half = Big::from_f64(0.5, n);
    let third = one.div(&Big::from_i64(3, n), n);
    // z = a1 / (1 − b1), a1 = ⅓, b1 = ⅓·e^{iπ/3}: 1 − b1 = (5/6, −√3/6), so
    // z = ⅓·(5/6 + i√3/6) / |1 − b1|², |1 − b1|² = 25/36 + 3/36 = 7/9.
    let k = third.mul(&Big::from_i64(9, n), n).div(&Big::from_i64(7, n), n); // ⅓ · 9/7
    let six = Big::from_i64(6, n);
    let z = Bc(Big::from_i64(5, n).div(&six, n).mul(&k, n), r3.div(&six, n).mul(&k, n));
    // Edge 0: a = (0,0), d = (½, √3/2): plane = d·z.
    let d = Bc(half.clone(), r3.mul(&half, n));
    let p = d.mul(&z, n);
    [p.0.decimal(digits), p.1.decimal(digits)]
}
