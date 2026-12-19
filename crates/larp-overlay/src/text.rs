//! Archivo, the launcher's typeface: measuring, wrapping and drawing.

use crate::canvas::Canvas;
use crate::geometry::Point;
use crate::theme::Rgb;
use ab_glyph::{Font, FontRef, FontVec, GlyphId, point};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::{LazyLock, OnceLock};

/// The instances of Archivo the overlays use (weight, width).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Face {
    /// 500, 100%: running text.
    Regular,
    /// 600, 100%: values.
    SemiBold,
    /// 700, 100%: group titles.
    Bold,
    /// 800, 108%: headings.
    Heading,
    /// Italic 800, 112%: tabs and units.
    ItalicBold,
    /// Italic 900, 118%: the mark and the large figures.
    ItalicBlack,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyle {
    pub face: Face,
    /// The em size, in design units.
    pub size: f32,
}

impl TextStyle {
    pub const fn new(face: Face, size: f32) -> Self {
        Self { face, size }
    }
}

// Verified against every instance by make-fonts.py.
const EM: f32 = 1000.0;
const CAP_HEIGHT: f32 = 686.0;

impl Face {
    fn font(self) -> &'static FontRef<'static> {
        static FONTS: LazyLock<[FontRef<'static>; 6]> = LazyLock::new(|| {
            let files: [&[u8]; 6] = [
                include_bytes!("../assets/Regular.ttf"),
                include_bytes!("../assets/SemiBold.ttf"),
                include_bytes!("../assets/Bold.ttf"),
                include_bytes!("../assets/Heading.ttf"),
                include_bytes!("../assets/ItalicBold.ttf"),
                include_bytes!("../assets/ItalicBlack.ttf"),
            ];
            files.map(|bytes| FontRef::try_from_slice(bytes).expect("embedded overlay font"))
        });
        &FONTS[self as usize]
    }
}

/// Archivo has Latin only. Other characters (the Chinese of the settings
/// menu in particular, `LARP_OVERLAY_LANG`) come from a font of the
/// system, read the first time one is needed: `LARP_OVERLAY_FONT` (a font
/// file), else the first of the usual CJK fonts in Windows' fonts folder.
static FALLBACK: OnceLock<Option<FontVec>> = OnceLock::new();
/// The fallback's glyphs are drawn a little below the em, nearer Archivo's
/// capitals and digits.
const FALLBACK_EM: f32 = 0.92;

/// Use `data` (a TrueType or OpenType font, or face `index` of a
/// collection) for the characters Archivo lacks. Only before the first
/// such character is drawn or measured; false if too late or unreadable.
pub fn set_fallback_font(data: Vec<u8>, index: u32) -> bool {
    let font = FontVec::try_from_vec_and_index(data, index).ok();
    let ok = font.is_some();
    FALLBACK.set(font).is_ok() && ok
}

fn fallback() -> Option<&'static FontVec> {
    FALLBACK.get_or_init(|| {
        let mut files = Vec::new();
        if let Some(path) = std::env::var_os("LARP_OVERLAY_FONT").filter(|p| !p.is_empty()) {
            files.push(std::path::PathBuf::from(path));
        }
        if let Some(windows) = std::env::var_os("WINDIR").or_else(|| std::env::var_os("SystemRoot")) {
            let fonts = std::path::Path::new(&windows).join("Fonts");
            for name in ["msyh.ttc", "msyh.ttf", "simhei.ttf", "simsun.ttc", "Deng.ttf", "msjh.ttc",
                         "YuGothM.ttc", "meiryo.ttc", "malgun.ttf"] {
                files.push(fonts.join(name));
            }
            // Under Wine the host's own fonts are on Z:.
            for unix in ["/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                         "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
                         "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
                         "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
                         "/usr/share/fonts/wenquanyi/wqy-zenhei/wqy-zenhei.ttc"] {
                files.push(std::path::PathBuf::from(format!("Z:{}", unix.replace('/', "\\"))));
            }
        }
        files.into_iter().find_map(|path| {
            let data = std::fs::read(&path).ok()?;
            FontVec::try_from_vec_and_index(data, 0).ok()
        })
    }).as_ref()
}

/// A character that may start a new line without a space before it: one
/// of the CJK scripts, but not their closing punctuation.
fn breaks_before(c: char) -> bool {
    let wide = matches!(c as u32,
        0x1100..=0x115F | 0x2E80..=0x303E | 0x3041..=0x33FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6 | 0x20000..=0x3FFFD);
    wide && !matches!(c, '、' | '。' | '，' | '．' | '：' | '；' | '！' | '？' | '）' | '」' | '』' | '】' | '〉'
        | '》' | '〕' | '・' | 'ー' | '％')
}

