//! iOS clipboard backend: plain text on `UIPasteboard.generalPasteboard`. HTML, images and files
//! are not written or read. A secret stays on this device (no Universal Clipboard) and iOS
//! removes it when its time is up, even while the app is suspended; removed that way before
//! Rune's own clear runs, its `SecretCopy` reports `Replaced`.
#![allow(unsafe_code)]

use super::*;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject};
use objc2::msg_send;
use objc2_foundation::NSString;

#[link(name = "UIKit", kind = "framework")]
unsafe extern "C" {
    static UIPasteboardOptionLocalOnly: &'static NSString;
    static UIPasteboardOptionExpirationDate: &'static NSString;
}

pub(super) struct IosBoard(Retained<AnyObject>);

// SAFETY: UIPasteboard is safe to use from any thread, and the clipboard worker owns this handle.
unsafe impl Send for IosBoard {}

pub(super) fn open() -> Option<IosBoard> {
    let class = AnyClass::get(c"UIPasteboard")?;
    autoreleasepool(|_| {
        // SAFETY: `generalPasteboard` returns the shared pasteboard, which lives for the process.
        let board: Option<Retained<AnyObject>> = unsafe { msg_send![class, generalPasteboard] };
        board.map(IosBoard)
    })
}

fn class(name: &std::ffi::CStr) -> Result<&'static AnyClass, String> {
    AnyClass::get(name).ok_or_else(|| "Foundation unavailable".to_string())
}

impl Backend for IosBoard {
    fn write(&mut self, copy: &ClipboardWrite) -> Result<(), String> {
        let text = copy.content.text();
        // Without text there is nothing this backend can put there; failing keeps the clipboard.
        if text.is_empty() {
            return Err("iOS clipboard writes text only".into());
        }
        autoreleasepool(|_| {
            let value = NSString::from_str(text);
            let Some(clear_after) = copy.clear_after else {
                // SAFETY: `setString:` takes an NSString.
                unsafe { let _: () = msg_send![&*self.0, setString: &*value]; }
                return Ok(());
            };
            let (dictionary, array, number, date) =
                (class(c"NSDictionary")?, class(c"NSArray")?, class(c"NSNumber")?, class(c"NSDate")?);
            let kind = NSString::from_str("public.utf8-plain-text");
            // SAFETY: the item maps a type identifier to its NSString, the items array holds that
            // dictionary, and the options map UIKit's local-only key to an NSNumber boolean and its
            // expiration key to an NSDate; all are autoreleased objects used inside this pool.
            unsafe {
                let item: *mut AnyObject = msg_send![dictionary, dictionaryWithObject: &*value, forKey: &*kind];
                let items: *mut AnyObject = msg_send![array, arrayWithObject: item];
                let yes: *mut AnyObject = msg_send![number, numberWithBool: true];
                let expiry: *mut AnyObject = msg_send![date, dateWithTimeIntervalSinceNow: clear_after.as_secs_f64()];
                let values: *mut AnyObject = msg_send![array, arrayWithObjects: [yes, expiry].as_ptr(), count: 2usize];
                let keys: *mut AnyObject = msg_send![array, arrayWithObjects: [
                    UIPasteboardOptionLocalOnly as *const NSString as *mut AnyObject,
                    UIPasteboardOptionExpirationDate as *const NSString as *mut AnyObject,
                ].as_ptr(), count: 2usize];
                let options: *mut AnyObject = msg_send![dictionary, dictionaryWithObjects: values, forKeys: keys];
                let _: () = msg_send![&*self.0, setItems: items, options: options];
            }
            Ok(())
        })
    }

    fn text(&mut self) -> Option<Zeroizing<String>> {
        autoreleasepool(|_| {
            // SAFETY: `string` returns the first string item or nil.
            let text: Option<Retained<NSString>> = unsafe { msg_send![&*self.0, string] };
            text.map(|t| Zeroizing::new(t.to_string()))
        })
    }

    fn revision(&self) -> Option<u64> {
        autoreleasepool(|_| {
            // SAFETY: `changeCount` is an NSInteger counter.
            let count: isize = unsafe { msg_send![&*self.0, changeCount] };
            u64::try_from(count).ok()
        })
    }

    fn clear(&mut self) -> Result<(), String> {
        let array = class(c"NSArray")?;
        autoreleasepool(|_| {
            // SAFETY: an empty array of items empties the pasteboard.
            unsafe {
                let empty: *mut AnyObject = msg_send![array, array];
                let _: () = msg_send![&*self.0, setItems: empty];
            }
        });
        Ok(())
    }
}
