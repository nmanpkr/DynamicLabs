use super::*;
#[derive(Clone, Copy)]
pub enum MandelbrotPreset {
    Pixels,
    Original,
    Classic,
    Folded,
    Height,
    Bifurcation,
}
impl MandelbrotPreset {
    pub fn view(self, previous: &View) -> View {
        let mut v = previous.clone();
        v.detail.enabled = false;
        v.settings = Settings {
            runner: previous.settings.runner,
            source: Source::Mandelbrot,
            resolution: 240,
            steps: 240,
            ..Settings::default()
        };
        v.transform = Transform::default();
        v.transform.color = 6;
        v.visual.dimensions = 3;
        v.visual.points = true;
        v.visual.fill = false;
        v.visual.lines = false;
        v.visual.wireframe = false;
        v.visual.field_colors = true;
        v.visual.opacity = 1.;
        v.visual.point_size = 1.5;
        v.visual.nd_angle = 0.;
        v.visual.perspective = false;
        v.visual.eye_distance = 4.;
        v.visual.fly_target = [0.; 3];
        v.three_d = true;
        v.yaw = 0.5;
        v.pitch = 0.4;
        v.zoom = 1.;
        v.pan = [0.; 2];
        match self {
            Self::Pixels => show_pixels(&mut v),
            Self::Bifurcation => { select_source(&mut v,Source::MandelbrotBifurcation); }
            Self::Original => {
                v.settings.resolution = 160;
                v.settings.steps = 180;
                v.transform.axes = [0, 1, 4];
                v.transform.scale = [1.; 3];
                v.visual.lighting = false;
                v.visual.point_size = 1.25;
                v.yaw = 16.389999999999883;
                v.pitch = 0.2899999999999807;
                v.zoom = 0.6187835030064789;
                v.pan = [0.3557141638228502, 0.004797487366797743];
            }
            Self::Classic => {
                v.transform.axes = [0, 1, 6];
                v.transform.scale[2] = 1. / 240.;
                v.visual.dimensions = 2;
                v.three_d = false;
                v.visual.lighting = false;
                v.pan = [0.5, 0.];
            }
            Self::Folded => {
                v.transform.axes = [2, 3, 1];
                v.transform.scale = [1.; 3];
                v.visual.lighting = false;
            }
            Self::Height => {
                v.transform.axes = [0, 1, 6];
                v.transform.scale[2] = 1. / 240.;
                v.visual.fill = true;
                v.visual.points = false;
                v.visual.lighting = true;
            }
        }
        v
    }
}
/// Mandelbrot quick views in menu order: (name, description). Index matches `QUICK_PRESETS`.
pub const QUICK_VIEWS: [(&str, &str); 6] = [
    (
        "Original magnitude 3D",
        "(Re c, Im c, |z_stop|), 160² samples, 180 iterations, original camera",
    ),
    (
        "Classic 2D",
        "Familiar parameter plane coloured by escape iteration",
    ),
    (
        "Escape-height 3D",
        "Height = escape iteration / cap, lit filled surface",
    ),
    (
        "Orbit-output cloud (experimental)",
        "Different X/Y: (Re z_stop, Im z_stop, Im c) — not the parameter plane",
    ),
    ("Bifurcation 3D","Lift late orbit branches above the complex parameter plane; colour by detected period"),
    ("Pixel image 2D", "The whole set as a sharp image, recomputed as you zoom. What the app opens with"),
];
pub const QUICK_PRESETS: [MandelbrotPreset; 6] = [
    MandelbrotPreset::Original,
    MandelbrotPreset::Classic,
    MandelbrotPreset::Height,
    MandelbrotPreset::Folded,
    MandelbrotPreset::Bifurcation,
    MandelbrotPreset::Pixels,
];
/// Appearance-only looks: they never touch sources, field mappings or cameras.
pub const LOOKS: [(&str, &str, fn(&mut visual::Visual)); 5] = [
    ("Dot cloud", "Points only", |v| {
        v.points = true;
        v.fill = false;
        v.lines = false;
        v.wireframe = false;
    }),
    (
        "Lit surface",
        "Filled, lit faces (grid and volume sources)",
        |v| {
            v.points = false;
            v.fill = true;
            v.lines = false;
            v.wireframe = false;
            v.lighting = true;
        },
    ),
    (
        "Surface + points",
        "Filled faces with the samples on top",
        |v| {
            v.points = true;
            v.fill = true;
            v.lighting = true;
        },
    ),
    ("Wireframe", "Sampled grid edges only", |v| {
        v.points = false;
        v.fill = false;
        v.lines = false;
        v.wireframe = true;
    }),
    (
        "Curve",
        "Connected samples with points (trajectories, paths)",
        |v| {
            v.points = true;
            v.lines = true;
            v.fill = false;
            v.wireframe = false;
        },
    ),
];
pub fn source_name(s: Source) -> &'static str {
    match s {
        Source::MandelbrotBifurcation => "Mandelbrot bifurcation (3D attractors)",
        Source::SierpinskiTriangle => "Sierpinski triangle",
        Source::SierpinskiCarpet => "Sierpinski carpet",
        Source::Vicsek => "Vicsek cross",
        Source::CantorDust => "Cantor dust",
        Source::KochSnowflake => "Koch snowflake",
        Source::Mandelbulb => "Mandelbulb",
        Source::MandelbulbOrbit => "Mandelbulb orbit",
        Source::Mandelbrot => "Mandelbrot set",
        Source::Julia => "Julia set",
        Source::QuadraticOrbit => "Quadratic orbit",
        Source::Zeta => "Zeta domain",
        Source::ZetaPath => "Zeta vertical path",
        Source::AdditiveZeta => "Additive zeta map",
        Source::Lissajous => "Lissajous curve",
        Source::Logistic => "Logistic bifurcation",
        Source::Null => "Null (node generator)",
    }
}
pub fn source_blurb(s: Source) -> &'static str {
    match s {
        Source::MandelbrotBifurcation => "Late quadratic orbits lifted above the parameter plane, revealing period doubling",
        Source::SierpinskiTriangle => "Recursive removal of the middle triangle",
        Source::SierpinskiCarpet => "A square sieve removing the middle ninth at each stage",
        Source::Vicsek => "Recursive square construction keeping the centre and four corners",
        Source::CantorDust => "Product of two ternary Cantor sets",
        Source::KochSnowflake => "Triangle with Koch curves on every edge (unlimited zoom)",
        Source::Mandelbulb => "White–Nylander spherical power map sampled in a 3-D volume",
        Source::MandelbulbOrbit => "One 3-D Mandelbulb orbit starting at zero",
        Source::Mandelbrot => "Iterates z² + c from zero, over a grid of parameters c",
        Source::Julia => "Iterates z² + c over a grid of starting points z, fixed c",
        Source::QuadraticOrbit => "Successive iterates of z² + c, starting at zero",
        Source::Zeta => "Riemann zeta over a grid of complex s (Euler–Maclaurin)",
        Source::ZetaPath => "Zeta along a vertical line Re s = constant",
        Source::AdditiveZeta => "z[n+1] = z[n] + ζ(z[n]) + c",
        Source::Lissajous => "Parametric sine curve with three frequencies",
        Source::Logistic => "Iterates r x (1 − x) after burn-in, over a range of r",
        Source::Null => "No built-in maths: a grid of samples over the ranges; generator nodes (Iterate …) in the node pipeline compute everything",
    }
}
/// What the source samples intrinsically, independent of how it is displayed.
pub fn source_nature(s: Source) -> &'static str {
    match s {
        Source::MandelbrotBifurcation => "2-D parameter plane with 3-D attractor branches",
        Source::SierpinskiTriangle | Source::SierpinskiCarpet | Source::Vicsek | Source::CantorDust | Source::KochSnowflake => "2-D geometric fractal",
        Source::Mandelbrot | Source::Julia | Source::Zeta => "2-D grid of complex inputs",
        Source::Mandelbulb => "3-D volume (boundary surface)",
        Source::MandelbulbOrbit | Source::QuadraticOrbit | Source::AdditiveZeta => {
            "1-D sequence of iterates"
        }
        Source::ZetaPath | Source::Lissajous => "1-D curve",
        Source::Logistic => "1-D parameter sweep × retained iterates",
        Source::Null => "2-D grid for generator nodes",
    }
}
/// Switch a view to a new source with sensible sampling and mappings for that source.
/// (Behavior preserved from the original sidebar source picker.)
pub fn select_source(v: &mut View, source: Source) {
    v.settings.source = source;
    v.transform = Transform::default();
    v.detail.enabled = false;
    v.three_d = true;
    v.visual.dimensions = 3;
    v.visual.field_colors = true;
    v.visual.points = true;
    v.visual.fill = false;
    v.visual.lines = matches!(
        source,
        Source::QuadraticOrbit | Source::AdditiveZeta | Source::ZetaPath | Source::Lissajous
    );
    if source == Source::Null {
        v.settings.resolution = 220;
        v.settings.steps = 200;
        v.settings.bounds = [-2.2, 0.8, -1.5, 1.5];
        v.transform.graph = generator_graph(Source::Mandelbrot, &v.settings);
        v.visual.dimensions = 3;
        return;
    }
    match source {
        Source::MandelbrotBifurcation => {
            v.settings.resolution=128; v.settings.steps=400; v.settings.bifurcation_samples=32;
            v.settings.bounds=[-2.,0.5,-1.25,1.25];
            v.detail.enabled=false; v.visual.sphere.enabled=false;
            v.transform.axes=[0,1,2]; v.transform.scale=[1.,1.,0.8];
            v.visual.dimensions=3; v.three_d=true; v.visual.points=true; v.visual.fill=true;
            v.visual.lines=false; v.visual.lighting=false; v.visual.axes=true;
            v.visual.point_size=1.6; v.visual.mesh_stride=1;
            v.yaw=0.55; v.pitch=0.65; v.zoom=1.; v.pan=[0.;2];
        }
        Source::SierpinskiTriangle | Source::SierpinskiCarpet | Source::Vicsek | Source::CantorDust | Source::KochSnowflake => {
            v.settings.steps = if source == Source::SierpinskiTriangle { 7 } else { 4 };
            v.settings.bounds = [-0.1,1.1,-0.1,1.1];
            v.transform.axes = [0,1,7];
            v.transform.color = 6;
            v.three_d = false;
            v.visual.dimensions = 2;
            v.detail.enabled = true;
            v.detail.iterations = v.settings.steps;
            crate::sieves::home(&mut v.detail,source);
        }
        Source::Mandelbulb => {
            v.settings.resolution = 64;
            v.settings.steps = 14;
            v.transform = Transform::default();
            v.transform.axes = [0, 1, 9];
            v.visual.dimensions = 3;
            v.three_d = true;
            v.visual.fill = true;
            v.visual.points = false;
            v.visual.field_colors = false;
        }
        Source::Logistic => {
            v.settings.bounds = [2.5, 4., 0., 1.];
            v.transform.axes = [2, 3, 6];
        }
        Source::Zeta | Source::ZetaPath => {
            v.settings.bounds = [-2., 3., -20., 20.];
            v.settings.c = [0.5, 0.];
            v.transform.axes = if source == Source::Zeta {
                [0, 1, 4]
            } else {
                [2, 3, 1]
            };
            v.transform.color = 5;
        }
        Source::Lissajous => {
            v.transform.axes = [2, 3, 8];
            v.transform.color = 7;
        }
        Source::QuadraticOrbit | Source::AdditiveZeta => {
            v.transform.axes = [2, 3, 6];
        }
        Source::MandelbulbOrbit => {
            v.settings.steps = 180;
            v.transform.axes = [2, 3, 9];
            v.transform.color = 6;
            v.visual.lines = true;
            // The orbit of 0 never moves; this one keeps wandering without escaping.
            if v.settings.bulb_center == [0.; 3] {
                v.settings.bulb_center = [0.38, -0.26, 0.56];
            }
        }
        _ => {
            v.settings.resolution = 160;
            v.settings.steps = 180;
            v.settings.bounds = [-2., 1., -1.5, 1.5];
            v.transform.axes = [0, 1, 4];
            v.transform.scale = [1.; 3];
            v.visual.fill = false;
            v.visual.points = true;
            v.transform.color = 6;
        }
    }
}
/// Show the Mandelbrot or Julia set of `v` as a flat pixel image framing the whole set.
fn show_pixels(v: &mut View) {
    v.detail.ifs = None;
    v.detail.raymarch = None;
    v.detail.lyapunov = None;
    v.detail.buddhabrot = None;
    v.detail.enabled = true;
    v.detail.iterations = v.detail.iterations.max(detail::Config::default().iterations);
    v.three_d = false;
    v.visual.dimensions = 2;
    // Wide enough for a maximised window's panel; Home fits the exact shape.
    detail_ui::home(v, 1.75);
}
/// What a new window or project opens with: the Mandelbrot set as a sharp pixel image.
/// `View::default()` stays as it is, because files and remote control fill gaps from it.
pub fn starting_view() -> View {
    let mut v = MandelbrotPreset::Pixels.view(&View::default());
    v.detail.preview_width = 0;
    v.detail.supersample = 2;
    v
}
/// `select_source` for a person choosing a source: a panel showing a pixel image keeps
/// showing one when the new source has it, and nothing is left over from the old source.
pub fn switch_source(v: &mut View, source: Source) {
    let pixels = v.detail.enabled && inspector::dense_applies(v);
    // Geometric fractals keep their construction depth in the iteration cap.
    if crate::sieves::applies(v.settings.source) {
        v.detail.iterations = detail::Config::default().iterations;
    }
    v.detail.ifs = None;
    v.detail.raymarch = None;
    v.detail.lyapunov = None;
    v.detail.buddhabrot = None;
    select_source(v, source);
    if pixels && matches!(source, Source::Mandelbrot | Source::Julia) {
        show_pixels(v);
    }
}
/// Starting points for new panels: (menu label, view).
pub fn templates() -> Vec<(&'static str, View)> {
    let original = MandelbrotPreset::Original.view(&View::default());
    let dense = starting_view();
    let mut deep = dense.clone();
    deep.detail.center = ["-0.743643887037151".into(), "0.131825904205330".into()];
    deep.detail.span = 2e-4;
    deep.detail.iterations = 4000;
    let mut julia = MandelbrotPreset::Classic.view(&View::default());
    julia.settings.source = Source::Julia;
    julia.settings.bounds = [-1.6, 1.6, -1.2, 1.2];
    julia.detail = starting_view().detail;
    detail_ui::home(&mut julia, 1.75);
    let mut bulb = View::default();
    select_source(&mut bulb, Source::Mandelbulb);
    let mut zeta = View::default();
    select_source(&mut zeta, Source::Zeta);
    vec![
        ("Mandelbrot — dense pixel image", dense),
        ("Mandelbrot — seahorse valley zoom", deep),
        ("Mandelbrot — original magnitude 3D", original),
        ("Julia set — dense pixel image", julia),
        ("Mandelbulb — lit surface", bulb),
        ("Riemann zeta — domain", zeta),
    ]
}
impl App {
    pub fn apply_quick_view(&mut self, k: usize) {
        let i = self.active;
        if self.panels[i].receiver.is_some() {
            self.toast_error("Panel is computing; try again when it finishes");
            return;
        }
        self.experiment.views[i] = QUICK_PRESETS[k].view(&self.experiment.views[i]);
        self.toast(format!("Loaded preset: {} — computing (Ctrl+Z to undo)", QUICK_VIEWS[k].0));
        self.launch(i);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opens_on_the_pixel_image_and_keeps_it_across_sources() {
        let mut v = starting_view();
        assert!(v.detail.enabled && !v.three_d && v.visual.dimensions == 2);
        crate::control::validate_view(&v).unwrap();
        assert!(v.detail.span / 1.75 >= 2.4, "the whole set fits a maximised panel");
        switch_source(&mut v, Source::Julia);
        assert!(v.detail.enabled && !v.three_d, "Julia stays a pixel image");
        assert_eq!(v.detail.center, ["0", "0"]);
        switch_source(&mut v, Source::KochSnowflake);
        assert!(v.detail.iterations < 32);
        switch_source(&mut v, Source::Mandelbrot);
        assert!(v.detail.enabled);
        assert_eq!(v.detail.iterations, detail::Config::default().iterations, "construction depth is not an iteration cap");
        lace_snowflake(&mut v);
        switch_source(&mut v, Source::Julia);
        assert!(v.detail.ifs.is_none(), "the lace drawing does not cover the next source");
        // Points stay points.
        let mut points = MandelbrotPreset::Original.view(&View::default());
        switch_source(&mut points, Source::Julia);
        assert!(!points.detail.enabled);
    }
    /// Points from the node graph must equal the native source's, value for value.
    fn same(a: &[[f64; 3]], b: &[[f64; 3]], what: &str) {
        assert_eq!(a.len(), b.len(), "{what}: sample counts");
        for (k, (p, q)) in a.iter().zip(b).enumerate() {
            for j in 0..3 {
                assert!(p[j] == q[j] || (p[j].is_nan() && q[j].is_nan()), "{what}: sample {k} axis {j}: nodes {} vs native {}", p[j], q[j]);
            }
        }
    }
    /// Native dataset vs the node generator's: same rows, every value bit for bit (NaN = NaN),
    /// same statuses, and the same drawn points.
    fn check(s: &Settings, what: &str) {
        let native = generate(s).unwrap();
        assert!(!native.rows.is_empty(), "{what}: the native source made no samples (test setting too narrow)");
        let mut v = View::default();
        v.settings = s.clone();
        let t = v.transform.clone();
        assert!(open_as_nodes(&mut v), "{what}: not node-buildable");
        assert_eq!(v.settings.source, Source::Null);
        let prog = crate::program::compile(v.settings.generator.as_ref().unwrap()).unwrap();
        if matches!(s.source, Source::Mandelbulb | Source::MandelbrotBifurcation) {
            assert!(prog.par.iter().any(|p| !p.writes.is_empty()), "{what}: expected a proven parallel array map");
            if s.source == Source::MandelbrotBifurcation {
                assert!(prog.par.iter().any(|p| !p.writes.is_empty() && !p.private.is_empty()), "{what}: expected private scratch in the orbit grid");
            }
        }
        crate::jit::compiles(&prog).unwrap_or_else(|e| panic!("{what}: JIT: {e}"));
        let nodes = generate(&v.settings).unwrap();
        // Machine code and the VM give identical bits (small jobs never reach the JIT in generate).
        let jit = crate::jit::run_now(&prog).unwrap().unwrap();
        let vm = prog.vm(None).unwrap();
        for runner in [crate::program::Runner::Auto, crate::program::Runner::Vm, crate::program::Runner::NativeJit] {
            v.settings.runner = runner;
            let actual = generate(&v.settings).unwrap();
            assert_eq!((actual.rows.len(), &actual.faces), (vm.rows.len(), &vm.faces), "{what}: {runner:?} rows/faces");
            for (a, b) in actual.rows.iter().zip(&vm.rows) {
                assert_eq!(a.fields.map(f64::to_bits), b.fields.map(f64::to_bits), "{what}: {runner:?} fields");
                assert_eq!(a.status, b.status, "{what}: {runner:?} status");
            }
            let timing = actual.run_timing.unwrap();
            assert!(timing.run_ms >= 0. && timing.fir_ms >= 0.);
            assert!(runner != crate::program::Runner::Vm || timing.backend == "VM");
            assert!(runner != crate::program::Runner::NativeJit || timing.backend.starts_with("Native JIT"));
        }
        let mut serial_program = prog.clone();
        serial_program.par.clear();
        let serial = serial_program.vm(None).unwrap();
        assert_eq!((serial.rows.len(), &serial.faces), (vm.rows.len(), &vm.faces), "{what}: serial vs parallel rows/faces");
        for (a, b) in serial.rows.iter().zip(&vm.rows) {
            assert_eq!(a.fields.map(f64::to_bits), b.fields.map(f64::to_bits), "{what}: serial vs parallel fields");
            assert_eq!(a.status, b.status, "{what}: serial vs parallel status");
        }
        assert_eq!((jit.rows.len(), &jit.faces), (vm.rows.len(), &vm.faces), "{what}: JIT vs VM rows/faces");
        for (k, (a, b)) in jit.rows.iter().zip(&vm.rows).enumerate() {
            assert_eq!(a.status, b.status, "{what}: JIT vs VM row {k} status");
            for f in 0..10 {
                let (x, y) = (a.fields[f], b.fields[f]);
                assert!(x.to_bits() == y.to_bits() || (x.is_nan() && y.is_nan()), "{what}: JIT vs VM row {k} field {f}: {x:e} vs {y:e}");
            }
        }
        assert_eq!(nodes.rows.len(), native.rows.len(), "{what}: row count");
        for (k, (a, b)) in nodes.rows.iter().zip(&native.rows).enumerate() {
            for f in 0..10 {
                let (x, y) = (a.fields[f], b.fields[f]);
                assert!(x.to_bits() == y.to_bits() || (x.is_nan() && y.is_nan()) || (x == 0. && y == 0.), "{what}: row {k} field {f}: nodes {x:e} vs native {y:e}");
            }
            assert_eq!(a.status, b.status, "{what}: row {k} status");
        }
        assert_eq!(nodes.faces, native.faces, "{what}: surface triangles");
        same(&t.project(&nodes), &t.project(&native), what);
        assert_eq!(crate::math::escape_time(&v.settings), crate::math::escape_time(s), "{what}: display mode");
    }
    #[test]
    fn node_generators_match_native_sources_exactly_everywhere() {
        // Mandelbrot and Julia over many locations: whole set, seahorse valley, a minibrot,
        // deep windows down to 1e-13 wide, and random windows, at several caps.
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut windows: Vec<([f64; 2], f64)> = vec![([-0.5, 0.], 3.), ([-0.7436438870371587, 0.1318259042053120], 2e-3), ([-1.7685736562998, 0.0017426], 1e-6), ([-0.743643887037158, 0.131825904205312], 1e-11), ([0.2925755, -0.0149977], 1e-13)];
        for _ in 0..12 {
            windows.push(([-2. + 2.5 * rnd(), -1.2 + 2.4 * rnd()], 10f64.powf(-13. * rnd())));
        }
        for source in [Source::Mandelbrot, Source::Julia] {
            for (k, (c, span)) in windows.iter().enumerate() {
                let mut s = Settings { source, ..Settings::default() };
                s.resolution = 24;
                s.steps = [60, 400, 2000][k % 3];
                s.bounds = [c[0] - span / 2., c[0] + span / 2., c[1] - span / 2., c[1] + span / 2.];
                s.c = [-0.8 + 0.4 * rnd(), 0.156 * rnd()];
                check(&s, &format!("{source:?} window {k} centre {c:?} span {span:e} steps {}", s.steps));
            }
        }
        // The other node-built sources at their default and varied settings.
        for source in [Source::QuadraticOrbit, Source::Lissajous, Source::Zeta, Source::ZetaPath, Source::Logistic] {
            let mut v = View::default();
            select_source(&mut v, source);
            for k in 0..3 {
                let mut s = v.settings.clone();
                s.resolution = [s.resolution.min(40), 16, 33][k];
                s.steps = [s.steps.min(300), 40, 250][k];
                s.c = [[-0.75, 0.1], [0.27, 0.53], [-1.2, 0.]][k];
                s.frequency = [[3., 2., 1.], [5., 4., 7.], [1.5, 2.25, 0.5]][k];
                s.phase = [0.5, -1.3, 2.9][k];
                if source == Source::Logistic {
                    s.bounds = [[2.5, 4.], [-0.5, 4.5], [3.5, 3.9]][k].iter().copied().chain([-1., 1.]).collect::<Vec<_>>().try_into().unwrap();
                }
                if matches!(source, Source::Zeta | Source::ZetaPath) {
                    s.bounds = [[-2., 2., -10., 30.], [0.5, 1.5, 13., 15.], [-3.5, 3., -1., 1.]][k];
                }
                check(&s, &format!("{source:?} case {k}"));
            }
        }
    }
    #[test]
    fn loop_and_random_generators_match_native_sources_exactly() {
        // Chaos-game constructions (shared random stream + a loop per point).
        for source in [Source::SierpinskiTriangle, Source::SierpinskiCarpet, Source::Vicsek, Source::CantorDust, Source::KochSnowflake] {
            let mut v = View::default();
            select_source(&mut v, source);
            for (k, (res, steps)) in [(16, 6), (40, 12), (25, 24), (160, 24)].into_iter().enumerate() {
                let mut s = v.settings.clone();
                s.resolution = res;
                s.steps = steps;
                if k == 2 {
                    // A zoomed window keeps only some points.
                    s.bounds = if source == Source::KochSnowflake { [-0.1, 0.4, -0.3, 0.3] } else { [0.2, 0.6, 0.1, 0.5] };
                }
                check(&s, &format!("{source:?} case {k}"));
            }
        }
        // Mandelbulb orbit and volume (3-D loop; the volume through the Surface block).
        for (k, (centre, power, steps)) in [([0.2, -0.3, 0.4], 8, 14), ([0., 0., 0.], 3, 40), ([0.9, 0.9, 0.9], 5, 300)].into_iter().enumerate() {
            let mut s = Settings { source: Source::MandelbulbOrbit, ..Settings::default() };
            s.bulb_center = centre;
            s.bulb_power = power;
            s.steps = steps;
            check(&s, &format!("Mandelbulb orbit case {k}"));
            let mut s = Settings { source: Source::Mandelbulb, ..Settings::default() };
            s.resolution = 24;
            s.steps = [8, 12, 64][k];
            s.bulb_power = power;
            s.bulb_center = [[0., 0., 0.], [0.1, -0.2, 0.05], [0., 0., 0.3]][k];
            s.bulb_extent = [1.2, 0.9, 0.5][k];
            check(&s, &format!("Mandelbulb volume case {k}"));
        }
        for (k, (res, power, steps)) in [(32, 2, 1), (36, 16, 16), (40, 8, 32)].into_iter().enumerate() {
            let s = Settings { source: Source::Mandelbulb, resolution: res, bulb_power: power, steps, ..Default::default() };
            check(&s, &format!("Mandelbulb larger volume case {k}"));
        }
        // Additive zeta orbits.
        for (k, c) in [[-0.75, 0.1], [0.3, 0.2], [-2., 1.5]].into_iter().enumerate() {
            let mut s = Settings { source: Source::AdditiveZeta, ..Settings::default() };
            s.c = c;
            s.steps = [30, 200, 500][k];
            check(&s, &format!("Additive zeta case {k}"));
        }
        // 4-D and 5-D Mandelbrot–Julia hypercube sampling (xorshift stream, rejection).
        for source in [Source::Mandelbrot, Source::Julia] {
            for hyper in [4, 5] {
                let mut s = Settings { source, ..Settings::default() };
                s.hyper = hyper;
                s.resolution = 16;
                s.steps = 60;
                check(&s, &format!("{source:?} {hyper}-D"));
            }
        }
    }
    #[test]
    fn program_mapping_does_not_replay_generator_nodes() {
        let mut v = View::default();
        select_source(&mut v, Source::Mandelbrot);
        v.settings.resolution = 16;
        v.settings.steps = 3;
        let native = generate(&v.settings).unwrap();
        let points = v.transform.project(&native);
        assert!(open_as_nodes(&mut v));
        let generator = v.transform.graph.generator_part().unwrap();
        let (output, columns) = v.transform.graph.evaluate(&native).unwrap();
        same(&output.xyz, &points, "program mapping");
        for node in generator.nodes {
            assert!(!columns.contains_key(&node.id), "generator node {} ({:?}) was replayed to preview a dataset column", node.id, node.op);
        }
    }
    /// Native vs node program generation time at each source's default settings.
    #[test]
    #[ignore]
    fn node_program_speed() {
        for source in SOURCES.iter().copied().filter(|s| *s != Source::Null) {
            let mut v = View::default();
            select_source(&mut v, source);
            let s = v.settings.clone();
            let t0 = std::time::Instant::now();
            let native = generate(&s).unwrap();
            let tn = t0.elapsed().as_secs_f64();
            assert!(open_as_nodes(&mut v));
            let t1 = std::time::Instant::now();
            let prog = crate::program::compile(v.settings.generator.as_ref().unwrap()).unwrap();
            let tc = t1.elapsed().as_secs_f64();
            let t2 = std::time::Instant::now();
            let vm = prog.run_with(crate::program::Runner::Vm).unwrap();
            let tv = t2.elapsed().as_secs_f64();
            let t3 = std::time::Instant::now();
            let nodes = prog.run().unwrap();
            let tr = t3.elapsed().as_secs_f64();
            assert!(crate::jit::prepare(&prog));
            let t4 = std::time::Instant::now();
            prog.run().unwrap();
            let tw = t4.elapsed().as_secs_f64();
            assert_eq!((nodes.rows.len(), vm.rows.len()), (native.rows.len(), native.rows.len()));
            eprintln!("{:<28} native {:>8.3} ms | VM {:>8.3} ms {:>5.2}x | JIT {:>8.3} ms {:>5.2}x (first run) | cached {:>8.3} ms {:>5.2}x | graph compile {:.3} ms | {} samples, {} instructions", format!("{source:?}"), tn * 1e3, tv * 1e3, tv / tn.max(1e-9), tr * 1e3, tr / tn.max(1e-9), tw * 1e3, tw / tn.max(1e-9), tc * 1e3, native.rows.len(), prog.code.len());
        }
    }
    /// Generation plus XYZ mapping, with prepared VM/JIT execution separated from the
    /// normal Advanced path (including graph-cache lookup). No drawing, GPU or disk I/O.
    #[test]
    #[ignore]
    fn generation_mode_performance() {
        let measure = |run: &mut dyn FnMut() -> Result<Dataset, String>, t: &Transform, expected: &Dataset, xyz: &[[f64; 3]]| {
            let started = std::time::Instant::now();
            let d = run().unwrap();
            let points = t.project(&d);
            std::hint::black_box((&d, &points));
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            assert_eq!(d.rows.len(), expected.rows.len());
            assert_eq!(d.faces, expected.faces);
            same(&points, xyz, "mode benchmark mapping");
            ms
        };
        for source in SOURCES.iter().copied().filter(|s| *s != Source::Null) {
            let mut builtin = View::default();
            select_source(&mut builtin, source);
            let expected = generate(&builtin.settings).unwrap();
            assert!(!expected.rows.is_empty());
            let xyz = builtin.transform.project(&expected);
            let native = measure(&mut || generate(&builtin.settings), &builtin.transform, &expected, &xyz);
            let mut simple = builtin.clone();
            assert!(set_gen_mode(&mut simple, GenMode::Simple));
            let simple_ms = measure(&mut || generate(&simple.settings), &simple.transform, &expected, &xyz);
            let mut advanced = builtin.clone();
            let start = std::time::Instant::now();
            assert!(set_gen_mode(&mut advanced, GenMode::Advanced));
            let program = crate::program::cached(advanced.settings.generator.as_ref().unwrap()).unwrap();
            assert!(crate::jit::prepare(&program));
            let prepare = start.elapsed().as_secs_f64() * 1000.0;
            let vm = measure(&mut || program.vm(None), &advanced.transform, &expected, &xyz);
            let jit = measure(&mut || crate::jit::run_cached(&program).expect("prepared JIT"), &advanced.transform, &expected, &xyz);
            let live = measure(&mut || generate(&advanced.settings), &advanced.transform, &expected, &xyz);
            eprintln!("MODE {source:?} native_ms={native:.3} simple_ms={simple_ms:.3} vm_ms={vm:.3} jit_ms={jit:.3} advanced_ms={live:.3} prepare_ms={prepare:.3} rows={}", expected.rows.len());
        }
    }
    #[test]
    fn generation_modes_round_trip() {
        let mut v = View::default();
        select_source(&mut v, Source::Julia);
        v.settings.resolution = 20;
        let native = generate(&v.settings).unwrap();
        assert_eq!(gen_mode(&v), GenMode::Builtin);
        assert!(set_gen_mode(&mut v, GenMode::Advanced));
        assert_eq!((gen_mode(&v), v.settings.source, v.settings.node_origin), (GenMode::Advanced, Source::Null, Some(Source::Julia)));
        let nodes = generate(&v.settings).unwrap();
        assert_eq!(nodes.rows.len(), native.rows.len());
        assert!(set_gen_mode(&mut v, GenMode::Simple));
        assert_eq!((gen_mode(&v), v.settings.source), (GenMode::Simple, Source::Julia));
        assert!(set_gen_mode(&mut v, GenMode::Builtin));
        assert_eq!((gen_mode(&v), v.settings.source), (GenMode::Builtin, Source::Julia));
        assert_eq!(generate(&v.settings).unwrap().rows.len(), native.rows.len());
    }
    #[test]
    fn bifurcation_program_matches_native_exactly() {
        let mut v = View::default();
        select_source(&mut v, Source::MandelbrotBifurcation);
        for (k, (res, steps, keep, bounds)) in [(24, 200, 16, [-2., 0.5, -1.25, 1.25]), (30, 300, 32, [-1.6, -0.6, -0.3, 0.3]), (20, 150, 8, [-0.9, 0.4, 0.2, 1.1])].into_iter().enumerate() {
            let mut s = v.settings.clone();
            s.resolution = res;
            s.steps = steps;
            s.bifurcation_samples = keep;
            s.bounds = bounds;
            check(&s, &format!("bifurcation case {k}"));
            let d = generate(&s).unwrap();
            eprintln!("bifurcation case {k}: {} samples, {} triangles, {} real-slice samples", d.rows.len(), d.faces.len(), d.rows.iter().filter(|r| r.status == "real bifurcation slice").count());
        }
    }
    #[test]
    fn every_source_as_a_source_node_matches_its_native_mapping() {
        let mut checked = vec![];
        for source in SOURCES.iter().copied().filter(|s| *s != Source::Null) {
            let mut v = View::default();
            select_source(&mut v, source);
            v.settings.resolution = v.settings.resolution.min(40);
            v.settings.steps = v.settings.steps.min(200);
            let Ok(d) = generate(&v.settings) else { continue };
            let g = crate::nodes::Graph::for_view(&v.transform, source);
            g.validate().unwrap();
            assert!(g.nodes.iter().any(|n| n.op == crate::nodes::Op::Source), "{source:?}");
            let (o, _) = g.evaluate(&d).unwrap();
            same(&o.xyz, &v.transform.project(&d), &format!("{source:?}"));
            checked.push(source);
        }
        assert_eq!(checked.len(), SOURCES.len() - 1, "every built-in source compared: {checked:?}");
    }
    #[test]
    fn original_view_retains_parameter_plane_when_camera_is_disabled() {
        let original = MandelbrotPreset::Original.view(&View::default());
        assert_eq!(original.transform.axes, [0, 1, 4]);
        assert_eq!(original.transform.scale, [1.; 3]);
        assert_eq!(original.settings.resolution, 160);
        assert_eq!(original.settings.steps, 180);
        let data = generate(&original.settings).unwrap();
        let points = original.visual.project(&data, &original.transform);
        let mut flat = original.clone();
        flat.three_d = false;
        flat.visual.dimensions = 2;
        for (row, p) in data.rows.iter().zip(points) {
            assert_eq!(p, [row.fields[0], row.fields[1], row.fields[4]]);
            let camera = visual::camera(p, &flat);
            assert_eq!(camera, [row.fields[0], row.fields[1], 0.]);
        }
    }
    #[test]
    fn export_coordinate_audit_samples() {
        let mut cases = vec![];
        for (resolution, steps) in [(160, 180), (240, 240)] {
            let mut view = MandelbrotPreset::Folded.view(&View::default());
            view.settings.resolution = resolution;
            view.settings.steps = steps;
            let data = generate(&view.settings).unwrap();
            let projected = view.visual.project(&data, &view.transform);
            for (row, p) in data.rows.iter().zip(&projected) {
                assert_eq!(*p, [row.fields[2], row.fields[3], row.fields[1]]);
            }
            let rows: Vec<_> = (0..128)
                .map(|i| {
                    let j = i * (data.rows.len() - 1) / 127;
                    let row = &data.rows[j];
                    serde_json::json!({"fields":row.fields,"status":row.status,"xyz":projected[j]})
                })
                .collect();
            cases.push(serde_json::json!({"resolution":resolution,"steps":steps,"rows":rows}));
        }
        let path = root().join("coordinate-audit");
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join("rust-samples.json"),
            serde_json::to_vec_pretty(&cases).unwrap(),
        )
        .unwrap();
    }
    #[test]
    fn presets_remove_stale_bulb_settings_and_axis_scale() {
        let mut old = View::default();
        old.settings.source = Source::Mandelbulb;
        old.settings.steps = 14;
        old.settings.resolution = 64;
        old.transform.scale[2] = 1. / 14.;
        old.transform.log = true;
        old.visual.nd_angle = 1.;
        old.visual.background = [20, 30, 40];
        let folded = MandelbrotPreset::Folded.view(&old);
        assert_eq!(folded.transform.axes, [2, 3, 1]);
        assert_eq!(folded.transform.scale, [1.; 3]);
        assert_eq!(folded.settings.steps, 240);
        assert_eq!(folded.settings.resolution, 240);
        assert_eq!(folded.visual.background, [20, 30, 40]);
        assert!(!folded.transform.log);
        assert_eq!(folded.visual.nd_angle, 0.);
        let classic = MandelbrotPreset::Classic.view(&old);
        assert!(!classic.three_d);
        assert_eq!(classic.visual.dimensions, 2);
        assert_eq!(classic.transform.color, 6);
    }
}

