//! Frozen serial implementations from before the native optimization pass.
//! Deliberately independent reference arithmetic, storage and traversal for regression tests.
#![allow(dead_code)]
use crate::math::{Dataset, Settings, Source};

fn same_data(actual: &Dataset, expected: &Dataset) {
    assert_eq!(actual.rows.len(), expected.rows.len());
    assert_eq!(actual.faces, expected.faces);
    assert_eq!(actual.warning, expected.warning);
    for (i, (a, b)) in actual.rows.iter().zip(&expected.rows).enumerate() {
        assert_eq!(a.fields.map(f64::to_bits), b.fields.map(f64::to_bits), "row {i}");
        assert_eq!(a.status, b.status, "row {i}");
    }
}

#[test]
fn dense_surface_matches_original_hash_table_for_every_cube_case_and_shared_edges() {
    for n in [2, 3, 4, 7] {
        for pattern in 0..if n == 2 {256} else {12} {
            let flags: Vec<_> = (0..n*n*n).map(|i| {
                if n == 2 {pattern & (1 << i) != 0}
                else {match pattern {
                    0 => false, 1 => true, 2 => i % 2 == 0,
                    _ => (i as u64).wrapping_mul(6364136223846793005).wrapping_add(pattern as u64 * 1442695040888963407).rotate_left(17) & 1 != 0,
                }}
            }).collect();
            let position = |i: usize| [(i%n) as f64 * 0.3 - 0.7, ((i/n)%n) as f64 * 0.7 - 0.2, (i/(n*n)) as f64 * 0.2 + 0.1];
            let expected = bulb::surface(n, &flags, position);
            let actual = crate::bulb::surface(n, &flags, position);
            assert_eq!(actual.1, expected.1, "n={n}, pattern={pattern}");
            assert_eq!(actual.0.len(), expected.0.len());
            for (a, b) in actual.0.iter().zip(&expected.0) {assert_eq!(a.map(f64::to_bits), b.map(f64::to_bits));}
        }
    }
}

#[test]
fn native_bulb_matches_frozen_serial_at_multiple_resolutions_powers_and_threads() {
    for (n, power, steps, center, extent) in [
        (24, 8, 0, [0.; 3], 1.35),
        (24, 3, 12, [0.1, -0.2, 0.05], 0.9),
        (32, 16, 16, [0.; 3], 1.35),
        (40, 8, 32, [0., 0., 0.3], 0.5),
        (64, 8, 14, [0.; 3], 1.35),
    ] {
        let cfg = Settings {source:Source::Mandelbulb, resolution:n, steps, bulb_power:power, bulb_center:center, bulb_extent:extent, ..Default::default()};
        let expected = bulb::generate(&cfg).unwrap();
        assert!(steps == 0 || !expected.rows.is_empty());
        for threads in [1, 2, 4] {
            rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap().install(|| {
                same_data(&crate::bulb::generate(&cfg).unwrap(), &expected);
            });
        }
    }
    for power in [2, 3, 5, 8, 16] {for steps in [0, 1, 8, 64] {
        for c in [[0.;3], [-0., 0., -0.], [1e-32, -1e-32, 1e-32], [0.2, -0.3, 0.4], [3.,0.,0.], [-0.8,0.1,0.2]] {
            assert_eq!(crate::bulb::iterate(c,power,steps), bulb::iterate(c,power,steps));
        }
    }}
}

