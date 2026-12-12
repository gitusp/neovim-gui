use neovim_gui_core::input::KeyDown;
use neovim_gui_core::keys::{KeyEvent, Mods};
use neovim_gui_core::mouse::Button;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{AnyThread, ClassType, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSDragOperation, NSDraggingDestination, NSDraggingInfo, NSEvent,
    NSEventModifierFlags, NSEventPhase, NSPasteboardTypeFileURL,
    NSPasteboardURLReadingFileURLsOnlyKey, NSResponder, NSTextInputClient, NSTrackingArea,
    NSTrackingAreaOptions, NSView, NSViewLayerContentsPlacement, NSViewLayerContentsRedrawPolicy,
};
use objc2_core_graphics::{CGColorSpace, kCGColorSpaceSRGB};
use objc2_foundation::{
    NSArray, NSAttributedString, NSAttributedStringKey, NSDictionary, NSNotFound, NSNumber,
    NSPoint, NSRange, NSRangePointer, NSRect, NSString, NSUInteger, NSURL,
};
use objc2_metal::MTLPixelFormat;
use objc2_quartz_core::{CALayer, CAMetalLayer};

use crate::session::Action;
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
            // SAFETY: kCGColorSpaceSRGB is a valid color space name.
            let srgb = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
            layer.setColorspace(srgb.as_deref());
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

        // SAFETY: the signature matches mouseDown:.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            self.take_button(event, Action::Press, Button::Left);
        }

        // SAFETY: the signature matches mouseDragged:.
        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            self.take_button(event, Action::Drag, Button::Left);
        }

        // SAFETY: the signature matches mouseUp:.
        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            self.take_button(event, Action::Release, Button::Left);
        }

        /// Never calls AppKit's default, which looks for the view's menu. The GUI has none
        /// (spec.md 「ボタン」).
        // SAFETY: the signature matches rightMouseDown:.
        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            self.take_button(event, Action::Press, Button::Right);
        }

        // SAFETY: the signature matches rightMouseDragged:.
        #[unsafe(method(rightMouseDragged:))]
        fn right_mouse_dragged(&self, event: &NSEvent) {
            self.take_button(event, Action::Drag, Button::Right);
        }

        // SAFETY: the signature matches rightMouseUp:.
        #[unsafe(method(rightMouseUp:))]
        fn right_mouse_up(&self, event: &NSEvent) {
            self.take_button(event, Action::Release, Button::Right);
        }

        // SAFETY: the signature matches otherMouseDown:.
        #[unsafe(method(otherMouseDown:))]
        fn other_mouse_down(&self, event: &NSEvent) {
            self.take_other(event, Action::Press);
        }

        // SAFETY: the signature matches otherMouseDragged:.
        #[unsafe(method(otherMouseDragged:))]
        fn other_mouse_dragged(&self, event: &NSEvent) {
            self.take_other(event, Action::Drag);
        }

        // SAFETY: the signature matches otherMouseUp:.
        #[unsafe(method(otherMouseUp:))]
        fn other_mouse_up(&self, event: &NSEvent) {
            self.take_other(event, Action::Release);
        }

        /// The tracking area sends this only while the window is key (spec.md 「ポインタの移動」).
        // SAFETY: the signature matches mouseMoved:.
        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            let point = self.point(event);
            let mods = mods(event.modifierFlags());
            with_app(|app| {
                if let Some(cell) = app.pointer_cell(point) {
                    app.session.moved(cell, mods);
                }
            });
        }

        /// Comes whether the window is key or not (spec.md 「ホイール」).
        // SAFETY: the signature matches scrollWheel:.
        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            let point = self.point(event);
            let deltas = (event.scrollingDeltaX(), event.scrollingDeltaY());
            let precise = event.hasPreciseScrollingDeltas();
            let began = event.phase() == NSEventPhase::Began;
            let mods = mods(event.modifierFlags());
            with_app(|app| {
                if let Some(cell) = app.pointer_cell(point) {
                    app.session.wheel(deltas, precise, began, cell, mods);
                }
            });
        }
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
        fn do_command_by_selector(&self, _selector: Sel) {
            with_app(|app| app.session.input.do_command());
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
            let window = self
                .window()
                .expect("the view is the content view of a window that never closes");
            window.convertRectToScreen(rect)
        }

        #[unsafe(method(characterIndexForPoint:))]
        fn character_index_for_point(&self, _point: NSPoint) -> NSUInteger {
            NOT_FOUND.location
        }
    }

    /// Files dropped on the window, whose paths go to nvim (spec.md 「ドロップ」).
    // SAFETY: each method's signature matches the protocol.
    unsafe impl NSDraggingDestination for GridView {
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            drag_operation(sender)
        }

        #[unsafe(method(draggingUpdated:))]
        fn dragging_updated(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            drag_operation(sender)
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag_operation(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            self.take_files(sender)
        }
    }
);

