use std::f64::consts::TAU;
use std::ffi::c_void;
use std::ptr::{self, NonNull};

use neovim_gui_core::font::{FontSpec, parse_guifont};
use objc2_app_kit::{NSFont, NSFontWeightRegular};
use objc2_core_foundation::{
    CFAttributedString, CFBoolean, CFDictionary, CFRetained, CFString, CFType, CGAffineTransform,
    CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImageAlphaInfo, CGImageByteOrderInfo,
    CGLineCap, CGTextDrawingMode, kCGColorSpaceSRGB,
};
use objc2_core_text::{
    CTFont, CTFontDescriptor, CTFontOrientation, CTFontSymbolicTraits, CTLine, CTRun,
    kCTFontAttributeName, kCTFontNameAttribute, kCTForegroundColorFromContextAttributeName,
};
use objc2_foundation::NSString;

use crate::atlas;
use crate::frame::{Corner, Diagonal, Lines, Metrics, band};

/// nvim 0.12.6's default `guifont`. It sizes the first grid, before nvim reports its own value.
pub const STARTUP_GUIFONT: &str = "SF Mono,Menlo,Monaco,Courier New,monospace";

/// The margin on each side of the grid, in points. It keeps the window's rounded corners off the
/// corner cells (spec.md 「レイアウト」).
const PADDING: f64 = 6.0;

const DEFAULT_HEIGHT: f64 = 12.0;

/// A linespace that leaves the cell shorter than this many points counts as 0 (spec.md
/// 「linespace」).
const MIN_CELL_HEIGHT: f64 = 1.0;

/// A synthesized bold strokes the outline with a line this share of the font size wide.
const SYNTHETIC_BOLD: f64 = 1.0 / 24.0;

/// A synthesized italic moves each point right by this share of its height above the baseline.
const SYNTHETIC_ITALIC: f64 = 0.2;

#[derive(Clone)]
pub struct Font {
    /// Regular, bold, italic, and bold italic, in the order of `Font::face`.
    faces: [Face; 4],
    /// Cell width and height in points, before `metrics` rounds them to pixels.
    pub cell: (f64, f64),
    linespace: f64,
}

/// A CoreText font for one style, and the traits it lacks and so draws by itself.
#[derive(Clone)]
struct Face {
    ct: CFRetained<CTFont>,
    bold: bool,
    italic: bool,
}

/// One glyph rasterized at the backing scale.
pub struct Bitmap {
    pub width: usize,
    pub height: usize,
    /// Premultiplied BGRA, top row first.
    pub pixels: Vec<u8>,
    /// From the pen on the baseline to the top-left pixel, in pixels.
    pub offset: (i32, i32),
    /// The advance in pixels.
    pub advance: f64,
    /// The image keeps its own colors. A cell's text does only when every run's font has color
    /// glyphs (spec.md 「書体と装飾」).
    pub color: bool,
}

impl Font {
    /// Loads the first `guifont` element that CoreText matches, or else the system monospaced
    /// font (spec.md 「guifont の書式」).
    pub fn load(guifont: &str, linespace: i64) -> Font {
        let specs = parse_guifont(guifont);
        let height =
            |spec: Option<&FontSpec>| spec.and_then(|s| s.height).unwrap_or(DEFAULT_HEIGHT);
        let (ct, spec) = specs
            .iter()
            .find_map(|spec| Some((matching(&spec.name, height(Some(spec)))?, Some(spec))))
            .unwrap_or_else(|| (system_monospaced(height(specs.first())), specs.first()));
        let width = spec
            .and_then(|s| s.width)
            .unwrap_or_else(|| advance_of_zero(&ct));
        // SAFETY: `ct` is a valid font.
        let (ascent, descent, leading) = unsafe { (ct.ascent(), ct.descent(), ct.leading()) };
        let natural = ascent + descent + leading;
        let linespace = Some(linespace as f64)
            .filter(|linespace| natural + linespace >= MIN_CELL_HEIGHT)
            .unwrap_or(0.0);
        Font {
            faces: [(false, false), (true, false), (false, true), (true, true)]
                .map(|(bold, italic)| Face::find(&ct, bold, italic)),
            cell: (width, natural + linespace),
            linespace,
        }
    }

    fn face(&self, bold: bool, italic: bool) -> &Face {
        &self.faces[usize::from(bold) | usize::from(italic) << 1]
    }

