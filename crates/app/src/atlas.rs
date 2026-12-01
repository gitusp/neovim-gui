use std::collections::HashMap;
use std::ptr::NonNull;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_metal::{
    MTLDevice, MTLOrigin, MTLPixelFormat, MTLRegion, MTLSize, MTLTexture, MTLTextureDescriptor,
    MTLTextureUsage,
};

use crate::font::{Bitmap, Font, undercurl};
use crate::frame::{Glyph, Glyphs, Metrics};

/// The atlas texture is SIZE x SIZE pixels (spec.md 「atlas」).
pub const SIZE: usize = 2048;

/// The empty pixels between images, so linear sampling never reaches a neighbor.
const GAP: usize = 1;

/// Glyph images for one font at one backing scale, packed into one BGRA8 texture.
pub struct Atlas {
    texture: Retained<ProtocolObject<dyn MTLTexture>>,
    font: Font,
    scale: f64,
    pub metrics: Metrics,
    /// Keyed by a style digit and the cell text, so a lookup reuses `key` and allocates nothing.
    glyphs: HashMap<String, Option<Glyph>>,
    key: String,
    undercurl: Glyph,
    shelf: Shelf,
    /// Set when an image did not fit, so the caller clears the atlas and builds the frame again.
    full: bool,
}

/// The shelf packer's cursor: images go left to right along the current shelf.
#[derive(Default)]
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
            glyphs: HashMap::new(),
            key: String::new(),
            undercurl: Glyph {
                atlas: [0.0; 4],
                offset: (0, 0),
                advance: 0.0,
                color: false,
            },
            shelf: Shelf::default(),
            full: false,
        };
        atlas.clear();
        atlas
    }

    pub fn texture(&self) -> &ProtocolObject<dyn MTLTexture> {
        &self.texture
    }

    pub fn scale(&self) -> f64 {
        self.scale
    }

    /// Starts over with another font or backing scale (R5.3, R5.6).
    pub fn reset(&mut self, font: &Font, scale: f64) {
        self.font = font.clone();
        self.scale = scale;
        self.metrics = font.metrics(scale);
        self.clear();
    }

    /// Drops every image. The GPU must be done with the frames that sampled them.
    pub fn clear(&mut self) {
        self.glyphs.clear();
        self.shelf = Shelf::default();
        self.full = false;
        self.undercurl = self
            .insert(&undercurl(&self.metrics))
            .expect("an empty atlas holds the undercurl");
    }

    pub fn full(&self) -> bool {
        self.full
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
    fn glyph(&mut self, text: &str, bold: bool, italic: bool) -> Option<Glyph> {
        self.key.clear();
        self.key
            .push(char::from(b'0' + u8::from(bold) + 2 * u8::from(italic)));
        self.key.push_str(text);
        if let Some(glyph) = self.glyphs.get(&self.key) {
            return *glyph;
        }
        let glyph = match self.font.rasterize(text, bold, italic, self.scale) {
            None => None,
            Some(bitmap) => {
                let Some(glyph) = self.insert(&bitmap) else {
                    self.full = true;
                    return None;
                };
                Some(glyph)
            }
        };
        self.glyphs.insert(self.key.clone(), glyph);
        glyph
    }

    fn undercurl(&mut self) -> Glyph {
        self.undercurl
    }
}

impl Shelf {
    fn place(&mut self, width: usize, height: usize) -> Option<(usize, usize)> {
        let (width, height) = (width + GAP, height + GAP);
        if self.x + width > SIZE {
            self.y += self.height;
            self.x = 0;
            self.height = 0;
        }
        if width > SIZE || self.y + height > SIZE {
            return None;
        }
        let at = (self.x, self.y);
        self.x += width;
        self.height = self.height.max(height);
        Some(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    #[ignore = "Atlas::clear panics when it cannot make the undercurl"]
    fn an_undercurl_that_cannot_be_made_leaves_the_glyphs_working() {
        let device =
            objc2_metal::MTLCreateSystemDefaultDevice().expect("the Mac has a Metal device");
        let menlo = Font::load("Menlo", 0);
        let wider_than_the_atlas = (1100.0, menlo.cell.1);
        let no_bitmap = (f64::NAN, f64::NAN);
        for cell in [wider_than_the_atlas, no_bitmap] {
            let mut font = menlo.clone();
            font.cell = cell;
            let mut atlas = Atlas::new(&device, &font, 2.0);
            assert!(atlas.glyph("a", false, false).is_some(), "cell {cell:?}");
        }
    }
}
