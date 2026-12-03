//! File dialogs on iOS. Opening presents `UIDocumentPickerViewController` in copy mode, so picked
//! files arrive as local copies in the app's container. Saving writes into the app's `Documents`
//! folder, which the Files app shows under the app's name. Folder dialogs are refused.
//!
//! The answer mapping and file naming compile on every target so they are unit-tested off-device.

use std::path::{Path, PathBuf};

use crate::file_dialog::{DialogAnswer, DialogOutcome, FileDialogError, FileDialogKind, FileHandle};
use crate::runtime::RuntimeCore;

/// An open dialog waiting for the system picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Open {
    pub(crate) id: u64,
    pub(crate) multiple: bool,
    pub(crate) handles: bool,
}

/// What claiming the next file dialog asks the host to do.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// No dialog is waiting.
    None,
    /// The dialog was answered at once: run another frame.
    Answered,
    /// Present the system picker for this dialog.
    Open(Open),
}

/// How the system picker ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Picked {
    Files(Vec<PathBuf>),
    Cancelled,
    Failed(String),
}

/// Claims the next file dialog from `rt`: saves are answered at once with a new file in
/// `documents`, folders are refused, and open dialogs go to the system picker.
pub(crate) fn take(rt: &mut RuntimeCore, documents: Option<&Path>) -> Step {
    if rt.file_dialog().is_none() {
        return Step::None;
    }
    let handles = rt.file_dialog_handles();
    let Some((id, kind, multiple, options)) = rt.take_file_dialog() else {
        return Step::None;
    };
    let outcome = match kind {
        FileDialogKind::Open => return Step::Open(Open { id, multiple, handles }),
        FileDialogKind::Folder => Err(FileDialogError("folder dialogs are not supported on iOS".into())),
        FileDialogKind::Save => documents
            .ok_or_else(|| FileDialogError("the app's Documents folder is unavailable".into()))
            .and_then(|dir| {
                std::fs::create_dir_all(dir).map_err(|e| FileDialogError(e.to_string()))?;
                Ok(unique_path(dir, options.file_name.as_deref()))
            })
            .map(|path| {
                if handles {
                    DialogAnswer::Handles(Some(vec![FileHandle::from_path(path)]))
                } else {
                    DialogAnswer::Single(Some(path))
                }
            }),
    };
    rt.answer_file_dialog(id, outcome);
    Step::Answered
}

/// The answer an open dialog gets for `picked`, in the form it asked for.
pub(crate) fn outcome(open: Open, picked: Picked) -> DialogOutcome {
    let files = match picked {
        Picked::Failed(message) => return Err(FileDialogError(message)),
        Picked::Cancelled => None,
        Picked::Files(files) if files.is_empty() => None,
        Picked::Files(files) => Some(files),
    };
    Ok(if open.handles {
        DialogAnswer::Handles(files.map(|files| files.into_iter().map(FileHandle::from_path).collect()))
    } else if open.multiple {
        DialogAnswer::Many(files)
    } else {
        DialogAnswer::Single(files.and_then(|files| files.into_iter().next()))
    })
}

/// `dir/name`, or `dir/stem (2).ext` and so on when a file already has that name.
pub(crate) fn unique_path(dir: &Path, name: Option<&str>) -> PathBuf {
    let name = name
        .map(|n| n.trim().replace(['/', '\\', ':'], "_"))
        .filter(|n| !n.is_empty() && n != "." && n != "..")
        .unwrap_or_else(|| "file".into());
    let first = dir.join(&name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem.to_string(), format!(".{ext}")),
        _ => (name.clone(), String::new()),
    };
    (2..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|path| !path.exists())
        .unwrap_or(first)
}

#[cfg(target_os = "ios")]
pub(crate) use native::{deliver, documents_dir, present};

#[cfg(target_os = "ios")]
#[allow(unsafe_code)]
mod native {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::sync::Mutex;

    use objc2::rc::{Allocated, Retained};
    use objc2::runtime::{AnyClass, AnyObject, Bool, NSObject};
    use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
    use objc2_foundation::NSString;

    use super::{Open, Picked, outcome};
    use crate::runtime::{RuntimeCore, Waker};

    #[link(name = "UniformTypeIdentifiers", kind = "framework")]
    unsafe extern "C" {}

    /// Picker results waiting for the next frame.
    static PICKED: Mutex<Vec<(Open, Picked)>> = Mutex::new(Vec::new());

    thread_local! {
        /// UIKit holds the picker's delegate weakly: keep it alive while the picker shows.
        static CURRENT: RefCell<Option<Retained<PickerDelegate>>> = const { RefCell::new(None) };
    }

    struct Ivars {
        open: Open,
        wake: Waker,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "RuneDocumentPickerDelegate"]
        #[ivars = Ivars]
        struct PickerDelegate;

        impl PickerDelegate {
            #[unsafe(method(documentPicker:didPickDocumentsAtURLs:))]
            fn did_pick(&self, _picker: *mut AnyObject, urls: *mut AnyObject) {
                let mut files = Vec::new();
                if !urls.is_null() {
                    // SAFETY: UIKit passes an `NSArray<NSURL *>`; each file URL has a path.
                    unsafe {
                        let count: usize = msg_send![urls, count];
                        for index in 0..count {
                            let url: *mut AnyObject = msg_send![urls, objectAtIndex: index];
                            let path: Option<Retained<NSString>> = msg_send![url, path];
                            if let Some(path) = path {
                                files.push(PathBuf::from(path.to_string()));
                            }
                        }
                    }
                }
                self.finish(Picked::Files(files));
            }