    /// The cell and line positions at `scale` pixels per point (spec.md 「セルの位置」, 「書体と装飾」,
    /// 「罫線」).
    pub fn metrics(&self, scale: f64) -> Metrics {
        let regular = self.face(false, false);
        let ct = &regular.ct;
        // SAFETY: `ct` is a valid font.
        let (ascent, position, thickness, x_height) = unsafe {
            (
                ct.ascent(),
                ct.underline_position(),
                ct.underline_thickness(),
                ct.x_height(),
            )
        };
        // SAFETY: a null context measures with default settings.
        let bar_width = regular
            .line("│")
            .map_or(0.0, |line| unsafe { line.image_bounds(None) }.size.width);
        let baseline = ((self.linespace / 2.0 + ascent) * scale).round();
        let thickness = (thickness * scale).round().max(1.0);
        let top_of = |center: f64| (baseline + center - thickness / 2.0).round() as i32;
        let side = |points: f64| (points * scale).round().max(1.0) as u32;
        Metrics {
            cell: (side(self.cell.0), side(self.cell.1)),
            padding: (PADDING * scale).round(),
            baseline: baseline as i32,
            underline: top_of(-position * scale),
            strikethrough: top_of(-x_height / 2.0 * scale),
            thickness: thickness as i32,
            box_line: (bar_width * scale).round().max(1.0) as i32,
        }
    }

    /// Rasterizes one cell's text, or returns None when it has no ink, or its bitmap fits no empty
    /// atlas or CoreGraphics cannot make it (spec.md 「書体と装飾」, 「atlas」).
    pub fn rasterize(&self, text: &str, bold: bool, italic: bool, scale: f64) -> Option<Bitmap> {
        let face = self.face(bold, italic);
        let line = face.line(text)?;
        // SAFETY: a null context measures with default settings, and null pointers skip the
        // ascent, descent, and leading.
        let (ink, advance) = unsafe {
            (
                line.image_bounds(None),
                line.typographic_bounds(ptr::null_mut(), ptr::null_mut(), ptr::null_mut()),
            )
        };
        if !(ink.size.width > 0.0 && ink.size.height > 0.0) {
            return None;
        }
        let (mut x0, y0) = (ink.origin.x, ink.origin.y);
        let (mut x1, y1) = (x0 + ink.size.width, y0 + ink.size.height);
        // SAFETY: `face.ct` is a valid font.
        let size = unsafe { face.ct.size() };
        if face.italic {
            x0 += SYNTHETIC_ITALIC * y0.min(0.0);
            x1 += SYNTHETIC_ITALIC * y1.max(0.0);
        }
        let stroke = if face.bold {
            size * SYNTHETIC_BOLD
        } else {
            0.0
        };
        let grow = stroke / 2.0;
        // One spare pixel on each side keeps antialiased edges.
        let left = ((x0 - grow) * scale).floor() as i32 - 1;
        let right = ((x1 + grow) * scale).ceil() as i32 + 1;
        let bottom = ((y0 - grow) * scale).floor() as i32 - 1;
        let top = ((y1 + grow) * scale).ceil() as i32 + 1;

        let (width, height) = ((right - left) as usize, (top - bottom) as usize);
        let pixels = draw(width, height, |context| {
            CGContext::translate_ctm(Some(context), f64::from(-left), f64::from(-bottom));
            CGContext::scale_ctm(Some(context), scale, scale);
            CGContext::set_rgb_fill_color(Some(context), 1.0, 1.0, 1.0, 1.0);
            // Smoothing would widen the white glyph as light text on a dark background, and the
            // alpha serves every color (D21).
            CGContext::set_should_smooth_fonts(Some(context), false);
            if face.italic {
                let skew = CGAffineTransform {
                    a: 1.0,
                    b: 0.0,
                    c: SYNTHETIC_ITALIC,
                    d: 1.0,
                    tx: 0.0,
                    ty: 0.0,
                };
                CGContext::set_text_matrix(Some(context), skew);
            }
            if face.bold {
                CGContext::set_text_drawing_mode(Some(context), CGTextDrawingMode::FillStroke);
                CGContext::set_rgb_stroke_color(Some(context), 1.0, 1.0, 1.0, 1.0);
                CGContext::set_line_width(Some(context), stroke);
            }
            // SAFETY: `line` and `context` are valid.
            unsafe { line.draw(context) };
        })?;
        // SAFETY: a line's runs are CTRuns, and a run's kCTFontAttributeName value is a CTFont.
        let color = unsafe {
            line.glyph_runs()
                .cast_unchecked::<CTRun>()
                .to_vec()
                .iter()
                .all(|run| {
                    run.attributes()
                        .cast_unchecked::<CFString, CTFont>()
                        .get(kCTFontAttributeName)
                        .is_some_and(|font| {
                            font.symbolic_traits()
                                .contains(CTFontSymbolicTraits::TraitColorGlyphs)
                        })
                })
        };
        Some(Bitmap {
            width,
            height,
            pixels,
            offset: (left, -top),
            advance: advance * scale,
            color,
        })
    }
}

/// One cell of the undercurl: a sine wave with one period per cell, a crest-to-trough height of a
/// quarter of the cell width, and the underline's thickness (spec.md 「書体と装飾」). Its offset
/// centers the wave on the underline. None when the bitmap fits no empty atlas or CoreGraphics
/// cannot make it.
pub fn undercurl(metrics: &Metrics) -> Option<Bitmap> {
    wave(metrics.cell.0, 1, &metrics.lines())
}

