//! Workspace layout: a grid of cells, each showing one panel (or empty). Layout is independent of
//! panel settings — changing the grid, swapping cells or hiding a panel never alters a view.
use eframe::egui::{self, Rect, pos2, vec2};
use serde::{Deserialize, Serialize};

pub const MAX_COLS: usize = 4;
pub const MAX_ROWS: usize = 3;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Grid {
    pub cols: usize,
    pub rows: usize,
    /// Row-major panel index per cell.
    pub cells: Vec<Option<usize>>,
    pub col_weights: Vec<f32>,
    pub row_weights: Vec<f32>,
    /// Temporarily show one panel over the whole area (the grid is kept).
    pub maximized: Option<usize>,
}
impl Default for Grid {
    fn default() -> Self {
        Self::new(1, 1, &[0])
    }
}
/// Named presets offered in the toolbar: (label, cols, rows, tooltip).
pub const PRESETS: [(&str, usize, usize, &str); 7] = [
    ("1", 1, 1, "One view"),
    ("2", 2, 1, "Two side by side"),
    ("2v", 1, 2, "Two stacked"),
    ("3", 3, 1, "Three side by side"),
    ("4", 2, 2, "2 × 2 grid"),
    ("6", 3, 2, "3 × 2 grid"),
    ("8", 4, 2, "4 × 2 grid"),
];
impl Grid {
    pub fn new(cols: usize, rows: usize, panels: &[usize]) -> Self {
        let cols = cols.clamp(1, MAX_COLS);
        let rows = rows.clamp(1, MAX_ROWS);
        let mut cells = vec![None; cols * rows];
        for (c, p) in cells.iter_mut().zip(panels) {
            *c = Some(*p);
        }
        Self {
            cols,
            rows,
            cells,
            col_weights: vec![1.; cols],
            row_weights: vec![1.; rows],
            maximized: None,
        }
    }
    /// Layout for a configuration saved before layouts existed.
    pub fn legacy(panels: usize) -> Self {
        if panels >= 2 {
            Self::new(2, 1, &[0, 1])
        } else {
            Self::default()
        }
    }
    pub fn visible(&self) -> Vec<usize> {
        if let Some(m) = self.maximized {
            return vec![m];
        }
        self.cells.iter().flatten().copied().collect()
    }
    pub fn contains(&self, panel: usize) -> bool {
        self.cells.contains(&Some(panel))
    }
    /// Change the grid size, keeping visible panels in reading order, then filling new cells
    /// with hidden panels (in index order). Panels that no longer fit stay available.
    pub fn resize(&mut self, cols: usize, rows: usize, panel_count: usize) {
        let mut order: Vec<usize> = self.cells.iter().flatten().copied().collect();
        for p in 0..panel_count {
            if !order.contains(&p) {
                order.push(p);
            }
        }
        let maximized = self.maximized;
        *self = Self::new(cols, rows, &order);
        self.maximized = maximized.filter(|_| cols * rows == 1);
    }
    /// Move a panel to a cell; whatever was there takes the panel's old cell (or becomes hidden
    /// if the panel was not visible).
    pub fn place(&mut self, panel: usize, cell: usize) {
        if cell >= self.cells.len() {
            return;
        }
        let previous = self.cells.iter().position(|c| *c == Some(panel));
        let displaced = self.cells[cell];
        self.cells[cell] = Some(panel);
        if let Some(old) = previous {
            if old != cell {
                self.cells[old] = displaced;
            }
        }
    }
    pub fn clear_cell(&mut self, cell: usize) {
        if let Some(c) = self.cells.get_mut(cell) {
            *c = None;
        }
    }
    /// Keep the layout consistent after panel `removed` was deleted (indices above it shift).
    pub fn remove_panel(&mut self, removed: usize) {
        for c in &mut self.cells {
            *c = match *c {
                Some(p) if p == removed => None,
                Some(p) if p > removed => Some(p - 1),
                other => other,
            };
        }
        self.maximized = match self.maximized {
            Some(p) if p == removed => None,
            Some(p) if p > removed => Some(p - 1),
            other => other,
        };
    }
    /// Make sure `panel` is visible: use an empty cell, or grow the grid by one column/row.
    /// Returns true if the layout changed.
    pub fn reveal(&mut self, panel: usize, panel_count: usize) -> bool {
        if self.maximized.is_some_and(|m| m != panel) {
            self.maximized = None;
        }
        if self.contains(panel) {
            return false;
        }
        if let Some(i) = self.cells.iter().position(|c| c.is_none()) {
            self.cells[i] = Some(panel);
            return true;
        }
        let (cols, rows) = if self.cols < MAX_COLS && self.cols <= self.rows * 2 {
            (self.cols + 1, self.rows)
        } else if self.rows < MAX_ROWS {
            (self.cols, self.rows + 1)
        } else {
            // Full: replace the last cell.
            let last = self.cells.len() - 1;
            self.cells[last] = Some(panel);
            return true;
        };
        let mut order: Vec<usize> = self.cells.iter().flatten().copied().collect();
        order.push(panel);
        let _ = panel_count;
        *self = Self::new(cols, rows, &order);
        true
    }
    pub fn sanitize(&mut self, panel_count: usize) {
        self.cols = self.cols.clamp(1, MAX_COLS);
        self.rows = self.rows.clamp(1, MAX_ROWS);
        self.cells.resize(self.cols * self.rows, None);
        let mut seen = vec![false; panel_count];
        for c in &mut self.cells {
            if let Some(p) = *c {
                if p >= panel_count || seen[p] {
                    *c = None;
                } else {
                    seen[p] = true;
                }
            }
        }
        for w in [&mut self.col_weights, &mut self.row_weights] {
            w.retain(|x| x.is_finite() && *x > 0.);
        }
        self.col_weights.resize(self.cols, 1.);
        self.row_weights.resize(self.rows, 1.);
        self.col_weights.truncate(self.cols);
        self.row_weights.truncate(self.rows);
        if self.maximized.is_some_and(|m| m >= panel_count) {
            self.maximized = None;
        }
        if panel_count > 0 && self.cells.iter().all(|c| c.is_none()) && self.maximized.is_none() {
            self.cells[0] = Some(0);
        }
    }
    fn edges(weights: &[f32], start: f32, length: f32, gap: f32) -> Vec<(f32, f32)> {
        let total: f32 = weights.iter().sum::<f32>().max(1e-6);
        let usable = (length - gap * (weights.len() as f32 - 1.)).max(1.);
        let mut x = start;
        weights
            .iter()
            .map(|w| {
                let size = usable * w / total;
                let r = (x, x + size);
                x += size + gap;
                r
            })
            .collect()
    }
    /// Screen rectangle of each cell (row-major), honouring weights and a gap between cells.
    pub fn cell_rects(&self, area: Rect, gap: f32) -> Vec<Rect> {
        let xs = Self::edges(&self.col_weights, area.left(), area.width(), gap);
        let ys = Self::edges(&self.row_weights, area.top(), area.height(), gap);
        let mut out = Vec::with_capacity(self.cells.len());
        for (y0, y1) in &ys {
            for (x0, x1) in &xs {
                out.push(Rect::from_min_max(pos2(*x0, *y0), pos2(*x1, *y1)));
            }
        }
        out
    }
    /// (panel, rect) pairs to draw, taking maximisation into account.
    pub fn arrange(&self, area: Rect, gap: f32) -> Vec<(Option<usize>, Rect)> {
        if let Some(m) = self.maximized {
            return vec![(Some(m), area)];
        }
        self.cells
            .iter()
            .copied()
            .zip(self.cell_rects(area, gap))
            .collect()
    }
    /// Drag a column (`vertical`) or row divider by `delta` pixels in an area of `length`.
    pub fn drag_divider(&mut self, vertical: bool, index: usize, delta: f32, length: f32) {
        let weights = if vertical {
            &mut self.col_weights
        } else {
            &mut self.row_weights
        };
        if index + 1 >= weights.len() || length <= 1. {
            return;
        }
        let total: f32 = weights.iter().sum();
        let dw = delta / length * total;
        let pair = weights[index] + weights[index + 1];
        let min = pair * 0.12;
        let a = (weights[index] + dw).clamp(min, pair - min);
        weights[index] = a;
        weights[index + 1] = pair - a;
    }
    pub fn equalize(&mut self) {
        self.col_weights = vec![1.; self.cols];
        self.row_weights = vec![1.; self.rows];
    }
    pub fn label(&self) -> String {
        if let Some(p) = PRESETS
            .iter()
            .find(|p| p.1 == self.cols && p.2 == self.rows)
        {
            p.3.to_string()
        } else {
            format!("{} × {} grid", self.cols, self.rows)
        }
    }
}

