//! Pure canvas layout math: camera transform, fit/center, hit testing, snap,
//! directional focus, clusters and the minimap mapping. No rendering here.

use tadd_proto::{Camera, PaneInfo};

pub const ZOOM_STEPS: [f32; 12] =
    [0.25, 0.33, 0.5, 0.67, 0.8, 1.0, 1.25, 1.5, 2.0, 2.5, 3.0, 4.0];
pub const ZOOM_MIN: f32 = 0.25;
pub const ZOOM_MAX: f32 = 4.0;
pub const OVERVIEW_ZOOM: f32 = 0.6;
pub const MIN_COLS: u16 = 20;
pub const MIN_ROWS: u16 = 5;
pub const HUD_H: u32 = 28;
pub const MINIMAP_W: u32 = 180;
pub const MINIMAP_H: u32 = 120;
pub const MINIMAP_MARGIN: u32 = 12;
/// Fit-all keeps a generous margin (28% each side) so the world breathes and
/// the fit lands in the overview regime (zoom < 0.6) for the demo world.
pub const FIT_ALL_PAD: f32 = 0.28;

/// Screen pixel rectangle (may have negative origin before clipping).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x as f32
            && px < self.right() as f32
            && py >= self.y as f32
            && py < self.bottom() as f32
    }
    pub fn contains_i(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }
    pub fn union(&self, o: &Rect) -> Rect {
        let x = self.x.min(o.x);
        let y = self.y.min(o.y);
        let r = self.right().max(o.right());
        let b = self.bottom().max(o.bottom());
        Rect { x, y, w: r - x, h: b - y }
    }
}

/// Screen cell size in pixels for a zoom factor.
pub fn cell_px(cell: u32, zoom: f32) -> u32 {
    let z = if zoom.is_finite() && zoom > 0.0 { zoom } else { 1.0 };
    ((cell as f32 * z).round() as i64).max(1) as u32
}

/// Font pixel size for a zoom factor: clamp(round(base * zoom), 6, 96).
pub fn font_px(base_px: f32, zoom: f32) -> u32 {
    let z = if zoom.is_finite() && zoom > 0.0 { zoom } else { 1.0 };
    (base_px * z).round().clamp(6.0, 96.0) as u32
}

/// Affine world<->screen view for a window size, base cell metrics and camera.
#[derive(Debug, Clone, Copy)]
pub struct View {
    pub w: u32,
    pub h: u32,
    /// Base cell metrics at zoom 1.0 (font at the configured base size).
    pub cell_w: u32,
    pub cell_h: u32,
    /// Base font pixel size at zoom 1.0.
    pub base_px: f32,
    pub cam: Camera,
}

impl View {
    pub fn new(w: u32, h: u32, cell_w: u32, cell_h: u32, base_px: f32, cam: Camera) -> View {
        View { w, h, cell_w, cell_h, base_px, cam }
    }
    pub fn cpx(&self) -> u32 {
        cell_px(self.cell_w, self.cam.zoom)
    }
    pub fn cpy(&self) -> u32 {
        cell_px(self.cell_h, self.cam.zoom)
    }
    pub fn font_px(&self) -> u32 {
        font_px(self.base_px, self.cam.zoom)
    }
    /// World cell coordinates -> screen pixels. The canvas viewport starts below
    /// the HUD (`HUD_H` px) and reserves one world row for the pane title bar, so
    /// a pane placed at `y = 0` has its title at world row `-1` visible right
    /// under the HUD.
    pub fn world_to_screen(&self, wx: f32, wy: f32) -> (f32, f32) {
        let cpx = self.cpx() as f32;
        let cpy = self.cpy() as f32;
        (
            ((wx - self.cam.x) * cpx).round(),
            (HUD_H as f32 + (wy - self.cam.y + 1.0) * cpy).round(),
        )
    }
    /// Screen pixels -> world cell coordinates (inverse of `world_to_screen`).
    pub fn screen_to_world(&self, sx: f32, sy: f32) -> (f32, f32) {
        let cpx = self.cpx() as f32;
        let cpy = self.cpy() as f32;
        (
            self.cam.x + sx / cpx,
            self.cam.y - 1.0 + (sy - HUD_H as f32) / cpy,
        )
    }
    pub fn pane_title_rect(&self, p: &PaneInfo) -> Rect {
        let (x, y) = self.world_to_screen(p.x as f32, (p.y - 1) as f32);
        Rect::new(x as i32, y as i32, (p.cols as u32 * self.cpx()).max(1) as i32, self.cpy() as i32)
    }
    pub fn pane_body_rect(&self, p: &PaneInfo) -> Rect {
        let (x, y) = self.world_to_screen(p.x as f32, p.y as f32);
        Rect::new(x as i32, y as i32, (p.cols as u32 * self.cpx()).max(1) as i32, (p.rows as u32 * self.cpy()).max(1) as i32)
    }
    pub fn pane_full_rect(&self, p: &PaneInfo) -> Rect {
        self.pane_title_rect(p).union(&self.pane_body_rect(p))
    }
    pub fn is_overview(&self) -> bool {
        self.cam.zoom < OVERVIEW_ZOOM
    }
}

