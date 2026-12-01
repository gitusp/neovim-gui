use neovim_gui_core::input::KeyDown;
use neovim_gui_core::keys::{KeyEvent, Mods};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSEvent, NSEventModifierFlags, NSResponder, NSTextInputClient, NSView,
    NSViewLayerContentsPlacement, NSViewLayerContentsRedrawPolicy,
};
use objc2_foundation::{
    NSArray, NSAttributedString, NSAttributedStringKey, NSNotFound, NSPoint, NSRange,
    NSRangePointer, NSRect, NSString, NSUInteger,
};
use objc2_metal::MTLPixelFormat;
use objc2_quartz_core::{CALayer, CAMetalLayer};

use crate::{run_effects, with_app};

define_class!(
    /// The window's content view. It is backed by the CAMetalLayer that the renderer draws into,
    /// and it takes the keys and the input method's callbacks (spec.md 「キーイベントの受け方」).
    ///
    /// The input method calls back into the view from interpretKeyEvents: and discardMarkedText,
    /// so the view borrows the App only for short steps between AppKit calls.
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

        // SAFETY: the signature matches acceptsFirstResponder.
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        // SAFETY: the signature matches keyDown:.
        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            self.take_key(event);
        }

        /// In the key window, every Ctrl or Cmd key comes here before keyDown:. Returning NO
        /// would let AppKit keep Ctrl+Tab and Ctrl+Esc, or pass the key through the IME again
        /// in keyDown: (D17).
        // SAFETY: the signature matches performKeyEquivalent:.
        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, event: &NSEvent) -> bool {
            let chord = NSEventModifierFlags::Control | NSEventModifierFlags::Command;
            let ours = event.modifierFlags().intersects(chord);
            if ours {
                self.take_key(event);
            }
            ours
        }

        // SAFETY: the signature matches keyUp:.
        #[unsafe(method(keyUp:))]
        fn key_up(&self, _event: &NSEvent) {}

        // SAFETY: the signature matches flagsChanged:.
        #[unsafe(method(flagsChanged:))]
        fn flags_changed(&self, _event: &NSEvent) {}
    }

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for GridView {}

    /// What macSKK and other input methods call (spec.md 「NSTextInputClient」).
    // SAFETY: each method's signature matches the protocol.
    unsafe impl NSTextInputClient for GridView {
        #[unsafe(method(insertText:replacementRange:))]
        fn insert_text(&self, string: &AnyObject, _replacement_range: NSRange) {
            let text = text_of(string);
            run_effects(with_app(|app| app.session.input.insert_text(&text)));
        }

        /// Never calls AppKit's default, which beeps at an unknown selector.
        #[unsafe(method(doCommandBySelector:))]
        fn do_command_by_selector(&self, selector: Sel) {
            let name = selector.name().to_str().unwrap_or_default();
            with_app(|app| app.session.input.do_command(name));
        }

        #[unsafe(method(setMarkedText:selectedRange:replacementRange:))]
        fn set_marked_text(
            &self,
            string: &AnyObject,
            selected_range: NSRange,
            _replacement_range: NSRange,
        ) {
            let text = text_of(string);
            let (location, length) = (selected_range.location, selected_range.length);
            run_effects(with_app(|app| {
                app.session.input.set_marked_text(&text, location, length)
            }));
        }

        #[unsafe(method(unmarkText))]
        fn unmark_text(&self) {
            run_effects(with_app(|app| app.session.input.unmark_text()));
        }

        #[unsafe(method(selectedRange))]
        fn selected_range(&self) -> NSRange {
            NOT_FOUND
        }

        #[unsafe(method(markedRange))]
        fn marked_range(&self) -> NSRange {
            with_app(|app| {
                let preedit = app.preedit.as_ref()?;
                Some(NSRange::new(0, preedit.text.encode_utf16().count()))
            })
            .unwrap_or(NOT_FOUND)
        }

        #[unsafe(method(hasMarkedText))]
        fn has_marked_text(&self) -> bool {
            with_app(|app| app.preedit.is_some())
        }

        #[unsafe(method_id(attributedSubstringForProposedRange:actualRange:))]
        fn attributed_substring_for_proposed_range(
            &self,
            _range: NSRange,
            _actual_range: NSRangePointer,
        ) -> Option<Retained<NSAttributedString>> {
            None
        }

        #[unsafe(method_id(validAttributesForMarkedText))]
        fn valid_attributes_for_marked_text(&self) -> Retained<NSArray<NSAttributedStringKey>> {
            NSArray::new()
        }

        /// The cell where the preedit starts, whatever range the input method asks for (R3.9).
        #[unsafe(method(firstRectForCharacterRange:actualRange:))]
        fn first_rect_for_character_range(
            &self,
            _range: NSRange,
            _actual_range: NSRangePointer,
        ) -> NSRect {
            let rect = self.convertRect_toView(with_app(|app| app.preedit_rect()), None);
            match self.window() {
                Some(window) => window.convertRectToScreen(rect),
                None => rect,
            }
        }

        #[unsafe(method(characterIndexForPoint:))]
        fn character_index_for_point(&self, _point: NSPoint) -> NSUInteger {
            NOT_FOUND.location
        }
    }
);

