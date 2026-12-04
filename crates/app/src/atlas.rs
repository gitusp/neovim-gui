use std::collections::HashMap;
use std::ptr::NonNull;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_metal::{
    MTLDevice, MTLOrigin, MTLPixelFormat, MTLRegion, MTLSize, MTLTexture, MTLTextureDescriptor,
    MTLTextureUsage,
};

use crate::font::{Bitmap, Font, arc, diagonal, run_wave, undercurl};
use crate::frame::{Drawn, Glyph, Glyphs, Metrics};

/// The atlas texture is SIZE x SIZE pixels (spec.md 「atlas」).
pub const SIZE: usize = 2048;

/// The empty pixels between images, so linear sampling never reaches a neighbor.
const GAP: usize = 1;

/// Past this many keys, the atlas remembers no new key with no image, since such a key takes no
/// room in it (D31).
const MAX_KEYS: usize = 65536;

/// Glyph images for one font at one backing scale, packed into one BGRA8 texture.
pub struct Atlas {
    texture: Retained<ProtocolObject<dyn MTLTexture>>,
    font: Font,
    scale: f64,
    pub metrics: Metrics,
    /// For each scale in use, as its percent, one map per style (bold, italic), keyed by the cell
    /// text, so a lookup allocates nothing. The font's own size, 100, comes first.
    glyphs: Vec<(u16, Styles)>,
    drawn: HashMap<Drawn, Option<Glyph>>,
    /// None when CoreGraphics cannot make it or even an empty atlas cannot hold it (spec.md
    /// 「atlas」).
    undercurl: Option<Glyph>,
    shelf: Shelf,
    /// The shelf as `clear` leaves it, with only the undercurl in it, if there is one.
    cleared: Shelf,
    /// Set when an image that a cleared atlas holds did not fit, or a new key with no image came
    /// past `MAX_KEYS`, so the caller clears the atlas and builds the frame again.
    full: bool,
}

struct Full;

type Styles = [HashMap<String, Option<Glyph>>; 4];

/// The shelf packer's cursor: images go left to right along the current shelf.
#[derive(Clone, Copy, Default)]
struct Shelf {
    x: usize,
    y: usize,
    height: usize,
}