fn world_bbox(panes: &[PaneInfo]) -> Option<(f32, f32, f32, f32)> {
    let mut it = panes.iter();
    let first = it.next()?;
    let mut x0 = first.x as f32;
    let mut y0 = (first.y - 1) as f32;
    let mut x1 = (first.x + first.cols as i32) as f32;
    let mut y1 = (first.y + first.rows as i32) as f32;
    for p in it {
        x0 = x0.min(p.x as f32);
        y0 = y0.min((p.y - 1) as f32);
        x1 = x1.max((p.x + p.cols as i32) as f32);
        y1 = y1.max((p.y + p.rows as i32) as f32);
    }
    Some((x0, y0, x1, y1))
}

/// Camera that puts world cell `(wx, wy)` at the center of the canvas area
/// below the HUD at the given zoom.
pub fn center_camera_on(
    wx: f32,
    wy: f32,
    w: u32,
    h: u32,
    cell_w: u32,
    cell_h: u32,
    zoom: f32,
) -> Camera {
    let zoom = clamp_zoom(zoom);
    let cpx = cell_px(cell_w, zoom) as f32;
    let cpy = cell_px(cell_h, zoom) as f32;
    let sx = w as f32 / 2.0;
    let sy = HUD_H as f32 + (h.saturating_sub(HUD_H)) as f32 / 2.0;
    Camera { x: wx - sx / cpx, y: wy + 1.0 - (sy - HUD_H as f32) / cpy, zoom }
}

pub fn clamp_zoom(z: f32) -> f32 {
    if z.is_finite() {
        z.clamp(ZOOM_MIN, ZOOM_MAX)
    } else {
        1.0
    }
}

/// Fit every pane (with its title row) into the window with generous padding.
pub fn fit_all(panes: &[PaneInfo], w: u32, h: u32, cell_w: u32, cell_h: u32) -> Camera {
    let Some((x0, y0, x1, y1)) = world_bbox(panes) else {
        return Camera::default();
    };
    let bw = (x1 - x0).max(1.0);
    let bh = (y1 - y0).max(1.0);
    let avail_w = w as f32 * (1.0 - 2.0 * FIT_ALL_PAD);
    let avail_h = h.saturating_sub(HUD_H) as f32 * (1.0 - 2.0 * FIT_ALL_PAD);
    let zoom = (avail_w / (bw * cell_w as f32))
        .min(avail_h / (bh * cell_h as f32));
    let zoom = clamp_zoom(zoom);
    center_camera_on((x0 + x1) / 2.0, (y0 + y1) / 2.0, w, h, cell_w, cell_h, zoom)
}

/// Fit one pane (body + title row) into the window, centered, used by present.
pub fn fit_pane(pane: &PaneInfo, w: u32, h: u32, cell_w: u32, cell_h: u32) -> Camera {
    fit_pane_margin(pane, w, h, cell_w, cell_h, 16.0)
}

pub fn fit_pane_margin(
    pane: &PaneInfo,
    w: u32,
    h: u32,
    cell_w: u32,
    cell_h: u32,
    margin: f32,
) -> Camera {
    let pw = (pane.cols as f32 * cell_w as f32).max(1.0);
    let ph = ((pane.rows as f32 + 1.0) * cell_h as f32).max(1.0);
    let avail_w = (w as f32 - 2.0 * margin).max(1.0);
    let avail_h = (h.saturating_sub(HUD_H) as f32 - 2.0 * margin).max(1.0);
    let zoom = clamp_zoom((avail_w / pw).min(avail_h / ph));
    let cx = pane.x as f32 + pane.cols as f32 / 2.0;
    let cy = (pane.y - 1) as f32 + (pane.rows as f32 + 1.0) / 2.0;
    center_camera_on(cx, cy, w, h, cell_w, cell_h, zoom)
}

/// Center the camera on a pane at its current zoom.
pub fn center_on_pane(pane: &PaneInfo, w: u32, h: u32, cell_w: u32, cell_h: u32, zoom: f32) -> Camera {
    let cx = pane.x as f32 + pane.cols as f32 / 2.0;
    let cy = (pane.y - 1) as f32 + (pane.rows as f32 + 1.0) / 2.0;
    center_camera_on(cx, cy, w, h, cell_w, cell_h, zoom)
}

/// Change zoom keeping the world point under screen pixel `(sx, sy)` fixed.
pub fn zoom_at(cam: Camera, sx: f32, sy: f32, new_zoom: f32, cell_w: u32, cell_h: u32) -> Camera {
    let new_zoom = clamp_zoom(new_zoom);
    let cpx = cell_px(cell_w, cam.zoom) as f32;
    let cpy = cell_px(cell_h, cam.zoom) as f32;
    let wx = cam.x + sx / cpx;
    let wy = cam.y - 1.0 + (sy - HUD_H as f32) / cpy;
    let ncpx = cell_px(cell_w, new_zoom) as f32;
    let ncpy = cell_px(cell_h, new_zoom) as f32;
    Camera { x: wx - sx / ncpx, y: wy + 1.0 - (sy - HUD_H as f32) / ncpy, zoom: new_zoom }
}

/// Change zoom keeping the canvas-area center fixed.
pub fn zoom_center(cam: Camera, w: u32, h: u32, cell_w: u32, cell_h: u32, new_zoom: f32) -> Camera {
    let sx = w as f32 / 2.0;
    let sy = HUD_H as f32 + h.saturating_sub(HUD_H) as f32 / 2.0;
    zoom_at(cam, sx, sy, new_zoom, cell_w, cell_h)
}