/// `{NSNotFound, 0}`, which the protocol returns for a range that does not exist.
const NOT_FOUND: NSRange = NSRange::new(NSNotFound as NSUInteger, 0);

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

    /// The keyDown: procedure, which performKeyEquivalent: shares (spec.md 「キーイベントの受け方」).
    fn take_key(&self, event: &NSEvent) {
        let key = key_event(
            event.keyCode(),
            event.characters().as_deref(),
            event.charactersIgnoringModifiers().as_deref(),
            event.modifierFlags(),
        );
        match with_app(|app| app.session.input.key_down(&key)) {
            KeyDown::Done(effects) => run_effects(effects),
            KeyDown::AskIme => {
                self.interpretKeyEvents(&NSArray::from_slice(&[event]));
                run_effects(with_app(|app| app.session.input.finish_ime(&key)));
            }
        }
    }
}

/// The fields of a key event that core reads. Modifiers other than the four are ignored.
fn key_event(
    keycode: u16,
    chars: Option<&NSString>,
    chars_ignoring_mods: Option<&NSString>,
    flags: NSEventModifierFlags,
) -> KeyEvent {
    let text = |s: Option<&NSString>| s.map(NSString::to_string).unwrap_or_default();
    KeyEvent {
        keycode,
        chars: text(chars),
        chars_ignoring_mods: text(chars_ignoring_mods),
        mods: Mods {
            shift: flags.contains(NSEventModifierFlags::Shift),
            ctrl: flags.contains(NSEventModifierFlags::Control),
            alt: flags.contains(NSEventModifierFlags::Option),
            cmd: flags.contains(NSEventModifierFlags::Command),
        },
    }
}

/// The text of the NSString or NSAttributedString that an input method passes.
fn text_of(string: &AnyObject) -> String {
    if let Some(attributed) = string.downcast_ref::<NSAttributedString>() {
        attributed.string().to_string()
    } else if let Some(string) = string.downcast_ref::<NSString>() {
        string.to_string()
    } else {
        String::new()
    }
}

fn srgb() -> Option<objc2_core_foundation::CFRetained<objc2_core_graphics::CGColorSpace>> {
    // SAFETY: kCGColorSpaceSRGB is a valid color space name.
    objc2_core_graphics::CGColorSpace::with_name(Some(unsafe {
        objc2_core_graphics::kCGColorSpaceSRGB
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_events_keep_the_four_modifiers_and_the_characters() {
        let s = NSString::from_str;
        let flags = NSEventModifierFlags::Control
            | NSEventModifierFlags::Shift
            | NSEventModifierFlags::CapsLock
            | NSEventModifierFlags::Function
            | NSEventModifierFlags::NumericPad;
        assert_eq!(
            key_event(0x00, Some(&s("\u{1}")), Some(&s("A")), flags),
            KeyEvent {
                keycode: 0x00,
                chars: "\u{1}".to_owned(),
                chars_ignoring_mods: "A".to_owned(),
                mods: Mods {
                    shift: true,
                    ctrl: true,
                    alt: false,
                    cmd: false,
                },
            }
        );
        let flags = NSEventModifierFlags::Option | NSEventModifierFlags::Command;
        let ev = key_event(0x7B, None, None, flags);
        assert_eq!(
            (ev.chars.as_str(), ev.chars_ignoring_mods.as_str()),
            ("", "")
        );
        assert!(ev.mods.alt && ev.mods.cmd && !ev.mods.shift && !ev.mods.ctrl);
    }

    #[test]
    fn input_methods_may_pass_either_string_class() {
        let plain = NSString::from_str("漢字");
        let attributed = NSAttributedString::from_nsstring(&NSString::from_str("▽か"));
        assert_eq!(text_of(&plain), "漢字");
        assert_eq!(text_of(&attributed), "▽か");
    }
}
