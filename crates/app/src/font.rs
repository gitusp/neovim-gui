use std::ptr::{self, NonNull};

use neovim_gui_core::font::{FontSpec, parse_guifont};
use objc2_app_kit::{NSFont, NSFontWeightRegular};
use objc2_core_foundation::{CFDictionary, CFRetained, CFString};
use objc2_core_text::{CTFont, CTFontDescriptor, CTFontOrientation, kCTFontNameAttribute};

/// nvim 0.12.6's default `guifont`. It sizes the first grid, before nvim reports its own value.
pub const STARTUP_GUIFONT: &str = "SF Mono,Menlo,Monaco,Courier New,monospace";

const DEFAULT_HEIGHT: f64 = 12.0;

pub struct Font {
    #[allow(dead_code, reason = "step 4 rasterizes glyphs with it")]
    pub ct: CFRetained<CTFont>,
    /// Cell width and height in points.
    pub cell: (f64, f64),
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
        Font {
            ct,
            cell: (width, ascent + descent + leading + linespace as f64),
        }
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
    use objc2_core_text::CTFontSymbolicTraits;

    use super::*;

    fn describe(font: &Font) -> (String, f64) {
        // SAFETY: `font.ct` is a valid font.
        unsafe { (font.ct.post_script_name().to_string(), font.ct.size()) }
    }

    #[test]
    fn uses_the_first_element_that_coretext_matches() {
        let font = Font::load("NoSuchFont:h20:w9, Menlo:h11", 3);
        assert_eq!(describe(&font), ("Menlo-Regular".to_owned(), 11.0));
        let plain = Font::load("Menlo:h11", 0);
        assert!(plain.cell.0 > 0.0 && plain.cell.0 != 9.0);
        assert_eq!(font.cell, (plain.cell.0, plain.cell.1 + 3.0));

        // D14: kCTFontNameAttribute matches the PostScript name too.
        let font = Font::load("Menlo-Regular", 0);
        assert_eq!(describe(&font), ("Menlo-Regular".to_owned(), 12.0));
    }

    #[test]
    fn falls_back_to_the_system_monospaced_font_at_the_first_size() {
        let font = Font::load("NoSuchFont:h20:w9, AlsoMissing:h30", 0);
        assert_eq!(describe(&font).1, 20.0);
        assert_eq!(font.cell.0, 9.0);
        // SAFETY: `font.ct` is a valid font.
        let traits = unsafe { font.ct.symbolic_traits() };
        assert!(traits.contains(CTFontSymbolicTraits::TraitMonoSpace));
    }
}