/// Next/previous discrete zoom step from `ZOOM_STEPS` (dir +1 / -1).
pub fn next_zoom_step(cur: f32, dir: i32) -> f32 {
    if dir >= 0 {
        for &s in ZOOM_STEPS.iter() {
            if s > cur + 0.001 {
                return s;
            }
        }
        ZOOM_STEPS[ZOOM_STEPS.len() - 1]
    } else {
        for &s in ZOOM_STEPS.iter().rev() {
            if s < cur - 0.001 {
                return s;
            }
        }
        ZOOM_STEPS[0]
    }
}

pub fn snap_cell(v: f32) -> i32 {
    v.round() as i32
}

/// Clamp geometry to minimum pane dimensions.
pub fn clamp_geometry(cols: u16, rows: u16) -> (u16, u16) {
    (cols.max(MIN_COLS), rows.max(MIN_ROWS))
}

/// One cell of the pane resize area.
pub fn edge_px(view: &View) -> (i32, i32) {
    ((view.cpx() as i32).max(2), (view.cpy() as i32).max(2))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Empty,
    Hud,
    Minimap,
    Title(u32),
    Body(u32),
    EdgeRight(u32),
    EdgeBottom(u32),
    Corner(u32),
}

/// Hit test panes (focus on top, then reverse world order), HUD and minimap.
pub fn hit_test(view: &View, panes: &[PaneInfo], focus: Option<u32>, mx: f32, my: f32) -> Hit {
    if my < HUD_H as f32 && my >= 0.0 && mx >= 0.0 && mx < view.w as f32 {
        return Hit::Hud;
    }
    let mm = minimap_rect(view.w, view.h);
    if mm.contains(mx, my) {
        return Hit::Minimap;
    }
    // Draw order: non-focused panes in world order, focused last (on top).
    let mut order: Vec<&PaneInfo> = panes.iter().filter(|p| Some(p.id) != focus).collect();
    if let Some(f) = focus {
        if let Some(p) = panes.iter().find(|p| p.id == f) {
            order.push(p);
        }
    }
    let (ex, ey) = edge_px(view);
    for p in order.iter().rev() {
        let full = view.pane_full_rect(p);
        if !full.contains(mx, my) {
            continue;
        }
        let title = view.pane_title_rect(p);
        if title.contains(mx, my) {
            return Hit::Title(p.id);
        }
        let body = view.pane_body_rect(p);
        if body.contains(mx, my) {
            let ix = mx as i32;
            let iy = my as i32;
            let right = ix >= body.right() - ex;
            let bottom = iy >= body.bottom() - ey;
            return match (right, bottom) {
                (true, true) => Hit::Corner(p.id),
                (true, false) => Hit::EdgeRight(p.id),
                (false, true) => Hit::EdgeBottom(p.id),
                (false, false) => Hit::Body(p.id),
            };
        }
    }
    Hit::Empty
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

fn pane_center(p: &PaneInfo) -> (f32, f32) {
    (
        p.x as f32 + p.cols as f32 / 2.0,
        (p.y - 1) as f32 + (p.rows as f32 + 1.0) / 2.0,
    )
}

/// Nearest pane in a direction from `cur` (by pane centers; title included).
pub fn direction_focus(panes: &[PaneInfo], cur: Option<u32>, dir: Dir) -> Option<u32> {
    let Some(cur_id) = cur else {
        return panes.iter().map(|p| p.id).min();
    };
    let Some(cp) = panes.iter().find(|p| p.id == cur_id) else {
        return panes.iter().map(|p| p.id).min();
    };
    let (cx, cy) = pane_center(cp);
    let mut best: Option<(f32, u32)> = None;
    for p in panes {
        if p.id == cur_id {
            continue;
        }
        let (px, py) = pane_center(p);
        let dx = px - cx;
        let dy = py - cy;
        let (ok, score) = match dir {
            Dir::Right => (dx > 0.01, dx + dy.abs() * 1.5),
            Dir::Left => (dx < -0.01, -dx + dy.abs() * 1.5),
            Dir::Down => (dy > 0.01, dy + dx.abs() * 1.5),
            Dir::Up => (dy < -0.01, -dy + dx.abs() * 1.5),
        };
        if !ok {
            continue;
        }
        match best {
            Some((bs, _)) if bs <= score => {}
            _ => best = Some((score, p.id)),
        }
    }
    best.map(|(_, id)| id)
}

/// Next pane by ascending id, wrapping around.
pub fn cycle_focus(panes: &[PaneInfo], cur: Option<u32>) -> Option<u32> {
    if panes.is_empty() {
        return None;
    }
    let mut ids: Vec<u32> = panes.iter().map(|p| p.id).collect();
    ids.sort_unstable();
    match cur {
        None => Some(ids[0]),
        Some(c) => match ids.iter().position(|&id| id == c) {
            Some(i) => Some(ids[(i + 1) % ids.len()]),
            None => Some(ids[0]),
        },
    }
}

/// World-cell rectangle of a pane including its title row.
pub fn pane_world_rect(p: &PaneInfo) -> (i32, i32, i32, i32) {
    (p.x, p.y - 1, p.cols as i32, p.rows as i32 + 1)
}

fn rects_connected(a: &PaneInfo, b: &PaneInfo, gap: i32) -> bool {
    let (ax, ay, aw, ah) = pane_world_rect(a);
    let (bx, by, bw, bh) = pane_world_rect(b);
    let gx = (ax - (bx + bw)).max(bx - (ax + aw)).max(0);
    let gy = (ay - (by + bh)).max(by - (ay + ah)).max(0);
    gx <= gap && gy <= gap
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cluster {
    pub panes: Vec<u32>,
    /// `(x, y, cols, rows)` in world cells, including title rows.
    pub bbox: (i32, i32, u16, u16),
}

/// Connected components of panes whose rectangles (with title) are within
/// `gap` cells (default 2). Only components with >= 2 panes are returned.
pub fn clusters(panes: &[PaneInfo], gap: i32) -> Vec<Cluster> {
    let n = panes.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for i in 0..n {
        for j in (i + 1)..n {
            if rects_connected(&panes[i], &panes[j], gap) {
                let a = find(&mut parent, i);
                let b = find(&mut parent, j);
                if a != b {
                    parent[a] = b;
                }
            }
        }
    }
    let mut groups: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
    for i in 0..n {
        let r = find(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    let mut out = Vec::new();
    for (_, idxs) in groups {
        if idxs.len() < 2 {
            continue;
        }
        let mut ids: Vec<u32> = idxs.iter().map(|&i| panes[i].id).collect();
        ids.sort_unstable();
        let mut x0 = i32::MAX;
        let mut y0 = i32::MAX;
        let mut x1 = i32::MIN;
        let mut y1 = i32::MIN;
        for &i in &idxs {
            let (x, y, w, h) = pane_world_rect(&panes[i]);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + w);
            y1 = y1.max(y + h);
        }
        out.push(Cluster {
            panes: ids,
            bbox: (x0, y0, (x1 - x0).max(1) as u16, (y1 - y0).max(1) as u16),
        });
    }
    out.sort_by_key(|c| c.panes.first().copied().unwrap_or(0));
    out
}

pub fn clusters_default(panes: &[PaneInfo]) -> Vec<Cluster> {
    clusters(panes, 2)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Minimap {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Minimap {
    pub fn contains(&self, mx: f32, my: f32) -> bool {
        mx >= self.x as f32
            && mx < (self.x + self.w as i32) as f32
            && my >= self.y as f32
            && my < (self.y + self.h as i32) as f32
    }
}

/// Bottom-right minimap rectangle for a window.
pub fn minimap_rect(w: u32, h: u32) -> Minimap {
    let (mw, mh) = (MINIMAP_W.min(w), MINIMAP_H.min(h));
    Minimap {
        x: (w as i32 - mw as i32 - MINIMAP_MARGIN as i32).max(0),
        y: (h as i32 - mh as i32 - MINIMAP_MARGIN as i32).max(0),
        w: mw,
        h: mh,
    }
}

/// Mapping between world cells and minimap pixels.
#[derive(Debug, Clone, Copy)]
pub struct MinimapMap {
    pub mm: Minimap,
    /// World bbox (cells, including title + padding).
    pub wx: f32,
    pub wy: f32,
    pub ww: f32,
    pub wh: f32,
    pub scale: f32,
    pub ox: f32,
    pub oy: f32,
}

pub fn minimap_map(panes: &[PaneInfo], mm: Minimap) -> MinimapMap {
    let (mut x0, mut y0, mut x1, mut y1) = match world_bbox(panes) {
        Some((a, b, c, d)) => (a, b, c, d),
        None => (0.0, 0.0, 80.0, 24.0),
    };
    // Padding of 4 cells around the world.
    x0 -= 4.0;
    y0 -= 4.0;
    x1 += 4.0;
    y1 += 4.0;
    let ww = (x1 - x0).max(1.0);
    let wh = (y1 - y0).max(1.0);
    let pad = 6.0f32;
    let scale = ((mm.w as f32 - 2.0 * pad) / ww).min((mm.h as f32 - 2.0 * pad) / wh).max(0.0001);
    let inner_w = ww * scale;
    let inner_h = wh * scale;
    let ox = mm.x as f32 + ((mm.w as f32 - inner_w) / 2.0).round();
    let oy = mm.y as f32 + ((mm.h as f32 - inner_h) / 2.0).round();
    MinimapMap { mm, wx: x0, wy: y0, ww, wh, scale, ox, oy }
}

impl MinimapMap {
    pub fn world_to_map(&self, x: f32, y: f32) -> (f32, f32) {
        (self.ox + (x - self.wx) * self.scale, self.oy + (y - self.wy) * self.scale)
    }
    pub fn map_to_world(&self, mx: f32, my: f32) -> (f32, f32) {
        (
            self.wx + (mx - self.ox) / self.scale,
            self.wy + (my - self.oy) / self.scale,
        )
    }
    /// Pane world rect (with title) mapped to minimap pixels `(x, y, w, h)`.
    pub fn pane_rect(&self, p: &PaneInfo) -> (i32, i32, u32, u32) {
        let (x, y, w, h) = pane_world_rect(p);
        let (mx, my) = self.world_to_map(x as f32, y as f32);
        let (mx2, my2) = self.world_to_map((x + w) as f32, (y + h) as f32);
        (
            mx.floor() as i32,
            my.floor() as i32,
            ((mx2 - mx).ceil().max(1.0)) as u32,
            ((my2 - my).ceil().max(1.0)) as u32,
        )
    }
    /// Viewport rectangle in minimap pixels.
    pub fn camera_rect(&self, view: &View) -> (i32, i32, u32, u32) {
        let vw = view.w as f32 / view.cpx() as f32;
        let vh = view.h.saturating_sub(HUD_H) as f32 / view.cpy() as f32;
        let top_x = view.cam.x;
        let top_y = view.cam.y - 1.0;
        let (mx, my) = self.world_to_map(top_x, top_y);
        let (mx2, my2) = self.world_to_map(top_x + vw, top_y + vh);
        (
            mx.round() as i32,
            my.round() as i32,
            ((mx2 - mx).round().max(1.0)) as u32,
            ((my2 - my).round().max(1.0)) as u32,
        )
    }
    /// Camera that centers the viewport on the world point under a minimap click.
    pub fn click_camera(
        &self,
        mx: f32,
        my: f32,
        view_w: u32,
        view_h: u32,
        cell_w: u32,
        cell_h: u32,
        zoom: f32,
    ) -> Camera {
        let (wx, wy) = self.map_to_world(mx, my);
        center_camera_on(wx, wy, view_w, view_h, cell_w, cell_h, zoom)
    }
}

/// S6: pane ids whose geometry `(x, y, cols, rows)` differs between two pane
/// lists (or that appear in only one of them). Used to drop stale selections
/// after a pane resize / layout change.
pub fn geometry_changes(old: &[PaneInfo], new: &[PaneInfo]) -> Vec<u32> {
    let mut out = Vec::new();
    for p in new {
        match old.iter().find(|o| o.id == p.id) {
            Some(o) if o.x == p.x && o.y == p.y && o.cols == p.cols && o.rows == p.rows => {}
            _ => out.push(p.id),
        }
    }
    for o in old {
        if !new.iter().any(|p| p.id == o.id) {
            out.push(o.id);
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// S8: after a split / new pane, make sure the new pane is visible in the
/// viewport. In overview (`zoom < OVERVIEW_ZOOM`) the camera is kept as-is;
/// a pane already fully inside the viewport (title row + body, below the HUD)
/// also keeps the camera. Otherwise the camera is recentered on the pane at
/// the current zoom (no zoom change).
pub fn ensure_pane_visible(
    pane: &PaneInfo,
    w: u32,
    h: u32,
    cell_w: u32,
    cell_h: u32,
    base_px: f32,
    cam: Camera,
) -> Camera {
    if cam.zoom < OVERVIEW_ZOOM {
        return cam;
    }
    let view = View::new(w, h, cell_w, cell_h, base_px, cam);
    let r = view.pane_full_rect(pane);
    let top = HUD_H as i32;
    let inside = r.x >= 0 && r.y >= top && r.right() <= w as i32 && r.bottom() <= h as i32;
    if inside {
        cam
    } else {
        center_on_pane(pane, w, h, cell_w, cell_h, cam.zoom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(id: u32, x: i32, y: i32, cols: u16, rows: u16) -> PaneInfo {
        PaneInfo {
            id,
            x,
            y,
            cols,
            rows,
            title: format!("p{id}"),
            shell: "/bin/sh".into(),
            cwd: None,
            argv: None,
            alive: true,
            exit_code: None,
            attention: false,
            cpu_pct: 0.0,
        }
    }

    fn cam(x: f32, y: f32, zoom: f32) -> Camera {
        Camera { x, y, zoom }
    }

    #[test]
    fn zoom_steps_and_font_clamp() {
        assert_eq!(ZOOM_STEPS[0], 0.25);
        assert_eq!(ZOOM_STEPS[11], 4.0);
        assert_eq!(next_zoom_step(1.0, 1), 1.25);
        assert_eq!(next_zoom_step(1.0, -1), 0.8);
        assert_eq!(next_zoom_step(0.1, 1), 0.25);
        assert_eq!(next_zoom_step(9.0, 1), 4.0);
        assert_eq!(next_zoom_step(0.1, -1), 0.25);
        assert_eq!(next_zoom_step(3.9, 1), 4.0);
        assert_eq!(font_px(16.0, 0.1), 6);
        assert_eq!(font_px(16.0, 1.0), 16);
        assert_eq!(font_px(16.0, 10.0), 96);
        assert_eq!(font_px(16.0, 0.5), 8);
    }

    #[test]
    fn camera_transform_roundtrip_and_rounding() {
        let v = View::new(1200, 800, 10, 20, 16.0, cam(2.0, 3.0, 1.25));
        // cell_px = round(10*1.25)=13, cell_py = round(20*1.25)=25
        assert_eq!(v.cpx(), 13);
        assert_eq!(v.cpy(), 25);
        let (sx, sy) = v.world_to_screen(4.0, 5.0);
        // HUD_H (28) + (wy - cam.y + 1) * 25 = 28 + 3 * 25 = 103
        assert_eq!((sx, sy), (26.0, 103.0));
        let (wx, wy) = v.screen_to_world(sx, sy);
        assert!((wx - 4.0).abs() < 1e-4 && (wy - 5.0).abs() < 1e-4);
        let r = v.pane_body_rect(&pane(0, 4, 5, 10, 4));
        assert_eq!((r.x, r.y, r.w, r.h), (26, 103, 130, 100));
        let t = v.pane_title_rect(&pane(0, 4, 5, 10, 4));
        assert_eq!((t.x, t.y, t.w, t.h), (26, 78, 130, 25));
        // zoom <0.6 -> overview
        let low = View::new(1200, 800, 10, 20, 16.0, cam(0.0, 0.0, 0.5));
        assert!(low.is_overview());
        assert_eq!(low.cpx(), 5);
        assert!(!v.is_overview());
    }

    #[test]
    fn fit_all_covers_demo_world_and_enters_overview() {
        let panes = vec![
            pane(0, 0, 0, 60, 16),
            pane(1, 62, 0, 58, 16),
            pane(2, 0, 18, 72, 18),
            pane(3, 74, 18, 46, 14),
        ];
        let c = fit_all(&panes, 1200, 800, 10, 19);
        assert!(c.zoom < OVERVIEW_ZOOM, "demo fit zoom={}", c.zoom);
        assert!(c.zoom >= ZOOM_MIN);
        let v = View::new(1200, 800, 10, 19, 16.0, c);
        for p in &panes {
            let r = v.pane_full_rect(p);
            assert!(r.x >= 0 && r.y >= HUD_H as i32, "pane {p:?} rect {r:?}");
            assert!(r.right() <= 1200 && r.bottom() <= 800, "pane {p:?} out: {r:?}");
        }
        // Empty world -> default camera.
        assert_eq!(fit_all(&[], 1200, 800, 10, 19), Camera::default());
    }

    #[test]
    fn fit_pane_centers_and_includes_title() {
        let p = pane(0, 0, 0, 60, 16);
        let c = fit_pane(&p, 1200, 800, 10, 20);
        let v = View::new(1200, 800, 10, 20, 16.0, c);
        let full = v.pane_full_rect(&p);
        let cx = full.x as f32 + full.w as f32 / 2.0;
        let cy = full.y as f32 + full.h as f32 / 2.0;
        assert!((cx - 600.0).abs() <= 2.0, "cx={cx}");
        let area_cy = HUD_H as f32 + (800.0 - HUD_H as f32) / 2.0;
        assert!((cy - area_cy).abs() <= 2.0, "cy={cy}");
        assert!(full.x >= 0 && full.right() <= 1200);
        assert!(full.y >= HUD_H as i32 && full.bottom() <= 800);
        // present zoom is not the fit-all overview zoom
        assert!(c.zoom > OVERVIEW_ZOOM);
    }

    #[test]
    fn zoom_at_keeps_point_under_cursor() {
        let c = cam(3.0, 4.0, 1.0);
        let (sx, sy) = (300.0, 250.0);
        let v0 = View::new(1200, 800, 10, 20, 16.0, c);
        let before = v0.screen_to_world(sx, sy);
        let c2 = zoom_at(c, sx, sy, 2.0, 10, 20);
        let v1 = View::new(1200, 800, 10, 20, 16.0, c2);
        let after = v1.screen_to_world(sx, sy);
        assert!((before.0 - after.0).abs() < 0.02, "{before:?} vs {after:?}");
        assert!((before.1 - after.1).abs() < 0.02, "{before:?} vs {after:?}");
        assert_eq!(c2.zoom, 2.0);
        let c3 = zoom_center(c, 1200, 800, 10, 20, 0.5);
        assert_eq!(c3.zoom, 0.5);
        // zoom is clamped
        assert_eq!(zoom_at(c, 0.0, 0.0, 99.0, 10, 20).zoom, ZOOM_MAX);
    }

    #[test]
    fn snap_and_min_sizes() {
        assert_eq!(snap_cell(2.4), 2);
        assert_eq!(snap_cell(2.6), 3);
        assert_eq!(snap_cell(-1.5), -2);
        assert_eq!(clamp_geometry(5, 2), (MIN_COLS, MIN_ROWS));
        assert_eq!(clamp_geometry(80, 24), (80, 24));
        assert_eq!((MIN_COLS, MIN_ROWS), (20, 5));
    }

    #[test]
    fn hit_test_body_title_edges_corner_empty_hud_minimap() {
        let panes = vec![pane(0, 0, 0, 40, 10), pane(1, 42, 0, 40, 10)];
        // Camera (0,0) with the canvas viewport below the HUD (28px) and one
        // title row reserved: pane title y=28..48, body y=48..248.
        let v2 = View::new(1200, 800, 10, 20, 16.0, cam(0.0, 0.0, 1.0));
        // HUD
        assert_eq!(hit_test(&v2, &panes, Some(0), 10.0, 5.0), Hit::Hud);
        assert_eq!(hit_test(&v2, &panes, Some(0), 50.0, 35.0), Hit::Title(0));
        assert_eq!(hit_test(&v2, &panes, Some(0), 50.0, 100.0), Hit::Body(0));
        // right edge of pane 0 at x=390..400
        assert_eq!(hit_test(&v2, &panes, Some(0), 396.0, 100.0), Hit::EdgeRight(0));
        // bottom edge of pane 0 at y=228..248
        assert_eq!(hit_test(&v2, &panes, Some(0), 50.0, 240.0), Hit::EdgeBottom(0));
        // corner
        assert_eq!(hit_test(&v2, &panes, Some(0), 396.0, 240.0), Hit::Corner(0));
        // pane 1 title/body
        assert_eq!(hit_test(&v2, &panes, Some(0), 450.0, 100.0), Hit::Body(1));
        // empty canvas
        assert_eq!(hit_test(&v2, &panes, Some(0), 50.0, 500.0), Hit::Empty);
        // minimap bottom-right (1200-180-12=1008, 800-120-12=668)
        assert_eq!(hit_test(&v2, &panes, Some(0), 1100.0, 750.0), Hit::Minimap);
        // Focused pane is hit first when overlapping
        let overlap = vec![pane(0, 0, 0, 40, 10), pane(1, 0, 0, 40, 10)];
        assert_eq!(hit_test(&v2, &overlap, Some(1), 50.0, 100.0), Hit::Body(1));
        assert_eq!(hit_test(&v2, &overlap, Some(0), 50.0, 100.0), Hit::Body(0));
    }

    #[test]
    fn direction_focus_and_cycle() {
        // Left column 0 and 2, right column 1.
        let panes = vec![
            pane(0, 0, 0, 20, 8),
            pane(1, 22, 0, 20, 8),
            pane(2, 0, 10, 20, 8),
        ];
        assert_eq!(direction_focus(&panes, Some(0), Dir::Right), Some(1));
        assert_eq!(direction_focus(&panes, Some(0), Dir::Down), Some(2));
        assert_eq!(direction_focus(&panes, Some(0), Dir::Up), None);
        assert_eq!(direction_focus(&panes, Some(0), Dir::Left), None);
        assert_eq!(direction_focus(&panes, Some(1), Dir::Left), Some(0));
        assert_eq!(direction_focus(&panes, Some(1), Dir::Down), Some(2));
        assert_eq!(direction_focus(&panes, Some(2), Dir::Up), Some(0));
        assert_eq!(direction_focus(&panes, None, Dir::Right), Some(0));
        // nearest in direction when two candidates
        let two = vec![pane(0, 0, 0, 10, 6), pane(1, 12, 0, 10, 6), pane(2, 50, 0, 10, 6)];
        assert_eq!(direction_focus(&two, Some(0), Dir::Right), Some(1));
        assert_eq!(cycle_focus(&panes, Some(0)), Some(1));
        assert_eq!(cycle_focus(&panes, Some(2)), Some(0));
        assert_eq!(cycle_focus(&panes, Some(42)), Some(0));
        assert_eq!(cycle_focus(&panes, None), Some(0));
        assert_eq!(cycle_focus(&[], Some(0)), None);
    }

    #[test]
    fn clusters_by_gap_two_cells() {
        // Panes 0 and 1 are 1-cell apart (split gap 1) -> cluster.
        // Pane 2 is far away -> its own component.
        // Pane 3 is 2 cells from pane 2 -> cluster with 2.
        let panes = vec![
            pane(0, 0, 0, 60, 16),
            pane(1, 62, 0, 58, 16),
            pane(2, 0, 18, 72, 18),
            pane(3, 74, 18, 46, 14),
        ];
        let cs = clusters_default(&panes);
        // 1 gap between 0 and 1; between row 0 and row 18: pane0 bottom y=16,
        // pane2 title at y=17 -> gap 1; pane1 bottom 16, pane3 title 17 gap 1.
        // Everything is connected through the 1-cell gap network.
        assert_eq!(cs.len(), 1);
        assert_eq!(cs[0].panes, vec![0, 1, 2, 3]);
        assert_eq!(cs[0].bbox, (0, -1, 120, 37));

        let far = vec![pane(0, 0, 0, 20, 8), pane(1, 100, 0, 20, 8)];
        assert!(clusters_default(&far).is_empty());
        let close = vec![pane(0, 0, 0, 20, 8), pane(1, 22, 0, 20, 8)];
        let cs = clusters_default(&close);
        assert_eq!(cs.len(), 1);
        assert_eq!(cs[0].panes, vec![0, 1]);
        // 3 cells gap -> not connected
        let gap3 = vec![pane(0, 0, 0, 20, 8), pane(1, 23, 0, 20, 8)];
        assert!(clusters_default(&gap3).is_empty());
        // clusters() with custom gap
        assert_eq!(clusters(&gap3, 3).len(), 1);
    }

    #[test]
    fn minimap_mapping_click_and_camera_rect() {
        let panes = vec![
            pane(0, 0, 0, 60, 16),
            pane(1, 62, 0, 58, 16),
            pane(2, 0, 18, 72, 18),
            pane(3, 74, 18, 46, 14),
        ];
        let mm = minimap_rect(1200, 800);
        assert_eq!((mm.x, mm.y, mm.w, mm.h), (1008, 668, 180, 120));
        let map = minimap_map(&panes, mm);
        // All pane rects are inside the minimap.
        for p in &panes {
            let (x, y, w, h) = map.pane_rect(p);
            assert!(x >= mm.x && y >= mm.y, "pane rect {x},{y}");
            assert!(x + w as i32 <= mm.x + mm.w as i32);
            assert!(y + h as i32 <= mm.y + mm.h as i32);
        }
        // Round-trip world<->map.
        let (mx, my) = map.world_to_map(50.0, 20.0);
        let (wx, wy) = map.map_to_world(mx, my);
        assert!((wx - 50.0).abs() < 0.01 && (wy - 20.0).abs() < 0.01);
        // Click on minimap maps to a camera centered on that world point.
        let view = View::new(1200, 800, 10, 20, 16.0, cam(0.0, 0.0, 1.0));
        let (x, y, w, h) = map.camera_rect(&view);
        assert!(w < mm.w && h < mm.h);
        assert!(x >= mm.x && y >= mm.y);
        let c = map.click_camera(mx, my, 1200, 800, 10, 20, 1.0);
        let v2 = View::new(1200, 800, 10, 20, 16.0, c);
        let center_world = v2.screen_to_world(600.0, HUD_H as f32 + (800.0 - HUD_H as f32) / 2.0);
        assert!((center_world.0 - 50.0).abs() < 0.5, "{center_world:?}");
        assert!((center_world.1 - 20.0).abs() < 0.5, "{center_world:?}");
    }

    #[test]
    fn center_on_pane_keeps_zoom() {
        let p = pane(3, 74, 18, 46, 14);
        let c = center_on_pane(&p, 1200, 800, 10, 20, 1.5);
        assert_eq!(c.zoom, 1.5);
        let v = View::new(1200, 800, 10, 20, 16.0, c);
        let cx = v.cam.x + (600.0 / v.cpx() as f32);
        let cy = v.cam.y - 1.0 + (HUD_H as f32 + (800.0 - HUD_H as f32) / 2.0 - HUD_H as f32) / v.cpy() as f32;
        let pc = pane_center(&p);
        assert!((cx - pc.0).abs() < 0.01 && (cy - pc.1).abs() < 0.01);
    }

    #[test]
    fn ensure_pane_visible_centers_off_screen_pane_and_keeps_overview() {
        let w = 1200;
        let h = 800;
        let (cw, ch) = (8, 16);
        // Pane 0 at origin is fully visible at zoom 1 -> camera unchanged.
        let p0 = pane(0, 0, 0, 80, 20);
        let c0 = cam(0.0, 0.0, 1.0);
        assert_eq!(ensure_pane_visible(&p0, w, h, cw, ch, 16.0, c0), c0);
        // A split-right pane at x=81 sticks out past 1200 px at zoom 1 ->
        // recentered on the pane, zoom unchanged, and fully inside afterwards.
        let p1 = pane(1, 81, 0, 80, 20);
        let c1 = ensure_pane_visible(&p1, w, h, cw, ch, 16.0, c0);
        assert_eq!(c1.zoom, 1.0);
        assert!(camera_diff(c1, c0));
        let v = View::new(w, h, cw, ch, 16.0, c1);
        let r = v.pane_full_rect(&p1);
        assert!(r.x >= 0 && r.y >= HUD_H as i32, "{r:?}");
        assert!(r.right() <= w as i32 && r.bottom() <= h as i32, "{r:?}");
        // A pane below the window is also brought into view.
        let p2 = pane(2, 0, 40, 80, 20);
        let c2 = ensure_pane_visible(&p2, w, h, cw, ch, 16.0, c0);
        let v2 = View::new(w, h, cw, ch, 16.0, c2);
        let r2 = v2.pane_full_rect(&p2);
        assert!(r2.y >= HUD_H as i32 && r2.bottom() <= h as i32, "{r2:?}");
        assert_eq!(c2.zoom, 1.0);
        // Overview (< 0.6): old behaviour, camera untouched even for an
        // off-screen pane.
        let ov = cam(0.0, 0.0, 0.5);
        assert_eq!(ensure_pane_visible(&p1, w, h, cw, ch, 16.0, ov), ov);
        // Zoom is kept when recentering at a non-1 zoom.
        let z = cam(0.0, 0.0, 1.5);
        let cz = ensure_pane_visible(&p1, w, h, cw, ch, 16.0, z);
        assert_eq!(cz.zoom, 1.5);
        let vz = View::new(w, h, cw, ch, 16.0, cz);
        let rz = vz.pane_full_rect(&p1);
        assert!(rz.x >= 0 && rz.right() <= w as i32, "{rz:?}");
    }

    fn camera_diff(a: Camera, b: Camera) -> bool {
        (a.x - b.x).abs() > 1e-3 || (a.y - b.y).abs() > 1e-3 || (a.zoom - b.zoom).abs() > 1e-3
    }

    #[test]
    fn geometry_changes_detects_size_position_add_and_remove() {
        let a = vec![pane(0, 0, 0, 80, 20), pane(1, 82, 0, 60, 20)];
        // Identical worlds: nothing changed.
        assert!(geometry_changes(&a, &a).is_empty());
        // Pane 0 resized (cols/rows) -> only pane 0.
        let b = vec![pane(0, 0, 0, 40, 20), pane(1, 82, 0, 60, 20)];
        assert_eq!(geometry_changes(&a, &b), vec![0]);
        // Pane 1 moved -> pane 1.
        let c = vec![pane(0, 0, 0, 80, 20), pane(1, 82, 5, 60, 20)];
        assert_eq!(geometry_changes(&a, &c), vec![1]);
        // Removed pane is reported too.
        let d = vec![pane(0, 0, 0, 80, 20)];
        assert_eq!(geometry_changes(&a, &d), vec![1]);
        // Added pane is reported; unchanged panes are not.
        let e = vec![pane(0, 0, 0, 80, 20), pane(1, 82, 0, 60, 20), pane(2, 0, 22, 80, 10)];
        assert_eq!(geometry_changes(&a, &e), vec![2]);
        // Non-geometry fields (title/attention/cpu) do not count as changes.
        let mut f = a.clone();
        f[0].title = "renamed".into();
        f[0].attention = true;
        f[0].cpu_pct = 42.0;
        f[1].alive = false;
        assert!(geometry_changes(&a, &f).is_empty());
    }
}
