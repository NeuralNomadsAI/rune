//! `CADisplayLink` pacing handle and `UIApplication` foreground/background notification
//! observers for `RuneView`.

#![allow(unsafe_code)]

use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use block2::RcBlock;
use objc2::encode::{Encode, Encoding};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send, sel};
use objc2_foundation::NSString;

use super::machine::Event;
use super::view::step_view;
use crate::platform::main_queue;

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

/// How long an unpaused link may stay silent before the main queue paces frames instead.
const FALLBACK_AFTER: Duration = Duration::from_millis(250);
/// The fallback's frame interval (60 Hz).
const FALLBACK_INTERVAL: Duration = Duration::from_micros(16_667);

/// Pacing state shared by the link's target and the main-queue fallback. A `CADisplayLink`
/// can stay silent: a simulator without a rendering display never fires one (WebKit bug
/// 160516), which would leave the view blank. After [`FALLBACK_AFTER`] without a single
/// callback, frames are paced from the main queue until the link fires or is paused.
#[derive(Default)]
struct Pacing {
    /// The link is unpaused: frames are wanted.
    running: AtomicBool,
    /// The link has delivered at least one callback.
    fired: AtomicBool,
    /// A fallback check or loop is scheduled.
    scheduled: AtomicBool,
    /// The fallback has paced frames before, so a resume starts it without waiting again.
    fell_back: AtomicBool,
}

fn pace(slot: Arc<WakeSlot>, pacing: Arc<Pacing>) {
    if pacing.fired.load(Ordering::Relaxed) || !pacing.running.load(Ordering::Relaxed) {
        pacing.scheduled.store(false, Ordering::Relaxed);
        return;
    }
    pacing.fell_back.store(true, Ordering::Relaxed);
    let ptr = slot.live_ptr();
    if ptr.is_null() {
        pacing.scheduled.store(false, Ordering::Relaxed);
        return;
    }
    // SAFETY: main-queue callback while `WakeSlot` points to a live `RuneView`.
    unsafe { step_view(ptr, Event::DisplayLinkTick) };
    main_queue::on_main_after(FALLBACK_INTERVAL, move || pace(slot, pacing));
}

struct DisplayLinkIvars {
    slot: Arc<WakeSlot>,
    pacing: Arc<Pacing>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "RuneIosDisplayLinkTarget"]
    #[ivars = DisplayLinkIvars]
    struct DisplayLinkTarget;

    impl DisplayLinkTarget {
        #[unsafe(method(onDisplayLink:))]
        fn on_display_link(&self, _link: *mut AnyObject) {
            self.ivars().pacing.fired.store(true, Ordering::Relaxed);
            let ptr = self.ivars().slot.live_ptr();
            if !ptr.is_null() {
                // SAFETY: main-thread `CADisplayLink` callback while `WakeSlot` points to a live `RuneView`.
                unsafe { step_view(ptr, Event::DisplayLinkTick) };
            }
        }
    }
);

impl DisplayLinkTarget {
    fn new(slot: Arc<WakeSlot>, pacing: Arc<Pacing>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(DisplayLinkIvars { slot, pacing });
        // SAFETY: `NSObject`'s `init` initializes a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }
}

/// Owns a lazy `CADisplayLink` attached to `NSRunLoop.mainRunLoop` in common modes.
#[derive(Default)]
pub(super) struct DisplayLink {
    link: Option<Retained<AnyObject>>,
    _target: Option<Retained<DisplayLinkTarget>>,
    pacing: Arc<Pacing>,
}

impl DisplayLink {
    unsafe fn ensure(&mut self, slot: &Arc<WakeSlot>) {
        if self.link.is_some() {
            return;
        }
        let Some(link_cls) = AnyClass::get(c"CADisplayLink") else {
            return;
        };
        let target = DisplayLinkTarget::new(Arc::clone(slot), Arc::clone(&self.pacing));
        // SAFETY: `CADisplayLink.displayLinkWithTarget:selector:` returns an autoreleased link.
        let link: Option<Retained<AnyObject>> = unsafe {
            msg_send![link_cls, displayLinkWithTarget: &*target, selector: sel!(onDisplayLink:)]
        };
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
                if !run_loop.is_null() {
                    let mode = NSString::from_str("kCFRunLoopCommonModes");
                    let _: () = msg_send![&*link, addToRunLoop: run_loop, forMode: &*mode];
                }
            }
        }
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
            }
        }
        let pacing = &self.pacing;
        pacing.running.store(!paused, Ordering::Relaxed);
        if !paused
            && !pacing.fired.load(Ordering::Relaxed)
            && !pacing.scheduled.swap(true, Ordering::Relaxed)
        {
            let delay = if pacing.fell_back.load(Ordering::Relaxed) {
                Duration::ZERO
            } else {
                FALLBACK_AFTER
            };
            let (slot, pacing) = (Arc::clone(slot), Arc::clone(pacing));
            main_queue::on_main_after(delay, move || pace(slot, pacing));
        }
    }

    pub(super) unsafe fn invalidate(&mut self) {
        self.pacing.running.store(false, Ordering::Relaxed);
        if let Some(link) = self.link.take() {
            // SAFETY: invalidating detaches the link from its run loop and breaks its retain on target.
            unsafe {
                let _: () = msg_send![&*link, invalidate];
            }
        }
        self._target = None;
    }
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