enum Mark {
    Glyph(GlyphId),
    /// A glyph of the [`fallback`] font.
    Other(GlyphId),
    Arrow { left: bool },
}

// Accumulate advances in font units. Rounding to output pixels only happens
// at paint time, so changing the output scale cannot change a line break.
#[derive(Clone, Copy)]
struct Pen {
    font: &'static FontRef<'static>,
    unit: f32,
    tracking: f32,
    previous: Option<GlyphId>,
    advance: f32,
}

impl Pen {
    fn new(style: TextStyle) -> Self {
        Self {
            font: style.face.font(),
            unit: style.size.max(0.0) / EM,
            tracking: if style.face == Face::ItalicBlack { -0.01 * EM } else { 0.0 },
            previous: None,
            advance: 0.0,
        }
    }

    fn width(&self) -> f32 {
        self.advance * self.unit
    }

    fn push(&mut self, c: char) -> (Mark, f32) {
        if matches!(c, '←' | '→') {
            let x = self.width();
            self.previous = None;
            self.advance += EM;
            return (Mark::Arrow { left: c == '←' }, x);
        }
        let mut id = self.font.glyph_id(c);
        if id.0 == 0 && !c.is_control() && let Some(other) = fallback() {
            let glyph = other.glyph_id(c);
            if glyph.0 != 0 {
                let x = self.width();
                self.previous = None;
                let em = other.units_per_em().unwrap_or(EM);
                self.advance += other.h_advance_unscaled(glyph) * EM / em * FALLBACK_EM;
                return (Mark::Other(glyph), x);
            }
        }
        if id.0 == 0 {
            id = self.font.glyph_id('?');
        }
        if let Some(previous) = self.previous.replace(id) {
            self.advance += self.font.kern_unscaled(previous, id) + self.tracking;
        }
        let x = self.width();
        self.advance += self.font.h_advance_unscaled(id);
        (Mark::Glyph(id), x)
    }
}

/// The width `text` takes, in design units. Digits are all equally wide,
/// so a changing figure does not move what stands beside it.
pub fn measure(text: &str, style: TextStyle) -> f32 {
    let mut pen = Pen::new(style);
    for c in text.chars() {
        pen.push(c);
    }
    pen.width()
}

/// `text` in lines no wider than `width`, broken at spaces. At most
/// `most` lines; the last ends in an ellipsis when text is left over.
pub fn wrap(text: &str, style: TextStyle, width: f32, most: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() && lines.len() < most && width > 0.0 {
        if lines.len() + 1 == most {
            let line = fit(rest, style, width);
            if !line.is_empty() {
                lines.push(line);
            }
            break;
        }

        let mut pen = Pen::new(style);
        let mut end = rest.len();
        let mut space = None;
        for (i, c) in rest.char_indices() {
            if c.is_whitespace() || (i > 0 && breaks_before(c)) {
                space = Some(i);
            }
            pen.push(c);
            if pen.width() > width {
                // A single long word can span lines. Never split a UTF-8 character.
                end = space.unwrap_or(i);
                break;
            }
        }
        if end == 0 {
            if measure("…", style) <= width {
                lines.push("…".to_owned());
            }
            break;
        }
        lines.push(rest[..end].trim_end().to_owned());
        rest = rest[end..].trim_start();
    }
    lines
}

/// `text`, cut with an ellipsis to fit `width`.
pub fn fit(text: &str, style: TextStyle, width: f32) -> String {
    if measure(text, style) <= width {
        return text.to_owned();
    }
    let mut pen = Pen::new(style);
    let mut cut = None;
    for (i, c) in text.char_indices() {
        let mut ending = pen;
        ending.push('…');
        if ending.width() > width {
            break;
        }
        cut = Some(i);
        pen.push(c);
    }
    cut.map(|end| format!("{}…", text[..end].trim_end())).unwrap_or_default()
}

/// The baseline that centres capitals and digits of `style` on `middle`.
pub fn baseline(middle: f32, style: TextStyle) -> f32 {
    middle + style.size * (CAP_HEIGHT / EM * 0.5)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    face: Face,
    size_bits: u32,
    glyph: GlyphId,
    quarter: u8,
    /// Of the [`fallback`] font.
    other: bool,
}

#[derive(Default)]
struct Mask {
    left: i32,
    top: i32,
    width: usize,
    coverage: Vec<u8>,
}

