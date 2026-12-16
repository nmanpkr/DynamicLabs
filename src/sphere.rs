//! An equirectangular 2-D picture viewed from the centre of an enclosing sphere.
use eframe::egui::{self, Color32, ColorImage, Pos2, Rect};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Camera {
    pub enabled: bool,
    pub yaw: f64,
    pub pitch: f64,
    pub fov: f64,
}
impl Default for Camera {
    fn default() -> Self { Self { enabled: false, yaw: 0., pitch: 0., fov: 90. } }
}
impl Camera {
    pub fn valid(&self) -> bool { self.yaw.is_finite() && self.pitch.is_finite() && self.pitch.abs() <= std::f64::consts::FRAC_PI_2 && self.fov.is_finite() && (15. ..=140.).contains(&self.fov) }
    /// Perspective ray -> longitude/latitude. Image centre faces the initial camera.
    pub fn uv(&self, x: f64, y: f64, aspect: f64) -> [f64; 2] {
        let scale = (self.fov.to_radians() / 2.).tan();
        let (rx, ry, rz) = (x * scale * aspect, y * scale, 1.);
        let (sp, cp) = self.pitch.sin_cos();
        let (sy, cy) = self.yaw.sin_cos();
        let (yy, zz) = (ry * cp + rz * sp, rz * cp - ry * sp);
        let (xx, zz) = (rx * cy + zz * sy, zz * cy - rx * sy);
        let len = (xx*xx + yy*yy + zz*zz).sqrt();
        [0.5 + xx.atan2(zz) / std::f64::consts::TAU, 0.5 - (yy / len).clamp(-1.,1.).asin() / std::f64::consts::PI]
    }
}
pub fn controls(ui: &mut egui::Ui, c: &mut Camera) {
    ui.checkbox(&mut c.enabled, "Inside sphere (2D panorama)");
    if c.enabled {
        ui.label("Drag to look · W/S or wheel: zoom into fractal · A/D turn · Q/E look up/down");
        ui.add(egui::Slider::new(&mut c.fov,15. ..=140.).text("Field of view"));
        if ui.button("Centre sphere view").clicked() { *c = Camera { enabled: true, ..Default::default() }; }
        ui.small("Pixel fractals are sampled for every screen pixel. Zoom follows your viewing direction and reveals new detail; field of view controls the lens separately.");
    }
}
pub fn input(ctx: &egui::Context, response: &egui::Response, c: &mut Camera) -> f64 {
    let mut zoom=1.;
    if response.dragged() {
        let delta = ctx.input(|i| i.pointer.delta());
        c.yaw -= delta.x as f64 * 0.005;
        c.pitch += delta.y as f64 * 0.005;
    }
    if (response.hovered() || response.contains_pointer()) && !ctx.egui_wants_keyboard_input() {
        let moving = ctx.input(|i| {
            let dt = i.stable_dt.clamp(0.,0.05) as f64;
            let key = |k| i.key_down(k) as i32;
            c.yaw += (key(egui::Key::D)-key(egui::Key::A)) as f64 * dt;
            c.pitch += (key(egui::Key::E)-key(egui::Key::Q)) as f64 * dt;
            zoom = (((key(egui::Key::S)-key(egui::Key::W)) as f64 * dt) - i.smooth_scroll_delta.y as f64 * 0.003).exp();
            [egui::Key::W,egui::Key::A,egui::Key::S,egui::Key::D,egui::Key::Q,egui::Key::E].iter().any(|k|i.key_down(*k))
        });
        if moving { ctx.request_repaint(); }
    }
    c.yaw = c.yaw.rem_euclid(std::f64::consts::TAU);
    c.pitch = c.pitch.clamp(-std::f64::consts::FRAC_PI_2 + 0.001,std::f64::consts::FRAC_PI_2 - 0.001);
    c.fov = c.fov.clamp(15.,140.);
    zoom
}
pub fn zoom_fractal(view:&mut crate::View,factor:f64)->Result<(),String> {
    let uv=view.visual.sphere.uv(0.,0.,1.);
    view.detail.zoom(factor,[uv[0]-0.5,(0.5-uv[1])*0.5])?;
    if crate::sieves::applies(view.settings.source) {
        let base=if view.settings.source==crate::Source::SierpinskiTriangle {2f64} else {3f64};
        let depth=(4.+((1.5f64.log10()-view.detail.log10_span())/base.log10()).max(0.)).ceil() as usize;
        view.detail.iterations=view.detail.iterations.max(depth).min(24);
    } else if view.detail.flight_auto_iterations {
        view.detail.iterations=view.detail.iterations.max((700.+(-view.detail.log10_span()).max(0.)*400.) as usize).min(crate::detail::MAX_ITERATIONS);
    }
    Ok(())
}
pub fn request(c:&crate::detail::Config,size:[usize;2],source:crate::Source,julia:[f64;2],samples:usize,camera:&Camera)->crate::detail::Request {
    let mut req=crate::detail::request(c,size,source,julia,samples);
    req.sphere=camera.enabled.then(||camera.clone());
    req
}
pub fn texture_options() -> egui::TextureOptions {
    egui::TextureOptions { wrap_mode: egui::TextureWrapMode::Repeat, ..egui::TextureOptions::LINEAR }
}
pub fn paint(painter: &egui::Painter, rect: Rect, texture: egui::TextureId, c: &Camera) {
    let mut mesh = egui::Mesh::with_texture(texture);
    let aspect = rect.width() as f64 / rect.height().max(1.) as f64;
    let (nx, ny) = (100, 64);
    for y in 0..ny { for x in 0..nx {
        let points = [[x,y],[x+1,y],[x+1,y+1],[x,y+1]];
        let mut uv = points.map(|[x,y]| c.uv(x as f64 / nx as f64 * 2. - 1.,1. - y as f64 / ny as f64 * 2.,aspect));
        let lo = uv.iter().map(|p|p[0]).fold(f64::INFINITY,f64::min);
        let hi = uv.iter().map(|p|p[0]).fold(f64::NEG_INFINITY,f64::max);
        if hi-lo > 0.5 { for p in &mut uv { if p[0] < 0.5 { p[0] += 1.; } } }
        let base = mesh.vertices.len() as u32;
        for (j,[x,y]) in points.iter().enumerate() {
            mesh.vertices.push(egui::epaint::Vertex { pos: Pos2::new(rect.left()+*x as f32/nx as f32*rect.width(),rect.top()+*y as f32/ny as f32*rect.height()), uv: Pos2::new(uv[j][0] as f32,uv[j][1] as f32), color: Color32::WHITE });
        }
        mesh.indices.extend([base,base+1,base+2,base,base+2,base+3]);
    } }
    painter.add(egui::Shape::mesh(mesh));
}
pub fn project(image: &ColorImage, c: &Camera, size: [usize;2]) -> ColorImage {
    let [w,h] = size;
    let [sw,sh] = image.size;
    let mut pixels = Vec::with_capacity(w*h);
    for y in 0..h { for x in 0..w {
        let uv = c.uv((x as f64+0.5)/w as f64*2.-1.,1.-(y as f64+0.5)/h as f64*2.,w as f64/h as f64);
        let sx = uv[0].rem_euclid(1.)*sw as f64-0.5;
        let sy = (uv[1]*sh as f64-0.5).clamp(0.,(sh-1) as f64);
        let (ix,iy) = (sx.floor() as isize,sy.floor() as usize);
        let (tx,ty) = (sx-sx.floor(),sy-sy.floor());
        let at = |dx:isize,dy:usize|image.pixels[(iy+dy).min(sh-1)*sw+(ix+dx).rem_euclid(sw as isize) as usize];
        let cs = [at(0,0),at(1,0),at(0,1),at(1,1)];
        let weights = [(1.-tx)*(1.-ty),tx*(1.-ty),(1.-tx)*ty,tx*ty];
        let mut rgb = [0.;3];
        for (p,k) in cs.iter().zip(weights) { rgb[0]+=p.r() as f64*k; rgb[1]+=p.g() as f64*k; rgb[2]+=p.b() as f64*k; }
        pixels.push(Color32::from_rgb(rgb[0].round() as u8,rgb[1].round() as u8,rgb[2].round() as u8));
    } }
    ColorImage::new(size,pixels)
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn perspective_rays_wrap_and_look_up() {
        let mut c=Camera::default(); assert_eq!(c.uv(0.,0.,1.),[0.5,0.5]);
        c.yaw=std::f64::consts::FRAC_PI_2; assert!((c.uv(0.,0.,1.)[0]-0.75).abs()<1e-12);
        c.pitch=0.5; assert!(c.uv(0.,0.,1.)[1]<0.5);
        let image=ColorImage::filled([16,8],Color32::RED);
        assert!(project(&image,&c,[32,24]).pixels.iter().all(|p|*p==Color32::RED));
        assert!(!Camera { fov:f64::NAN,..Default::default() }.valid());
    }
    #[test] fn sphere_camera_persists_and_export_projects_the_flat_source() {
        let mut v=crate::View::default();
        crate::presets::select_source(&mut v,crate::Source::SierpinskiCarpet);
        v.detail.supersample=1;
        let stop=std::sync::atomic::AtomicBool::new(false);
        v.visual.sphere=Camera {enabled:true,yaw:0.2,pitch:0.1,fov:95.};
        let restored:crate::View=serde_json::from_str(&serde_json::to_string(&v).unwrap()).unwrap();
        assert!(restored.visual.sphere.enabled); assert_eq!(restored.visual.sphere.fov,95.);
        let inside=crate::timeline::panel_image(&restored,[64,48],&mut None,&stop).unwrap();
        let direct=crate::detail::render(request(&restored.detail,[64,48],restored.settings.source,restored.settings.c,1,&restored.visual.sphere),&stop,&std::sync::atomic::AtomicUsize::new(0)).unwrap();
        assert!(inside.pixels==direct.image.pixels,"sphere exports must use direct fractal samples");
        assert_eq!(inside.size,[64,48]);
    }
    #[test] fn hovered_wasd_changes_sphere_camera() {
        let ctx=egui::Context::default();
        let mut c=Camera {enabled:true,..Default::default()};
        let _=ctx.run_ui(Default::default(),|ui| {
            ui.interact(Rect::from_min_size(Pos2::ZERO,egui::vec2(200.,200.)),egui::Id::new("sphere-input-test"),egui::Sense::click_and_drag());
        });
        let mut raw=egui::RawInput::default();
        raw.events.push(egui::Event::PointerMoved(Pos2::new(50.,50.)));
        for key in [egui::Key::W,egui::Key::D] {
            raw.events.push(egui::Event::Key {key,physical_key:None,pressed:true,repeat:false,modifiers:Default::default()});
        }
        let mut zoom=1.;
        let _=ctx.run_ui(raw,|ui| {
            let response=ui.interact(Rect::from_min_size(Pos2::ZERO,egui::vec2(200.,200.)),egui::Id::new("sphere-input-test"),egui::Sense::click_and_drag());
            zoom=input(&ctx,&response,&mut c);
        });
        assert!(zoom<1.); assert_eq!(c.fov,90.); assert!(c.yaw>0.);
    }
    #[test] fn repeated_real_zoom_preserves_look_point_and_reveals_subpixel_detail() {
        let mut v=crate::View::default(); v.detail.enabled=true;
        v.visual.sphere=Camera {enabled:true,yaw:0.8,pitch:0.35,fov:15.};
        let before=request(&v.detail,[320,180],v.settings.source,v.settings.c,1,&v.visual.sphere).coordinate(160.,90.).unwrap();
        let initial=v.detail.log10_span();
        for _ in 0..50 { zoom_fractal(&mut v,0.8).unwrap(); }
        assert!((v.detail.log10_span()-(initial+50.*0.8f64.log10())).abs()<1e-10);
        let after=request(&v.detail,[320,180],v.settings.source,v.settings.c,1,&v.visual.sphere).coordinate(160.,90.).unwrap();
        for axis in 0..2 { assert!((before[axis].value()-after[axis].value()).abs()<1e-14); }
        assert_eq!(v.visual.sphere.fov,15.);
        assert!(v.detail.iterations>700);
    }
}
