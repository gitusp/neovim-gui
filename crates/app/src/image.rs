#![cfg_attr(not(test), expect(dead_code))]

use std::ffi::c_void;
use std::fs::File;
use std::path::Path;
use std::ptr::NonNull;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2_core_foundation::{CFRetained, CFType, CGAffineTransform, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo,
    CGImageByteOrderInfo, kCGColorSpaceSRGB,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, NSURL};
use objc2_metal::{
    MTLBlitCommandEncoder, MTLCommandBuffer, MTLCommandBufferStatus, MTLCommandEncoder,
    MTLCommandQueue, MTLDevice, MTLOrigin, MTLPixelFormat, MTLRegion, MTLSize, MTLTexture,
    MTLTextureDescriptor, MTLTextureUsage,
};

/// The longest side of a Metal 2D texture on Apple silicon. Longer images shrink to it (spec.md
/// 「読み込み」).
const MAX_SIDE: i32 = 16384;

type Properties = NSDictionary<NSString, AnyObject>;

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    static kCGImagePropertyDPIWidth: &'static NSString;
    static kCGImagePropertyOrientation: &'static NSString;
    static kCGImagePropertyPixelHeight: &'static NSString;
    static kCGImagePropertyPixelWidth: &'static NSString;
    static kCGImageSourceCreateThumbnailFromImageAlways: &'static NSString;
    static kCGImageSourceThumbnailMaxPixelSize: &'static NSString;

    fn CGImageSourceCopyTypeIdentifiers() -> *mut NSArray<NSString>;
    fn CGImageSourceCreateWithURL(
        url: &NSURL,
        options: Option<&Properties>,
    ) -> Option<NonNull<CFType>>;
    fn CGImageSourceGetType(source: &CFType) -> Option<NonNull<NSString>>;
    fn CGImageSourceCopyPropertiesAtIndex(
        source: &CFType,
        index: usize,
        options: Option<&Properties>,
    ) -> *mut Properties;
    fn CGImageSourceCreateThumbnailAtIndex(
        source: &CFType,
        index: usize,
        options: Option<&Properties>,
    ) -> Option<NonNull<CGImage>>;
}

/// One file read by ImageIO: premultiplied BGRA8 pixels in sRGB at the texture's size, and the
/// natural size in points (spec.md 「読み込み」).
pub struct Decoded {
    width: usize,
    height: usize,
    /// `height` rows of `width * 4` bytes, from the top.
    bgra: Vec<u8>,
    pub natural: (f64, f64),
}

/// Reads the first image of the file at `path`, turned upright and shrunk to fit a texture. The
/// error is a short English sentence for people (spec.md 「読み込み」).
pub fn read(path: &Path) -> Result<Decoded, String> {
    let unreadable = || match File::open(path) {
        Err(err) => err.to_string(),
        Ok(_) => "ImageIO cannot read this file as an image".to_owned(),
    };
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    // SAFETY: the source is a new CF object that this function owns.
    let source = unsafe { CGImageSourceCreateWithURL(&url, None).map(|s| CFRetained::from_raw(s)) }
        .ok_or_else(unreadable)?;
    // SAFETY: the source owns its type and outlives it here. The list is a new object that this
    // function owns.
    let (ty, listed) = unsafe {
        let ty = CGImageSourceGetType(&source).map(|ty| ty.as_ref());
        (
            ty.ok_or_else(unreadable)?,
            Retained::from_raw(CGImageSourceCopyTypeIdentifiers()),
        )
    };
    if !listed.is_some_and(|listed| listed.containsObject(ty)) {
        return Err(format!("ImageIO does not list {ty} as an image type"));
    }
    let yes = NSNumber::numberWithBool(true);
    let max = NSNumber::numberWithInt(MAX_SIDE);
    // SAFETY: the keys are ImageIO's constants, and each value has the type ImageIO wants.
    let options = unsafe {
        Properties::from_slices(
            &[
                kCGImageSourceCreateThumbnailFromImageAlways,
                kCGImageSourceThumbnailMaxPixelSize,
            ],
            &[&yes, &max],
        )
    };
    // SAFETY: the image and the properties are new objects that this function owns.
    let (image, properties) = unsafe {
        let image = CGImageSourceCreateThumbnailAtIndex(&source, 0, Some(&options))
            .map(|image| CFRetained::from_raw(image));
        let properties = Retained::from_raw(CGImageSourceCopyPropertiesAtIndex(&source, 0, None));
        (image.ok_or_else(unreadable)?, properties)
    };
    // SAFETY: the key is ImageIO's constant.
    let key = unsafe { kCGImagePropertyOrientation };
    let orientation = number(properties.as_deref(), key).map_or(1, |o| o.integerValue());
    let (width, height, bgra) =
        upright(&image, orientation).ok_or("CoreGraphics cannot draw the image")?;
    Ok(Decoded {
        width,
        height,
        bgra,
        natural: natural_size(properties.as_deref(), orientation, (width, height)),
    })
}