impl Mask {
    fn rasterize(key: Key) -> Self {
        let size = f32::from_bits(key.size_bits);
        match fallback().filter(|_| key.other) {
            Some(other) => {
                let em = other.units_per_em().unwrap_or(EM);
                Self::outline(other, key, size * FALLBACK_EM * other.height_unscaled() / em)
            }
            // ab_glyph's scale is ascent minus descent, not the em size.
            None => Self::outline(key.face.font(), key, size * key.face.font().height_unscaled() / EM),
        }
    }

    fn outline(font: &impl Font, key: Key, scale: f32) -> Self {
        let glyph = key.glyph.with_scale_and_position(scale, point(f32::from(key.quarter) * 0.25, 0.0));
        let Some(outline) = font.outline_glyph(glyph) else {
            return Self::default(); // Spaces.
        };
        let bounds = outline.px_bounds();
        let width = bounds.width() as usize;
        let mut coverage = vec![0; width * bounds.height() as usize];
        outline.draw(|x, y, alpha| {
            coverage[y as usize * width + x as usize] = (alpha * 255.0).round() as u8;
        });
        Self { left: bounds.min.x as i32, top: bounds.min.y as i32, width, coverage }
    }

    fn paint(&self, canvas: &mut Canvas, x: i32, y: i32, colour: Rgb) {
        if self.width == 0 {
            return;
        }
        if canvas.translucent() {
            for (dy, row) in self.coverage.chunks_exact(self.width).enumerate() {
                let row_y = y.saturating_add(self.top + dy as i32);
                for (dx, &alpha) in row.iter().enumerate() {
                    if alpha != 0 {
                        canvas.back_glyph(x + self.left + dx as i32, row_y, alpha);
                    }
                }
            }
        }
        for (dy, row) in self.coverage.chunks_exact(self.width).enumerate() {
            let row_y = y.saturating_add(self.top + dy as i32);
            for (dx, &alpha) in row.iter().enumerate() {
                if alpha != 0 {
                    canvas.blend(x + self.left + dx as i32, row_y, colour, f32::from(alpha) / 255.0);
                }
            }
        }
    }
}

// The drawing worker reuses masks across panels and colours. Bound both
// memory at high resolutions and the number of tiny masks after resizes.
#[derive(Default)]
struct Cache {
    masks: HashMap<Key, Mask>,
    order: VecDeque<Key>,
    bytes: usize,
}

impl Cache {
    fn paint(&mut self, key: Key, canvas: &mut Canvas, x: i32, y: i32, colour: Rgb) {
        if let Some(mask) = self.masks.get(&key) {
            mask.paint(canvas, x, y, colour);
            return;
        }
        let mask = Mask::rasterize(key);
        mask.paint(canvas, x, y, colour);
        while self.order.len() >= 4096 || self.bytes + mask.coverage.len() > 4 * 1024 * 1024 {
            let Some(old) = self.order.pop_front() else { return };
            self.bytes -= self.masks.remove(&old).unwrap().coverage.len();
        }
        self.bytes += mask.coverage.len();
        self.order.push_back(key);
        self.masks.insert(key, mask);
    }
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::default();
}

// Archivo Latin has ↑ and ↓ only. Match their shaft and flared tip.
fn arrow(canvas: &mut Canvas, at: Point, size: f32, left: bool, colour: Rgb) {
    let shape = [(0.04, -0.04), (0.77, -0.04), (0.71, -0.18), (0.76, -0.18),
                 (0.96, 0.0), (0.76, 0.18), (0.71, 0.18), (0.77, 0.04), (0.04, 0.04)];
    let points = shape.map(|(x, y)| {
        let x = if left { 1.0 - x } else { x };
        Point::new(at.x + x * size, at.y + (y - CAP_HEIGHT / EM * 0.5) * size)
    });
    canvas.polygon(&points, colour);
}