#[test]
fn native_bifurcation_matches_frozen_serial_including_real_slice_and_sheet_indices() {
    for (n, burn, keep, bounds) in [
        (24, 200, 16, [-2.,0.5,-1.25,1.25]),
        (30, 300, 32, [-1.6,-0.6,-0.3,0.3]),
        (20, 150, 8, [-0.9,0.4,0.2,1.1]),
        (40, 120, 64, [-2.,0.5,-1.25,1.25]),
        (24, 80, 128, [-1.5,0.4,-0.3,0.3]),
        (128, 400, 32, [-2.,0.5,-1.25,1.25]),
        (24, 20, 4, [2.,3.,2.,3.]),
    ] {
        let cfg = Settings {source:Source::MandelbrotBifurcation, resolution:n, steps:burn, bifurcation_samples:keep, bounds, ..Default::default()};
        let expected = bifurcation::generate(&cfg);
        for threads in [1, 2, 4] {
            rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap().install(|| {
                same_data(&crate::bifurcation::generate(&cfg), &expected);
            });
        }
    }
    for c in [num_complex::Complex64::new(0.,0.), num_complex::Complex64::new(-1.,0.), num_complex::Complex64::new(-1.31,0.), num_complex::Complex64::new(-0.75,0.1), num_complex::Complex64::new(1.,0.)] {
        for keep in [0, 4, 32, 128] {for burn in [0, 20, 400] {
            let expected = bifurcation::orbit(c,burn,keep);
            let actual = crate::bifurcation::orbit(c,burn,keep);
            assert_eq!(actual.is_some(),expected.is_some());
            if let (Some((a,p,l)),Some((b,q,m))) = (actual,expected) {
                assert_eq!(p,q); assert_eq!(l.to_bits(),m.to_bits());
                assert_eq!(a.len(),b.len());
                for (a,b) in a.iter().zip(b) {assert_eq!([a.re.to_bits(),a.im.to_bits()],[b.re.to_bits(),b.im.to_bits()]);}
            }
        }}
    }
}
mod bulb {
use crate::math::*;
use std::collections::HashMap;
pub fn iterate(c: [f64; 3], power: u32, steps: usize) -> (bool, usize) {
    let mut z: [f64; 3] = [0.; 3];
    for i in 0..steps {
        let r = (z[0] * z[0] + z[1] * z[1] + z[2] * z[2]).sqrt();
        if r > 2. || !r.is_finite() {
            return (false, i);
        }
        z = step(z, c, power);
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
    let mut edges: HashMap<(usize, usize), usize> = HashMap::new();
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
                    let a: Vec<_> = ids.iter().copied().filter(|&j| inside[j]).collect();
                    let b: Vec<_> = ids.iter().copied().filter(|&j| !inside[j]).collect();
                    if a.is_empty() || b.is_empty() {
                        continue;
                    }
                    let mut vertex = |p: usize, q: usize| {
                        let key = (p.min(q), p.max(q));
                        *edges.entry(key).or_insert_with(|| {
                            let p = position(p);
                            let q = position(q);
                            let id = points.len();
                            points.push([
                                (p[0] + q[0]) * 0.5,
                                (p[1] + q[1]) * 0.5,
                                (p[2] + q[2]) * 0.5,
                            ]);
                            id
                        })
                    };
                    let mut tris = vec![];
                    if a.len() == 1 {
                        tris.push([vertex(a[0], b[0]), vertex(a[0], b[1]), vertex(a[0], b[2])]);
                    } else if a.len() == 3 {
                        tris.push([vertex(a[0], b[0]), vertex(a[1], b[0]), vertex(a[2], b[0])]);
                    } else {
                        let p = vertex(a[0], b[0]);
                        let q = vertex(a[0], b[1]);
                        let r = vertex(a[1], b[0]);
                        let s = vertex(a[1], b[1]);
                        tris.extend([[p, q, r], [q, s, r]]);
                    }
                    let outward = sub(position(b[0]), position(a[0]));
                    for mut tri in tris {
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
        .map(|id| iterate(position(id), cfg.bulb_power, steps).0)
        .collect();
    let (points, faces) = surface(n, &inside, position);
    let rows = points
        .into_iter()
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

pub fn step(z: [f64; 3], c: [f64; 3], power: u32) -> [f64; 3] {
    let r = z.iter().map(|x| x * x).sum::<f64>().sqrt();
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

}
mod bifurcation {
use crate::math::{Dataset,Sample,Settings};
use num_complex::Complex64 as C;
pub fn orbit(c:C,burn:usize,keep:usize)->Option<(Vec<C>,usize,f64)> {
    let mut z=C::new(0.,0.);
    for _ in 0..burn { z=z*z+c; if z.norm_sqr()>4. || !z.re.is_finite() {return None;} }
    let mut tail=Vec::with_capacity(keep*2);
    let mut lyapunov=0.;
    for _ in 0..keep*2 {
        z=z*z+c; if z.norm_sqr()>4. || !z.re.is_finite(){return None;}
        lyapunov+=(2.*z.norm()).max(1e-30).ln(); tail.push(z);
    }
    let period=(1..=keep).find(|p| (tail.len()-keep..tail.len()).all(|j| (tail[j]-tail[j-p]).norm()<1e-6*(1.+tail[j].norm()))).unwrap_or(0);
    Some((tail.split_off(keep),period,lyapunov/(keep*2) as f64))
}
pub fn generate(cfg:&Settings)->Dataset {
    let n=cfg.resolution.min(220);
    let keep=cfg.bifurcation_samples;
    let mut data=Dataset::default();
    let mut sheets=vec![Vec::<usize>::new();n*n];
    for y in 0..n { for x in 0..n {
        let c=C::new(cfg.bounds[0]+(cfg.bounds[1]-cfg.bounds[0])*x as f64/(n-1) as f64,cfg.bounds[2]+(cfg.bounds[3]-cfg.bounds[2])*y as f64/(n-1) as f64);
        if let Some((mut tail,period,lyap))=orbit(c,cfg.steps,keep) {
            let count=if period>0 {period.min(tail.len())} else {tail.len()};
            tail.truncate(count);
            if period>0 { tail.sort_by(|a,b| a.arg().total_cmp(&b.arg())); }
            for (j,z) in tail.iter().take(count).enumerate() {
                if period>0 && period<=8 { sheets[y*n+x].push(data.rows.len()); }
                data.rows.push(Sample {fields:[c.re,c.im,z.re,z.im,z.norm(),z.arg(),period as f64,j as f64/count as f64,lyap,z.re],status:if period>0 {"periodic attractor"} else if lyap>0. {"chaotic orbit sample"} else {"period unresolved"}});
            }
        }
    } }
    // Join only corresponding low-period branches, never across a period boundary or jump.
    for y in 0..n-1 { for x in 0..n-1 {
        let corners=[&sheets[y*n+x],&sheets[y*n+x+1],&sheets[(y+1)*n+x],&sheets[(y+1)*n+x+1]];
        let count=corners[0].len();
        if count==0 || corners.iter().any(|c|c.len()!=count) {continue;}
        for branch in 0..count {
            let ids=corners.map(|c|c[branch]);
            let z=ids.map(|j|C::new(data.rows[j].fields[2],data.rows[j].fields[3]));
            if [(0,1),(0,2),(1,3),(2,3)].iter().all(|&(a,b)|(z[a]-z[b]).norm()<0.3) {
                data.faces.extend([[ids[0],ids[1],ids[2]],[ids[1],ids[3],ids[2]]]);
            }
        }
    } }
    // Include the real slice exactly: an even grid otherwise misses Im c = 0.
    for x in 0..n*5 {
        let c=C::new(cfg.bounds[0]+(cfg.bounds[1]-cfg.bounds[0])*x as f64/(n*5-1) as f64,0.);
        if cfg.bounds[2]<=0. && cfg.bounds[3]>=0. {
            if let Some((tail,period,lyap))=orbit(c,cfg.steps*2,keep) {
                for z in tail.iter().take(if period>0 {period} else {keep}) {
                    data.rows.push(Sample {fields:[c.re,0.,z.re,z.im,z.norm(),z.arg(),period as f64,0.,lyap,z.re],status:"real bifurcation slice"});
                }
            }
        }
    }
    data.warning="Quadratic attractor lift: X=Re(c), Y=Im(c), Z=Re(z). Colours indicate detected period; the real slice shows period doubling. Finite burn-in and sampled periods are numerical evidence, not certification.".into();
    data
}

}
