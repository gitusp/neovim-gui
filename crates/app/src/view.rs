use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSResponder, NSView, NSViewLayerContentsPlacement, NSViewLayerContentsRedrawPolicy,
};
use objc2_foundation::NSRect;
use objc2_metal::MTLPixelFormat;
use objc2_quartz_core::{CALayer, CAMetalLayer};

define_class!(
    /// The window's content view. It is backed by the CAMetalLayer that the renderer draws into.
    // SAFETY: NSView has no subclassing requirements, and GridView does not implement Drop.
    #[unsafe(super(NSView, NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    pub struct GridView;

    impl GridView {
        // SAFETY: the signature matches makeBackingLayer.
        #[unsafe(method_id(makeBackingLayer))]
        fn make_backing_layer(&self) -> Retained<CALayer> {
            let layer = CAMetalLayer::new();
            layer.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
            layer.setPresentsWithTransaction(true);
            layer.setColorspace(srgb().as_deref());
            Retained::into_super(layer)
        }

        /// Metal fills the layer, so AppKit has nothing to draw.
        // SAFETY: the signature matches wantsUpdateLayer.
        #[unsafe(method(wantsUpdateLayer))]
        fn wants_update_layer(&self) -> bool {
            true
        }

        // SAFETY: the signature matches updateLayer.
        #[unsafe(method(updateLayer))]
        fn update_layer(&self) {}

        // SAFETY: the signature matches isOpaque.
        #[unsafe(method(isOpaque))]
        fn is_opaque(&self) -> bool {
            true
        }
    }
);

impl GridView {
    pub fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<GridView> {
        let this = GridView::alloc(mtm).set_ivars(());
        // SAFETY: NSView's initWithFrame: has this signature.
        let view: Retained<GridView> = unsafe { msg_send![super(this), initWithFrame: frame] };
        view.setWantsLayer(true);
        // Until the next frame arrives, the last one stays unscaled at the top left, and the
        // layer's background fills the rest (R4.6, R4.7).
        view.setLayerContentsRedrawPolicy(NSViewLayerContentsRedrawPolicy::Never);
        view.setLayerContentsPlacement(NSViewLayerContentsPlacement::TopLeft);
        view
    }

    pub fn metal_layer(&self) -> Retained<CAMetalLayer> {
        self.layer()
            .expect("setWantsLayer made the backing layer")
            .downcast()
            .expect("makeBackingLayer makes a CAMetalLayer")
    }
}

fn srgb() -> Option<objc2_core_foundation::CFRetained<objc2_core_graphics::CGColorSpace>> {
    // SAFETY: kCGColorSpaceSRGB is a valid color space name.
    objc2_core_graphics::CGColorSpace::with_name(Some(unsafe {
        objc2_core_graphics::kCGColorSpaceSRGB
    }))
}
