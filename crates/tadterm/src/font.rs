//! Font loading and glyph rasterization (ab_glyph, CPU only).

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use ab_glyph::{Font as AbFont, FontVec, PxScale, ScaleFont};

/// Rasterized glyph coverage mask, positioned relative to an integer pen origin
/// (x = pen, y = baseline).
#[derive(Clone, Debug)]
pub struct GlyphMask {
    pub w: usize,
    pub h: usize,
    pub off_x: i32,
    pub off_y: i32,
    pub advance: f32,
    /// Row-major coverage, 0.0..=1.0
    pub cov: Vec<f32>,
}

pub struct Font {
    /// Primary face: provides metrics and most glyphs.
    inner: Rc<FontVec>,
    /// Fallback faces (box drawing, symbols, CJK) tried when the primary has
    /// no glyph for a character.
    fallbacks: Rc<Vec<FontVec>>,
    pub size: f32,
    pub path: PathBuf,
    /// Cell width in pixels: ceil(advance('M')).
    pub cell_w: u32,
    /// Cell height in pixels: ceil(ascent - descent + line_gap).
    pub cell_h: u32,
    pub ascent: f32,
    pub descent: f32,
    /// Baseline offset from the top of the cell, in pixels.
    pub baseline: u32,
    cache: RefCell<HashMap<(char, u32), Option<Rc<GlyphMask>>>>,
}

fn fc_match(pattern: &str) -> Option<PathBuf> {
    let o = std::process::Command::new("fc-match")
        .args(["-f", "%{file}", pattern])
        .output()
        .ok()?;
    if !o.status.success() {
        return None;
    }
    let p = String::from_utf8_lossy(&o.stdout).trim().to_string();
    if p.is_empty() {
        None
    } else {
        Some(PathBuf::from(p))
    }
}

/// Fallback faces: box drawing, symbols, CJK — whatever the system has.
fn fallback_candidates(primary: &PathBuf) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push = |p: PathBuf| {
        if p.as_os_str().is_empty() || p == *primary || out.contains(&p) {
            return;
        }
        out.push(p);
    };
    // IBM Plex Mono lacks box-drawing glyphs, so DejaVu is the default first fallback.
    push(PathBuf::from("/usr/share/fonts/TTF/DejaVuSansMono.ttf"));
    push(PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"));
    push(PathBuf::from("/usr/share/fonts/droid/DroidSansFallbackFull.ttf"));
    push(PathBuf::from("/usr/share/fonts/droid/DroidSansFallback.ttf"));
    if let Some(p) = fc_match("monospace") {
        push(p);
    }
    if let Some(p) = fc_match("monospace:charset=2500") {
        push(p);
    }
    if let Some(p) = fc_match("monospace:charset=4e00") {
        push(p);
    }
    out
}