/// The undercurl of a run char whose span is `width` pixels wide: `periods` periods, centered on
/// the run's underline at `percent` and as thick (spec.md 「並びを描く」).
pub fn run_wave(width: u32, periods: u16, percent: u16, metrics: &Metrics) -> Option<Bitmap> {
    wave(width, periods, &metrics.run_lines(percent))
}

/// `periods` periods of a sine wave across `width` pixels, with a crest-to-trough height of a
/// quarter of one period and the thickness of `at`'s lines. Its offset centers it on `at`'s
/// underline. Both ends of the wave are at phase 0, so the waves of neighbors meet.
fn wave(width: u32, periods: u16, at: &Lines) -> Option<Bitmap> {
    let width = f64::from(width);
    let period = width / f64::from(periods.max(1));
    let amplitude = period / 8.0;
    let thickness = f64::from(at.thickness);
    let height = (2.0 * amplitude + thickness).ceil() + 2.0;
    let pixels = draw(width as usize, height as usize, |context| {
        let context = Some(context);
        CGContext::set_rgb_stroke_color(context, 1.0, 1.0, 1.0, 1.0);
        CGContext::set_line_width(context, thickness);
        CGContext::set_line_cap(context, CGLineCap::Butt);
        let steps = (width * 4.0) as usize;
        for step in 0..=steps {
            let x = width * step as f64 / steps as f64;
            let y = height / 2.0 + amplitude * (TAU * x / period).sin();
            if step == 0 {
                CGContext::move_to_point(context, x, y);
            } else {
                CGContext::add_line_to_point(context, x, y);
            }
        }
        CGContext::stroke_path(context);
    })?;
    let center = f64::from(at.underline) + thickness / 2.0;
    Some(Bitmap {
        width: width as usize,
        height: height as usize,
        pixels,
        offset: (0, (center - height / 2.0).round() as i32 - at.baseline),
        advance: width,
        color: false,
    })
}

/// The curve of the arc whose arms point toward `corner`, in a square `Metrics::arc_size` pixels
/// on a side, placed for a span `width` pixels wide. The curve is a quarter circle around the
/// square's corner toward the arms, of radius `arc_size - box_line / 2` and `box_line` thick
/// (spec.md 「罫線」). None when the bitmap fits no empty atlas or CoreGraphics cannot make it.
pub fn arc(corner: Corner, width: u32, metrics: &Metrics) -> Option<Bitmap> {
    let size = metrics.arc_size();
    let (side, thickness) = (size as f64, f64::from(metrics.box_line));
    let radius = side - thickness / 2.0;
    // CoreGraphics puts y = 0 at the bottom row.
    let center = CGPoint::new(
        if corner.right { side } else { 0.0 },
        if corner.down { 0.0 } else { side },
    );
    let pixels = draw(size, size, |context| {
        let context = Some(context);
        CGContext::set_rgb_stroke_color(context, 1.0, 1.0, 1.0, 1.0);
        CGContext::set_line_width(context, thickness);
        let circle = CGRect::new(
            CGPoint::new(center.x - radius, center.y - radius),
            CGSize::new(2.0 * radius, 2.0 * radius),
        );
        CGContext::stroke_ellipse_in_rect(context, circle);
    })?;
    let t = metrics.box_line as f32;
    let [x0, x1] = band(0.0, width as f32, t);
    let [y0, y1] = band(0.0, metrics.cell.1 as f32, t);
    let left = if corner.right { x0 } else { x1 - size as f32 };
    let top = if corner.down { y0 } else { y1 - size as f32 };
    Some(Bitmap {
        width: size,
        height: size,
        pixels,
        offset: (left as i32, top as i32 - metrics.baseline),
        advance: f64::from(width),
        color: false,
    })
}

/// The lines of `diagonal` across a span `width` pixels wide (spec.md 「罫線」).
pub fn diagonal(diagonal: Diagonal, width: u32, metrics: &Metrics) -> Option<Bitmap> {
    let (w, h) = (f64::from(width), f64::from(metrics.cell.1));
    let thickness = f64::from(metrics.box_line);
    let e = (thickness * w.hypot(h) / (2.0 * w)).ceil();
    // CoreGraphics puts y = 0 at the bottom row.
    let (bottom, top) = (e, e + h);
    let lines: &[(f64, f64)] = match diagonal {
        Diagonal::Rising => &[(bottom, top)],
        Diagonal::Falling => &[(top, bottom)],
        Diagonal::Cross => &[(bottom, top), (top, bottom)],
    };
    let height = h + 2.0 * e;
    let pixels = draw(width as usize, height as usize, |context| {
        let context = Some(context);
        CGContext::set_rgb_stroke_color(context, 1.0, 1.0, 1.0, 1.0);
        CGContext::set_line_width(context, thickness);
        CGContext::set_line_cap(context, CGLineCap::Butt);
        let reach = w + height;
        for &(left_y, right_y) in lines {
            let slope = (right_y - left_y) / w;
            CGContext::move_to_point(context, -reach, left_y - slope * reach);
            CGContext::add_line_to_point(context, w + reach, right_y + slope * reach);
        }
        CGContext::stroke_path(context);
    })?;
    Some(Bitmap {
        width: width as usize,
        height: height as usize,
        pixels,
        offset: (0, -(e as i32) - metrics.baseline),
        advance: w,
        color: false,
    })
}