/// `{NSNotFound, 0}`, which the protocol returns for a range that does not exist.
const NOT_FOUND: NSRange = NSRange::new(NSNotFound as NSUInteger, 0);

impl GridView {
    pub fn new(mtm: MainThreadMarker) -> Retained<GridView> {
        let this = GridView::alloc(mtm).set_ivars(());
        // SAFETY: NSView's initWithFrame: has this signature.
        let view: Retained<GridView> =
            unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        view.setWantsLayer(true);
        // Until the next frame arrives, the last one stays unscaled at the top left, and the
        // layer's background fills the rest (R4.6, R4.7).
        view.setLayerContentsRedrawPolicy(NSViewLayerContentsRedrawPolicy::Never);
        view.setLayerContentsPlacement(NSViewLayerContentsPlacement::TopLeft);
        // SAFETY: the static is AppKit's pasteboard type for a file URL.
        view.registerForDraggedTypes(&NSArray::from_slice(&[unsafe { NSPasteboardTypeFileURL }]));
        let options = NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::ActiveInKeyWindow
            | NSTrackingAreaOptions::InVisibleRect;
        let owner: &AnyObject = &view;
        // SAFETY: the view owns the area and gets its mouseMoved:, and the area has no user info.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                options,
                Some(owner),
                None,
            )
        };
        view.addTrackingArea(&area);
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

    /// The point of `event` in the view. Mouse events never reach the input context, so the input
    /// method keeps its marked text (spec.md 「preedit があるとき」).
    fn point(&self, event: &NSEvent) -> NSPoint {
        self.convertPoint_fromView(event.locationInWindow(), None)
    }

    /// The …Down:, …Dragged:, and …Up: procedure (spec.md 「ボタン」).
    fn take_button(&self, event: &NSEvent, action: Action, button: Button) {
        let point = self.point(event);
        let mods = mods(event.modifierFlags());
        with_app(|app| {
            if let Some(cell) = app.pointer_cell(point) {
                app.session.button(action, button, cell, mods);
            }
        });
    }

    /// Buttons 2, 3, and 4 are the middle button and the two side buttons. The GUI sends no
    /// other (spec.md 「ボタン」).
    fn take_other(&self, event: &NSEvent, action: Action) {
        let button = match event.buttonNumber() {
            2 => Button::Middle,
            3 => Button::X1,
            4 => Button::X2,
            _ => return,
        };
        self.take_button(event, action, button);
    }

    /// The performDragOperation: procedure (R8.5, R8.7). The window becoming key calls the
    /// delegate, so it runs outside the App borrow. Under `run_inactive` the Prohibited policy
    /// keeps the app in the back.
    fn take_files(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
        let paths = file_paths(sender);
        if paths.is_empty() {
            return false;
        }
        with_app(|app| app.session.send_dropped(paths));
        NSApplication::sharedApplication(self.mtm()).activate();
        if let Some(window) = self.window() {
            window.makeKeyAndOrderFront(None);
        }
        true
    }
}

/// The fields of a key event that core reads.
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
        mods: mods(flags),
    }
}

/// The four modifiers that keys and the mouse send. Others, such as Caps Lock, are ignored
/// (spec.md 「修飾キー」).
fn mods(flags: NSEventModifierFlags) -> Mods {
    Mods {
        shift: flags.contains(NSEventModifierFlags::Shift),
        ctrl: flags.contains(NSEventModifierFlags::Control),
        alt: flags.contains(NSEventModifierFlags::Option),
        cmd: flags.contains(NSEventModifierFlags::Command),
    }
}

/// The paths of the file URLs on the dragging pasteboard, in its order (spec.md 「ドロップ」).
fn file_paths(sender: &ProtocolObject<dyn NSDraggingInfo>) -> Vec<String> {
    let classes = NSArray::from_slice(&[NSURL::class()]);
    let yes = NSNumber::numberWithBool(true);
    // SAFETY: the static is AppKit's reading option key.
    let key = unsafe { NSPasteboardURLReadingFileURLsOnlyKey };
    let options = NSDictionary::from_slices(&[key], &[yes.as_ref()]);
    // SAFETY: NSURL reads from a pasteboard, and the option takes an NSNumber.
    let objects = unsafe {
        sender
            .draggingPasteboard()
            .readObjectsForClasses_options(&classes, Some(&options))
    };
    let Some(objects) = objects else {
        return Vec::new();
    };
    objects
        .iter()
        .filter_map(|object| object.downcast::<NSURL>().ok())
        .filter_map(|url| url.path())
        .map(|path| path.to_string())
        .collect()
}

/// Copy while the drag holds a file URL, and None for any other drag (R8.6).
fn drag_operation(sender: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
    if file_paths(sender).is_empty() {
        NSDragOperation::None
    } else {
        NSDragOperation::Copy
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
