//! Render targets shared by PNG, MP4 and the preview cache: a list of panels placed side by
//! side, or the workspace grid as arranged (cells, weights and empty cells included).
use super::*;
use egui::ColorImage;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Target {
    /// These panels side by side, each rendered at the per-panel size.
    Panels(Vec<usize>),
    /// The grid as arranged, rendered at the overall size.
    Layout(layout::Grid),
}
impl Target {
    /// Legacy choice codes from the two-panel era: 0 = left, 1 = right, 2 = both.
    pub fn from_choice(choice: usize) -> Option<Self> {
        match choice {
            0 => Some(Self::Panels(vec![0])),
            1 => Some(Self::Panels(vec![1])),
            2 => Some(Self::Panels(vec![0, 1])),
            _ => None,
        }
    }
    pub fn panels(&self) -> Vec<usize> {
        match self {
            Self::Panels(p) => p.clone(),
            Self::Layout(g) => g.visible(),
        }
    }
    pub fn output_size(&self, size: [usize; 2]) -> [usize; 2] {
        match self {
            Self::Panels(p) => [size[0] * p.len().max(1), size[1]],
            Self::Layout(_) => size,
        }
    }
    pub fn validate(&self, panel_count: usize) -> Result<(), String> {
        let panels = self.panels();
        if panels.is_empty() {
            return Err("Nothing to render: choose at least one panel".into());
        }
        if let Some(p) = panels.iter().find(|p| **p >= panel_count) {
            return Err(format!("There is no panel {}", p + 1));
        }
        Ok(())
    }
    pub fn describe(&self, app: &App) -> String {
        match self {
            Self::Panels(p) if p.len() == 1 => app.panel_name(p[0]),
            Self::Panels(p) => format!("{} panels side by side", p.len()),
            Self::Layout(g) => format!("Layout as arranged ({})", g.label()),
        }
    }
}
pub fn check_video_size(out: [usize; 2]) -> Result<(), String> {
    if out.iter().any(|n| *n < 32 || n % 2 != 0) || out[0] > 7680 || out[1] > 4320 {
        return Err(format!(
            "Video frames must have even sides between 32 and 7680 × 4320 pixels (this target is {}×{})",
            out[0], out[1]
        ));
    }
    Ok(())
}
const EMPTY_CELL: Color32 = Color32::from_rgb(12, 13, 17);
/// Assemble a target image, asking `render(panel, size)` for each panel image.
pub fn compose(
    target: &Target,
    size: [usize; 2],
    mut render: impl FnMut(usize, [usize; 2]) -> Result<ColorImage, String>,
) -> Result<ColorImage, String> {
    match target {
        Target::Panels(panels) => {
            let mut images = Vec::with_capacity(panels.len());
            for p in panels {
                images.push(render(*p, size)?);
            }
            Ok(join_all(&images))
        }
        Target::Layout(grid) => {
            let [w, h] = size;
            let mut canvas = ColorImage::filled([w, h], EMPTY_CELL);
            let area = egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(w as f32, h as f32));
            for (panel, rect) in grid.arrange(area, 0.) {
                let x0 = (rect.left().round() as usize).min(w);
                let y0 = (rect.top().round() as usize).min(h);
                let x1 = (rect.right().round() as usize).min(w);
                let y1 = (rect.bottom().round() as usize).min(h);
                let (cw, ch) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
                let Some(p) = panel else { continue };
                if cw == 0 || ch == 0 {
                    continue;
                }
                let image = render(p, [cw, ch])?;
                let image = if image.size == [cw, ch] {
                    image
                } else {
                    resize(&image, [cw, ch])
                };
                for y in 0..ch {
                    let row = &image.pixels[y * cw..(y + 1) * cw];
                    canvas.pixels[(y0 + y) * w + x0..(y0 + y) * w + x0 + cw].copy_from_slice(row);
                }
            }
            Ok(canvas)
        }
    }
}
/// Nearest-neighbour resample (used only to fit a preview image into a cell).
pub fn resize(image: &ColorImage, size: [usize; 2]) -> ColorImage {
    let [w, h] = image.size;
    let [nw, nh] = size;
    if w == 0 || h == 0 {
        return ColorImage::filled(size, EMPTY_CELL);
    }
    let mut pixels = Vec::with_capacity(nw * nh);
    for y in 0..nh {
        for x in 0..nw {
            pixels.push(image.pixels[(y * h / nh).min(h - 1) * w + (x * w / nw).min(w - 1)]);
        }
    }
    ColorImage::new(size, pixels)
}

