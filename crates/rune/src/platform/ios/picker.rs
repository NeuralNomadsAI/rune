//! File dialogs on iOS. Opening presents `UIDocumentPickerViewController` in copy mode, so picked
//! files arrive as local copies in the app's container. Saving creates a new file in the app's
//! `Documents` folder, which the Files app shows under the app's name. Folder dialogs are refused.
//! Each view owns its picker and the results it delivers ([`Files`]).
//!
//! The answer mapping and file naming compile on every target so they are unit-tested off-device.
#![cfg_attr(not(target_os = "ios"), allow(dead_code))]

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::file_dialog::{
    DialogAnswer, DialogOutcome, FileDialogError, FileDialogKind, FileHandle, FileHandleProvider,
};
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
                let name = options.file_name.as_deref();
                Ok(if handles {
                    let file = DocumentsFile { dir: dir.to_path_buf(), name: name.map(str::to_owned), path: Mutex::default() };
                    DialogAnswer::Handles(Some(vec![FileHandle::from_provider(visible_name(name), file)]))
                } else {
                    // Limit: a path answer cannot defer its name to the write, so another file
                    // can still take it first; handle-based saves reserve it as they write.
                    DialogAnswer::Single(Some(free_path(dir, name)))
                })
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

/// A name the Files app shows: path separators replaced, and a leading dot (which hides a file
/// there) kept behind an underscore.
pub(crate) fn visible_name(name: Option<&str>) -> String {
    let name = name
        .map(|n| n.trim().replace(['/', '\\', ':'], "_"))
        .filter(|n| !n.is_empty() && n != "." && n != "..")
        .unwrap_or_else(|| "file".into());
    if name.starts_with('.') { format!("_{name}") } else { name }
}

/// `name`'s candidates in `dir`: the name itself, then `stem (2).ext`, `stem (3).ext`...; a
/// former dot-file keeps its whole name as the stem.
fn candidates(dir: &Path, name: Option<&str>) -> impl Iterator<Item = PathBuf> {
    let dotfile = name.is_some_and(|n| n.trim().starts_with('.'));
    let name = visible_name(name);
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !dotfile && !stem.is_empty() => (stem.to_string(), format!(".{ext}")),
        _ => (name.clone(), String::new()),
    };
    let dir = dir.to_path_buf();
    (1..10_000u32).map(move |n| if n == 1 { dir.join(&name) } else { dir.join(format!("{stem} ({n}){ext}")) })
}

/// The first of `name`'s candidates in `dir` no file holds yet.
pub(crate) fn free_path(dir: &Path, name: Option<&str>) -> PathBuf {
    candidates(dir, name).find(|path| !path.exists()).unwrap_or_else(|| dir.join(visible_name(name)))
}

/// Creates the first of `name`'s candidates in `dir` no file holds, so a save never replaces an
/// existing file.
pub(crate) fn reserve(dir: &Path, name: Option<&str>) -> std::io::Result<(PathBuf, std::fs::File)> {
    for path in candidates(dir, name) {
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::other("no free file name"))
}

/// A save in the Documents folder whose file is created on its first write, so a save the app
/// gives up leaves nothing behind.
struct DocumentsFile {
    dir: PathBuf,
    name: Option<String>,
    path: Mutex<Option<PathBuf>>,
}

impl FileHandleProvider for DocumentsFile {
    fn reader(&self) -> std::io::Result<Box<dyn std::io::Read + Send>> {
        let path = self.path.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let path = path.ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "nothing saved yet"))?;
        Ok(Box::new(std::fs::File::open(path)?))
    }

    fn writer(&self) -> std::io::Result<Box<dyn std::io::Write + Send>> {
        let mut slot = self.path.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(path) = slot.as_ref() {
            return Ok(Box::new(std::fs::File::create(path)?));
        }
        let (path, file) = reserve(&self.dir, self.name.as_deref())?;
        *slot = Some(path);
        Ok(Box::new(file))
    }
}

#[cfg(target_os = "ios")]
pub(crate) use native::{Files, documents_dir};

#[cfg(target_os = "ios")]
#[allow(unsafe_code)]
mod native {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    use objc2::rc::{Allocated, Retained};
    use objc2::runtime::{AnyClass, AnyObject, Bool, NSObject};
    use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
    use objc2_foundation::NSString;

    use super::{Open, Picked, outcome};
    use crate::runtime::{RuntimeCore, Waker};

    #[link(name = "UniformTypeIdentifiers", kind = "framework")]
    unsafe extern "C" {}

    type Results = Arc<Mutex<Vec<(Open, Picked)>>>;

    fn push(results: &Results, open: Open, picked: Picked, wake: &Waker) {
        results.lock().unwrap_or_else(|e| e.into_inner()).push((open, picked));
        wake();
    }

    struct Ivars {
        open: Open,
        wake: Waker,
        results: Results,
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
        fn new(mtm: MainThreadMarker, ivars: Ivars) -> Retained<Self> {
            let this: Allocated<Self> = Self::alloc(mtm);
            let this = this.set_ivars(ivars);
            // SAFETY: `NSObject`'s `init` initializes the freshly allocated delegate.
            unsafe { msg_send![super(this), init] }
        }

