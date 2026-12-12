use std::collections::HashMap;
use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::mpsc::{self, Sender};
use std::thread;

use neovim_gui_core::image::Notification;
use neovim_gui_core::rpc::Request;

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2_core_foundation::{CFRetained, CFType, CGAffineTransform, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextGetData, CGBlendMode, CGColorSpace, CGContext, CGImage,
    CGImageAlphaInfo, CGImageByteOrderInfo, kCGColorSpaceSRGB,
};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
use objc2_metal::{
    MTLBlitCommandEncoder, MTLCommandBuffer, MTLCommandBufferStatus, MTLCommandEncoder,
    MTLCommandQueue, MTLCreateSystemDefaultDevice, MTLDevice, MTLOrigin, MTLPixelFormat, MTLRegion,
    MTLSize, MTLTexture, MTLTextureDescriptor, MTLTextureUsage,
};

/// The longest side of a Metal 2D texture on Apple silicon. Longer images shrink to it (spec.md
/// 「読み込み」).
const MAX_SIDE: i32 = 16384;
const POINTS_PER_INCH: f64 = 72.0;
/// open(2) returns at once for a named pipe with no writer (spec.md 「読み込み」).
const O_NONBLOCK: i32 = 0x0004;

type Properties = NSDictionary<NSString, AnyObject>;

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    static kCGImagePropertyDPIWidth: &'static NSString;
    static kCGImagePropertyOrientation: &'static NSString;
    static kCGImagePropertyPixelHeight: &'static NSString;
    static kCGImagePropertyPixelWidth: &'static NSString;
    static kCGImageSourceCreateThumbnailFromImageAlways: &'static NSString;
    static kCGImageSourceThumbnailMaxPixelSize: &'static NSString;

    fn CGImageSourceCreateWithURL(
        url: &NSURL,
        options: Option<&Properties>,
    ) -> Option<NonNull<CFType>>;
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

struct Decoded {
    width: usize,
    height: usize,
    /// CoreGraphics owns these bytes, because malloc can keep a freed `Vec` of this size resident
    /// (decisions.md D63).
    bitmap: CFRetained<CGContext>,
    natural: (f64, f64),
}

impl Decoded {
    fn bgra(&self) -> &[u8] {
        let data = CGBitmapContextGetData(Some(&self.bitmap));
        // SAFETY: `bitmap` holds `height` rows of `width * 4` bytes until it drops, and nothing
        // draws into it after `upright`.
        unsafe { std::slice::from_raw_parts(data.cast::<u8>(), self.width * self.height * 4) }
    }
}

