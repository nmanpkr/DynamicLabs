//! Projection and sampled topology, independent of the mathematical equations.
use crate::{View, color, math::*};
use eframe::egui::{self, Color32, Pos2};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SpatialProjection {
    pub dimensions: usize,
    pub extra_fields: [usize; 6],
    pub rotation_plane: [usize; 2],
    pub nd_angle: f64,
    pub projection: crate::nd::Projection,
}
impl SpatialProjection {
    pub fn from_visual(v: &Visual) -> Self {
        Self {
            dimensions: v.dimensions,
            extra_fields: v.extra_fields,
            rotation_plane: v.rotation_plane,
            nd_angle: v.nd_angle,
            projection: v.projection.clone(),
        }
    }
    fn apply(&self, v: &mut Visual) {
        v.dimensions = self.dimensions;
        v.extra_fields = self.extra_fields;
        v.rotation_plane = self.rotation_plane;
        v.nd_angle = self.nd_angle;
        v.projection = self.projection.clone();
        v.spatial_morph = None;
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SpatialMorph {
    pub from: SpatialProjection,
    pub to: SpatialProjection,
    pub weight: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Visual {
    /// Raster appearance; regular independent pixel programs resample the visible plane.
    pub pixel_dense: bool,
    pub sphere: crate::sphere::Camera,
    #[serde(skip)]
    pub spatial_morph: Option<SpatialMorph>,
    pub perspective: bool,
    /// Depth cueing strength for 3-D views (0 = off).
    pub fog: f32,
    /// Supersampling per axis for final 3-D renders (1 = off; the viewport stays a preview).
    pub final_supersample: usize,
    pub eye_distance: f64,
    pub fly_target: [f64; 3],
    pub projection: crate::nd::Projection,
    pub lighting: bool,
    pub ambient: f32,
    pub specular: f32,
    pub light_azimuth: f64,
    pub light_elevation: f64,
    pub field_colors: bool,
    pub surface_color: [u8; 3],
    pub background: [u8; 3],
    pub points: bool,
    pub lines: bool,
    pub fill: bool,
    pub wireframe: bool,
    pub axes: bool,
    pub point_size: f32,
    pub line_width: f32,
    pub opacity: f32,
    pub mesh_stride: usize,
    pub break_seams: bool,
    pub dimensions: usize,
    pub extra_fields: [usize; 6],
    pub rotation_plane: [usize; 2],
    pub nd_angle: f64,
}
impl Default for Visual {
    fn default() -> Self {
        Self {
            pixel_dense: false,
            sphere: Default::default(),
            spatial_morph: None,
            perspective: false,
            fog: 0.,
            final_supersample: 2,
            eye_distance: 4.,
            fly_target: [0.; 3],
            projection: crate::nd::Projection::default(),
            lighting: true,
            ambient: 0.22,
            specular: 0.3,
            light_azimuth: -0.6,
            light_elevation: 0.7,
            field_colors: true,
            surface_color: [90, 180, 230],
            background: [10, 16, 29],
            points: true,
            lines: false,
            fill: false,
            wireframe: false,
            axes: true,
            point_size: 1.4,
            line_width: 1.,
            opacity: 1.,
            mesh_stride: 2,
            break_seams: true,
            dimensions: 2,
            extra_fields: [3, 4, 5, 6, 7, 8],
            rotation_plane: [0, 3],
            nd_angle: 0.,
        }
    }
}
impl Visual {
    pub fn set_dimensions(&mut self, n: usize, t: &Transform) {
        let previous = self.dimensions;
        self.dimensions = n.clamp(1, 9);
        if n == 1 {
            self.points = true;
        }
        if n > 3 && previous <= 3 && !self.projection.initialized {
            self.projection.initialized = true;
            self.projection.standardize = true;
            let candidates: Vec<_> = (0..FIELDS.len()).filter(|i| !t.axes.contains(i)).collect();
            for k in 0..6 {
                self.extra_fields[k] = candidates[k % candidates.len()];
            }
            if self.projection.mode == crate::nd::Mode::Orthographic && self.nd_angle == 0. {
                self.projection.mode = crate::nd::Mode::Oblique;
            }
        }
    }
    pub fn validate(&self) -> bool {
        self.sphere.valid() && (1e-9..=1e6).contains(&self.eye_distance)
            && (0. ..=1.).contains(&self.fog)
            && (1..=4).contains(&self.final_supersample)
            && self.fly_target.iter().all(|x| x.is_finite())
            && self.projection.valid()
            && (0.05..=1.).contains(&self.ambient)
            && (0. ..=1.).contains(&self.specular)
            && self.light_azimuth.is_finite()
            && self.light_elevation.is_finite()
            && (1..=9).contains(&self.dimensions)
            && self.extra_fields.iter().all(|&x| x < FIELDS.len())
            && self.rotation_plane.iter().all(|&x| x < 9)
            && self.nd_angle.is_finite()
            && (1..=16).contains(&self.mesh_stride)
            && (0.2..=12.).contains(&self.point_size)
            && (0.2..=8.).contains(&self.line_width)
            && (0.05..=1.).contains(&self.opacity)
    }
    pub fn project(&self, d: &Dataset, t: &Transform) -> Vec<[f64; 3]> {
        if let Some(m) = &self.spatial_morph {
            let mut a = self.clone();
            let mut b = self.clone();
            m.from.apply(&mut a);
            m.to.apply(&mut b);
            return a
                .project(d, t)
                .into_iter()
                .zip(b.project(d, t))
                .map(|(a, b)| std::array::from_fn(|k| a[k] * (1. - m.weight) + b[k] * m.weight))
                .collect();
        }
        let base = t.project(d);
        let n = self.dimensions;
        let mut high: Vec<[f64; 6]> = d
            .rows
            .iter()
            .map(|s| {
                self.extra_fields.map(|i| {
                    let x = s.fields[i];
                    if t.log {
                        x.signum() * x.abs().ln_1p()
                    } else {
                        x
                    }
                })
            })
            .collect();
        if (t.normalize || self.projection.standardize) && n > 3 {
            for k in 0..n - 3 {
                let mut sum = 0.;
                let mut count: f64 = 0.;
                for p in &high {
                    if p[k].is_finite() {
                        sum += p[k];
                        count += 1.;
                    }
                }
                let mean = sum / count.max(1.);
                let std = (high
                    .iter()
                    .filter(|p| p[k].is_finite())
                    .map(|p| (p[k] - mean).powi(2))
                    .sum::<f64>()
                    / count.max(1.))
                .sqrt();
                for p in &mut high {
                    if p[k].is_finite() {
                        p[k] = if std <= 1e-12 {
                            0.
                        } else {
                            (p[k] - mean) / std
                        };
                    }
                }
            }
        }
        base.iter()
            .zip(&high)
            .map(|(p, h)| {
                let mut q = [0.; 9];
                q[..3].copy_from_slice(p);
                q[3..].copy_from_slice(h);
                let [a, b] = self.rotation_plane;
                if n > 3 && a < n && b < n && a != b {
                    let (s, c) = self.nd_angle.sin_cos();
                    let (x, y) = (q[a], q[b]);
                    q[a] = c * x - s * y;
                    q[b] = s * x + c * y;
                }
                self.projection.reduce(q, n)
            })
            .collect()
    }
    pub fn equation(&self, t: &Transform) -> String {
        format!(
            "{}; embed = [displayed.xyz, {:?}] (extra fields use signed-log/normalization when enabled); rotate plane {:?} by {} radians in {}D; {}; standardize hidden={}; orthographic display camera",
            t.equation(),
            self.extra_fields.map(|i| FIELDS[i]),
            self.rotation_plane,
            self.nd_angle,
            self.dimensions,
            self.projection.equation(self.dimensions),
            self.projection.standardize,
        )
    }
}

pub fn camera(p: [f64; 3], v: &View) -> [f64; 3] {
    if !v.three_d || v.visual.dimensions < 3 {
        return [p[0], p[1], 0.];
    }
    let (s, c) = v.yaw.sin_cos();
    let x = c * p[0] + s * p[2];
    let z = -s * p[0] + c * p[2];
    let (s, c) = v.pitch.sin_cos();
    [x, c * p[1] - s * z, s * p[1] + c * z]
}
pub fn depth(p: [f64; 3], v: &View) -> f64 {
    if v.visual.perspective && v.three_d {
        let q = camera(crate::bulb::sub(p, v.visual.fly_target), v);
        1. / (v.visual.eye_distance - q[2])
    } else {
        camera(p, v)[2]
    }
}
pub fn screen(p: [f64; 3], v: &View, r: egui::Rect) -> Option<Pos2> {
    if !p.iter().all(|x| x.is_finite()) {
        return None;
    }
    let p = camera(
        if v.visual.perspective {
            crate::bulb::sub(p, v.visual.fly_target)
        } else {
            p
        },
        v,
    );
    let perspective = if v.visual.perspective && v.three_d {
        let distance = v.visual.eye_distance - p[2];
        if distance <= (v.visual.eye_distance * 0.005).max(1e-12) {
            return None;
        }
        3. / distance
    } else {
        1.
    };
    let scale = r.width().min(r.height()) as f64 * 0.26 * v.zoom;
    let x = r.center().x as f64 + (p[0] * perspective + v.pan[0]) * scale;
    let y = r.center().y as f64 - (p[1] * perspective + v.pan[1]) * scale;
    if !x.is_finite() || !y.is_finite() || x.abs() > 1e7 || y.abs() > 1e7 {
        return None;
    }
    Some(Pos2::new(x as f32, y as f32))
}
pub fn fit(view: &mut View, d: &Dataset) {
    if view.visual.perspective {
        let points = view.visual.project(d, &view.transform);
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for p in points {
            if p.iter().all(|x| x.is_finite()) {
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
        if lo[0].is_finite() {
            view.visual.fly_target = std::array::from_fn(|k| (lo[k] + hi[k]) / 2.);
            view.visual.eye_distance =
                (crate::bulb::dot(crate::bulb::sub(hi, lo), crate::bulb::sub(hi, lo)).sqrt() * 1.8)
                    .clamp(1e-9, 1e6);
            view.pan = [0.; 2];
            view.zoom = 1.;
        }
        return;
    }
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for p in view.visual.project(d, &view.transform) {
        let q = camera(p, view);
        if q.iter().all(|v| v.is_finite()) {
            for k in 0..2 {
                lo[k] = lo[k].min(q[k]);
                hi[k] = hi[k].max(q[k]);
            }
        }
    }
    if lo[0].is_finite() {
        view.pan = [-(lo[0] + hi[0]) / 2., -(lo[1] + hi[1]) / 2.];
        view.zoom = (3.4 / (hi[0] - lo[0]).max(hi[1] - lo[1]).max(0.01)).clamp(1e-5, 1e8);
    }
}
#[derive(Default)]
pub struct Topology {
    pub edges: Vec<[usize; 2]>,
    pub faces: Vec<[usize; 3]>,
}
pub fn topology(cfg: &Settings, len: usize, stride: usize) -> Topology {
    let mut out = Topology::default();
    if cfg.source==Source::MandelbrotBifurcation {return out;}
    let grid = matches!(
        cfg.source,
        Source::Mandelbrot | Source::Julia | Source::Zeta
    );
    let n = cfg.resolution;
    if grid && len == n * n {
        let mut indices: Vec<_> = (0..n).step_by(stride).collect();
        if indices.last() != Some(&(n - 1)) {
            indices.push(n - 1);
        }
        for ys in indices.windows(2) {
            for xs in indices.windows(2) {
                let (a, b, c, d) = (
                    ys[0] * n + xs[0],
                    ys[0] * n + xs[1],
                    ys[1] * n + xs[0],
                    ys[1] * n + xs[1],
                );
                out.faces.extend([[a, b, c], [b, d, c]]);
            }
        }
        for &y in &indices {
            for xs in indices.windows(2) {
                out.edges.push([y * n + xs[0], y * n + xs[1]]);
            }
        }
        for &x in &indices {
            for ys in indices.windows(2) {
                out.edges.push([ys[0] * n + x, ys[1] * n + x]);
            }
        }
    } else if !grid {
        for j in 1..len {
            if cfg.source != Source::Logistic || j % 80 != 0 {
                out.edges.push([j - 1, j]);
            }
        }
    }
    out
}

/// Colour of a sample; `graph` is the node pipeline's Colour output (a hue cycle: 0…1 is one
/// turn of the colour wheel), which overrides the colour field when connected.
/// Palettes for the node graph's Colour output; `t` is usually 0…1.
pub fn palette(id: usize, t: f64) -> Color32 {
    if !t.is_finite() {
        return Color32::from_rgb(60, 60, 70);
    }
    let stops: &[[f32; 3]] = match id {
        1 => &[[10., 5., 30.], [120., 20., 40.], [230., 90., 30.], [255., 220., 120.], [255., 255., 240.]],
        2 => &[[5., 10., 30.], [20., 60., 120.], [60., 160., 210.], [190., 235., 250.], [255., 255., 255.]],
        3 => &[[0., 0., 0.], [255., 255., 255.]],
        4 => &[[30., 25., 60.], [90., 110., 200.], [230., 230., 240.], [200., 100., 90.], [30., 25., 60.]],
        _ => return color(t),
    };
    let u = (t.clamp(0., 1.) as f32) * (stops.len() - 1) as f32;
    let k = (u.floor() as usize).min(stops.len() - 2);
    let f = u - k as f32;
    let c: [u8; 3] = std::array::from_fn(|i| (stops[k][i] * (1. - f) + stops[k + 1][i] * f) as u8);
    Color32::from_rgb(c[0], c[1], c[2])
}
pub fn sample_color_with(row: &Sample, v: &View, graph: Option<(f64, usize)>) -> Color32 {
    // A connected Colour pin always wins over the material/field colour settings.
    if let Some((g, id)) = graph {
        return palette(id, g).gamma_multiply(v.visual.opacity);
    }
    if !v.visual.field_colors {
        return Color32::from_rgb(
            v.visual.surface_color[0],
            v.visual.surface_color[1],
            v.visual.surface_color[2],
        )
        .gamma_multiply(v.visual.opacity);
    }
    if matches!(row.status,"periodic attractor"|"chaotic orbit sample"|"period unresolved"|"real bifurcation slice") {
        return crate::bifurcation::colour(row).gamma_multiply(v.visual.opacity);
    }
    let c = if let Some((g, id)) = graph {
        palette(id, g)
    } else if row.status == "unresolved"
        && crate::math::escape_time(&v.settings)
    {
        Color32::from_rgb(40, 48, 72)
    } else {
        color(
            row.fields[v.transform.color]
                * if v.transform.color == 5 {
                    1. / std::f64::consts::TAU
                } else {
                    0.07
                },
        )
    };
    c.gamma_multiply(v.visual.opacity)
}
#[derive(Clone)]
pub enum Primitive {
    Face([Pos2; 3], [Color32; 3], [f64; 3]),
    Line([Pos2; 2], Color32, f32, [f64; 2]),
    Point(Pos2, Color32, f32, f64),
}
pub fn scene(
    d: &Dataset,
    cfg: &Settings,
    v: &View,
    rect: egui::Rect,
) -> (Vec<[f64; 3]>, Vec<Primitive>) {
    let points = v.visual.project(d, &v.transform);
    let positions: Vec<_> = points.iter().map(|&p| screen(p, v, rect)).collect();
    let graph_colors = v.transform.graph_colors(d);
    let colour_at = |j: usize| sample_color_with(&d.rows[j], v, graph_colors.as_ref().and_then(|(c, id)| c.get(j).map(|x| (*x, *id))));
    let mut result = vec![];
    let topo = if v.visual.fill || v.visual.wireframe || v.visual.lines {
        if d.faces.is_empty() {
            topology(cfg, d.rows.len(), v.visual.mesh_stride)
        } else {
            let faces = d.faces.clone();
            let edges = if v.visual.wireframe || v.visual.lines {
                let mut edges = std::collections::HashSet::new();
                for f in &faces {
                    for [a, b] in [[f[0], f[1]], [f[1], f[2]], [f[2], f[0]]] {
                        edges.insert([a.min(b), a.max(b)]);
                    }
                }
                edges.into_iter().collect()
            } else {
                vec![]
            };
            Topology { faces, edges }
        }
    } else {
        Topology::default()
    };
    let continuous = |a: usize, b: usize| {
        !v.visual.break_seams
            || !crate::math::escape_time(cfg)
            || (d.rows[a].status == d.rows[b].status
                && (d.rows[a].fields[6] - d.rows[b].fields[6]).abs() <= 1.)
    };
    if v.visual.fill {
        let mut normals = vec![[0.; 3]; points.len()];
        for f in &topo.faces {
            let n = crate::bulb::cross(
                crate::bulb::sub(points[f[1]], points[f[0]]),
                crate::bulb::sub(points[f[2]], points[f[0]]),
            );
            for &j in f {
                for k in 0..3 {
                    normals[j][k] += n[k];
                }
            }
        }
        let mut faces: Vec<_> = topo
            .faces
            .iter()
            .filter(|f| {
                f.iter().all(|&j| positions[j].is_some())
                    && continuous(f[0], f[1])
                    && continuous(f[1], f[2])
                    && continuous(f[2], f[0])
            })
            .map(|f| {
                let depth = f.iter().map(|&j| depth(points[j], v)).sum::<f64>();
                (depth, *f)
            })
            .collect();
        faces.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, f) in faces {
            result.push(Primitive::Face(
                f.map(|j| positions[j].unwrap()),
                f.map(|j| crate::render3d::lit(colour_at(j), normals[j], v)),
                f.map(|j| depth(points[j], v)),
            ));
        }
    }
    if v.visual.lines || v.visual.wireframe {
        for [a, b] in topo.edges {
            if continuous(a, b) {
                if let (Some(p), Some(q)) = (positions[a], positions[b]) {
                    result.push(Primitive::Line(
                        [p, q],
                        colour_at(a),
                        v.visual.line_width,
                        [depth(points[a], v), depth(points[b], v)],
                    ));
                }
            }
        }
    }
    if v.visual.points {
        let mut order: Vec<_> = (0..points.len()).collect();
        if v.three_d {
            order.sort_by(|&a, &b| depth(points[a], v).total_cmp(&depth(points[b], v)));
        }
        for j in order {
            if let Some(p) = positions[j] {
                if rect.contains(p) {
                    result.push(Primitive::Point(
                        p,
                        colour_at(j),
                        v.visual.point_size,
                        depth(points[j], v),
                    ));
                }
            }
        }
    }
    (points, result)
}
pub fn paint(painter: &egui::Painter, items: &[Primitive]) {
    for p in items {
        match p {
            Primitive::Face(ps, cs, _) => {
                let mut m = egui::Mesh::default();
                for j in 0..3 {
                    m.colored_vertex(ps[j], cs[j]);
                }
                m.add_triangle(0, 1, 2);
                painter.add(egui::Shape::mesh(m));
            }
            Primitive::Line(ps, c, w, _) => {
                painter.line_segment(*ps, egui::Stroke::new(*w, *c));
            }
            Primitive::Point(p, c, r, _) => {
                painter.circle_filled(*p, *r, *c);
            }
        }
    }
}
pub fn svg(items: &[Primitive], background: [u8; 3]) -> String {
    let hex = |c: Color32| format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b());
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1000\" height=\"1000\"><defs><clipPath id=\"viewport\"><rect width=\"1000\" height=\"1000\"/></clipPath></defs><rect width=\"1000\" height=\"1000\" fill=\"{}\"/><g clip-path=\"url(#viewport)\">",
        hex(Color32::from_rgb(
            background[0],
            background[1],
            background[2]
        ))
    );
    for item in items {
        match item {
            Primitive::Face(ps, cs, _) => {
                out += &format!(
                    "<polygon points=\"{},{} {},{} {},{}\" fill=\"{}\" fill-opacity=\"{}\"/>",
                    ps[0].x,
                    ps[0].y,
                    ps[1].x,
                    ps[1].y,
                    ps[2].x,
                    ps[2].y,
                    hex(cs[0]),
                    cs[0].a() as f32 / 255.
                );
            }
            Primitive::Line(ps, c, w, _) => {
                out += &format!(
                    "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"{}\" stroke-opacity=\"{}\" stroke-width=\"{}\"/>",
                    ps[0].x,
                    ps[0].y,
                    ps[1].x,
                    ps[1].y,
                    hex(*c),
                    c.a() as f32 / 255.,
                    w
                );
            }
            Primitive::Point(p, c, r, _) => {
                out += &format!(
                    "<circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"{}\" fill-opacity=\"{}\"/>",
                    p.x,
                    p.y,
                    r,
                    hex(*c),
                    c.a() as f32 / 255.
                );
            }
        }
    }
    out + "</g></svg>"
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn perspective_projects_depth_and_clips_behind_camera() {
        let mut v = View::default();
        v.visual.perspective = true;
        v.visual.eye_distance = 4.;
        v.yaw = 0.;
        v.pitch = 0.;
        let r = egui::Rect::from_min_size(Pos2::ZERO, egui::Vec2::splat(400.));
        let far = screen([1., 0., 0.], &v, r).unwrap();
        let near = screen([1., 0., 2.], &v, r).unwrap();
        assert!(((near.x - r.center().x) / (far.x - r.center().x) - 2.).abs() < 1e-5);
        assert!(screen([0., 0., 5.], &v, r).is_none());
        assert!(depth([0., 0., 2.], &v) > depth([0., 0., 0.], &v));
    }
    #[test]
    fn selecting_four_dimensions_changes_geometry_and_three_restores_it() {
        let view = crate::presets::MandelbrotPreset::Original.view(&View::default());
        let mut cfg = view.settings.clone();
        cfg.resolution = 16;
        let data = generate(&cfg).unwrap();
        let base = view.visual.project(&data, &view.transform);
        let mut visual = view.visual.clone();
        visual.set_dimensions(4, &view.transform);
        assert_eq!(visual.projection.mode, crate::nd::Mode::Oblique);
        assert!(!view.transform.axes.contains(&visual.extra_fields[0]));
        let higher = visual.project(&data, &view.transform);
        assert!(
            higher
                .iter()
                .zip(&base)
                .any(|(a, b)| (a[0] - b[0]).abs() > 0.1)
        );
        visual.set_dimensions(3, &view.transform);
        assert_eq!(visual.project(&data, &view.transform), base);
        visual.set_dimensions(4, &view.transform);
        visual.extra_fields[0] = 8;
        assert_eq!(visual.project(&data, &view.transform), base);
        let json = serde_json::to_string(&visual).unwrap();
        let loaded: Visual = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.project(&data, &view.transform), base);
    }
    #[test]
    fn grid_faces_and_curve_connections_preserve_topology() {
        let mut cfg = Settings::default();
        cfg.resolution = 16;
        let t = topology(&cfg, 256, 1);
        assert_eq!(t.faces.len(), 450);
        assert!(
            t.edges
                .iter()
                .all(|[a, b]| a / 16 == b / 16 || a % 16 == b % 16)
        );
        cfg.source = Source::QuadraticOrbit;
        assert!(topology(&cfg, 17, 1).faces.is_empty());
        cfg.source = Source::Logistic;
        let t = topology(&cfg, 160, 1);
        assert!(!t.edges.contains(&[79, 80]));
    }
    #[test]
    fn nd_rotation_and_lower_dimensions() {
        let mut cfg = Settings::default();
        cfg.source = Source::Lissajous;
        cfg.resolution = 16;
        let d = generate(&cfg).unwrap();
        let t = Transform::default();
        let mut v = Visual::default();
        v.dimensions = 4;
        v.extra_fields[0] = 3;
        let base = t.project(&d);
        v.nd_angle = std::f64::consts::FRAC_PI_2;
        let projected = v.project(&d, &t);
        for (i, p) in projected.iter().enumerate() {
            assert!((p[0] + d.rows[i].fields[3]).abs() < 1e-12);
            assert_eq!(p[1], base[i][1]);
        }
        v.dimensions = 1;
        for p in v.project(&d, &t) {
            assert_eq!(p[1], 0.);
            assert_eq!(p[2], 0.);
        }
    }
    #[test]
    fn fit_uses_rotated_camera() {
        let mut v = View::default();
        v.settings.source = Source::Lissajous;
        v.settings.resolution = 16;
        v.transform.axes = [2, 3, 8];
        v.visual.dimensions = 3;
        v.three_d = true;
        v.yaw = 1.2;
        v.pitch = 0.8;
        let d = generate(&v.settings).unwrap();
        fit(&mut v, &d);
        let rect = egui::Rect::from_min_size(Pos2::ZERO, egui::Vec2::splat(800.));
        assert!(
            v.visual
                .project(&d, &v.transform)
                .iter()
                .all(|&p| screen(p, &v, rect).is_some_and(|s| rect.contains(s)))
        );
    }
    #[test]
    fn faces_require_grid_and_escape_seams_are_respected() {
        let mut v = View::default();
        v.settings.resolution = 16;
        v.visual.fill = true;
        v.visual.points = false;
        v.visual.mesh_stride = 1;
        let d = generate(&v.settings).unwrap();
        let rect = egui::Rect::from_min_size(Pos2::ZERO, egui::Vec2::splat(800.));
        let (_, safe) = scene(&d, &v.settings, &v, rect);
        v.visual.break_seams = false;
        let (_, all) = scene(&d, &v.settings, &v, rect);
        assert!(safe.len() < all.len());
        assert_eq!(all.len(), 450);
        v.settings.source = Source::Lissajous;
        let d = generate(&v.settings).unwrap();
        assert!(scene(&d, &v.settings, &v, rect).1.is_empty());
    }
    #[test]
    fn appearance_svg_and_legacy_config() {
        let mut app = crate::App::default();
        app.duplicate_panel(0).unwrap();
        let mut old = serde_json::to_value(&app.experiment).unwrap();
        for v in old["views"].as_array_mut().unwrap() {
            v.as_object_mut().unwrap().remove("visual");
        }
        let path = crate::root().join("test-smoke/legacy.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        app.path = path.display().to_string();
        app.load().unwrap();
        assert_eq!(app.experiment.views[1].visual.dimensions, 3);
        app.experiment.views[0].visual.background = [12, 34, 56];
        let encoded = serde_json::to_string(&app.experiment).unwrap();
        let decoded: crate::Experiment = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.views[0].visual.background, [12, 34, 56]);
        assert_ne!(
            decoded.views[0].visual.background,
            decoded.views[1].visual.background
        );
        let svg = svg(&[], [12, 34, 56]);
        assert!(svg.contains("#0c2238"));
        assert!(svg.contains("clipPath"));
    }
}
