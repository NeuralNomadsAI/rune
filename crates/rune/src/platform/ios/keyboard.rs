//! Software keyboard observers for `RuneView`: how far the keyboard covers the view's bottom
//! edge becomes `Cx::keyboard_inset()`, as it slides in, changes height and goes away.

#![allow(unsafe_code)]

use std::ptr;
use std::sync::Arc;

use block2::RcBlock;
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_core_foundation::CGRect;
use objc2_foundation::NSString;

use super::display_link::WakeSlot;
use super::insets;
use super::machine::Event;
use super::view::step_view;

// SAFETY: UIKit declares each as an `NSString` constant that lives for the process.
#[link(name = "UIKit", kind = "framework")]
unsafe extern "C" {
    static UIKeyboardWillChangeFrameNotification: &'static NSString;
    static UIKeyboardWillHideNotification: &'static NSString;
    static UIKeyboardFrameEndUserInfoKey: &'static NSString;
}

/// Registers the keyboard's frame observers for the `RuneView` `slot` points at. The tokens are
/// removed with its lifecycle observers.
pub(super) unsafe fn register_keyboard_observers(slot: Arc<WakeSlot>) -> Vec<Retained<AnyObject>> {
    let Some(center_cls) = AnyClass::get(c"NSNotificationCenter") else {
        return Vec::new();
    };
    // SAFETY: `NSNotificationCenter.defaultCenter` is a process-lifetime singleton.
    let center: Retained<AnyObject> = unsafe { msg_send![center_cls, defaultCenter] };
    // SAFETY: UIKit sets its constants before any view exists.
    let names = unsafe { [(UIKeyboardWillChangeFrameNotification, false), (UIKeyboardWillHideNotification, true)] };
    let mut tokens = Vec::with_capacity(names.len());
    for (name, hide) in names {
        let slot = Arc::clone(&slot);
        let block = RcBlock::new(move |note: *mut AnyObject| {
            let view = slot.live_ptr();
            if view.is_null() {
                return;
            }
            // SAFETY: UIKit posts keyboard notifications on the main thread, and the slot
            // still holds a live `RuneView`.
            unsafe {
                let inset = if hide { 0.0 } else { overlap(view, note) };
                step_view(view, Event::KeyboardInsetChanged(inset));
            }
        });
        // SAFETY: `addObserverForName:object:queue:usingBlock:` returns a retained token removed
        // on teardown; a nil queue runs the block on the posting (main) thread.
        let token: Option<Retained<AnyObject>> = unsafe {
            msg_send![
                &*center,
                addObserverForName: name,
                object: ptr::null::<AnyObject>(),
                queue: ptr::null::<AnyObject>(),
                usingBlock: &*block
            ]
        };
        tokens.extend(token);
    }
    tokens
}

/// How far the keyboard of notification `note` will cover `view`: its end frame, in screen
/// coordinates, converted to the view's points.
unsafe fn overlap(view: *mut AnyObject, note: *mut AnyObject) -> f32 {
    if note.is_null() {
        return 0.0;
    }
    // SAFETY: `NSNotification.userInfo`, an `NSDictionary` whose frame entry is an `NSValue`
    // holding a `CGRect`, and `UIView`/`UIWindow`/`UIScreen` queries on the main thread.
    unsafe {
        let info: *mut AnyObject = msg_send![note, userInfo];
        if info.is_null() {
            return 0.0;
        }
        let value: *mut AnyObject = msg_send![info, objectForKey: UIKeyboardFrameEndUserInfoKey];
        let window: *mut AnyObject = msg_send![view, window];
        if value.is_null() || window.is_null() {
            return 0.0;
        }
        let end: CGRect = msg_send![value, CGRectValue];
        let screen: *mut AnyObject = msg_send![window, screen];
        if screen.is_null() {
            return 0.0;
        }
        let space: *mut AnyObject = msg_send![screen, coordinateSpace];
        let rect: CGRect = msg_send![view, convertRect: end, fromCoordinateSpace: space];
        let bounds: CGRect = msg_send![view, bounds];
        insets::keyboard_overlap(bounds.size.height as f32, rect.origin.y as f32, rect.size.height as f32)
    }
}