/// Runs `paint` on a transparent sRGB bitmap and returns its pixels, or None when even an empty
/// atlas cannot hold the bitmap or CoreGraphics cannot make it, such as one 0 pixels high (spec.md
/// 「atlas」).
fn draw(width: usize, height: usize, paint: impl FnOnce(&CGContext)) -> Option<Vec<u8>> {
    if !atlas::fits_empty(width, height) {
        return None;
    }
    let mut pixels = vec![0; width * height * 4];
    // SAFETY: kCGColorSpaceSRGB is a valid color space name.
    let srgb = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
    let info = CGImageByteOrderInfo::Order32Little.0 | CGImageAlphaInfo::PremultipliedFirst.0;
    // SAFETY: `pixels` holds `height` rows of `width * 4` bytes and outlives the context, which
    // drops at the end of this function.
    let context = unsafe {
        CGBitmapContextCreate(
            pixels.as_mut_ptr().cast::<c_void>(),
            width,
            height,
            8,
            width * 4,
            srgb.as_deref(),
            info,
        )
    }?;
    paint(&context);
    drop(context);
    Some(pixels)
}

impl Face {
    /// Finds the face with the most of the wanted traits, and synthesizes the rest.
    fn find(regular: &CFRetained<CTFont>, bold: bool, italic: bool) -> Face {
        [(bold, italic), (bold, false), (false, italic)]
            .into_iter()
            .filter(|&(b, i)| b || i)
            .find_map(|(b, i)| {
                let mut traits = CTFontSymbolicTraits::empty();
                traits.set(CTFontSymbolicTraits::TraitBold, b);
                traits.set(CTFontSymbolicTraits::TraitItalic, i);
                let mask = CTFontSymbolicTraits::TraitBold | CTFontSymbolicTraits::TraitItalic;
                // SAFETY: a null matrix keeps the font's own, and size 0 keeps its size.
                let ct =
                    unsafe { regular.copy_with_symbolic_traits(0.0, ptr::null(), traits, mask)? };
                Some(Face {
                    ct,
                    bold: bold && !b,
                    italic: italic && !i,
                })
            })
            .unwrap_or_else(|| Face {
                ct: regular.clone(),
                bold,
                italic,
            })
    }

    /// `text` laid out by CoreText as one line in this face, drawn in the context's fill color.
    /// Text of more than one character is composed first (spec.md 「書体と装飾」).
    fn line(&self, text: &str) -> Option<CFRetained<CTLine>> {
        let text = match text.chars().nth(1) {
            // NFC would turn a compatibility ideograph such as U+FA19 into another character.
            None => text.to_owned(),
            Some(_) => NSString::from_str(text)
                .precomposedStringWithCanonicalMapping()
                .to_string(),
        };
        // SAFETY: CoreText defines both keys before any of its functions can run.
        let keys = unsafe {
            [
                kCTFontAttributeName,
                kCTForegroundColorFromContextAttributeName,
            ]
        };
        let values: [&CFType; 2] = [self.ct.as_ref(), CFBoolean::new(true).as_ref()];
        let attributes = CFDictionary::<CFString, CFType>::from_slices(&keys, &values);
        // SAFETY: the keys take a CTFont and a CFBoolean.
        let string = unsafe {
            CFAttributedString::new(
                None,
                Some(&CFString::from_str(&text)),
                Some(attributes.as_opaque()),
            )
        }?;
        // SAFETY: `string` is a valid attributed string.
        Some(unsafe { CTLine::with_attributed_string(&string) })
    }
}

/// Matches `name` as a family or PostScript name. CTFontCreateWithName is no use here, because
/// it returns Helvetica for unknown names (D14).
fn matching(name: &str, size: f64) -> Option<CFRetained<CTFont>> {
    let name = CFString::from_str(name);
    // SAFETY: CoreText defines kCTFontNameAttribute before any of its functions can run.
    let key = unsafe { kCTFontNameAttribute };
    let attributes = CFDictionary::<CFString, CFString>::from_slices(&[key], &[&name]);
    // SAFETY: kCTFontNameAttribute takes a CFString value, and a null matrix is the identity.
    unsafe {
        let descriptor = CTFontDescriptor::with_attributes(attributes.as_opaque());
        let matched = descriptor.matching_font_descriptor(None)?;
        Some(CTFont::with_font_descriptor(&matched, size, ptr::null()))
    }
}

fn system_monospaced(size: f64) -> CFRetained<CTFont> {
    // SAFETY: AppKit defines NSFontWeightRegular before any of its methods can run.
    let font = NSFont::monospacedSystemFontOfSize_weight(size, unsafe { NSFontWeightRegular });
    // SAFETY: NSFont is toll-free bridged with CTFont, so the pointer is a CTFont.
    unsafe { CFRetained::retain(NonNull::from(&*font).cast()) }
}