impl Atlas {
    pub fn new(device: &ProtocolObject<dyn MTLDevice>, font: &Font, scale: f64) -> Atlas {
        // SAFETY: the size is within Metal's texture limits, and a single level needs no mipmaps.
        let descriptor = unsafe {
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                MTLPixelFormat::BGRA8Unorm,
                SIZE,
                SIZE,
                false,
            )
        };
        descriptor.setUsage(MTLTextureUsage::ShaderRead);
        let texture = device
            .newTextureWithDescriptor(&descriptor)
            .expect("Metal makes the atlas texture");
        let mut atlas = Atlas {
            texture,
            font: font.clone(),
            scale,
            metrics: font.metrics(scale),
            glyphs: vec![(100, Styles::default())],
            drawn: HashMap::new(),
            undercurl: None,
            shelf: Shelf::default(),
            cleared: Shelf::default(),
            full: false,
        };
        atlas.clear();
        atlas
    }

    pub fn texture(&self) -> &ProtocolObject<dyn MTLTexture> {
        &self.texture
    }

    pub fn font(&self) -> &Font {
        &self.font
    }

    pub fn scale(&self) -> f64 {
        self.scale
    }

    /// Drops every image. The GPU must be done with the frames that sampled them.
    pub fn clear(&mut self) {
        self.glyphs.truncate(1);
        self.glyphs[0].1.iter_mut().for_each(HashMap::clear);
        self.drawn.clear();
        self.shelf = Shelf::default();
        self.full = false;
        self.undercurl = undercurl(&self.metrics).and_then(|wave| self.insert(&wave));
        self.cleared = self.shelf;
    }

    pub fn full(&self) -> bool {
        self.full
    }

    /// Whether `bitmap` fits the atlas as `clear` leaves it.
    fn fits_cleared(&self, bitmap: &Bitmap) -> bool {
        let mut shelf = self.cleared;
        shelf.place(bitmap.width, bitmap.height).is_some()
    }

    fn pack(&mut self, bitmap: Option<Bitmap>) -> Result<Option<Glyph>, Full> {
        let glyph = match bitmap {
            None => None,
            Some(bitmap) => {
                let glyph = self.insert(&bitmap);
                if glyph.is_none() && self.fits_cleared(&bitmap) {
                    self.full = true;
                }
                glyph
            }
        };
        let keys = self.keys();
        if glyph.is_none() && keys >= MAX_KEYS {
            self.full = true;
            return Err(Full);
        }
        Ok(glyph)
    }

    /// How many keys the atlas remembers, with or without an image (D31).
    fn keys(&self) -> usize {
        let glyphs = self.glyphs.iter().flat_map(|(_, styles)| styles);
        glyphs.map(HashMap::len).sum::<usize>() + self.drawn.len()
    }

    fn insert(&mut self, bitmap: &Bitmap) -> Option<Glyph> {
        let (x, y) = self.shelf.place(bitmap.width, bitmap.height)?;
        let region = MTLRegion {
            origin: MTLOrigin { x, y, z: 0 },
            size: MTLSize {
                width: bitmap.width,
                height: bitmap.height,
                depth: 1,
            },
        };
        // SAFETY: `pixels` holds `height` rows of `width * 4` bytes, and `region` lies inside the
        // texture. New images go where no frame in flight samples.
        unsafe {
            self.texture
                .replaceRegion_mipmapLevel_withBytes_bytesPerRow(
                    region,
                    0,
                    NonNull::from(&bitmap.pixels[0]).cast(),
                    bitmap.width * 4,
                );
        }
        Some(Glyph {
            atlas: [x, y, bitmap.width, bitmap.height].map(|n| n as f32),
            offset: bitmap.offset,
            advance: bitmap.advance,
            color: bitmap.color,
        })
    }
}

impl Glyphs for Atlas {
    /// A glyph at another scale is the font's outline at `percent` of the font size, so it
    /// rasterizes at that share of the backing scale (spec.md 「並びを描く」, 「小さく描く文字」).
    fn glyph(&mut self, text: &str, bold: bool, italic: bool, percent: u16) -> Option<Glyph> {
        let style = usize::from(bold) | usize::from(italic) << 1;
        let index = match self.glyphs.iter().position(|(p, _)| *p == percent) {
            Some(index) => index,
            None => {
                self.glyphs.push((percent, Styles::default()));
                self.glyphs.len() - 1
            }
        };
        if let Some(glyph) = self.glyphs[index].1[style].get(text) {
            return *glyph;
        }
        let scale = self.scale * f64::from(percent) / 100.0;
        let glyph = self
            .pack(self.font.rasterize(text, bold, italic, scale))
            .ok()?;
        self.glyphs[index].1[style].insert(text.to_owned(), glyph);
        glyph
    }

    fn drawn(&mut self, shape: Drawn) -> Option<Glyph> {
        if let Some(glyph) = self.drawn.get(&shape) {
            return *glyph;
        }
        let bitmap = match shape {
            Drawn::Curve { corner, width } => arc(corner, width, &self.metrics),
            Drawn::Diagonal { lines, width } => diagonal(lines, width, &self.metrics),
            Drawn::Wave {
                width,
                periods,
                percent,
            } => run_wave(width, periods, percent, &self.metrics),
        };
        let glyph = self.pack(bitmap).ok()?;
        self.drawn.insert(shape, glyph);
        glyph
    }

    fn undercurl(&mut self) -> Option<Glyph> {
        self.undercurl
    }
}

/// Whether an image `width` by `height` pixels fits an empty atlas (spec.md 「atlas」).
pub fn fits_empty(width: usize, height: usize) -> bool {
    Shelf::default().place(width, height).is_some()
}