/// Small grid icon painted inside a button.
pub fn grid_icon(
    ui: &mut egui::Ui,
    cols: usize,
    rows: usize,
    selected: bool,
    hint: &str,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(30., 22.), egui::Sense::click());
    let response = response.on_hover_text(hint);
    let visuals = ui.style().interact_selectable(&response, selected);
    ui.painter().rect_filled(
        rect,
        4.,
        if selected {
            crate::theme::ACCENT_DIM
        } else {
            visuals.weak_bg_fill
        },
    );
    let inner = rect.shrink2(vec2(6., 5.));
    let g = Grid::new(cols, rows, &[]);
    let color = if selected {
        egui::Color32::WHITE
    } else {
        visuals.fg_stroke.color
    };
    for r in g.cell_rects(inner, 1.5) {
        ui.painter().rect_stroke(
            r,
            1.,
            egui::Stroke::new(1., color),
            egui::StrokeKind::Inside,
        );
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resizing_keeps_panels_and_order() {
        let mut g = Grid::new(2, 1, &[0, 1]);
        g.resize(2, 2, 3);
        assert_eq!(g.cells, vec![Some(0), Some(1), Some(2), None]);
        g.place(2, 0);
        assert_eq!(g.cells, vec![Some(2), Some(1), Some(0), None]);
        // Shrinking hides panels without losing them; growing brings them back in order.
        g.resize(1, 1, 3);
        assert_eq!(g.visible(), vec![2]);
        g.resize(3, 1, 3);
        assert_eq!(g.cells, vec![Some(2), Some(0), Some(1)]);
    }
    #[test]
    fn removing_a_panel_shifts_indices_and_reveal_grows_the_grid() {
        let mut g = Grid::new(2, 1, &[0, 2]);
        g.remove_panel(1);
        assert_eq!(g.cells, vec![Some(0), Some(1)]);
        g.remove_panel(0);
        assert_eq!(g.cells, vec![None, Some(0)]);
        let mut g = Grid::new(1, 1, &[0]);
        assert!(g.reveal(1, 2));
        assert_eq!((g.cols, g.rows), (2, 1));
        assert!(g.contains(1) && g.contains(0));
        assert!(!g.reveal(1, 2));
    }
    #[test]
    fn rects_tile_the_area_and_dividers_respect_minimum_size() {
        let mut g = Grid::new(3, 2, &[0, 1, 2, 3, 4, 5]);
        let area = Rect::from_min_size(pos2(0., 0.), vec2(906., 406.));
        let r = g.cell_rects(area, 6.);
        assert_eq!(r.len(), 6);
        assert!((r[0].width() - 298.).abs() < 1e-3 && (r[2].right() - 906.).abs() < 1e-3);
        assert!((r[5].bottom() - 406.).abs() < 1e-3);
        g.drag_divider(true, 0, 10_000., 906.);
        let r = g.cell_rects(area, 6.);
        assert!(r[1].width() > 30., "neighbour keeps a minimum size");
        g.equalize();
        assert_eq!(g.col_weights, vec![1.; 3]);
        g.maximized = Some(4);
        assert_eq!(g.arrange(area, 6.), vec![(Some(4), area)]);
    }
    #[test]
    fn sanitize_repairs_damaged_layouts() {
        let mut g = Grid {
            cols: 9,
            rows: 0,
            cells: vec![Some(7), Some(1), Some(1)],
            col_weights: vec![f32::NAN],
            row_weights: vec![],
            maximized: Some(9),
        };
        g.sanitize(2);
        assert_eq!((g.cols, g.rows), (4, 1));
        assert_eq!(g.cells, vec![None, Some(1), None, None]);
        assert_eq!(g.col_weights.len(), 4);
        assert_eq!(g.maximized, None);
    }
}