fn advance_of_zero(ct: &CTFont) -> f64 {
    let mut character = u16::from(b'0');
    let mut glyph = 0;
    // SAFETY: each pointer is valid for the one element that `count` names.
    unsafe {
        ct.glyphs_for_characters(NonNull::from(&mut character), NonNull::from(&mut glyph), 1);
        ct.advances_for_glyphs(
            CTFontOrientation::Horizontal,
            NonNull::from(&mut glyph),
            ptr::null_mut(),
            1,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn describe(face: &Face) -> (String, f64) {
        // SAFETY: `face.ct` is a valid font.
        unsafe { (face.ct.post_script_name().to_string(), face.ct.size()) }
    }

    #[test]
    fn uses_the_first_element_that_coretext_matches() {
        let font = Font::load("NoSuchFont:h20:w9, Menlo:h11", 3);
        assert_eq!(
            describe(font.face(false, false)),
            ("Menlo-Regular".to_owned(), 11.0)
        );
        let plain = Font::load("Menlo:h11", 0);
        assert!(plain.cell.0 > 0.0 && plain.cell.0 != 9.0);
        assert_eq!(font.cell, (plain.cell.0, plain.cell.1 + 3.0));

        // D14: kCTFontNameAttribute matches the PostScript name too.
        let font = Font::load("Menlo-Regular", 0);
        assert_eq!(
            describe(font.face(false, false)),
            ("Menlo-Regular".to_owned(), 12.0)
        );
    }

    #[test]
    fn falls_back_to_the_system_monospaced_font_at_the_first_size() {
        let font = Font::load("NoSuchFont:h20:w9, AlsoMissing:h30", 0);
        let face = font.face(false, false);
        assert_eq!(describe(face).1, 20.0);
        assert_eq!(font.cell.0, 9.0);
        // SAFETY: `face.ct` is a valid font.
        let traits = unsafe { face.ct.symbolic_traits() };
        assert!(traits.contains(CTFontSymbolicTraits::TraitMonoSpace));
    }

    #[test]
    fn styles_use_real_faces_when_the_family_has_them() {
        let font = Font::load("Menlo", 0);
        let names = [(true, false), (false, true), (true, true)].map(|(bold, italic)| {
            let face = font.face(bold, italic);
            (describe(face).0, face.bold, face.italic)
        });
        assert_eq!(
            names,
            [
                ("Menlo-Bold".to_owned(), false, false),
                ("Menlo-Italic".to_owned(), false, false),
                ("Menlo-BoldItalic".to_owned(), false, false),
            ]
        );
    }

    #[test]
    fn styles_are_synthesized_when_the_family_lacks_them() {
        // Hiragino Sans has weights but no italic.
        let font = Font::load("Hiragino Sans", 0);
        let italic = font.face(false, true);
        assert!(italic.italic && !italic.bold);
        let plain = font.rasterize("a", false, false, 2.0).unwrap();
        let slanted = font.rasterize("a", false, true, 2.0).unwrap();
        assert!(slanted.width > plain.width, "the slant widens the image");
    }

    #[test]
    fn a_stem_covers_its_outline_width_and_no_more() {
        // Font smoothing would widen it as light text on a dark background (D21).
        let font = Font::load("Menlo:h12", 0);
        let line = font.face(false, false).line("|").unwrap();
        // SAFETY: a null context measures with default settings.
        let outline = unsafe { line.image_bounds(None) };
        let bar = font.rasterize("|", false, false, 2.0).unwrap();
        let middle = bar.height / 2 * bar.width * 4;
        let covered: f64 = bar.pixels[middle..middle + bar.width * 4]
            .chunks(4)
            .map(|px| f64::from(px[3]) / 255.0)
            .sum();
        let width = outline.size.width * 2.0;
        assert!(
            (covered - width).abs() < 0.1,
            "the bar's middle row covers {covered:.2} pixels of a {width:.2}-pixel outline"
        );
    }

    #[test]
    fn rasterizes_at_the_backing_scale_with_fallback_and_color() {
        let font = Font::load("Menlo:h12", 0);
        let a1 = font.rasterize("a", false, false, 1.0).unwrap();
        let a2 = font.rasterize("a", false, false, 2.0).unwrap();
        assert!(!a1.color);
        assert_eq!(a2.advance, 2.0 * a1.advance);
        assert!(a2.height > a1.height);
        assert!(a1.pixels.chunks(4).any(|px| px[3] > 0), "a draws ink");
        // White ink in premultiplied BGRA: each channel equals alpha.
        assert!(
            a1.pixels
                .chunks(4)
                .all(|px| px[0] == px[3] && px[2] == px[3])
        );

        // Menlo has no あ, so CoreText picks a font whose advance is not Menlo's.
        let wide = font.rasterize("あ", false, false, 1.0).unwrap();
        assert!(!wide.color && wide.advance > a1.advance);

        let emoji = font.rasterize("😀", false, false, 1.0).unwrap();
        assert!(emoji.color);

        assert!(font.rasterize(" ", false, false, 1.0).is_none());
        // CoreText finds no glyph for a variation selector by itself.
        assert!(font.rasterize("\u{FE00}", false, false, 1.0).is_none());
    }

    #[test]
    fn a_character_and_its_marks_draw_as_the_composed_character() {
        // macOS can keep a file name's dakuten apart from its kana, and nvim sends both in one
        // cell (D47).
        let font = Font::load("Menlo:h12", 0);
        let image = |text: &str| {
            let bitmap = font.rasterize(text, false, false, 2.0).unwrap();
            (
                bitmap.width,
                bitmap.height,
                bitmap.offset,
                bitmap.advance,
                bitmap.pixels,
            )
        };
        for (apart, composed) in [
            ("か\u{3099}", "が"),
            ("e\u{301}", "é"),
            ("\u{1112}\u{1161}\u{11AB}", "한"),
        ] {
            assert!(
                image(apart) == image(composed),
                "{apart:?} draws as {composed}"
            );
        }
        // One character stays as it is. NFC would turn the compatibility ideograph U+FA19 into
        // U+795E, which has another shape.
        assert!(image("\u{FA19}") != image("\u{795E}"));
    }

    #[test]
    fn an_emoji_sequence_in_one_cell_draws_as_one_emoji() {
        // nvim puts each of these sequences in one cell (#99).
        let font = Font::load("Menlo:h12", 0);
        let smile = font.rasterize("😀", false, false, 2.0).unwrap();
        let drawn = [
            "\u{1F1EF}\u{1F1F5}",
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
            "\u{1F44D}\u{1F3FD}",
            "1\u{FE0F}\u{20E3}",
        ]
        .map(|text| {
            let emoji = font.rasterize(text, false, false, 2.0).unwrap();
            (text, emoji.color, emoji.advance, emoji.width)
        });
        assert_eq!(
            drawn.map(|(_, color, advance, width)| (color, advance, width)),
            [(true, smile.advance, smile.width); 4],
            "{drawn:?}"
        );
    }

    #[test]
    fn a_mark_with_no_composed_character_keeps_its_character_in_place() {
        // No character composes か and U+309A, so NFC leaves them apart (#98).
        let font = Font::load("Menlo:h12", 0);
        let span = 2.0 * f64::from(font.metrics(2.0).cell.0);
        let placed = |text: &str| {
            let glyph = font.rasterize(text, false, false, 2.0).unwrap();
            let pen = ((span - glyph.advance) / 2.0).round() as i32;
            let column = (0..glyph.width)
                .find(|&x| (0..glyph.height).any(|y| alpha(&glyph, x, y) > 0.0))
                .unwrap();
            (glyph.advance, pen + glyph.offset.0 + column as i32)
        };
        let (ka_advance, ka_left) = placed("か");
        let (advance, left) = placed("か\u{309A}");
        assert!(
            (left - ka_left).abs() <= 1,
            "the ink starts at {left}, and か's at {ka_left}"
        );
        assert_eq!(advance, ka_advance);
    }

    #[test]
    fn an_enclosing_circle_draws_around_its_character() {
        let font = Font::load("Menlo:h12", 0);
        let a = font.rasterize("a", false, false, 2.0).unwrap();
        let circled = font.rasterize("a\u{20DD}", false, false, 2.0).unwrap();
        assert!(
            circled.width > a.width && circled.height > a.height,
            "{} by {} pixels around a's {} by {}",
            circled.width,
            circled.height,
            a.width,
            a.height
        );
    }

    #[test]
    fn metrics_place_lines_inside_the_cell_at_whole_pixels() {
        let font = Font::load("Menlo:h12", 4);
        let m1 = font.metrics(1.0);
        let m2 = font.metrics(2.0);
        assert_eq!((m1.padding, m2.padding), (6.0, 12.0));
        // linespace 4 puts 2 points above the ascent.
        let plain = Font::load("Menlo:h12", 0).metrics(1.0);
        assert_eq!(m1.baseline, plain.baseline + 2);
        // The baseline is the top edge of the first pixel row below the text.
        assert!(m1.strikethrough < m1.baseline && m1.baseline <= m1.underline);
        assert!(m1.thickness >= 1);
        let wave = undercurl(&m2).unwrap();
        assert_eq!(wave.width, m2.cell.0 as usize);
        assert!(wave.pixels.chunks(4).any(|px| px[3] > 0));
    }

    #[test]
    fn each_side_of_the_cell_rounds_to_whole_pixels_at_the_scale() {
        // Menlo's 0 advances 7.2246 points at 12 points, and its line is 13.96875 points high.
        let menlo = Font::load("Menlo:h12", 0);
        assert_eq!(menlo.metrics(1.0).cell, (7, 14));
        assert_eq!(menlo.metrics(2.0).cell, (14, 28));
        let narrow = Font::load("Menlo:h12:w6.336", 0);
        assert_eq!(
            [1.0, 2.0].map(|scale| narrow.metrics(scale).cell.0),
            [6, 13]
        );
        let mut tiny = menlo.clone();
        tiny.cell = (0.2, 0.4);
        assert_eq!(tiny.metrics(1.0).cell, (1, 1), "never under 1 pixel");
    }

    #[test]
    fn the_thin_box_line_is_the_bar_width_rounded_to_pixels() {
        // Menlo's │ is 0.9375 points wide at 12 points, and 0.3125 at 4 points (D38).
        let font = Font::load("Menlo:h12", 0);
        let lines = [1.0, 2.0, 4.0].map(|scale| font.metrics(scale).box_line);
        assert_eq!(lines, [1, 2, 4]);
        let small = Font::load("Menlo:h4", 0).metrics(1.0);
        assert_eq!(small.box_line, 1, "never thinner than 1 pixel");
    }

    #[test]
    fn an_arc_leaves_its_square_in_the_thin_bands_toward_its_arms() {
        let metrics = Font::load("Menlo:h12", 0).metrics(2.0);
        // Menlo's cell is 14 pixels wide at scale 2, so the square is 7 pixels on a side.
        let (size, t) = (7, 2);
        assert_eq!((metrics.arc_size(), metrics.box_line), (size, t as i32));
        let band = |from_start: bool| if from_start { 0..t } else { size - t..size };
        for (right, down) in [(true, true), (false, true), (false, false), (true, false)] {
            let curve = arc(Corner { right, down }, metrics.cell.0, &metrics).unwrap();
            assert_eq!((curve.width, curve.height), (size, size));
            // The column that meets the horizontal arm, and the row that meets the vertical one.
            let (column, row) = (
                if right { size - 1 } else { 0 },
                if down { size - 1 } else { 0 },
            );
            for i in 0..size {
                for (covered, inside) in [
                    (alpha(&curve, column, i), band(down).contains(&i)),
                    (alpha(&curve, i, row), band(right).contains(&i)),
                ] {
                    assert!(
                        if inside { covered > 0.9 } else { covered < 0.1 },
                        "right {right}, down {down}, pixel {i}: {covered:.3}"
                    );
                }
            }
            assert_eq!(
                alpha(&curve, size - 1 - column, size - 1 - row),
                0.0,
                "the far corner"
            );
        }
    }

    #[test]
    fn an_arc_puts_its_square_on_the_bands_of_a_narrow_and_a_wide_span() {
        let menlo = Font::load("Menlo:h12", 0);
        let (m1, m2) = (menlo.metrics(1.0), menlo.metrics(2.0));
        assert_eq!((m1.cell, m1.box_line, m1.arc_size()), ((7, 14), 1, 3));
        assert_eq!((m2.cell, m2.box_line, m2.arc_size()), ((14, 28), 2, 7));
        // The square's left edge from the span's, for arms right and left, and its top edge from
        // the cell's, for arms down and up. A thin band ends t past where it starts, and the
        // square ends r past where it starts.
        for (metrics, width, [x_right, x_left], [y_down, y_up]) in [
            // The bands start at round((14 - 2) / 2) = 6 across and round((28 - 2) / 2) = 13 down.
            (m2, 14, [6, 8 - 7], [13, 15 - 7]),
            (m2, 28, [13, 15 - 7], [13, 15 - 7]),
            // Across 7 and 14 pixels, round(6 / 2) = 3 and round(13 / 2) = 7.
            (m1, 7, [3, 4 - 3], [7, 8 - 3]),
            (m1, 14, [7, 8 - 3], [7, 8 - 3]),
        ] {
            for (right, down) in [(true, true), (false, true), (false, false), (true, false)] {
                let curve = arc(Corner { right, down }, width, &metrics).unwrap();
                let pen = ((f64::from(width) - curve.advance) / 2.0).round() as i32;
                let square = (pen + curve.offset.0, metrics.baseline + curve.offset.1);
                assert_eq!(
                    square,
                    (
                        if right { x_right } else { x_left },
                        if down { y_down } else { y_up }
                    ),
                    "{width} pixels wide, right {right}, down {down}"
                );
            }
        }
    }

    fn alpha(bitmap: &Bitmap, x: usize, y: usize) -> f64 {
        f64::from(bitmap.pixels[(y * bitmap.width + x) * 4 + 3]) / 255.0
    }

    #[test]
    fn diagonals_in_diagonal_neighbors_meet_with_even_ink_at_the_row_boundary() {
        let menlo = Font::load("Menlo:h12", 0);
        for (scale, span_cells) in [(2.0, 1), (1.0, 1), (2.0, 2)] {
            let metrics = menlo.metrics(scale);
            let (w, h) = (metrics.cell.0 * span_cells, metrics.cell.1);
            let t = f64::from(metrics.box_line);
            let length = f64::from(w).hypot(f64::from(h));
            let e = (t * length / (2.0 * f64::from(w))).ceil() as usize;
            let (w, h) = (w as usize, h as usize);
            for (kind, neighbors) in [
                (Diagonal::Rising, [(1, 0), (0, 1)]),
                (Diagonal::Falling, [(0, 0), (1, 1)]),
            ] {
                let case = format!("{kind:?} {w} pixels wide at scale {scale}");
                let line = diagonal(kind, w as u32, &metrics).unwrap();
                assert_eq!(
                    (line.width, line.height, line.offset),
                    (w, h + 2 * e, (0, -(e as i32) - metrics.baseline)),
                    "{case}"
                );
                let mut canvas = vec![vec![0.0; 2 * w]; 2 * h + 2 * e];
                for (row, col) in neighbors {
                    for y in 0..line.height {
                        for x in 0..w {
                            canvas[row * h + y][col * w + x] += alpha(&line, x, y);
                        }
                    }
                }
                for y in e..2 * h - e {
                    let pixels = &canvas[y + e];
                    let ink: f64 = pixels.iter().sum();
                    let center = pixels
                        .iter()
                        .enumerate()
                        .map(|(x, a)| a * (x as f64 + 0.5))
                        .sum::<f64>()
                        / ink;
                    let across = (y as f64 + 0.5) * w as f64 / h as f64;
                    let on_line = match kind {
                        Diagonal::Rising => 2.0 * w as f64 - across,
                        _ => across,
                    };
                    assert!(
                        (ink - t * length / h as f64).abs() < 0.02,
                        "{case}, row {y}: {ink:.3} pixels of ink"
                    );
                    assert!(
                        (center - on_line).abs() < 0.1,
                        "{case}, row {y}: centered at {center:.3}, not {on_line:.3}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_thick_diagonal_in_a_tiny_cell_keeps_its_whole_band() {
        let base = Font::load("Menlo:h12", 0).metrics(1.0);
        for (cell, t) in [((1, 1), 4), ((1, 10), 4), ((3, 1), 7), ((2, 3), 5)] {
            let metrics = Metrics {
                cell,
                box_line: t,
                ..base
            };
            let (w, h) = cell;
            let band = f64::from(t) * f64::from(w).hypot(f64::from(h));
            for kind in [Diagonal::Rising, Diagonal::Falling] {
                let line = diagonal(kind, w, &metrics).unwrap();
                let ink: f64 = (0..line.height)
                    .flat_map(|y| (0..line.width).map(move |x| (x, y)))
                    .map(|(x, y)| alpha(&line, x, y))
                    .sum();
                assert!(
                    (ink / band - 1.0).abs() < 0.01,
                    "{kind:?} in {cell:?} with t = {t}: {ink:.3} pixels of ink, not {band:.3}"
                );
            }
        }
    }

    #[test]
    fn a_cross_is_both_diagonals() {
        let metrics = Font::load("Menlo:h12", 0).metrics(2.0);
        let [rising, falling, cross] = [Diagonal::Rising, Diagonal::Falling, Diagonal::Cross]
            .map(|kind| diagonal(kind, metrics.cell.0, &metrics).unwrap());
        assert_eq!(
            (cross.width, cross.height, cross.offset),
            (rising.width, rising.height, rising.offset)
        );
        for y in 0..cross.height {
            for x in 0..cross.width {
                let (a, b, both) = (
                    alpha(&rising, x, y),
                    alpha(&falling, x, y),
                    alpha(&cross, x, y),
                );
                assert!(
                    a.max(b) <= both + 0.01 && both <= a + b + 0.01,
                    "({x}, {y}): {a:.3} and {b:.3} make {both:.3}"
                );
            }
        }
    }

    #[test]
    fn a_diagonal_taller_than_the_atlas_has_no_bitmap() {
        let base = Font::load("Menlo:h12", 0).metrics(2.0);
        let metrics = Metrics {
            cell: (base.cell.0, 2049),
            ..base
        };
        for kind in [Diagonal::Rising, Diagonal::Falling, Diagonal::Cross] {
            assert!(
                diagonal(kind, metrics.cell.0, &metrics).is_none(),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn draw_makes_no_bitmap_with_a_side_past_2047_pixels() {
        for (width, height, fits) in [
            (2047, 1, true),
            (1, 2047, true),
            (2048, 1, false),
            (1, 2048, false),
        ] {
            assert_eq!(
                draw(width, height, |_| {}).is_some(),
                fits,
                "{width} by {height}"
            );
        }
    }

    #[test]
    fn a_linespace_that_leaves_the_cell_under_one_point_counts_as_zero() {
        let plain = Font::load("Menlo:h12", 0);
        let barely = Font::load("Menlo:h12", -12);
        assert_eq!(barely.cell.1, plain.cell.1 - 12.0);
        assert!(barely.cell.1 >= 1.0);
        for linespace in [-13, -14, -20, i64::MIN] {
            let font = Font::load("Menlo:h12", linespace);
            assert_eq!(font.cell, plain.cell, "linespace {linespace}");
            assert_eq!(
                font.metrics(2.0),
                plain.metrics(2.0),
                "linespace {linespace}"
            );
        }
    }
}
