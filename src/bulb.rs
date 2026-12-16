//! White–Nylander spherical-power map, sampled in a volume; marching tetrahedra.
use crate::math::*;
use rayon::prelude::*;
pub fn iterate(c: [f64; 3], power: u32, steps: usize) -> (bool, usize) {
    let mut z: [f64; 3] = [0.; 3];
    for i in 0..steps {
        let r = (z[0] * z[0] + z[1] * z[1] + z[2] * z[2]).sqrt();
        if r > 2. || !r.is_finite() {
            return (false, i);
        }
        z = step_with_radius(z, c, power, r);
    }
    ((z.iter().map(|x| x * x).sum::<f64>() <= 4.), steps)
}
pub fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}
pub fn unit(a: [f64; 3]) -> [f64; 3] {
    let len = dot(a, a).sqrt().max(1e-30);
    a.map(|x| x / len)
}
/// Marching tetrahedra over an n³ inside/outside grid: surface vertices (edge midpoints of
/// `position`) and outward-facing triangles. Shared by the Mandelbulb source and the Surface
/// node, so both give the same mesh.
pub fn surface(n: usize, inside: &[bool], position: impl Fn(usize) -> [f64; 3]) -> (Vec<[f64; 3]>, Vec<[usize; 3]>) {
    let mut points: Vec<[f64; 3]> = vec![];
    let mut faces = vec![];
    // Every tetrahedron edge has one of these seven positive voxel offsets.
    // Zero means absent; store vertex id + 1 and preserve first-use vertex order.
    let nn = n * n;
    let offsets = [1, n, n + 1, nn, nn + 1, nn + n, nn + n + 1];
    let mut edges = vec![0u32; n * nn * 7];
    let tets = [
        [0, 1, 3, 7],
        [0, 3, 2, 7],
        [0, 2, 6, 7],
        [0, 6, 4, 7],
        [0, 4, 5, 7],
        [0, 5, 1, 7],
    ];
    for z in 0..n - 1 {
        for y in 0..n - 1 {
            for x in 0..n - 1 {
                let base = z * n * n + y * n + x;
                let cube = [
                    base,
                    base + 1,
                    base + n,
                    base + n + 1,
                    base + n * n,
                    base + n * n + 1,
                    base + n * n + n,
                    base + n * n + n + 1,
                ];
                if cube.iter().all(|&id| inside[id]) || cube.iter().all(|&id| !inside[id]) {
                    continue;
                }
                for tet in tets {
                    let ids = tet.map(|j| cube[j]);
                    let (mut a, mut b) = ([0usize; 4], [0usize; 4]);
                    let (mut na, mut nb) = (0, 0);
                    for id in ids {
                        if inside[id] { a[na] = id; na += 1; }
                        else { b[nb] = id; nb += 1; }
                    }
                    if na == 0 || nb == 0 {
                        continue;
                    }
                    let mut vertex = |p: usize, q: usize| {
                        let lo = p.min(q);
                        let difference = p.max(q) - lo;
                        let slot = offsets.iter().position(|&d| d == difference).expect("tetrahedron edge offset");
                        let cell = &mut edges[lo * 7 + slot];
                        if *cell == 0 {
                            let p = position(p);
                            let q = position(q);
                            let id = points.len();
                            points.push([
                                (p[0] + q[0]) * 0.5,
                                (p[1] + q[1]) * 0.5,
                                (p[2] + q[2]) * 0.5,
                            ]);
                            *cell = u32::try_from(id + 1).expect("too many surface vertices");
                            id
                        } else { (*cell - 1) as usize }
                    };
                    let mut tris = [[0usize; 3]; 2];
                    let count;
                    if na == 1 {
                        tris[0] = [vertex(a[0], b[0]), vertex(a[0], b[1]), vertex(a[0], b[2])];
                        count = 1;
                    } else if na == 3 {
                        tris[0] = [vertex(a[0], b[0]), vertex(a[1], b[0]), vertex(a[2], b[0])];
                        count = 1;
                    } else {
                        let p = vertex(a[0], b[0]);
                        let q = vertex(a[0], b[1]);
                        let r = vertex(a[1], b[0]);
                        let s = vertex(a[1], b[1]);
                        tris = [[p, q, r], [q, s, r]];
                        count = 2;
                    }
                    let outward = sub(position(b[0]), position(a[0]));
                    for mut tri in tris.into_iter().take(count) {
                        let normal = cross(
                            sub(points[tri[1]], points[tri[0]]),
                            sub(points[tri[2]], points[tri[0]]),
                        );
                        if dot(normal, outward) < 0. {
                            tri.swap(1, 2);
                        }
                        faces.push(tri);
                    }
                }
            }
        }
    }
    (points, faces)
}
pub fn generate(cfg: &Settings) -> Result<Dataset, String> {
    // Bound interactive volume work regardless of the 2D resolution/iteration controls in old files.
    let n = cfg.resolution.clamp(24, 112);
    let steps = cfg.steps.min(64);
    let e = cfg.bulb_extent;
    let h = 2. * e / (n - 1) as f64;
    let position = |id: usize| {
        let x = id % n;
        let y = (id / n) % n;
        let z = id / (n * n);
        [
            cfg.bulb_center[0] - e + x as f64 * h,
            cfg.bulb_center[1] - e + y as f64 * h,
            cfg.bulb_center[2] - e + z as f64 * h,
        ]
    };
    let inside: Vec<_> = (0..n * n * n)
        .into_par_iter()
        .map(|id| iterate(position(id), cfg.bulb_power, steps).0)
        .collect();
    let (points, faces) = surface(n, &inside, position);
    let rows = points
        .into_par_iter()
        .map(|p| Sample {
            fields: [
                p[0],
                p[1],
                0.,
                0.,
                dot(p, p).sqrt(),
                p[1].atan2(p[0]),
                steps as f64,
                cfg.bulb_power as f64,
                h,
                p[2],
            ],
            status: "sampled surface",
        })
        .collect();
    Ok(Dataset {
        run_timing: None,
        rows,
        faces,
        warning: format!(
            "Mandelbulb power {} | {n}^3 volume | {steps} iterations | cell width {h:.4}; finite-resolution surface",
            cfg.bulb_power
        ),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    #[test]
    fn bulb_origin_and_exterior() {
        assert!(iterate([0.; 3], 8, 20).0);
        assert!(!iterate([3., 0., 0.], 8, 20).0);
        assert!(!iterate([0., 0., 3.], 8, 20).0);
    }
    #[test]
    fn bulb_mesh_is_closed_and_indexed() {
        let mut cfg = Settings::default();
        cfg.resolution = 24;
        cfg.steps = 12;
        let d = generate(&cfg).unwrap();
        assert!(d.faces.len() > 1000);
        let mut counts = HashMap::new();
        for f in &d.faces {
            assert!(f.iter().all(|&j| j < d.rows.len()));
            for [a, b] in [[f[0], f[1]], [f[1], f[2]], [f[2], f[0]]] {
                *counts.entry((a.min(b), a.max(b))).or_insert(0) += 1;
            }
        }
        assert!(counts.values().all(|&n| n == 2));
        assert!(d.rows.iter().flat_map(|r| r.fields).all(f64::is_finite));
    }
}

pub fn step(z: [f64; 3], c: [f64; 3], power: u32) -> [f64; 3] {
    let r = z.iter().map(|x| x * x).sum::<f64>().sqrt();
    step_with_radius(z, c, power, r)
}
fn step_with_radius(z: [f64; 3], c: [f64; 3], power: u32, r: f64) -> [f64; 3] {
    if r < 1e-30 {
        return c;
    }
    let theta = (z[2] / r).clamp(-1., 1.).acos() * power as f64;
    let phi = z[1].atan2(z[0]) * power as f64;
    let rp = r.powi(power as i32);
    let (st, ct) = theta.sin_cos();
    let (sp, cp) = phi.sin_cos();
    [rp * st * cp + c[0], rp * st * sp + c[1], rp * ct + c[2]]
}
#[cfg(test)]
mod orbit_selection_tests {
    use super::*;
    #[test]
    fn selected_xyz_and_power_drive_orbit() {
        let mut cfg = Settings::default();
        cfg.source = Source::MandelbulbOrbit;
        cfg.bulb_center = [0.2, -0.3, 0.4];
        cfg.steps = 14;
        let data = crate::math::generate(&cfg).unwrap();
        assert_eq!(
            [
                data.rows[1].fields[2],
                data.rows[1].fields[3],
                data.rows[1].fields[9]
            ],
            cfg.bulb_center
        );
        let expected = step(cfg.bulb_center, cfg.bulb_center, cfg.bulb_power);
        assert_eq!(
            [
                data.rows[2].fields[2],
                data.rows[2].fields[3],
                data.rows[2].fields[9]
            ],
            expected
        );
        let inside = iterate(cfg.bulb_center, cfg.bulb_power, cfg.steps).0;
        assert_eq!(data.rows.last().unwrap().status != "escaped", inside);
        cfg.bulb_power = 3;
        let other = crate::math::generate(&cfg).unwrap();
        assert_ne!(other.rows[2].fields[9], data.rows[2].fields[9]);
    }
}
