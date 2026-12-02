//! `CADisplayLink` pacing handle and `UIApplication` foreground/background notification
//! observers for `RuneView`.

#![allow(unsafe_code)]

use std::ptr;
use std::sync::{Arc, Mutex};

use block2::RcBlock;
use objc2::encode::{Encode, Encoding};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send, sel};
use objc2_foundation::NSString;

use super::machine::Event;
use super::view::step_view;

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {}

/// ABI-compatible layout for QuartzCore's `CAFrameRateRange` (iOS 15+).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CaFrameRateRange {
    minimum: f32,
    maximum: f32,
    preferred: f32,
}

// SAFETY: matches QuartzCore's `CAFrameRateRange` struct encoding (`{CAFrameRateRange=fff}`).
unsafe impl Encode for CaFrameRateRange {
    const ENCODING: Encoding =
        Encoding::Struct("CAFrameRateRange", &[f32::ENCODING, f32::ENCODING, f32::ENCODING]);
}

/// Thread-safe handle allowing background wakers and timed main-queue callbacks to reach a live
/// `RuneView` without ever dereferencing a freed pointer. Both clearing (`dealloc`/`Destroy`) and
/// reading happen exclusively on UIKit's main thread.
pub(super) struct WakeSlot {
    view_ptr: Mutex<usize>,
}

impl WakeSlot {
    pub(super) fn new(view: *mut AnyObject) -> Arc<Self> {
        Arc::new(Self {
            view_ptr: Mutex::new(view as usize),
        })
    }

    pub(super) fn clear(&self) {
        *self.view_ptr.lock().unwrap_or_else(|e| e.into_inner()) = 0;
    }

    pub(super) fn live_ptr(&self) -> *mut AnyObject {
        (*self.view_ptr.lock().unwrap_or_else(|e| e.into_inner())) as *mut AnyObject
    }
}

struct DisplayLinkIvars {
    slot: Arc<WakeSlot>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "RuneIosDisplayLinkTarget"]
    #[ivars = DisplayLinkIvars]
    struct DisplayLinkTarget;

    impl DisplayLinkTarget {
        #[unsafe(method(onDisplayLink:))]
        fn on_display_link(&self, _link: *mut AnyObject) {
            let ptr = self.ivars().slot.live_ptr();
            static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if n < 5 || n % 120 == 0 {
                eprintln!("rune-ios-trace: onDisplayLink #{n} view_null={}", ptr.is_null());
            }
            if !ptr.is_null() {
                // SAFETY: main-thread `CADisplayLink` callback while `WakeSlot` points to a live `RuneView`.
                unsafe { step_view(ptr, Event::DisplayLinkTick) };
            }
        }
    }
);