            #[unsafe(method(documentPickerWasCancelled:))]
            fn cancelled(&self, _picker: *mut AnyObject) {
                self.finish(Picked::Cancelled);
            }
        }
    );

    impl PickerDelegate {
        fn new(mtm: MainThreadMarker, open: Open, wake: Waker) -> Retained<Self> {
            let this: Allocated<Self> = Self::alloc(mtm);
            let this = this.set_ivars(Ivars { open, wake });
            // SAFETY: `NSObject`'s `init` initializes the freshly allocated delegate.
            unsafe { msg_send![super(this), init] }
        }

        fn finish(&self, picked: Picked) {
            let ivars = self.ivars();
            push(ivars.open, picked, &ivars.wake);
            CURRENT.with(|current| current.borrow_mut().take());
        }
    }

    fn push(open: Open, picked: Picked, wake: &Waker) {
        PICKED.lock().unwrap_or_else(|e| e.into_inner()).push((open, picked));
        wake();
    }

    /// Answers the dialogs whose picker finished; true when any did.
    pub(crate) fn deliver(rt: &mut RuntimeCore) -> bool {
        let picked = std::mem::take(&mut *PICKED.lock().unwrap_or_else(|e| e.into_inner()));
        let any = !picked.is_empty();
        for (open, picked) in picked {
            rt.answer_file_dialog(open.id, outcome(open, picked));
        }
        any
    }

    /// The app container's `Documents` folder, which the Files app shows.
    pub(crate) fn documents_dir() -> Option<PathBuf> {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Documents"))
    }

    /// Presents the system document picker for `open` above `view`'s window. A failure is
    /// answered on the next frame.
    ///
    /// # Safety
    /// `view` is a live `UIView` and this runs on the main thread.
    pub(crate) unsafe fn present(view: &AnyObject, open: Open, wake: Waker) {
        // SAFETY: the caller's contract.
        if let Err(message) = unsafe { try_present(view, open, wake.clone()) } {
            push(open, Picked::Failed(message), &wake);
        }
    }

    unsafe fn try_present(view: &AnyObject, open: Open, wake: Waker) -> Result<(), String> {
        let mtm = MainThreadMarker::new().ok_or("the document picker needs the main thread")?;
        let class = |name: &std::ffi::CStr| AnyClass::get(name).ok_or_else(|| format!("{name:?} unavailable"));
        let (types_class, array_class, picker_class) =
            (class(c"UTType")?, class(c"NSArray")?, class(c"UIDocumentPickerViewController")?);
        // SAFETY: plain UIKit and UniformTypeIdentifiers calls on the main thread; every object
        // is checked for nil before use and retained while needed.
        unsafe {
            let identifier = NSString::from_str("public.item");
            let item: *mut AnyObject = msg_send![types_class, typeWithIdentifier: &*identifier];
            if item.is_null() {
                return Err("public.item type unavailable".into());
            }
            let types: *mut AnyObject = msg_send![array_class, arrayWithObject: item];
            let allocated: *mut AnyObject = msg_send![picker_class, alloc];
            let picker: *mut AnyObject =
                msg_send![allocated, initForOpeningContentTypes: types, asCopy: Bool::YES];
            let picker = Retained::from_raw(picker).ok_or("the document picker could not be created")?;
            let _: () = msg_send![&*picker, setAllowsMultipleSelection: Bool::new(open.multiple)];
            let delegate = PickerDelegate::new(mtm, open, wake);
            let _: () = msg_send![&*picker, setDelegate: &*delegate];
            let window: *mut AnyObject = msg_send![view, window];
            if window.is_null() {
                return Err("the view has no window".into());
            }
            let mut presenter: *mut AnyObject = msg_send![window, rootViewController];
            if presenter.is_null() {
                return Err("the window has no view controller".into());
            }
            loop {
                let next: *mut AnyObject = msg_send![presenter, presentedViewController];
                if next.is_null() {
                    break;
                }
                presenter = next;
            }
            CURRENT.with(|current| *current.borrow_mut() = Some(delegate));
            let done: Option<&block2::Block<dyn Fn()>> = None;
            let _: () = msg_send![presenter, presentViewController: &*picker, animated: Bool::YES, completion: done];
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_files_keep_their_name_and_never_overwrite() {
        let dir = std::env::temp_dir().join(format!("rune-ios-picker-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(unique_path(&dir, Some("report.md")), dir.join("report.md"));
        std::fs::write(dir.join("report.md"), b"1").unwrap();
        assert_eq!(unique_path(&dir, Some("report.md")), dir.join("report (2).md"));
        std::fs::write(dir.join("report (2).md"), b"2").unwrap();
        assert_eq!(unique_path(&dir, Some("report.md")), dir.join("report (3).md"));
        assert_eq!(unique_path(&dir, Some("../a/b")), dir.join(".._a_b"));
        assert_eq!(unique_path(&dir, None), dir.join("file"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn picked_files_answer_in_the_form_the_dialog_asked_for() {
        let open = |multiple, handles| Open { id: 1, multiple, handles };
        let files = || Picked::Files(vec!["/a".into(), "/b".into()]);
        assert!(matches!(outcome(open(false, false), files()), Ok(DialogAnswer::Single(Some(p))) if p == Path::new("/a")));
        assert!(matches!(outcome(open(true, false), files()), Ok(DialogAnswer::Many(Some(p))) if p.len() == 2));
        assert!(matches!(outcome(open(true, true), files()), Ok(DialogAnswer::Handles(Some(h))) if h.len() == 2));
        assert!(matches!(outcome(open(false, true), Picked::Cancelled), Ok(DialogAnswer::Handles(None))));
        assert!(matches!(outcome(open(false, false), Picked::Files(Vec::new())), Ok(DialogAnswer::Single(None))));
        assert!(outcome(open(false, false), Picked::Failed("no".into())).is_err());
    }
}