pub fn join_all(images: &[ColorImage]) -> ColorImage {
    let w: usize = images.iter().map(|i| i.size[0]).sum();
    let h = images.iter().map(|i| i.size[1]).max().unwrap_or(0);
    let mut pixels = vec![Color32::BLACK; w * h];
    let mut offset = 0;
    for image in images {
        for y in 0..image.size[1] {
            pixels[y * w + offset..y * w + offset + image.size[0]]
                .copy_from_slice(&image.pixels[y * image.size[0]..(y + 1) * image.size[0]]);
        }
        offset += image.size[0];
    }
    ColorImage::new([w, h], pixels)
}

impl App {
    /// A panel exactly as the viewport shows it (preview quality), at `size`.
    fn panel_png(&self, i: usize, size: [usize; 2]) -> Result<ColorImage, String> {
        if self.render_ui.follow_editor && self.render_ui.follow.panel == i {
            if let Some(image) = &self.render_ui.follow.image { return Ok(resize(image, size)); }
        }
        if self.experiment.views[i].visual.sphere.enabled {
            return timeline::panel_image(&self.experiment.views[i],size,&mut None,&std::sync::atomic::AtomicBool::new(false));
        }
        if let Some(entry) = self
            .timeline_runtime
            .disk_index
            .get(&self.experiment.timeline.frame)
        {
            if entry.signature == timeline::view_signature(&self.experiment.views)
                && !self
                    .timeline_runtime
                    .cache_frames
                    .contains_key(&self.experiment.timeline.frame)
            {
                let images = disk_cache::Store::load(entry)?;
                let image = images
                    .get(i)
                    .ok_or("Disk cache has no image for this panel")?;
                return Ok(resize(image, size));
            }
        }
        let p = self.panels.get(i).ok_or("No such panel")?;
        if let Some((key, images)) = self
            .timeline_runtime
            .cache_frames
            .get(&self.experiment.timeline.frame)
        {
            if *key == timeline::view_signature(&self.experiment.views) {
                if let Some(image) = images.get(i) {
                    return Ok(resize(image, size));
                }
            }
        }
        let view = &self.experiment.views[i];
        if view.detail.enabled && inspector::dense_applies(view)
        {
            return p
                .detail
                .rendered_image
                .as_ref()
                .map(|im| {
                    if im.size == size {
                        im.clone()
                    } else {
                        resize(im, size)
                    }
                })
                .ok_or(format!(
                    "Render a dense preview of {} first",
                    self.panel_name(i)
                ));
        }
        let cfg = p
            .computed
            .as_ref()
            .ok_or(format!("Generate {} first", self.panel_name(i)))?;
        if p.data.rows.is_empty() {
            return Err(format!("{} has no data", self.panel_name(i)));
        }
        let rect = egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(size[0] as f32, size[1] as f32));
        let mut rendered = view.clone();
        rendered.settings = cfg.clone();
        let mut buffer = render3d::Buffer::new(size[0], size[1], view.visual.background);
        let (_, items) = visual::scene(&p.data, cfg, &rendered, rect);
        buffer.draw(&items);
        buffer.apply_fog(view.visual.fog, view.visual.background);
        if self.experiment.overlay && i == 0 && self.panels.len() > 1 {
            for q in self.experiment.views[1]
                .visual
                .project(&self.panels[1].data, &self.experiment.views[1].transform)
            {
                if let Some(pt) = screen(q, &rendered, rect) {
                    let x = pt.x.round() as isize;
                    let y = pt.y.round() as isize;
                    if x >= 0 && y >= 0 && (x as usize) < size[0] && (y as usize) < size[1] {
                        buffer.image.pixels[y as usize * size[0] + x as usize] =
                            Color32::from_rgb(255, 160, 75);
                    }
                }
            }
        }
        Ok(buffer.image)
    }
    /// Save what the viewport shows. Panel targets use each panel's canvas size; the layout
    /// target uses the size of the whole viewport area.
    pub fn render_png(&self, target: &Target, path: &std::path::Path) -> Result<(), String> {
        target.validate(self.panel_count())?;
        let image = match target {
            Target::Panels(panels) => {
                let mut images = vec![];
                for &p in panels {
                    images.push(self.panel_png(p, self.panels[p].canvas)?);
                }
                join_all(&images)
            }
            Target::Layout(_) => {
                let r = self.viewport_rect;
                let size = if r.is_positive() {
                    [
                        r.width().round().max(32.) as usize,
                        r.height().round().max(32.) as usize,
                    ]
                } else {
                    [1280, 720]
                };
                compose(target, size, |p, s| self.panel_png(p, s))?
            }
        };
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        bookmarks::save_png(&image, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn panel_targets_and_layout_composition() {
        let mut app = App::default();
        app.duplicate_panel(0).unwrap();
        app.panels[0].canvas = [32, 24];
        app.panels[1].canvas = [40, 24];
        for i in 0..2 {
            let mut c = app.experiment.views[i].settings.clone();
            c.resolution = 16;
            app.experiment.views[i].settings = c.clone();
            app.panels[i].data = generate(&c).unwrap();
            app.panels[i].computed = Some(c);
        }
        let dir = root().join("test-smoke/png-menu");
        for (choice, size) in [(0, (32, 24)), (1, (40, 24)), (2, (72, 24))] {
            let path = dir.join(format!("{choice}.png"));
            app.render_png(&Target::from_choice(choice).unwrap(), &path)
                .unwrap();
            let image = image::open(path).unwrap();
            assert_eq!((image.width(), image.height()), size);
        }
        assert!(
            app.render_png(&Target::Panels(vec![5]), &dir.join("x.png"))
                .is_err()
        );
        app.experiment.views[0].detail.enabled = true;
        assert!(app.panel_png(0, [2, 1]).is_err());
        app.panels[0].detail.rendered_image =
            Some(ColorImage::new([2, 1], vec![Color32::RED, Color32::BLUE]));
        assert_eq!(
            app.panel_png(0, [2, 1]).unwrap().pixels,
            [Color32::RED, Color32::BLUE]
        );
        // Layout composition places each panel in its cell and leaves empty cells dark.
        let grid = layout::Grid::new(2, 2, &[1, 0]);
        let red = |_: usize, s: [usize; 2]| Ok(ColorImage::filled(s, Color32::RED));
        let image = compose(&Target::Layout(grid.clone()), [40, 20], red).unwrap();
        assert_eq!(image.size, [40, 20]);
        assert_eq!(image.pixels[0], Color32::RED);
        assert_eq!(
            image.pixels[15 * 40 + 30],
            EMPTY_CELL,
            "bottom-right cell is empty"
        );
        let mut asked = vec![];
        compose(&Target::Layout(grid), [41, 21], |p, s| {
            asked.push((p, s));
            Ok(ColorImage::filled(s, Color32::RED))
        })
        .unwrap();
        assert_eq!(asked.len(), 2);
        assert_eq!(
            asked.iter().map(|a| a.1[0]).sum::<usize>(),
            41,
            "cells tile the width exactly"
        );
        assert!(check_video_size([1281, 720]).is_err() && check_video_size([1280, 720]).is_ok());
    }
}