impl DisplayLinkTarget {
    fn new(slot: Arc<WakeSlot>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(DisplayLinkIvars { slot });
        // SAFETY: `NSObject`'s `init` initializes a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }
}

/// Owns a lazy `CADisplayLink` attached to `NSRunLoop.mainRunLoop` in common modes.
#[derive(Default)]
pub(super) struct DisplayLink {
    link: Option<Retained<AnyObject>>,
    _target: Option<Retained<DisplayLinkTarget>>,
}

impl DisplayLink {
    unsafe fn ensure(&mut self, slot: &Arc<WakeSlot>) {
        if self.link.is_some() {
            return;
        }
        let Some(link_cls) = AnyClass::get(c"CADisplayLink") else {
            eprintln!("rune-ios-trace: CADisplayLink class missing");
            return;
        };
        let target = DisplayLinkTarget::new(Arc::clone(slot));
        // SAFETY: `CADisplayLink.displayLinkWithTarget:selector:` returns an autoreleased link.
        let link: Option<Retained<AnyObject>> = unsafe {
            msg_send![link_cls, displayLinkWithTarget: &*target, selector: sel!(onDisplayLink:)]
        };
        eprintln!("rune-ios-trace: displayLinkWithTarget -> {}", link.is_some());
        let Some(link) = link else { return };
        // Ask ProMotion panels for 120 Hz while staying compatible with pre-iOS 15 APIs.
        // SAFETY: selector presence is checked before sending `setPreferredFrameRateRange:`.
        unsafe {
            let has_range: bool =
                msg_send![&*link, respondsToSelector: sel!(setPreferredFrameRateRange:)];
            if has_range {
                let range = CaFrameRateRange {
                    minimum: 60.0,
                    maximum: 120.0,
                    preferred: 120.0,
                };
                let _: () = msg_send![&*link, setPreferredFrameRateRange: range];
            } else {
                let _: () = msg_send![&*link, setPreferredFramesPerSecond: 120isize];
            }
            let _: () = msg_send![&*link, setPaused: true];
            if let Some(rl_cls) = AnyClass::get(c"NSRunLoop") {
                let run_loop: *mut AnyObject = msg_send![rl_cls, mainRunLoop];
                eprintln!("rune-ios-trace: has_range={has_range} main_run_loop_null={}", run_loop.is_null());
                if !run_loop.is_null() {
                    let mode = NSString::from_str("kCFRunLoopCommonModes");
                    let _: () = msg_send![&*link, addToRunLoop: run_loop, forMode: &*mode];
                }
            }
        }
        // DIAG (ios/s1-diag only): a bare link with no frame-rate range, and a readback of both
        // links two seconds later, to tell a range problem from a link that never runs.
        let probe_target = DisplayLinkTarget::new(WakeSlot::new(ptr::null_mut()));
        // SAFETY: as above.
        let probe: Option<Retained<AnyObject>> = unsafe {
            msg_send![link_cls, displayLinkWithTarget: &*probe_target, selector: sel!(onDisplayLink:)]
        };
        if let (Some(probe), Some(rl_cls)) = (probe.clone(), AnyClass::get(c"NSRunLoop")) {
            // SAFETY: main-thread run loop registration of a fresh link.
            unsafe {
                let run_loop: *mut AnyObject = msg_send![rl_cls, mainRunLoop];
                let mode = NSString::from_str("kCFRunLoopCommonModes");
                let _: () = msg_send![&*probe, addToRunLoop: run_loop, forMode: &*mode];
            }
        }
        // A third link made by the main screen rather than the class method.
        let screen_target = DisplayLinkTarget::new(WakeSlot::new(ptr::null_mut()));
        // SAFETY: main-thread UIScreen link creation and run loop registration.
        let screen_link: Option<Retained<AnyObject>> = unsafe {
            AnyClass::get(c"UIScreen").and_then(|cls| {
                let screen: *mut AnyObject = msg_send![cls, mainScreen];
                if screen.is_null() {
                    return None;
                }
                let l: Option<Retained<AnyObject>> =
                    msg_send![screen, displayLinkWithTarget: &*screen_target, selector: sel!(onDisplayLink:)];
                if let (Some(l), Some(rl_cls)) = (&l, AnyClass::get(c"NSRunLoop")) {
                    let run_loop: *mut AnyObject = msg_send![rl_cls, mainRunLoop];
                    let mode = NSString::from_str("kCFRunLoopCommonModes");
                    let _: () = msg_send![&**l, addToRunLoop: run_loop, forMode: &*mode];
                }
                l
            })
        };
        eprintln!("rune-ios-trace: screen link created={}", screen_link.is_some());
        // Leaked on purpose (diagnostic only) so the closure can carry plain addresses.
        let main_addr = Retained::into_raw(link.clone()) as usize;
        let probe_addr = probe.map_or(0, |p| Retained::into_raw(p) as usize);
        let screen_addr = screen_link.map_or(0, |p| Retained::into_raw(p) as usize);
        std::mem::forget(probe_target);
        std::mem::forget(screen_target);
        let tick_slot = Arc::clone(slot);
        crate::platform::main_queue::on_main_after(std::time::Duration::from_secs(2), move || {
            // SAFETY: the addresses are leaked +1 references to live CADisplayLinks.
            let main_link: &AnyObject = unsafe { &*(main_addr as *const AnyObject) };
            let probe = (probe_addr != 0).then(|| unsafe { &*(probe_addr as *const AnyObject) });
            let screen = (screen_addr != 0).then(|| unsafe { &*(screen_addr as *const AnyObject) });
            // SAFETY: main-thread UIApplication / NSRunLoop reads.
            unsafe {
                if let Some(app_cls) = AnyClass::get(c"UIApplication") {
                    let app: *mut AnyObject = msg_send![app_cls, sharedApplication];
                    if !app.is_null() {
                        let state: isize = msg_send![app, applicationState];
                        eprintln!("rune-ios-trace: applicationState={state} (0 active, 1 inactive, 2 background)");
                    }
                }
                if let Some(rl_cls) = AnyClass::get(c"NSRunLoop") {
                    let run_loop: *mut AnyObject = msg_send![rl_cls, mainRunLoop];
                    let mode: *mut AnyObject = msg_send![run_loop, currentMode];
                    let name = if mode.is_null() {
                        "nil".to_string()
                    } else {
                        let c: *const std::ffi::c_char = msg_send![mode, UTF8String];
                        std::ffi::CStr::from_ptr(c).to_string_lossy().into_owned()
                    };
                    eprintln!("rune-ios-trace: main run loop mode={name}");
                }
            }
            if let Some(l) = screen {
                // SAFETY: plain CADisplayLink property read on the main queue.
                let ts: f64 = unsafe { msg_send![l, timestamp] };
                eprintln!("rune-ios-trace: screen link after 2s: timestamp={ts}");
            }
            // Drive 900 frames (~15 s) by hand to tell a missing vsync from a broken draw path.
            manual_ticks(tick_slot, 900);
            let read = |l: &AnyObject, name: &str| {
                // SAFETY: plain CADisplayLink property reads on the main queue.
                unsafe {
                    let ts: f64 = msg_send![l, timestamp];
                    let target: f64 = msg_send![l, targetTimestamp];
                    let duration: f64 = msg_send![l, duration];
                    let paused: bool = msg_send![l, isPaused];
                    eprintln!("rune-ios-trace: {name} after 2s: timestamp={ts} target={target} duration={duration} paused={paused}");
                }
            };
            read(main_link, "main link");
            if let Some(p) = probe {
                read(p, "probe link");
            }
            // SAFETY: selector presence is checked before the struct-returning read.
            if let Some(range) = unsafe {
                let has: bool = msg_send![main_link, respondsToSelector: sel!(preferredFrameRateRange)];
                has.then(|| { let r: CaFrameRateRange = msg_send![main_link, preferredFrameRateRange]; r })
            } {
                eprintln!("rune-ios-trace: main link range {range:?}");
            }
            if let Some(screen_cls) = AnyClass::get(c"UIScreen") {
                // SAFETY: main-thread UIScreen read.
                let fps: isize = unsafe {
                    let screen: *mut AnyObject = msg_send![screen_cls, mainScreen];
                    msg_send![screen, maximumFramesPerSecond]
                };
                eprintln!("rune-ios-trace: UIScreen.maximumFramesPerSecond={fps}");
            }
        });
        self.link = Some(link);
        self._target = Some(target);
    }

