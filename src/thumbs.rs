//! Thumbnail cache shared by the Storage and Content views: images are decoded and shrunk on
//! background threads (videos: their first frame through ffmpeg, called directly, never via a
//! shell), uploaded once, and kept by path and modification time.
use crate::*;
use std::collections::HashMap;
use std::sync::mpsc;
use std::time::SystemTime;

/// Longest side of a cached thumbnail, in pixels.
pub const SIZE: u32 = 320;
/// At most this many decodes at once.
const PARALLEL: usize = 4;

enum Slot {
    Loading,
    Ready(egui::TextureHandle),
    Failed,
}
#[derive(Default)]
pub struct Cache {
    slots: HashMap<PathBuf, (Option<SystemTime>, Slot)>,
    rx: Option<mpsc::Receiver<(PathBuf, Option<egui::ColorImage>)>>,
    tx: Option<mpsc::Sender<(PathBuf, Option<egui::ColorImage>)>>,
    busy: usize,
}
pub fn is_image(p: &std::path::Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "bmp" | "webp"))
}
pub fn is_video(p: &std::path::Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "mp4" | "mov" | "webm" | "mkv"))
}
fn shrink(img: image::DynamicImage) -> egui::ColorImage {
    let img = img.thumbnail(SIZE, SIZE).to_rgba8();
    egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw())
}
fn decode(p: &std::path::Path) -> Option<egui::ColorImage> {
    if is_image(p) {
        return image::open(p).ok().map(shrink);
    }
    if is_video(p) {
        // First frame as PNG on stdout. The path is one argument; no shell is involved.
        let out = crate::console::quiet_command("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(p)
            .args(["-frames:v", "1", "-vf", &format!("scale={SIZE}:-2"), "-f", "image2pipe", "-vcodec", "png", "-"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        return image::load_from_memory(&out.stdout).ok().map(shrink);
    }
    None
}
impl Cache {
    /// The thumbnail for `path` if ready; starts loading it otherwise (call every frame).
    pub fn get(&mut self, ctx: &egui::Context, path: &std::path::Path) -> Option<egui::TextureHandle> {
        if self.tx.is_none() {
            let (tx, rx) = mpsc::channel();
            self.tx = Some(tx);
            self.rx = Some(rx);
        }
        // Collect finished decodes.
        if let Some(rx) = &self.rx {
            while let Ok((p, img)) = rx.try_recv() {
                self.busy = self.busy.saturating_sub(1);
                let slot = match img {
                    Some(img) => Slot::Ready(ctx.load_texture(format!("thumb:{}", p.display()), img, egui::TextureOptions::LINEAR)),
                    None => Slot::Failed,
                };
                if let Some(s) = self.slots.get_mut(&p) {
                    s.1 = slot;
                }
            }
        }
        let modified = fs::metadata(path).and_then(|m| m.modified()).ok();
        match self.slots.get(path) {
            Some((m, Slot::Ready(t))) if *m == modified => return Some(t.clone()),
            Some((m, Slot::Loading | Slot::Failed)) if *m == modified => {
                if matches!(self.slots.get(path), Some((_, Slot::Loading))) {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                }
                return None;
            }
            _ => {}
        }
        if self.busy >= PARALLEL {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return None;
        }
        self.busy += 1;
        self.slots.insert(path.to_path_buf(), (modified, Slot::Loading));
        let (tx, p) = (self.tx.clone().unwrap(), path.to_path_buf());
        std::thread::spawn(move || {
            let img = decode(&p);
            let _ = tx.send((p, img));
        });
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        None
    }
    /// Forget everything (e.g. after files were deleted).
    pub fn clear(&mut self) {
        self.slots.clear();
    }
}
/// Draw `tex` fitted into `rect` (letterboxed).
pub fn paint_fit(painter: &egui::Painter, rect: egui::Rect, tex: &egui::TextureHandle) {
    let s = tex.size_vec2();
    let k = (rect.width() / s.x).min(rect.height() / s.y);
    let r = egui::Rect::from_center_size(rect.center(), s * k);
    painter.image(tex.id(), r, egui::Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.)), egui::Color32::WHITE);
}