/// Draws `text` with its baseline's left end at `at`; its width.
pub(crate) fn draw(canvas: &mut Canvas, at: Point, text: &str, style: TextStyle, colour: Rgb) -> f32 {
    let scale = canvas.scale();
    let pixels = style.size * scale;
    // Reject invalid sizes before allocating raster buffers.
    if !(pixels > 0.0 && pixels <= 1024.0 && at.x.is_finite() && at.y.is_finite()) {
        return measure(text, style);
    }
    let y = (at.y * scale).round() as i32;
    let mut pen = Pen::new(style);
    CACHE.with_borrow_mut(|cache| {
        for c in text.chars() {
            let (mark, offset) = pen.push(c);
            let x = at.x + offset;
            match mark {
                Mark::Glyph(glyph) | Mark::Other(glyph) => {
                    let quarters = (x * scale * 4.0).round() as i32;
                    let key = Key {
                        face: style.face,
                        size_bits: pixels.to_bits(),
                        glyph,
                        quarter: quarters.rem_euclid(4) as u8,
                        other: matches!(mark, Mark::Other(_)),
                    };
                    cache.paint(key, canvas, quarters.div_euclid(4), y, colour);
                }
                Mark::Arrow { left } => arrow(canvas, Point::new(x, at.y), style.size, left, colour),
            }
        }
    });
    pen.width()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Size;
    use Face::*;

    const FACES: [Face; 6] = [Regular, SemiBold, Bold, Heading, ItalicBold, ItalicBlack];
    const BODY: TextStyle = TextStyle::new(Regular, 14.5);
    const WHITE: Rgb = Rgb([255; 3]);

    #[test]
    fn numbers_stay_put_and_letters_kern() {
        for face in FACES {
            let style = TextStyle::new(face, 15.5);
            for digit in 0..=9 {
                assert_eq!(measure(&format!("1{digit}.7 ms"), style), measure("10.7 ms", style));
            }
            assert!(measure("To", style) < measure("T", style) + measure("o", style));
            for c in "×°…’“”–↑↓".chars() {
                assert_ne!(face.font().glyph_id(c).0, 0);
            }
        }
    }

    #[test]
    fn draw_keeps_design_advances_at_every_scale() {
        let sample = "AV 61 FPS ↑↓←→ 1280×720 65° café…";
        for scale in [0.82, 1.0, 1.375, 3.0] {
            let mut canvas = Canvas::new(Size::new(320.0, 64.0), scale, Rgb::default());
            for face in FACES {
                for size in [0.25, 13.5, 50.0, 128.0] {
                    let style = TextStyle::new(face, size);
                    let at = Point::new(-0.25, baseline(24.0, style));
                    assert_eq!(canvas.text(at, sample, style, WHITE), measure(sample, style));
                }
            }
        }
    }

    #[test]
    fn capitals_and_digits_centre_on_the_requested_row() {
        for face in FACES {
            let style = TextStyle::new(face, 32.0);
            let mut canvas = Canvas::new(Size::new(80.0, 48.0), 1.0, Rgb::default());
            canvas.text(Point::new(5.0, baseline(24.0, style)), "H0", style, WHITE);
            let picture = canvas.finish(0.0);
            let mut ink = picture.pixels.chunks_exact(80).enumerate()
                .filter(|(_, row)| row.iter().any(|p| p[0] > 127));
            let top = ink.next().unwrap().0;
            let bottom = ink.next_back().unwrap().0 + 1;
            assert!((top + bottom).abs_diff(48) <= 2);
        }
    }

    #[test]
    fn wrap_and_fit_respect_both_limits() {
        let width = measure("GPU in use", BODY);
        assert_eq!(wrap("GPU in use now", BODY, width, 2), ["GPU in use", "now"]);
        let lines = wrap("GPU in use with frame generation enabled", BODY, width, 2);
        assert_eq!(lines.len(), 2);
        assert!(lines[1].ends_with('…'));
        assert!(lines.iter().all(|line| measure(line, BODY) <= width));
        let word = "résolution×résolution";
        let lines = wrap(word, BODY, width, 10);
        assert_eq!(lines.concat(), word);
        assert!(lines.iter().all(|line| measure(line, BODY) <= width));
        assert_eq!(fit("café now", BODY, measure("café…", BODY)), "café…");
        assert_eq!(fit(word, BODY, measure("…", BODY)), "…");
        assert_eq!(fit("GPU", BODY, 0.5), "");
        assert!(wrap("GPU", BODY, width, 0).is_empty());
    }

    #[test]
    fn chinese_breaks_between_characters_without_spaces() {
        let text = "超分辨率画面锐化强度";
        let width = measure("超分辨率", BODY).max(measure("GPU in", BODY));
        let lines = wrap(text, BODY, width, 10);
        assert_eq!(lines.concat(), text);
        assert!(lines.len() > 1 || measure(text, BODY) <= width);
        assert!(!breaks_before('，') && breaks_before('超') && !breaks_before('a'));
    }

    #[test]
    fn empty_text_and_visible_fallbacks() {
        assert_eq!(measure("", BODY), 0.0);
        assert!(fit("", BODY, 20.0).is_empty());
        assert!(wrap("", BODY, 20.0, 1).is_empty());
        let render = |text| {
            let mut canvas = Canvas::new(Size::new(30.0, 30.0), 1.0, Rgb::default());
            canvas.text(Point::new(5.0, 20.0), text, BODY, WHITE);
            canvas.finish(0.0).pixels
        };
        assert_eq!(render("🐈"), render("?"));
        assert_ne!(render("🐈"), render(""));
        assert_ne!(render("←"), render("→"));
        assert_ne!(render("→"), render("?"));
    }
}