    pub(super) unsafe fn set_paused(&mut self, slot: &Arc<WakeSlot>, paused: bool) {
        if !paused {
            // SAFETY: main-thread `RuneView` initialization.
            unsafe { self.ensure(slot) };
        }
        if let Some(link) = &self.link {
            // SAFETY: `CADisplayLink.paused` is a standard main-thread property.
            unsafe {
                let _: () = msg_send![&**link, setPaused: paused];
                let now: bool = msg_send![&**link, isPaused];
                eprintln!("rune-ios-trace: set_paused({paused}) -> isPaused={now}");
            }
        } else {
            eprintln!("rune-ios-trace: set_paused({paused}) without a link");
        }
    }

    pub(super) unsafe fn invalidate(&mut self) {
        if let Some(link) = self.link.take() {
            // SAFETY: invalidating detaches the link from its run loop and breaks its retain on target.
            unsafe {
                let _: () = msg_send![&*link, invalidate];
            }
        }
        self._target = None;
    }
}

/// DIAG (ios/s1-diag only): feed `DisplayLinkTick` from the main queue every 16 ms.
fn manual_ticks(slot: Arc<WakeSlot>, left: u32) {
    if left == 0 {
        eprintln!("rune-ios-trace: manual ticks done");
        return;
    }
    crate::platform::main_queue::on_main_after(std::time::Duration::from_millis(16), move || {
        let ptr = slot.live_ptr();
        if !ptr.is_null() {
            // SAFETY: main-queue callback while `WakeSlot` points to a live `RuneView`.
            unsafe { step_view(ptr, Event::DisplayLinkTick) };
        }
        manual_ticks(slot, left - 1);
    });
}

/// Registers `UIApplication` foreground/background observers forwarding into `RuneView`.
pub(super) unsafe fn register_lifecycle_observers(slot: Arc<WakeSlot>) -> Vec<Retained<AnyObject>> {
    let Some(center_cls) = AnyClass::get(c"NSNotificationCenter") else {
        return Vec::new();
    };
    // SAFETY: `NSNotificationCenter.defaultCenter` is a process-lifetime singleton.
    let center: Retained<AnyObject> = unsafe { msg_send![center_cls, defaultCenter] };
    let pairs: &[(&str, Event)] = &[
        ("UIApplicationDidEnterBackgroundNotification", Event::Backgrounded),
        ("UIApplicationWillEnterForegroundNotification", Event::Foregrounded),
        ("UIApplicationDidBecomeActiveNotification", Event::Foregrounded),
    ];
    let mut tokens = Vec::with_capacity(pairs.len());
    for &(name, event) in pairs {
        let slot_cb = Arc::clone(&slot);
        let block = RcBlock::new(move |_: *mut AnyObject| {
            let ptr = slot_cb.live_ptr();
            if !ptr.is_null() {
                // SAFETY: UIKit delivers app lifecycle notifications on the main thread while `slot` is live.
                unsafe { step_view(ptr, event) };
            }
        });
        let ns_name = NSString::from_str(name);
        // SAFETY: `addObserverForName:object:queue:usingBlock:` returns a retained token we remove on teardown.
        let token: Option<Retained<AnyObject>> = unsafe {
            msg_send![
                &*center,
                addObserverForName: &*ns_name,
                object: ptr::null::<AnyObject>(),
                queue: ptr::null::<AnyObject>(),
                usingBlock: &*block
            ]
        };
        if let Some(token) = token {
            tokens.push(token);
        }
    }
    tokens
}

/// Removes all notification tokens previously returned by [`register_lifecycle_observers`].
pub(super) unsafe fn remove_lifecycle_observers(observers: &mut Vec<Retained<AnyObject>>) {
    if observers.is_empty() {
        return;
    }
    if let Some(center_cls) = AnyClass::get(c"NSNotificationCenter") {
        // SAFETY: `NSNotificationCenter.defaultCenter` is a process-lifetime singleton.
        let center: Retained<AnyObject> = unsafe { msg_send![center_cls, defaultCenter] };
        for token in observers.drain(..) {
            // SAFETY: each `token` was returned by `addObserverForName:object:queue:usingBlock:`.
            unsafe {
                let _: () = msg_send![&*center, removeObserver: &*token];
            }
        }
    } else {
        observers.clear();
    }
}