fn number(properties: Option<&Properties>, key: &NSString) -> Option<Retained<NSNumber>> {
    properties?.objectForKey(key)?.downcast().ok()
}

/// Whether the EXIF orientation `orientation` turns the image a quarter turn, which swaps its
/// sides.
fn turns(orientation: isize) -> bool {
    (5..=8).contains(&orientation)
}

/// The size in points of the image before it shrinks: its pixels after orientation, at its
/// horizontal DPI, or 72 when it has none. With no pixel size among the properties, it is
/// `upright`, the size of the pixels read and turned.
fn natural_size(
    properties: Option<&Properties>,
    orientation: isize,
    upright: (usize, usize),
) -> (f64, f64) {
    // SAFETY: the keys are ImageIO's constants.
    let (width, height, dpi) = unsafe {
        (
            number(properties, kCGImagePropertyPixelWidth),
            number(properties, kCGImagePropertyPixelHeight),
            number(properties, kCGImagePropertyDPIWidth),
        )
    };
    let (width, height) = match (width, height) {
        (Some(w), Some(h)) if turns(orientation) => (h.doubleValue(), w.doubleValue()),
        (Some(w), Some(h)) => (w.doubleValue(), h.doubleValue()),
        _ => (upright.0 as f64, upright.1 as f64),
    };
    let dpi = dpi.map_or(0.0, |dpi| dpi.doubleValue());
    let dpi = if dpi > 0.0 { dpi } else { 72.0 };
    (width * 72.0 / dpi, height * 72.0 / dpi)
}

/// `image` turned upright for the EXIF orientation `orientation` and drawn at its own size into
/// premultiplied BGRA8 pixels in sRGB, with their width and height.
fn upright(image: &CGImage, orientation: isize) -> Option<(usize, usize, Vec<u8>)> {
    let stored = (CGImage::width(Some(image)), CGImage::height(Some(image)));
    let (width, height) = if turns(orientation) {
        (stored.1, stored.0)
    } else {
        stored
    };
    let mut bgra = vec![0; width * height * 4];
    // SAFETY: kCGColorSpaceSRGB is a valid color space name.
    let srgb = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
    let info = CGImageByteOrderInfo::Order32Little.0 | CGImageAlphaInfo::PremultipliedFirst.0;
    // SAFETY: `bgra` holds `height` rows of `width * 4` bytes and outlives the context, which
    // drops at the end of this function.
    let context = unsafe {
        CGBitmapContextCreate(
            bgra.as_mut_ptr().cast::<c_void>(),
            width,
            height,
            8,
            width * 4,
            srgb.as_deref(),
            info,
        )
    }?;
    let (w, h) = (stored.0 as f64, stored.1 as f64);
    CGContext::concat_ctm(Some(&context), turn(orientation, w, h));
    CGContext::draw_image(
        Some(&context),
        CGRect::new(CGPoint::ZERO, CGSize::new(w, h)),
        Some(image),
    );
    drop(context);
    Some((width, height, bgra))
}