/// "Lace snowflake": the Koch snowflake drawn by the chaos game (7 copies, equal weights) in
/// icy blue, with density smoothing, framed whole and zoomable without limit.
pub fn lace_snowflake(v: &mut View) {
    select_source(v, Source::Mandelbrot);
    let mut s = crate::ifs::preset("Koch snowflake (7 copies)").unwrap();
    s.density = 150.;
    s.gamma = 1.4;
    s.background = [2, 4, 12];
    v.detail.ifs = Some(s);
    v.detail.raymarch = None;
    v.detail.lyapunov = None;
    v.detail.buddhabrot = None;
    v.detail.enabled = true;
    v.detail.center = ["0".into(), "0".into()];
    v.detail.set_log10_span(3.9f64.log10());
}
/// The node graph that computes `source` from a Null grid, value for value the same as the
/// native Mandelbrot / Julia source: Field re/im → Iterate (z*z + c, the native escape radius,
/// whole-iteration count) inside a labelled comment box, then `t`'s mapping wired to the
/// Iterate outputs that match each field (output re/im, magnitude, phase, iteration).
/// Mandelbrot: c = the sample, z₀ = 0. Julia: z₀ = the sample, c = the panel's parameter.
pub fn generator_graph(source: Source, s: &Settings) -> crate::nodes::Graph {
    generator_graph_for(source, s, &Transform::default())
}
pub fn generator_graph_for(source: Source, s: &Settings, t: &Transform) -> crate::nodes::Graph {
    node_generator(source, s, t).unwrap_or_else(|| crate::nodes::Graph::for_view(t, source))
}
/// Every built-in source can be built from nodes (the Null source is nodes already).
pub fn node_buildable(s: &Settings) -> bool {
    s.source != Source::Null
}
/// A source built from basic nodes: its node program (Loop / If blocks, maths, integers,
/// arrays, Emit) in a labelled comment box, and `t`'s mapping beside it reading the samples
/// the program emits. The program makes exactly the samples the native generator makes.
pub fn node_generator(source: Source, s: &Settings, t: &Transform) -> Option<crate::nodes::Graph> {
    use crate::nodes::{Comment, Graph};
    let s = Settings { source, ..s.clone() };
    let mut g = crate::programs::build(&s)?;
    let width = g.nodes.iter().map(|m| m.pos[0]).fold(0f32, f32::max) + 300.;
    let height = g.nodes.iter().map(|m| m.pos[1]).fold(0f32, f32::max) + 160.;
    let mapping = Graph::from_transform(t);
    let shift = g.next_id();
    for mut m in mapping.nodes {
        m.id += shift;
        m.pos[0] += width + 60.;
        g.nodes.push(m);
    }
    for mut l in mapping.links {
        l.from.0 += shift;
        l.to.0 += shift;
        g.links.push(l);
    }
    g.comments.push(Comment { id: 1, rect: [0., 0., width, height], title: format!("{} (node program)", source_name(source)), desc: "Basic nodes only: Loop / If blocks, maths, integers, arrays and Emit, compiled to FIR bytecode. Same samples as the built-in source. The mapping on the right reads them.".into(), color: [70, 110, 170] });
    if let Err(e) = g.validate() {
        eprintln!("node program for {source:?} does not validate: {e}");
        return None;
    }
    Some(g)
}
/// How a panel's samples are made: the built-in generator, the built-in generator as one
/// node with nodes after it (simple), or the full node program (advanced).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GenMode {
    Builtin,
    Simple,
    Advanced,
}
pub fn gen_mode(v: &View) -> GenMode {
    if v.settings.source == Source::Null && v.settings.node_origin.is_some() {
        GenMode::Advanced
    } else if v.transform.graph.enabled && v.transform.graph.nodes.iter().any(|n| n.op == crate::nodes::Op::Source) {
        GenMode::Simple
    } else {
        GenMode::Builtin
    }
}
/// Switch how panel `v` generates. Returns false when nothing changed.
pub fn set_gen_mode(v: &mut View, mode: GenMode) -> bool {
    let now = gen_mode(v);
    if now == mode {
        return false;
    }
    // Back to the built-in source first (from a node program).
    if now == GenMode::Advanced {
        if let Some(src) = v.settings.node_origin.take() {
            v.settings.source = src;
            v.settings.generator = None;
            v.transform.graph = Default::default();
        }
    }
    match mode {
        GenMode::Builtin => {
            v.transform.graph.enabled = false;
            true
        }
        GenMode::Simple => {
            v.transform.graph = crate::nodes::Graph::for_view(&v.transform, v.settings.source);
            v.transform.graph.enabled = true;
            true
        }
        GenMode::Advanced => open_as_nodes(v),
    }
}
/// Rebuild panel `v` from nodes (Null source + node generator), keeping its mapping.
pub fn open_as_nodes(v: &mut View) -> bool {
    match node_generator(v.settings.source, &v.settings, &v.transform) {
        Some(g) => {
            v.settings.generator = g.generator_part().map(Box::new);
            v.settings.node_origin = Some(v.settings.source);
            v.settings.source = Source::Null;
            v.transform.graph = g;
            true
        }
        None => false,
    }
}