fn default_candidates(explicit: Option<&str>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(p) = explicit {
        if !p.is_empty() {
            out.push(PathBuf::from(p));
        }
    }
    if let Ok(p) = std::env::var("TADTERM_FONT") {
        if !p.is_empty() {
            out.push(PathBuf::from(p));
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        out.push(home.join(".local/share/fonts/ibm-plex-mono/IBMPlexMono-Regular.ttf"));
        out.push(home.join(".local/share/fonts/IBMPlexMono-Regular.ttf"));
    }
    out.push(PathBuf::from("/usr/share/fonts/TTF/DejaVuSansMono.ttf"));
    out.push(PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"));
    // Last resort: whatever fontconfig calls the default monospace face.
    if let Some(p) = fc_match("monospace") {
        out.push(p);
    }
    out
}

impl Font {
    /// Load a font from `explicit`, then `$TADTERM_FONT`, then the built-in
    /// candidate list and finally `fc-match monospace`.
    pub fn load(explicit: Option<&str>, size: f32) -> Result<Font, String> {
        let size = if size.is_finite() && size >= 4.0 { size } else { 16.0 };
        let candidates = default_candidates(explicit);
        let mut errors = Vec::new();
        for path in &candidates {
            match std::fs::read(path) {
                Ok(data) => match FontVec::try_from_vec(data) {
                    Ok(inner) => {
                        let mut fallbacks = Vec::new();
                        for fb in fallback_candidates(path) {
                            if let Ok(d) = std::fs::read(&fb) {
                                if let Ok(f) = FontVec::try_from_vec(d) {
                                    fallbacks.push(f);
                                }
                            }
                        }
                        return Ok(Font::from_vec(inner, fallbacks, path.clone(), size));
                    }
                    Err(e) => errors.push(format!("{}: {}", path.display(), e)),
                },
                Err(e) => errors.push(format!("{}: {}", path.display(), e)),
            }
        }
        Err(format!(
            "no usable font found (tried {} candidates): {}",
            candidates.len(),
            errors.join("; ")
        ))
    }

    fn from_vec(inner: FontVec, fallbacks: Vec<FontVec>, path: PathBuf, size: f32) -> Font {
        let inner = Rc::new(inner);
        let fallbacks = Rc::new(fallbacks);
        let mut f = Font {
            inner,
            fallbacks,
            size,
            path,
            cell_w: 1,
            cell_h: 1,
            ascent: 0.0,
            descent: 0.0,
            baseline: 1,
            cache: RefCell::new(HashMap::new()),
        };
        f.recompute();
        f
    }

    /// Derive a new font at another pixel size, sharing the loaded faces.
    pub fn scaled(&self, size: f32) -> Font {
        let size = if size.is_finite() && size >= 4.0 { size } else { self.size };
        let mut f = Font {
            inner: self.inner.clone(),
            fallbacks: self.fallbacks.clone(),
            size,
            path: self.path.clone(),
            cell_w: 1,
            cell_h: 1,
            ascent: 0.0,
            descent: 0.0,
            baseline: 1,
            cache: RefCell::new(HashMap::new()),
        };
        f.recompute();
        f
    }

    fn recompute(&mut self) {
        let scale = PxScale::from(self.size);
        let sf = self.inner.as_scaled(scale);
        let m_id = self.inner.glyph_id('M');
        let advance = sf.h_advance(m_id);
        let cell_w = advance.ceil().max(1.0) as u32;
        let ascent = sf.ascent();
        let descent = sf.descent();
        let line_gap = sf.line_gap();
        let cell_h = (ascent - descent + line_gap.max(0.0)).ceil().max(1.0) as u32;
        let glyph_box = ascent - descent;
        let baseline = (((cell_h as f32 - glyph_box) / 2.0).floor() + ascent)
            .round()
            .clamp(1.0, (cell_h as f32 - 1.0).max(1.0)) as u32;
        self.cell_w = cell_w;
        self.cell_h = cell_h;
        self.ascent = ascent;
        self.descent = descent;
        self.baseline = baseline;
    }

    /// Rasterized mask for `ch` at this font's size (cached).
    pub fn glyph_mask(&self, ch: char) -> Option<Rc<GlyphMask>> {
        let key = (ch, self.size.to_bits());
        if let Some(hit) = self.cache.borrow().get(&key) {
            return hit.clone();
        }
        let mask = self.rasterize(ch).map(Rc::new);
        self.cache.borrow_mut().insert(key, mask.clone());
        mask
    }

    fn rasterize(&self, ch: char) -> Option<GlyphMask> {
        if ch.is_whitespace() || ch.is_control() {
            return None;
        }
        let scale = PxScale::from(self.size);
        // Primary face first, then fallbacks for characters it lacks
        // (box drawing, symbols, CJK).
        for face in std::iter::once(self.inner.as_ref()).chain(self.fallbacks.iter()) {
            let id = face.glyph_id(ch);
            if id == ab_glyph::GlyphId(0) {
                continue;
            }
            let sf = face.as_scaled(scale);
            let advance = sf.h_advance(id);
            let glyph = id.with_scale_and_position(scale, ab_glyph::point(0.0, 0.0));
            let Some(outlined) = face.outline_glyph(glyph) else {
                continue;
            };
            let b = outlined.px_bounds();
            let w = b.width().max(0.0) as usize;
            let h = b.height().max(0.0) as usize;
            if w == 0 || h == 0 {
                return None;
            }
            let mut cov = vec![0.0f32; w * h];
            outlined.draw(|x, y, c| {
                let (x, y) = (x as usize, y as usize);
                if x < w && y < h {
                    cov[y * w + x] = c.clamp(0.0, 1.0);
                }
            });
            return Some(GlyphMask {
                w,
                h,
                off_x: b.min.x as i32,
                off_y: b.min.y as i32,
                advance,
                cov,
            });
        }
        None
    }
}

/// Per-integer-pixel-size font cache (glyph cache keyed by whole px size).
pub struct FontSet {
    base: Font,
    by_px: HashMap<u32, Rc<Font>>,
}

impl FontSet {
    pub fn new(base: Font) -> FontSet {
        let mut set = FontSet { base, by_px: HashMap::new() };
        let px = set.base.size.round().clamp(6.0, 96.0) as u32;
        let base = set.base.scaled(px as f32);
        set.by_px.insert(px, Rc::new(base));
        set
    }

    pub fn base_size(&self) -> f32 {
        self.base.size
    }

    /// Font scaled to `px` (clamped 6..=96), cached by integer size.
    pub fn at(&mut self, px: u32) -> Rc<Font> {
        let px = px.clamp(6, 96);
        if let Some(f) = self.by_px.get(&px) {
            return f.clone();
        }
        let f = Rc::new(self.base.scaled(px as f32));
        self.by_px.insert(px, f.clone());
        f
    }

    pub fn cached_sizes(&self) -> usize {
        self.by_px.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_a_font_and_has_metrics() {
        let Ok(f) = Font::load(None, 16.0) else {
            eprintln!("skip: no font available");
            return;
        };
        assert!(f.cell_w >= 6 && f.cell_w <= 20, "cell_w={}", f.cell_w);
        assert!(f.cell_h >= 12 && f.cell_h <= 32, "cell_h={}", f.cell_h);
        assert!(f.baseline < f.cell_h);
        // Latin and Cyrillic glyphs both rasterize.
        assert!(f.glyph_mask('A').is_some());
        assert!(f.glyph_mask('Ж').is_some());
        // Whitespace has no mask.
        assert!(f.glyph_mask(' ').is_none());
        // Box drawing and CJK come from fallback faces when available.
        #[cfg(target_os = "linux")]
        if PathBuf::from("/usr/share/fonts/TTF/DejaVuSansMono.ttf").exists() {
            assert!(f.glyph_mask('─').is_some(), "box drawing must resolve via fallback");
        }
        if f.path.file_name().map(|n| n != "DroidSansFallbackFull.ttf").unwrap_or(true)
            && PathBuf::from("/usr/share/fonts/droid/DroidSansFallbackFull.ttf").exists()
        {
            assert!(f.glyph_mask('宽').is_some(), "CJK must resolve via fallback");
        }
        // Cache returns the same allocation.
        let a = f.glyph_mask('A').unwrap();
        let b = f.glyph_mask('A').unwrap();
        assert!(Rc::ptr_eq(&a, &b));
    }

    #[test]
    fn bad_explicit_font_falls_back() {
        let Ok(f) = Font::load(Some("/nonexistent/definitely-not-a-font.ttf"), 16.0) else {
            eprintln!("skip: no fallback font available");
            return;
        };
        assert!(f.path.exists());
    }

    #[test]
    fn scaled_font_and_fontset_sizes() {
        let Ok(f) = Font::load(None, 16.0) else {
            eprintln!("skip: no font available");
            return;
        };
        let small = f.scaled(8.0);
        assert!(small.cell_w <= f.cell_w && small.cell_h < f.cell_h);
        assert_eq!(small.size, 8.0);
        let mut set = FontSet::new(f);
        let a = set.at(12);
        let b = set.at(12);
        assert!(Rc::ptr_eq(&a, &b));
        assert_eq!(a.size, 12.0);
        let _c = set.at(500);
        assert_eq!(set.cached_sizes(), 3);
    }
}