/// The transform that draws an image of `w` x `h` stored pixels upright for the EXIF orientation
/// `orientation`. Any value outside 1 to 8 draws the pixels as stored. In CoreGraphics, y grows
/// upward.
fn turn(orientation: isize, w: f64, h: f64) -> CGAffineTransform {
    let [a, b, c, d, tx, ty] = match orientation {
        2 => [-1.0, 0.0, 0.0, 1.0, w, 0.0],
        3 => [-1.0, 0.0, 0.0, -1.0, w, h],
        4 => [1.0, 0.0, 0.0, -1.0, 0.0, h],
        5 => [0.0, -1.0, -1.0, 0.0, h, w],
        6 => [0.0, -1.0, 1.0, 0.0, 0.0, w],
        7 => [0.0, 1.0, 1.0, 0.0, 0.0, 0.0],
        8 => [0.0, 1.0, -1.0, 0.0, h, 0.0],
        _ => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    };
    CGAffineTransform { a, b, c, d, tx, ty }
}

/// A texture with every mip level: level 0 from `image`, the rest made on the GPU. Returns when
/// the GPU has finished, so the caller can hand it to main. None when Metal cannot make it.
pub fn texture(
    device: &ProtocolObject<dyn MTLDevice>,
    queue: &ProtocolObject<dyn MTLCommandQueue>,
    image: &Decoded,
) -> Option<Retained<ProtocolObject<dyn MTLTexture>>> {
    // SAFETY: `read` keeps each side between 1 and 16384 pixels, which Metal allows.
    let descriptor = unsafe {
        MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
            MTLPixelFormat::BGRA8Unorm,
            image.width,
            image.height,
            true,
        )
    };
    descriptor.setUsage(MTLTextureUsage::ShaderRead);
    let texture = device.newTextureWithDescriptor(&descriptor)?;
    let region = MTLRegion {
        origin: MTLOrigin { x: 0, y: 0, z: 0 },
        size: MTLSize {
            width: image.width,
            height: image.height,
            depth: 1,
        },
    };
    // SAFETY: `bgra` holds `height` rows of `width * 4` bytes, and `region` is all of level 0.
    // No command uses the new texture yet.
    unsafe {
        texture.replaceRegion_mipmapLevel_withBytes_bytesPerRow(
            region,
            0,
            NonNull::from(&image.bgra[..]).cast(),
            image.width * 4,
        );
    }
    let commands = queue.commandBuffer()?;
    let blit = commands.blitCommandEncoder()?;
    blit.generateMipmapsForTexture(&texture);
    blit.endEncoding();
    commands.commit();
    commands.waitUntilCompleted();
    (commands.status() == MTLCommandBufferStatus::Completed).then_some(texture)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::{env, fs, process};

    use objc2_core_foundation::{CFString, CFURL};
    use objc2_core_graphics::{
        CGBitmapContextCreateImage, CGPDFContextClose, CGPDFContextCreateWithURL,
        kCGColorSpaceDisplayP3,
    };
    use objc2_metal::MTLCreateSystemDefaultDevice;

    use super::*;

    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        static kCGImagePropertyDPIHeight: &'static NSString;
        static kCGImageDestinationEmbedThumbnail: &'static NSString;

        fn CGImageDestinationCreateWithURL(
            url: &NSURL,
            ty: &NSString,
            count: usize,
            options: Option<&Properties>,
        ) -> Option<NonNull<CFType>>;
        fn CGImageDestinationAddImage(
            destination: &CFType,
            image: &CGImage,
            properties: Option<&Properties>,
        );
        fn CGImageDestinationFinalize(destination: &CFType) -> bool;
    }

    const RED: [u8; 4] = [0, 0, 255, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [255, 0, 0, 255];
    const WHITE: [u8; 4] = [255; 4];

    /// An empty directory of its own for each test.
    fn dir(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("neovim-gui-image-{name}-{}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A bitmap context that draws into `bgra` as premultiplied BGRA8 in the color space `space`.
    ///
    /// # Safety
    ///
    /// `space` names a color space, and `bgra` outlives the context.
    unsafe fn context(
        bgra: &mut [u8],
        width: usize,
        height: usize,
        space: &CFString,
    ) -> CFRetained<CGContext> {
        assert_eq!(bgra.len(), width * height * 4);
        let space = CGColorSpace::with_name(Some(space));
        let info = CGImageByteOrderInfo::Order32Little.0 | CGImageAlphaInfo::PremultipliedFirst.0;
        // SAFETY: `bgra` holds `height` rows of `width * 4` bytes, and the caller keeps it.
        unsafe {
            CGBitmapContextCreate(
                bgra.as_mut_ptr().cast(),
                width,
                height,
                8,
                width * 4,
                space.as_deref(),
                info,
            )
        }
        .expect("CoreGraphics makes the bitmap")
    }

    /// An image in the color space `space`, with `pixel(x, y)` as premultiplied BGRA8, from the
    /// top left.
    fn image(
        width: usize,
        height: usize,
        space: &CFString,
        pixel: impl Fn(usize, usize) -> [u8; 4],
    ) -> CFRetained<CGImage> {
        let mut bgra: Vec<u8> = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| pixel(x, y))
            .collect();
        // SAFETY: the callers pass color space names, and `bgra` outlives the context.
        let context = unsafe { context(&mut bgra, width, height, space) };
        CGBitmapContextCreateImage(Some(&context)).expect("CoreGraphics makes the image")
    }

    fn srgb(width: usize, height: usize, pixel: [u8; 4]) -> CFRetained<CGImage> {
        // SAFETY: kCGColorSpaceSRGB is a valid color space name.
        image(width, height, unsafe { kCGColorSpaceSRGB }, |_, _| pixel)
    }

    /// Writes `frames` to `path` as a file of the type `uti`, each frame with `properties`.
    fn write(path: &Path, uti: &str, frames: &[&CGImage], properties: &[(&NSString, &NSNumber)]) {
        let (keys, values): (Vec<&NSString>, Vec<&AnyObject>) = properties
            .iter()
            .map(|&(key, value)| (key, AsRef::<AnyObject>::as_ref(value)))
            .unzip();
        let properties = Properties::from_slices(&keys, &values);
        let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str().unwrap()));
        // SAFETY: the destination is a new CF object that this function owns, and the other
        // arguments are valid objects.
        unsafe {
            let destination =
                CGImageDestinationCreateWithURL(&url, &NSString::from_str(uti), frames.len(), None)
                    .map(|d| CFRetained::from_raw(d))
                    .expect("ImageIO writes the type");
            for frame in frames {
                CGImageDestinationAddImage(&destination, frame, Some(&properties));
            }
            assert!(
                CGImageDestinationFinalize(&destination),
                "ImageIO writes {path:?}"
            );
        }
    }

    fn png(path: &Path, image: &CGImage, properties: &[(&NSString, &NSNumber)]) {
        write(path, "public.png", &[image], properties);
    }

    fn pixel(decoded: &Decoded, x: usize, y: usize) -> [u8; 4] {
        let at = (y * decoded.width + x) * 4;
        decoded.bgra[at..at + 4].try_into().unwrap()
    }

    fn near(a: [u8; 4], b: [u8; 4], tolerance: u8) -> bool {
        a.iter().zip(b).all(|(&a, b)| a.abs_diff(b) <= tolerance)
    }

    #[test]
    fn the_natural_size_is_the_pixels_at_the_horizontal_dpi() {
        let dir = dir("dpi");
        let pixels = srgb(560, 336, RED);
        // SAFETY: the keys are ImageIO's constants.
        let (dpi_width, dpi_height) =
            unsafe { (kCGImagePropertyDPIWidth, kCGImagePropertyDPIHeight) };
        // A file whose horizontal and vertical DPI differ keeps its pixels.
        let cases = [
            ("public.png", Some((144, 144)), (280.0, 168.0)),
            ("public.png", Some((144, 72)), (280.0, 168.0)),
            ("public.png", Some((72, 144)), (560.0, 336.0)),
            ("public.jpeg", Some((144, 72)), (280.0, 168.0)),
            ("public.png", None, (560.0, 336.0)),
        ];
        for (i, (uti, dpi, natural)) in cases.into_iter().enumerate() {
            let numbers = dpi.map(|(w, h)| [w, h].map(NSNumber::numberWithInt));
            let properties: Vec<(&NSString, &NSNumber)> = numbers
                .iter()
                .flat_map(|[w, h]| [(dpi_width, &**w), (dpi_height, &**h)])
                .collect();
            let path = dir.join(i.to_string());
            write(&path, uti, &[&pixels], &properties);
            let decoded = read(&path).unwrap();
            assert_eq!((decoded.width, decoded.height), (560, 336), "{uti} {dpi:?}");
            assert_eq!(decoded.natural, natural, "{uti} {dpi:?}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pixels_are_premultiplied_bgra_in_srgb() {
        let dir = dir("srgb");
        // SAFETY: kCGColorSpaceSRGB is a valid color space name.
        let pixels = image(2, 1, unsafe { kCGColorSpaceSRGB }, |x, _| {
            [[0, 0, 128, 128], [200, 100, 50, 255]][x]
        });
        let path = dir.join("alpha.png");
        png(&path, &pixels, &[]);
        let decoded = read(&path).unwrap();
        assert_eq!(decoded.bgra, [0, 0, 128, 128, 200, 100, 50, 255]);

        // The same sRGB color drawn into Display P3 has other values there.
        let mut p3 = [0; 4];
        // SAFETY: kCGColorSpaceDisplayP3 is a valid color space name, and `p3` outlives the
        // context.
        let context = unsafe { context(&mut p3, 1, 1, kCGColorSpaceDisplayP3) };
        let bounds = CGRect::new(CGPoint::ZERO, CGSize::new(1.0, 1.0));
        CGContext::draw_image(
            Some(&context),
            bounds,
            Some(&srgb(1, 1, [200, 100, 50, 255])),
        );
        let in_p3 = CGBitmapContextCreateImage(Some(&context)).unwrap();
        drop(context);
        assert!(!near(p3, [200, 100, 50, 255], 8), "P3 holds {p3:?}");
        let path = dir.join("p3.png");
        png(&path, &in_p3, &[]);
        let decoded = read(&path).unwrap();
        assert!(
            near(pixel(&decoded, 0, 0), [200, 100, 50, 255], 1),
            "{:?}",
            decoded.bgra
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn each_exif_orientation_turns_the_pixels_and_the_natural_size() {
        let dir = dir("orientations");
        // 3 x 2 pixels that all differ. TIFF keeps them exact.
        let color = |x: usize, y: usize| [40 * x as u8, 100 * y as u8, 200, 255];
        // SAFETY: kCGColorSpaceSRGB is a valid color space name.
        let stored = image(3, 2, unsafe { kCGColorSpaceSRGB }, color);
        // The stored pixel that shows at (x, y) of the upright image, for each EXIF orientation.
        // The tag says where the stored row 0 and column 0 show. For 6, row 0 is the right side
        // and column 0 is the top.
        let shows = |orientation, x, y| match orientation {
            1 => (x, y),
            2 => (2 - x, y),
            3 => (2 - x, 1 - y),
            4 => (x, 1 - y),
            5 => (y, x),
            6 => (y, 1 - x),
            7 => (2 - y, 1 - x),
            _ => (2 - y, x),
        };
        for orientation in 1..=8 {
            let path = dir.join(format!("{orientation}.tiff"));
            // SAFETY: the key is ImageIO's constant.
            let key = unsafe { kCGImagePropertyOrientation };
            let value = NSNumber::numberWithInt(orientation);
            write(&path, "public.tiff", &[&stored], &[(key, &value)]);
            let decoded = read(&path).unwrap();
            let size = if orientation < 5 { (3, 2) } else { (2, 3) };
            assert_eq!((decoded.width, decoded.height), size, "{orientation}");
            assert_eq!(
                decoded.natural,
                (size.0 as f64, size.1 as f64),
                "{orientation}"
            );
            for (x, y) in (0..size.1).flat_map(|y| (0..size.0).map(move |x| (x, y))) {
                let (sx, sy) = shows(orientation, x, y);
                assert_eq!(
                    pixel(&decoded, x, y),
                    color(sx, sy),
                    "{orientation} at {x}, {y}"
                );
            }
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_jpeg_turned_by_exif_takes_its_natural_size_from_its_pixels() {
        let dir = dir("orientation");
        // Quadrants of 32 x 16 pixels, so their middles keep their colors through JPEG.
        let stored = srgb_quadrants(64, 32, [RED, GREEN, BLUE, WHITE]);
        let path = dir.join("6.jpg");
        // SAFETY: the keys are ImageIO's constants.
        let properties = unsafe {
            [
                (kCGImagePropertyOrientation, &*NSNumber::numberWithInt(6)),
                (kCGImagePropertyDPIWidth, &*NSNumber::numberWithInt(144)),
                (kCGImagePropertyDPIHeight, &*NSNumber::numberWithInt(144)),
            ]
        };
        write(&path, "public.jpeg", &[&stored], &properties);
        let decoded = read(&path).unwrap();
        assert_eq!((decoded.width, decoded.height), (32, 64));
        assert_eq!(decoded.natural, (16.0, 32.0));
        // Orientation 6 shows the stored image turned a quarter turn clockwise, so the stored top
        // left shows at the top right.
        let middles = [(8, 16), (24, 16), (8, 48), (24, 48)].map(|(x, y)| pixel(&decoded, x, y));
        for (got, want) in middles.into_iter().zip([BLUE, RED, WHITE, GREEN]) {
            assert!(near(got, want, 8), "{got:?} is not {want:?}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    /// `width` x `height` pixels in four quadrants: top left, top right, bottom left, bottom right.
    fn srgb_quadrants(width: usize, height: usize, colors: [[u8; 4]; 4]) -> CFRetained<CGImage> {
        // SAFETY: kCGColorSpaceSRGB is a valid color space name.
        image(width, height, unsafe { kCGColorSpaceSRGB }, |x, y| {
            colors[usize::from(x >= width / 2) + 2 * usize::from(y >= height / 2)]
        })
    }

    #[test]
    fn a_long_side_over_16384_shrinks_to_16384() {
        let dir = dir("shrink");
        for (width, height) in [(20000, 10), (10, 20000)] {
            let path = dir.join(format!("{width}x{height}.png"));
            png(&path, &srgb(width, height, RED), &[]);
            let decoded = read(&path).unwrap();
            let (long, short) = if width > height {
                (decoded.width, decoded.height)
            } else {
                (decoded.height, decoded.width)
            };
            assert_eq!(long, 16384, "{width}x{height}");
            assert!(
                (8..=9).contains(&short),
                "{width}x{height} keeps its shape: {short}"
            );
            assert_eq!(decoded.natural, (width as f64, height as f64));
            assert!(decoded.bgra.chunks(4).all(|p| p == RED));
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn images_up_to_16384_keep_their_size() {
        let dir = dir("keep");
        for (width, height) in [(1, 1), (3, 5), (567, 341), (16384, 3), (2, 16384)] {
            let path = dir.join(format!("{width}x{height}.png"));
            png(&path, &srgb(width, height, GREEN), &[]);
            let decoded = read(&path).unwrap();
            assert_eq!((decoded.width, decoded.height), (width, height));
            assert_eq!(decoded.natural, (width as f64, height as f64));
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_jpeg_with_a_small_embedded_thumbnail_gives_the_whole_image() {
        let dir = dir("thumbnail");
        let path = dir.join("thumbnail.jpg");
        // SAFETY: the key is ImageIO's constant.
        let embed = unsafe { kCGImageDestinationEmbedThumbnail };
        write(
            &path,
            "public.jpeg",
            &[&srgb(1200, 800, BLUE)],
            &[(embed, &NSNumber::numberWithBool(true))],
        );
        // SAFETY: the source and the image are new CF objects owned here, and the key is
        // ImageIO's constant.
        let embedded = unsafe {
            let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str().unwrap()));
            let source = CFRetained::from_raw(CGImageSourceCreateWithURL(&url, None).unwrap());
            let max = NSNumber::numberWithInt(MAX_SIDE);
            let options =
                Properties::from_slices(&[kCGImageSourceThumbnailMaxPixelSize], &[max.as_ref()]);
            let image = CGImageSourceCreateThumbnailAtIndex(&source, 0, Some(&options)).unwrap();
            CGImage::width(Some(&CFRetained::from_raw(image)))
        };
        assert!(
            embedded < 1200,
            "the file has a smaller thumbnail, {embedded} wide"
        );
        let decoded = read(&path).unwrap();
        assert_eq!((decoded.width, decoded.height), (1200, 800));
        assert_eq!(decoded.natural, (1200.0, 800.0));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_animated_gif_gives_its_first_frame() {
        let dir = dir("gif");
        let path = dir.join("two.gif");
        let frames = [srgb(4, 3, RED), srgb(4, 3, BLUE)];
        write(&path, "com.compuserve.gif", &[&frames[0], &frames[1]], &[]);
        let decoded = read(&path).unwrap();
        assert_eq!((decoded.width, decoded.height), (4, 3));
        assert!(
            decoded
                .bgra
                .chunks(4)
                .all(|p| near(p.try_into().unwrap(), RED, 2))
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn files_imageio_cannot_read_are_errors() {
        let dir = dir("errors");
        let svg = dir.join("square.svg");
        fs::write(
            &svg,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#,
        )
        .unwrap();
        let pdf = dir.join("square.pdf");
        let url = NSURL::fileURLWithPath(&NSString::from_str(pdf.to_str().unwrap()));
        // SAFETY: NSURL and CFURL are toll-free bridged.
        let url = unsafe { &*Retained::as_ptr(&url).cast::<CFURL>() };
        let page = CGRect::new(CGPoint::ZERO, CGSize::new(10.0, 10.0));
        // SAFETY: `page` is a valid rectangle.
        let context = unsafe { CGPDFContextCreateWithURL(Some(url), &page, None) }.unwrap();
        // SAFETY: `page` is a valid rectangle.
        unsafe { CGContext::begin_page(Some(&context), &page) };
        CGContext::set_rgb_fill_color(Some(&context), 1.0, 0.0, 0.0, 1.0);
        CGContext::fill_rect(Some(&context), page);
        CGContext::end_page(Some(&context));
        CGPDFContextClose(Some(&context));
        drop(context);
        let text = dir.join("notes.txt");
        fs::write(&text, "not an image\n").unwrap();
        for path in [svg, pdf, text, dir.join("missing.png"), dir.clone()] {
            assert!(read(&path).is_err(), "{path:?} reads as an image");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_texture_holds_the_pixels_and_every_mip_level() {
        let dir = dir("texture");
        let device = MTLCreateSystemDefaultDevice().expect("the Mac has a Metal device");
        let queue = device
            .newCommandQueue()
            .expect("Metal makes a command queue");
        let path = dir.join("7x5.png");
        png(&path, &srgb_quadrants(7, 5, [RED, GREEN, BLUE, WHITE]), &[]);
        let decoded = read(&path).unwrap();
        let quadrants = texture(&device, &queue, &decoded).unwrap();
        assert_eq!(quadrants.pixelFormat(), MTLPixelFormat::BGRA8Unorm);
        assert_eq!((quadrants.width(), quadrants.height()), (7, 5));
        let levels: Vec<Vec<u8>> = (0..quadrants.mipmapLevelCount())
            .map(|level| level_bytes(&quadrants, level))
            .collect();
        assert_eq!(levels.len(), 3, "7 x 5, 3 x 2 and 1 x 1");
        assert_eq!(levels[0], decoded.bgra);

        let path = dir.join("uniform.png");
        let color = [40, 80, 200, 255];
        png(&path, &srgb(300, 20, color), &[]);
        let decoded = read(&path).unwrap();
        let uniform = texture(&device, &queue, &decoded).unwrap();
        assert_eq!(
            uniform.mipmapLevelCount(),
            9,
            "300 wide halves 8 times to 1"
        );
        for level in 0..uniform.mipmapLevelCount() {
            let bytes = level_bytes(&uniform, level);
            assert!(
                bytes
                    .chunks(4)
                    .all(|p| near(p.try_into().unwrap(), color, 1)),
                "level {level} has the image's color"
            );
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    fn level_bytes(texture: &ProtocolObject<dyn MTLTexture>, level: usize) -> Vec<u8> {
        let width = (texture.width() >> level).max(1);
        let height = (texture.height() >> level).max(1);
        let mut bytes = vec![0u8; width * height * 4];
        let region = MTLRegion {
            origin: MTLOrigin { x: 0, y: 0, z: 0 },
            size: MTLSize {
                width,
                height,
                depth: 1,
            },
        };
        // SAFETY: `bytes` holds the whole level, and the GPU has finished with the texture.
        unsafe {
            texture.getBytes_bytesPerRow_fromRegion_mipmapLevel(
                NonNull::from(&mut bytes[..]).cast(),
                width * 4,
                region,
                level,
            );
        }
        bytes
    }
}