impl Shelf {
    fn place(&mut self, width: usize, height: usize) -> Option<(usize, usize)> {
        let (width, height) = (width + GAP, height + GAP);
        let mut shelf = *self;
        if shelf.x + width > SIZE {
            shelf = Shelf {
                x: 0,
                y: shelf.y + shelf.height,
                height: 0,
            };
        }
        if width > SIZE || shelf.y + height > SIZE {
            return None;
        }
        let at = (shelf.x, shelf.y);
        shelf.x += width;
        shelf.height = shelf.height.max(height);
        *self = shelf;
        Some(at)
    }
}

#[cfg(test)]
mod tests {
    use objc2_metal::MTLCreateSystemDefaultDevice;

    use super::*;
    use crate::frame::{Corner, Diagonal};

    fn new_atlas(font: &Font, scale: f64) -> Atlas {
        let device = MTLCreateSystemDefaultDevice().expect("the Mac has a Metal device");
        Atlas::new(&device, font, scale)
    }

    #[test]
    fn only_a_glyph_that_a_cleared_atlas_holds_asks_for_a_clear() {
        // At 500 points and scale 2, ﷽ is wider than the atlas. Zapfino's G fits an empty atlas,
        // but neither right of nor below the undercurl that a cleared atlas holds.
        let zapfino = Font::load("Zapfino:h500", 0);
        let mut atlas = new_atlas(&zapfino, 2.0);
        for text in ["\u{FDFD}", "G", "\u{FDFD}"] {
            assert_eq!(atlas.glyph(text, false, false, 100), None);
            assert!(
                !atlas.full(),
                "{text} fits no cleared atlas, so a clear would not help it"
            );
        }

        // Cells 2200 pixels wide leave no undercurl, so a cleared atlas is empty. d finds no room
        // right of or below G, but it fits an empty atlas.
        let mut wide = zapfino.clone();
        wide.cell.0 = 1100.0;
        let mut atlas = new_atlas(&wide, 2.0);
        assert_eq!(atlas.undercurl(), None);
        assert!(atlas.glyph("G", false, false, 100).is_some());
        assert_eq!(atlas.glyph("d", false, false, 100), None);
        assert!(atlas.full(), "d asks for a clear");

        let mut atlas = new_atlas(&Font::load("Menlo:h400", 0), 1.0);
        let unfit = ('!'..='~')
            .map(String::from)
            .find(|text| atlas.glyph(text, false, false, 100).is_none() && atlas.full())
            .expect("the printable ASCII glyphs at 400 points fill the atlas");
        assert_eq!(
            atlas.glyphs[0].1[0].get(&unfit),
            Some(&None),
            "{unfit} finds no room until the clear, so the atlas remembers it"
        );
        atlas.clear();
        assert!(!atlas.full());
        assert!(
            atlas.glyph(&unfit, false, false, 100).is_some(),
            "{unfit} fits once the atlas is cleared"
        );
    }

    #[test]
    fn past_65536_keys_only_a_new_key_with_no_image_asks_for_a_clear() {
        let mut atlas = new_atlas(&Font::load("Menlo:h12", 0), 1.0);
        // A space and two of the 256 variation selectors draw nothing, so these 65536 keys take no
        // room in the atlas.
        let selectors = || ('\u{FE00}'..='\u{FE0F}').chain('\u{E0100}'..='\u{E01EF}');
        for a in selectors() {
            for b in selectors() {
                assert_eq!(atlas.glyph(&format!(" {a}{b}"), false, false, 100), None);
            }
        }
        assert!(!atlas.full());
        assert_eq!(atlas.glyph(" \u{FE00}\u{FE00}", false, false, 100), None);
        assert!(!atlas.full(), "a key the atlas has asks for no clear");
        // The frame built again after a clear meets the same 65536 keys before A, so A must draw
        // here.
        assert!(atlas.glyph("A", false, false, 100).is_some(), "A draws");
        assert!(
            !atlas.full(),
            "A takes room in the atlas, so it asks for no clear"
        );
        assert_eq!(atlas.glyph(" ", false, false, 100), None);
        assert!(atlas.full(), "a new key with no image asks for a clear");
        assert_eq!(atlas.keys(), MAX_KEYS + 1, "the space is not remembered");
        atlas.clear();
        assert_eq!(atlas.glyph(" ", false, false, 100), None);
        assert!(
            !atlas.full(),
            "a cleared atlas remembers keys with no image again"
        );
    }