fn read(path: &Path) -> Result<Decoded, String> {
    let unreadable = || match OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK)
        .open(path)
    {
        Err(err) => err.to_string(),
        Ok(_) => "ImageIO cannot read this file as an image".to_owned(),
    };
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    // SAFETY: the source is a new CF object that this function owns.
    let source = unsafe { CGImageSourceCreateWithURL(&url, None).map(|s| CFRetained::from_raw(s)) }
        .ok_or_else(unreadable)?;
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
    let (width, height, bitmap) =
        upright(&image, orientation).ok_or("CoreGraphics cannot draw the image")?;
    Ok(Decoded {
        width,
        height,
        bitmap,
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
    let dpi = if dpi > 0.0 { dpi } else { POINTS_PER_INCH };
    (
        width * POINTS_PER_INCH / dpi,
        height * POINTS_PER_INCH / dpi,
    )
}

fn upright(image: &CGImage, orientation: isize) -> Option<(usize, usize, CFRetained<CGContext>)> {
    let stored = (CGImage::width(Some(image)), CGImage::height(Some(image)));
    let (width, height) = if turns(orientation) {
        (stored.1, stored.0)
    } else {
        stored
    };
    // SAFETY: kCGColorSpaceSRGB is a valid color space name.
    let srgb = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
    let info = CGImageByteOrderInfo::Order32Little.0 | CGImageAlphaInfo::PremultipliedFirst.0;
    // SAFETY: with no `data`, CoreGraphics allocates the bytes and frees them when the context
    // drops.
    let bitmap = unsafe {
        CGBitmapContextCreate(
            std::ptr::null_mut(),
            width,
            height,
            8,
            width * 4,
            srgb.as_deref(),
            info,
        )
    }?;
    // CoreGraphics does not say that it clears the bytes, so the image replaces them.
    CGContext::set_blend_mode(Some(&bitmap), CGBlendMode::Copy);
    let (w, h) = (stored.0 as f64, stored.1 as f64);
    CGContext::concat_ctm(Some(&bitmap), turn(orientation, w, h));
    CGContext::draw_image(
        Some(&bitmap),
        CGRect::new(CGPoint::ZERO, CGSize::new(w, h)),
        Some(image),
    );
    Some((width, height, bitmap))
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

fn texture(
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
            NonNull::from(image.bgra()).cast(),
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

pub struct Image {
    pub texture: Retained<ProtocolObject<dyn MTLTexture>>,
    pub natural: (f64, f64),
}

// SAFETY: the image thread waits for the GPU to finish the mip levels, then hands the texture to
// main and keeps no reference to it, so one thread at a time uses it (spec.md 「スレッド」).
unsafe impl Send for Image {}

pub struct Loaded {
    pub id: u16,
    pub ticket: u64,
    pub result: Result<Image, String>,
}

struct Job {
    id: u16,
    ticket: u64,
    path: PathBuf,
}

pub struct Loader(Sender<Job>);

pub fn spawn(mut on_loaded: impl FnMut(Loaded) + Send + 'static) -> Loader {
    let (jobs, queue) = mpsc::channel::<Job>();
    thread::spawn(move || {
        let mut gpu = None;
        for Job { id, ticket, path } in queue {
            // A thread from thread::spawn has no autorelease pool (decisions.md D70).
            let result = autoreleasepool(|_| {
                let (device, queue) = gpu.get_or_insert_with(|| {
                    let device =
                        MTLCreateSystemDefaultDevice().expect("the Mac has a Metal device");
                    let queue = device
                        .newCommandQueue()
                        .expect("Metal makes a command queue");
                    (device, queue)
                });
                read(&path).and_then(|decoded| {
                    let texture = texture(device, queue, &decoded)
                        .ok_or("Metal cannot make a texture of the image")?;
                    Ok(Image {
                        texture,
                        natural: decoded.natural,
                    })
                })
            });
            on_loaded(Loaded { id, ticket, result });
        }
    });
    Loader(jobs)
}

enum Slot {
    Loading(u64),
    Ready(Image),
}

pub struct Images {
    loader: Loader,
    slots: HashMap<u16, Slot>,
    ticket: u64,
}

impl Images {
    pub fn new(loader: Loader) -> Images {
        Images {
            loader,
            slots: HashMap::new(),
            ticket: 0,
        }
    }

    pub fn handle(&mut self, notification: Notification) -> Option<Request> {
        match notification {
            Notification::Load { id, .. } if self.slots.contains_key(&id) => {
                Some(Request::ImageFailed {
                    id,
                    error: format!("image {id} is loaded or loading already"),
                })
            }
            Notification::Load { id, path } if !Path::new(&path).is_absolute() => {
                Some(Request::ImageFailed {
                    id,
                    error: format!("{path} is not an absolute path"),
                })
            }
            Notification::Load { id, path } => {
                self.ticket += 1;
                self.slots.insert(id, Slot::Loading(self.ticket));
                let job = Job {
                    id,
                    ticket: self.ticket,
                    path: PathBuf::from(path),
                };
                let _ = self.loader.0.send(job);
                None
            }
            Notification::Unload { id } => {
                self.slots.remove(&id);
                None
            }
        }
    }

    pub fn loaded(&mut self, Loaded { id, ticket, result }: Loaded) -> Option<Request> {
        let slot = self.slots.get_mut(&id)?;
        if !matches!(*slot, Slot::Loading(waits) if waits == ticket) {
            return None;
        }
        match result {
            Ok(image) => {
                let (width, height) = image.natural;
                *slot = Slot::Ready(image);
                Some(Request::ImageLoaded { id, width, height })
            }
            Err(error) => {
                self.slots.remove(&id);
                Some(Request::ImageFailed { id, error })
            }
        }
    }

    pub fn get(&self, id: u16) -> Option<&Image> {
        match self.slots.get(&id)? {
            Slot::Ready(image) => Some(image),
            Slot::Loading(_) => None,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;
    use std::sync::mpsc::Receiver;
    use std::time::Duration;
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

    pub(crate) fn dir(name: &str) -> PathBuf {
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

    pub(crate) fn red_png(path: &Path, (width, height): (usize, usize), dpi: Option<i32>) {
        let dpi = dpi.map(NSNumber::numberWithInt);
        // SAFETY: the keys are ImageIO's constants.
        let keys = unsafe { [kCGImagePropertyDPIWidth, kCGImagePropertyDPIHeight] };
        let properties: Vec<(&NSString, &NSNumber)> = dpi
            .iter()
            .flat_map(|dpi| keys.map(|key| (key, &**dpi)))
            .collect();
        png(path, &srgb(width, height, RED), &properties);
    }

    fn pixel(decoded: &Decoded, x: usize, y: usize) -> [u8; 4] {
        let at = (y * decoded.width + x) * 4;
        decoded.bgra()[at..at + 4].try_into().unwrap()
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
        assert_eq!(decoded.bgra(), [0, 0, 128, 128, 200, 100, 50, 255]);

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
            decoded.bgra()
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn each_exif_orientation_turns_the_pixels_and_the_natural_size() {
        let dir = dir("orientations");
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
            assert!(decoded.bgra().chunks(4).all(|p| p == RED));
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
                .bgra()
                .chunks(4)
                .all(|p| near(p.try_into().unwrap(), RED, 2))
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    fn pdf(path: &Path, pages: &[(f64, f64)]) {
        let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str().unwrap()));
        // SAFETY: NSURL and CFURL are toll-free bridged.
        let url = unsafe { &*Retained::as_ptr(&url).cast::<CFURL>() };
        // SAFETY: a null media box gives the default page, which every page below replaces.
        let context =
            unsafe { CGPDFContextCreateWithURL(Some(url), std::ptr::null(), None) }.unwrap();
        for &(width, height) in pages {
            let page = CGRect::new(CGPoint::ZERO, CGSize::new(width, height));
            // SAFETY: `page` is a valid rectangle.
            unsafe { CGContext::begin_page(Some(&context), &page) };
            CGContext::set_rgb_fill_color(Some(&context), 1.0, 0.0, 0.0, 1.0);
            CGContext::fill_rect(
                Some(&context),
                CGRect::new(CGPoint::ZERO, CGSize::new(width / 2.0, height)),
            );
            CGContext::end_page(Some(&context));
        }
        CGPDFContextClose(Some(&context));
    }

    #[test]
    fn a_pdf_gives_its_first_page_on_white_at_one_pixel_per_point() {
        let dir = dir("pdf");
        let path = dir.join("two-pages.pdf");
        pdf(&path, &[(10.0, 6.0), (30.0, 30.0)]);
        let decoded = read(&path).unwrap();
        assert_eq!((decoded.width, decoded.height), (10, 6));
        assert_eq!(decoded.natural, (10.0, 6.0));
        for row in decoded.bgra().chunks(10 * 4) {
            let (left, right) = row.split_at(5 * 4);
            assert!(left.chunks(4).all(|p| near(p.try_into().unwrap(), RED, 2)));
            assert!(
                right
                    .chunks(4)
                    .all(|p| near(p.try_into().unwrap(), WHITE, 2))
            );
        }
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
        let text = dir.join("notes.txt");
        fs::write(&text, "not an image\n").unwrap();
        for path in [svg, text, dir.join("missing.png"), dir.clone()] {
            assert!(read(&path).is_err(), "{path:?} reads as an image");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_named_pipe_fails_without_holding_up_the_loads_after_it() {
        let dir = dir("fifo");
        let fifo = dir.join("pipe.png");
        let made = process::Command::new("mkfifo").arg(&fifo).status().unwrap();
        assert!(made.success(), "mkfifo makes {fifo:?}");
        let png = dir.join("a.png");
        red_png(&png, (2, 2), None);
        let (sender, loaded) = mpsc::channel();
        let mut images = Images::new(spawn(move |result| {
            let _ = sender.send(result);
        }));

        for (id, path) in [(1, &fifo), (2, &png)] {
            assert_eq!(images.handle(load(id, path.to_str().unwrap())), None);
        }
        let mut reply = |what: &str| {
            let result = loaded
                .recv_timeout(Duration::from_secs(10))
                .unwrap_or_else(|_| panic!("the image thread answers {what} within 10 s"));
            images.loaded(result)
        };
        assert!(failed(reply("the named pipe"), 1));
        assert_eq!(
            reply("the PNG after the named pipe"),
            Some(Request::ImageLoaded {
                id: 2,
                width: 2.0,
                height: 2.0
            })
        );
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
        assert_eq!(levels[0], decoded.bgra());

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

    fn without_thread() -> (Images, Receiver<Job>) {
        let (jobs, queue) = mpsc::channel();
        (Images::new(Loader(jobs)), queue)
    }

    fn load(id: u16, path: &str) -> Notification {
        Notification::Load {
            id,
            path: path.to_owned(),
        }
    }

    fn ready(job: &Job, natural: (f64, f64)) -> Loaded {
        let device = MTLCreateSystemDefaultDevice().expect("the Mac has a Metal device");
        let queue = device
            .newCommandQueue()
            .expect("Metal makes a command queue");
        let (width, height, bitmap) = upright(&srgb(1, 1, WHITE), 1).unwrap();
        let decoded = Decoded {
            width,
            height,
            bitmap,
            natural,
        };
        let texture = texture(&device, &queue, &decoded).expect("Metal makes the texture");
        Loaded {
            id: job.id,
            ticket: job.ticket,
            result: Ok(Image { texture, natural }),
        }
    }

    fn natural(images: &Images, id: u16) -> Option<(f64, f64)> {
        images.get(id).map(|image| image.natural)
    }

    fn failed(reply: Option<Request>, id: u16) -> bool {
        matches!(reply, Some(Request::ImageFailed { id: got, .. }) if got == id)
    }

    #[test]
    fn a_load_replies_with_the_natural_size_once_the_thread_has_read_it() {
        let (mut images, queue) = without_thread();
        assert_eq!(images.handle(load(1, "/a.png")), None);
        let job = queue.try_recv().expect("the load goes to the image thread");
        assert_eq!((job.id, job.path.as_path()), (1, Path::new("/a.png")));
        assert_eq!(natural(&images, 1), None, "nothing to draw while it loads");
        assert_eq!(
            images.loaded(ready(&job, (280.0, 168.0))),
            Some(Request::ImageLoaded {
                id: 1,
                width: 280.0,
                height: 168.0
            })
        );
        assert_eq!(natural(&images, 1), Some((280.0, 168.0)));
    }

    #[test]
    fn a_second_load_of_an_id_fails_and_changes_nothing() {
        let (mut images, queue) = without_thread();
        images.handle(load(1, "/a.png"));
        let first = queue.try_recv().unwrap();
        assert!(failed(images.handle(load(1, "/b.png")), 1), "while loading");
        assert!(
            images.loaded(ready(&first, (2.0, 1.0))).is_some(),
            "the first load goes on"
        );
        assert!(failed(images.handle(load(1, "/b.png")), 1), "once loaded");
        assert!(
            queue.try_recv().is_err(),
            "neither second load reads a file"
        );
        assert_eq!(natural(&images, 1), Some((2.0, 1.0)));
    }

    #[test]
    fn a_relative_path_fails_and_reads_nothing() {
        let (mut images, queue) = without_thread();
        for path in ["a.png", "./a.png", "~/a.png", ""] {
            assert!(failed(images.handle(load(2, path)), 2), "{path:?}");
        }
        assert!(queue.try_recv().is_err());
        assert_eq!(
            images.handle(load(2, "/a.png")),
            None,
            "the id is still free"
        );
    }

    #[test]
    fn an_unload_while_loading_drops_the_result_without_a_reply() {
        let (mut images, queue) = without_thread();
        images.handle(load(3, "/a.png"));
        let unloaded = queue.try_recv().unwrap();
        assert_eq!(images.handle(Notification::Unload { id: 3 }), None);
        assert_eq!(images.loaded(ready(&unloaded, (1.0, 1.0))), None);
        assert_eq!(natural(&images, 3), None);

        images.handle(load(3, "/a.png"));
        let unloaded = queue.try_recv().unwrap();
        images.handle(Notification::Unload { id: 3 });
        images.handle(load(3, "/b.png"));
        let again = queue.try_recv().unwrap();
        assert_eq!(images.loaded(ready(&unloaded, (1.0, 1.0))), None);
        assert_eq!(natural(&images, 3), None, "the id waits for the new load");
        assert!(images.loaded(ready(&again, (4.0, 2.0))).is_some());
        assert_eq!(natural(&images, 3), Some((4.0, 2.0)));
    }

    #[test]
    fn an_unload_drops_the_image_and_frees_the_id() {
        let (mut images, queue) = without_thread();
        images.handle(load(4, "/a.png"));
        let job = queue.try_recv().unwrap();
        images.loaded(ready(&job, (1.0, 1.0)));
        assert_eq!(images.handle(Notification::Unload { id: 4 }), None);
        assert_eq!(natural(&images, 4), None);
        assert_eq!(images.handle(load(4, "/a.png")), None);
        assert!(queue.try_recv().is_ok(), "the id loads again");
    }

    #[test]
    fn an_unload_of_an_unknown_id_changes_nothing() {
        let (mut images, queue) = without_thread();
        images.handle(load(5, "/a.png"));
        let job = queue.try_recv().unwrap();
        assert_eq!(images.handle(Notification::Unload { id: 6 }), None);
        assert!(images.loaded(ready(&job, (1.0, 1.0))).is_some());
        assert_eq!(natural(&images, 5), Some((1.0, 1.0)));
    }

    #[test]
    fn a_file_the_thread_cannot_read_fails_and_frees_the_id() {
        let (mut images, queue) = without_thread();
        images.handle(load(7, "/notes.txt"));
        let job = queue.try_recv().unwrap();
        let error = "ImageIO cannot read this file as an image".to_owned();
        let result = Loaded {
            id: 7,
            ticket: job.ticket,
            result: Err(error.clone()),
        };
        assert_eq!(
            images.loaded(result),
            Some(Request::ImageFailed { id: 7, error })
        );
        assert_eq!(images.handle(load(7, "/a.png")), None, "the id is free");
    }
}