        fn finish(&self, picked: Picked) {
            let ivars = self.ivars();
            push(&ivars.results, ivars.open, picked, &ivars.wake);
        }
    }

    /// The picker a view shows, and the results waiting for its next frame.
    #[derive(Default)]
    pub(crate) struct Files {
        results: Results,
        /// The picker on screen and its delegate, which UIKit holds weakly.
        showing: Option<(Open, Retained<AnyObject>, Retained<PickerDelegate>)>,
    }

    impl Files {
        /// Answers the dialogs whose picker finished; true when any did.
        pub(crate) fn deliver(&mut self, rt: &mut RuntimeCore) -> bool {
            let picked = std::mem::take(&mut *self.results.lock().unwrap_or_else(|e| e.into_inner()));
            let any = !picked.is_empty();
            for (open, picked) in picked {
                if self.showing.as_ref().is_some_and(|(shown, ..)| shown.id == open.id) {
                    self.showing = None;
                }
                rt.answer_file_dialog(open.id, outcome(open, picked));
            }
            any
        }

        /// Closes a picker still on screen and drops pending results, when the view shuts down
        /// (its runtime then cancels the dialogs).
        pub(crate) fn dismiss(&mut self) {
            self.results.lock().unwrap_or_else(|e| e.into_inner()).clear();
            if let Some((_, controller, _)) = self.showing.take() {
                let done: Option<&block2::Block<dyn Fn()>> = None;
                // SAFETY: the retained picker controller, dismissed on the main thread.
                unsafe { let _: () = msg_send![&*controller, dismissViewControllerAnimated: Bool::NO, completion: done]; }
            }
        }

        /// Presents the system document picker for `open` above `view`'s window; a failure is
        /// answered on the next frame.
        ///
        /// # Safety
        /// `view` is a live `UIView` and this runs on the main thread.
        pub(crate) unsafe fn present(&mut self, view: &AnyObject, open: Open, wake: Waker) {
            // SAFETY: the caller's contract.
            match unsafe { try_present(view, open, wake.clone(), self.results.clone()) } {
                Ok((controller, delegate)) => self.showing = Some((open, controller, delegate)),
                Err(message) => push(&self.results, open, Picked::Failed(message), &wake),
            }
        }
    }

    /// The app container's `Documents` folder, which the Files app shows.
    pub(crate) fn documents_dir() -> Option<PathBuf> {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Documents"))
    }

    unsafe fn try_present(
        view: &AnyObject,
        open: Open,
        wake: Waker,
        results: Results,
    ) -> Result<(Retained<AnyObject>, Retained<PickerDelegate>), String> {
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
            let delegate = PickerDelegate::new(mtm, Ivars { open, wake, results });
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
                let leaving: Bool = msg_send![next, isBeingDismissed];
                if leaving.as_bool() {
                    break;
                }
                presenter = next;
            }
            let done: Option<&block2::Block<dyn Fn()>> = None;
            let _: () = msg_send![presenter, presentViewController: &*picker, animated: Bool::YES, completion: done];
            let presenting: *mut AnyObject = msg_send![&*picker, presentingViewController];
            if presenting.is_null() {
                return Err("the document picker could not be presented".into());
            }
            Ok((picker, delegate))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_reserve_a_new_visible_file_and_never_reuse_a_name() {
        let dir = std::env::temp_dir().join(format!("rune-ios-picker-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let reserved = |name| reserve(&dir, name).unwrap().0;
        assert_eq!(reserved(Some("report.md")), dir.join("report.md"));
        assert_eq!(reserved(Some("report.md")), dir.join("report (2).md"));
        assert_eq!(reserved(Some("report.md")), dir.join("report (3).md"));
        assert_eq!(reserved(Some("report_.pdf")), dir.join("report_.pdf"));
        assert_eq!(reserved(Some("report_.pdf")), dir.join("report_ (2).pdf"));
        assert_eq!(reserved(Some("../a/b")), dir.join("_.._a_b"));
        assert_eq!(reserved(Some(".env")), dir.join("_.env"));
        assert_eq!(reserved(Some(".env")), dir.join("_.env (2)"));
        assert_eq!(reserved(None), dir.join("file"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_save_creates_its_file_only_when_written() {
        let dir = std::env::temp_dir().join(format!("rune-ios-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = || DocumentsFile { dir: dir.clone(), name: Some("notes.txt".into()), path: Mutex::default() };
        let declined = FileHandle::from_provider("notes.txt", file());
        drop(declined);
        assert!(!dir.join("notes.txt").exists(), "a save never written leaves nothing behind");
        let saved = FileHandle::from_provider("notes.txt", file());
        saved.write_bytes(b"one").unwrap();
        saved.write_bytes(b"two").unwrap();
        assert_eq!(std::fs::read(dir.join("notes.txt")).unwrap(), b"two");
        assert!(!dir.join("notes (2).txt").exists(), "rewriting keeps the same file");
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