    #[test]
    fn shelves_fill_left_to_right_then_top_to_bottom_until_full() {
        let mut shelf = Shelf::default();
        assert_eq!(shelf.place(1000, 10), Some((0, 0)));
        assert_eq!(shelf.place(1000, 20), Some((1001, 0)));
        // 2002 + 47 > 2048: a new shelf starts below the tallest image of the last one.
        assert_eq!(shelf.place(46, 5), Some((0, 21)));
        assert_eq!(shelf.place(SIZE, 1), None);
        let mut shelf = Shelf::default();
        assert_eq!(shelf.place(10, SIZE - 1), Some((0, 0)));
        assert_eq!(shelf.place(SIZE - 12, 1), Some((11, 0)));
        assert_eq!(
            shelf.place(1, 1),
            None,
            "no shelf fits below a full-height one"
        );
    }

    #[test]
    fn an_image_that_finds_no_room_leaves_the_shelf_as_it_was() {
        let mut shelf = Shelf::default();
        assert_eq!(shelf.place(600, 100), Some((0, 0)));
        assert_eq!(shelf.place(SIZE, 1), None, "wider than the atlas");
        assert_eq!(shelf.place(1000, 1900), Some((601, 0)));
        assert_eq!(shelf.place(1000, 1900), None, "no room below");
        assert_eq!(shelf.place(400, 1900), Some((1602, 0)));
    }

    #[test]
    fn an_arcs_curve_is_an_image_of_its_square() {
        let menlo = Font::load("Menlo", 0);
        let mut atlas = new_atlas(&menlo, 2.0);
        let size = atlas.metrics.arc_size() as f32;
        let corner = Drawn::Curve {
            corner: Corner {
                right: true,
                down: true,
            },
            width: atlas.metrics.cell.0,
        };
        let curve = atlas.drawn(corner).expect("the curve fits");
        assert_eq!(curve.atlas[2..], [size, size]);

        // A 1-pixel cell leaves a square 0 pixels on a side, which CoreGraphics cannot make.
        let mut tiny = menlo.clone();
        tiny.cell = (0.2, 0.2);
        let mut atlas = new_atlas(&tiny, 2.0);
        assert_eq!(atlas.drawn(corner), None);
        assert!(!atlas.full());
    }

    #[test]
    fn a_narrow_and_a_wide_diagonal_get_images_as_wide_as_their_spans() {
        let mut atlas = new_atlas(&Font::load("Menlo:h12", 0), 2.0);
        assert_eq!((atlas.metrics.cell, atlas.metrics.box_line), ((14, 28), 2));
        let baseline = atlas.metrics.baseline;
        for (width, size, offset) in [
            (14, [14.0, 34.0], (0, -3 - baseline)),
            (28, [28.0, 32.0], (0, -2 - baseline)),
        ] {
            let line = atlas
                .drawn(Drawn::Diagonal {
                    lines: Diagonal::Rising,
                    width,
                })
                .expect("the diagonal fits");
            assert_eq!(line.atlas[2..], size, "{width} pixels wide");
            assert_eq!(line.offset, offset, "{width} pixels wide");
        }
    }

    #[test]
    fn an_undercurl_wider_than_the_atlas_leaves_the_glyphs_working() {
        let mut font = Font::load("Menlo", 0);
        font.cell.0 = 1100.0;
        let mut atlas = new_atlas(&font, 2.0);
        assert_eq!(atlas.undercurl(), None);
        assert!(atlas.glyph("a", false, false, 100).is_some());
    }
}
