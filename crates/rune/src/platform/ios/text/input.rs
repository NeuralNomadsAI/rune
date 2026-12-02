//! `RuneTextInput`: what the iOS keyboard talks to. A hidden view inside a `RuneView` that
//! becomes first responder while a field takes text, and answers UIKit's text input protocol
//! from the keyboard's copy of the field (`doc`): the soft keyboard, autocorrection, dictation
//! and marked text all edit through it.
//!
//! Positions and ranges are UTF-16 offsets into that copy. Rune draws its own caret and
//! selection, so UIKit gets no selection rects, and every rect it asks for is the caret's as
//! last drawn, which places the keyboard's candidates and marked-text popups.
//!
//! The keyboard reads the field's traits (which keys, capitals, correction, the Return key's
//! caption) when it attaches, so it is reloaded when they change under it, once any marked text
//! is closed (`traits::Reload`).

#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use objc2::encode::{Encode, Encoding};
use objc2::rc::{Allocated, Retained, Weak};
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, class, define_class, extern_class, extern_protocol, msg_send};
use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
use objc2_foundation::NSString;

use super::TextState;
use super::doc::{Document, Effect, Event};
use super::traits::{Frame, Reload, ReloadEffect, Traits};
use crate::machine::Effects;
use crate::platform::ios::display_link::WakeSlot;
use crate::platform::ios::view;

extern_class!(
    // SAFETY: UIKit's class of this name is an `NSObject` subclass kept to the main thread.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "UIResponder"]
    pub(crate) struct UIResponder;
);

extern_class!(
    // SAFETY: as for `UIResponder`, of which it is a subclass.
    #[unsafe(super(UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "UIView"]
    pub(crate) struct UIView;
);

extern_class!(
    // SAFETY: as for `UIResponder`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "UITextPosition"]
    struct UITextPosition;
);

extern_class!(
    // SAFETY: as for `UIResponder`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "UITextRange"]
    struct UITextRange;
);

extern_protocol!(
    /// Declared without its methods: `RuneTextInput`'s `unsafe impl` block registers them by
    /// selector, and nothing in Rust calls them.
    #[name = "UITextInput"]
    unsafe trait TextInput: NSObjectProtocol {}
);

/// Foundation's `NSRange`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct NsRange {
    location: usize,
    length: usize,
}

// SAFETY: matches Foundation's `NSRange` (`{_NSRange=QQ}` on 64-bit).
unsafe impl Encode for NsRange {
    const ENCODING: Encoding = Encoding::Struct("_NSRange", &[usize::ENCODING, usize::ENCODING]);
}

/// `NSOrderedAscending`, `NSOrderedSame` and `NSOrderedDescending`.
const ORDER: [isize; 3] = [-1, 0, 1];
/// `UITextLayoutDirectionLeft` and `UITextLayoutDirectionUp`: the two that move backward.
const DIRECTION_LEFT: isize = 3;
const DIRECTION_UP: isize = 4;
/// `NSWritingDirectionNatural`.
const WRITING_NATURAL: isize = -1;

define_class!(
    // SAFETY: `UITextPosition` is made to be subclassed, and `Position` has no `Drop`.
    #[unsafe(super(UITextPosition, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RuneTextPosition"]
    #[ivars = usize]
    struct Position;
);

impl Position {
    /// UTF-16 offset `at` of the document.
    fn new(mtm: MainThreadMarker, at: usize) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(at);
        // SAFETY: `init` is `UITextPosition`'s initializer.
        unsafe { msg_send![super(this), init] }
    }

    fn at(&self) -> usize { *self.ivars() }
}

define_class!(
    // SAFETY: `UITextRange` is made to be subclassed with these three overridden, and `Span`
    // has no `Drop`.
    #[unsafe(super(UITextRange, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RuneTextRange"]
    #[ivars = (usize, usize)]
    struct Span;

    impl Span {
        #[unsafe(method_id(start))]
        fn start(&self) -> Retained<Position> {
            Position::new(self.mtm(), self.ivars().0)
        }

        #[unsafe(method_id(end))]
        fn end(&self) -> Retained<Position> {
            Position::new(self.mtm(), self.ivars().1)
        }

        #[unsafe(method(isEmpty))]
        fn is_empty(&self) -> bool {
            self.ivars().0 == self.ivars().1
        }
    }
);

impl Span {
    /// UTF-16 range `range` of the document.
    fn new(mtm: MainThreadMarker, range: std::ops::Range<usize>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars((range.start, range.end.max(range.start)));
        // SAFETY: `init` is `UITextRange`'s initializer.
        unsafe { msg_send![super(this), init] }
    }

    fn range(&self) -> std::ops::Range<usize> { self.ivars().0..self.ivars().1 }
}

pub(crate) struct Ivars {
    /// The `RuneView` this sits in, which carries the keyboard's edits to the runtime.
    host: Arc<WakeSlot>,
    doc: RefCell<Document>,
    /// The caret's rect in the host view's points.
    caret: Cell<CGRect>,
    /// What the focused field asks of the keyboard.
    traits: Cell<Traits>,
    /// Whether the attached keyboard has read `traits`.
    reload: Cell<Reload>,
    /// The focused element `doc` copies, which the keyboard's edits are sent for.
    field: RefCell<Option<String>>,
    /// UIKit's `inputDelegate`, which hears that the text or selection changed under it.
    delegate: RefCell<Option<Weak<AnyObject>>>,
    tokenizer: RefCell<Option<Retained<AnyObject>>>,
}

define_class!(
    // SAFETY: `UIView` is made to be subclassed, and `RuneTextInput` has no `Drop`.
    #[unsafe(super(UIView, UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RuneTextInput"]
    #[ivars = Ivars]
    pub(crate) struct RuneTextInput;

    // SAFETY: the superclass chain ends in `NSObject`, which implements the protocol.
    unsafe impl NSObjectProtocol for RuneTextInput {}

    impl RuneTextInput {
        #[unsafe(method(canBecomeFirstResponder))]
        fn can_become_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(isSecureTextEntry))]
        fn is_secure(&self) -> bool {
            self.ivars().traits.get().secure
        }

        #[unsafe(method(keyboardType))]
        fn keyboard_type(&self) -> isize {
            self.ivars().traits.get().keyboard_type()
        }

        #[unsafe(method(autocapitalizationType))]
        fn autocapitalization_type(&self) -> isize {
            self.ivars().traits.get().autocapitalization_type()
        }

        #[unsafe(method(autocorrectionType))]
        fn autocorrection_type(&self) -> isize {
            self.ivars().traits.get().correction_type()
        }

        #[unsafe(method(spellCheckingType))]
        fn spell_checking_type(&self) -> isize {
            self.ivars().traits.get().correction_type()
        }

        #[unsafe(method(returnKeyType))]
        fn return_key_type(&self) -> isize {
            self.ivars().traits.get().return_key_type()
        }

        #[unsafe(method(hasText))]
        fn has_text(&self) -> bool {
            self.ivars().doc.borrow().len() > 0
        }

        #[unsafe(method(insertText:))]
        fn insert_text(&self, text: &NSString) {
            self.edit(Event::Insert(text.to_string()));
        }

        #[unsafe(method(deleteBackward))]
        fn delete_backward(&self) {
            self.edit(Event::DeleteBackward);
        }
    }

    // SAFETY: this block implements every required method of `UITextInput`, each with the
    // signature `UITextInput.h` declares. The required methods of `UIKeyInput`, which the
    // protocol inherits, are in the block above.
    unsafe impl TextInput for RuneTextInput {
        // UIKit passes back the positions and ranges this view made, but any caller may pass
        // another `UITextPosition` or `UITextRange`: each is checked before its ivars are read
        // (`at`, `span`), and a foreign one gets the empty answer.
        #[unsafe(method_id(textInRange:))]
        fn text_in_range(&self, range: &AnyObject) -> Option<Retained<NSString>> {
            span(range).map(|range| NSString::from_str(&self.ivars().doc.borrow().slice(range)))
        }

        #[unsafe(method(replaceRange:withText:))]
        fn replace_range(&self, range: &AnyObject, text: &NSString) {
            if let Some(range) = span(range) {
                self.edit(Event::Replace { range, text: text.to_string() });
            }
        }

        #[unsafe(method_id(selectedTextRange))]
        fn selected_text_range(&self) -> Option<Retained<Span>> {
            Some(Span::new(self.mtm(), self.ivars().doc.borrow().selection()))
        }

        #[unsafe(method(setSelectedTextRange:))]
        fn set_selected_text_range(&self, range: Option<&AnyObject>) {
            if let Some(range) = range.and_then(span) { self.edit(Event::Select(range)); }
        }

        #[unsafe(method_id(markedTextRange))]
        fn marked_text_range(&self) -> Option<Retained<Span>> {
            self.ivars().doc.borrow().marked().map(|range| Span::new(self.mtm(), range))
        }

        #[unsafe(method_id(markedTextStyle))]
        fn marked_text_style(&self) -> Option<Retained<AnyObject>> {
            None
        }

        /// Rune draws the composition its own way.
        #[unsafe(method(setMarkedTextStyle:))]
        fn set_marked_text_style(&self, _style: Option<&AnyObject>) {}

        #[unsafe(method(setMarkedText:selectedRange:))]
        fn set_marked_text(&self, text: Option<&NSString>, selected: NsRange) {
            let text = text.map(NSString::to_string).unwrap_or_default();
            self.edit(Event::SetMarked { text, selection: selected.location..selected.location + selected.length });
        }

        #[unsafe(method(unmarkText))]
        fn unmark_text(&self) {
            self.edit(Event::Unmark);
        }

        #[unsafe(method_id(beginningOfDocument))]
        fn beginning_of_document(&self) -> Retained<Position> {
            Position::new(self.mtm(), 0)
        }

        #[unsafe(method_id(endOfDocument))]
        fn end_of_document(&self) -> Retained<Position> {
            Position::new(self.mtm(), self.ivars().doc.borrow().len())
        }

        #[unsafe(method_id(textRangeFromPosition:toPosition:))]
        fn text_range(&self, from: &AnyObject, to: &AnyObject) -> Option<Retained<Span>> {
            at(from).zip(at(to)).map(|(from, to)| Span::new(self.mtm(), from.min(to)..from.max(to)))
        }

        #[unsafe(method_id(positionFromPosition:offset:))]
        fn position_offset(&self, position: &AnyObject, offset: isize) -> Option<Retained<Position>> {
            at(position).and_then(|position| self.moved(position, offset))
        }

        #[unsafe(method_id(positionFromPosition:inDirection:offset:))]
        fn position_in_direction(&self, position: &AnyObject, direction: isize, offset: isize) -> Option<Retained<Position>> {
            let offset = if backward(direction) { offset.checked_neg() } else { Some(offset) };
            at(position).zip(offset).and_then(|(position, offset)| self.moved(position, offset))
        }

        #[unsafe(method(comparePosition:toPosition:))]
        fn compare(&self, a: &AnyObject, b: &AnyObject) -> isize {
            match (at(a), at(b)) {
                (Some(a), Some(b)) => ORDER[(a.cmp(&b) as isize + 1) as usize],
                _ => ORDER[1],
            }
        }

        #[unsafe(method(offsetFromPosition:toPosition:))]
        fn offset(&self, from: &AnyObject, to: &AnyObject) -> isize {
            match (at(from), at(to)) {
                (Some(from), Some(to)) => to as isize - from as isize,
                _ => 0,
            }
        }

        #[unsafe(method_id(inputDelegate))]
        fn input_delegate(&self) -> Option<Retained<AnyObject>> {
            self.delegate()
        }

        #[unsafe(method(setInputDelegate:))]
        fn set_input_delegate(&self, delegate: Option<&AnyObject>) {
            *self.ivars().delegate.borrow_mut() = delegate.map(Weak::new);
        }

        #[unsafe(method_id(tokenizer))]
        fn tokenizer(&self) -> Retained<AnyObject> {
            self.ivars().tokenizer.borrow_mut().get_or_insert_with(|| {
                // SAFETY: UIKit's own tokenizer, made for a view that conforms to `UITextInput`.
                unsafe {
                    let tokenizer: Allocated<AnyObject> = msg_send![class!(UITextInputStringTokenizer), alloc];
                    msg_send![tokenizer, initWithTextInput: self]
                }
            }).clone()
        }

        #[unsafe(method_id(positionWithinRange:farthestInDirection:))]
        fn farthest(&self, range: &AnyObject, direction: isize) -> Option<Retained<Position>> {
            span(range).map(|range| Position::new(self.mtm(), if backward(direction) { range.start } else { range.end }))
        }

        #[unsafe(method_id(characterRangeByExtendingPosition:inDirection:))]
        fn extending(&self, position: &AnyObject, direction: isize) -> Option<Retained<Span>> {
            let end = if backward(direction) { 0 } else { self.ivars().doc.borrow().len() };
            at(position).map(|position| Span::new(self.mtm(), position.min(end)..position.max(end)))
        }

        #[unsafe(method(baseWritingDirectionForPosition:inDirection:))]
        fn base_writing_direction(&self, _position: &AnyObject, _direction: isize) -> isize {
            WRITING_NATURAL
        }

        /// The field takes its direction from its text.
        #[unsafe(method(setBaseWritingDirection:forRange:))]
        fn set_base_writing_direction(&self, _direction: isize, _range: &AnyObject) {}

        #[unsafe(method(firstRectForRange:))]
        fn first_rect(&self, _range: &AnyObject) -> CGRect {
            self.ivars().caret.get()
        }

        #[unsafe(method(caretRectForPosition:))]
        fn caret_rect(&self, _position: &AnyObject) -> CGRect {
            self.ivars().caret.get()
        }

        #[unsafe(method_id(selectionRectsForRange:))]
        fn selection_rects(&self, _range: &AnyObject) -> Retained<AnyObject> {
            // SAFETY: `+[NSArray array]` returns an empty array.
            unsafe { msg_send![class!(NSArray), array] }
        }

        #[unsafe(method_id(closestPositionToPoint:))]
        fn closest_position(&self, _point: CGPoint) -> Option<Retained<Position>> {
            Some(Position::new(self.mtm(), self.caret_offset()))
        }

        #[unsafe(method_id(closestPositionToPoint:withinRange:))]
        fn closest_position_within(&self, _point: CGPoint, range: &AnyObject) -> Option<Retained<Position>> {
            span(range).map(|range| Position::new(self.mtm(), self.caret_offset().clamp(range.start, range.end)))
        }

        #[unsafe(method_id(characterRangeAtPoint:))]
        fn character_range_at(&self, _point: CGPoint) -> Option<Retained<Span>> {
            None
        }
    }
);

/// A rect of the view's points as UIKit's.
fn cg_rect([x, y, w, h]: [f32; 4]) -> CGRect {
    CGRect::new(CGPoint::new(x as CGFloat, y as CGFloat), CGSize::new(w as CGFloat, h as CGFloat))
}

/// The offset of a position this view made; none for any other `UITextPosition`.
fn at(position: &AnyObject) -> Option<usize> {
    position.downcast_ref::<Position>().map(Position::at)
}

/// The range of a range this view made; none for any other `UITextRange`.
fn span(range: &AnyObject) -> Option<std::ops::Range<usize>> {
    range.downcast_ref::<Span>().map(Span::range)
}

/// Whether a `UITextLayoutDirection` moves toward the start of the text.
fn backward(direction: isize) -> bool {
    direction == DIRECTION_LEFT || direction == DIRECTION_UP
}

impl RuneTextInput {
    /// A hidden, empty view for the `RuneView` `host` points at, which adds it to itself.
    pub(in crate::platform::ios) fn new(mtm: MainThreadMarker, host: Arc<WakeSlot>) -> Retained<Self> {
        let zero = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(0.0, 0.0));
        let this = Self::alloc(mtm).set_ivars(Ivars {
            host,
            doc: RefCell::new(Document::default()),
            caret: Cell::new(zero),
            traits: Cell::new(Traits::default()),
            reload: Cell::new(Reload::default()),
            field: RefCell::new(None),
            delegate: RefCell::new(None),
            tokenizer: RefCell::new(None),
        });
        // SAFETY: `initWithFrame:` is `UIView`'s designated initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: zero] };
        // SAFETY: `UIView` properties of these types.
        unsafe { let _: () = msg_send![&*this, setUserInteractionEnabled: false]; }
        this
    }

    /// The position `offset` UTF-16 units from `at`, or none past either end of the document.
    fn moved(&self, at: usize, offset: isize) -> Option<Retained<Position>> {
        let to = at.checked_add_signed(offset)?;
        (to <= self.ivars().doc.borrow().len()).then(|| Position::new(self.mtm(), to))
    }

    /// The caret's offset, for every point: Rune keeps the field's lines to itself.
    fn caret_offset(&self) -> usize {
        self.ivars().doc.borrow().selection().end
    }

    /// The keyboard's side of the conversation, while it lives.
    fn delegate(&self) -> Option<Retained<AnyObject>> {
        self.ivars().delegate.borrow().as_ref().and_then(Weak::load)
    }

    /// An edit the keyboard made: the copy takes it now, and the runtime hears of it.
    fn edit(&self, event: Event) {
        let effects = self.ivars().doc.borrow_mut().step(event);
        let field = self.ivars().field.borrow().clone();
        // SAFETY: the slot holds the live `RuneView` this view sits in, or null once it is gone;
        // UIKit calls the text input on the main thread.
        unsafe { view::text_edits(self.ivars().host.live_ptr(), field, effects) };
    }

    /// After a frame: takes or gives up the keyboard, and tells it when the runtime's text is
    /// not what it believed or the field asks for other keys.
    pub(in crate::platform::ios) fn sync(&self, state: TextState) {
        let TextState { wanted, snapshot, caret, traits, field } = state;
        let ivars = self.ivars();
        *ivars.field.borrow_mut() = field;
        if let Some(rect) = caret {
            ivars.caret.set(cg_rect(rect));
        }
        ivars.traits.set(traits);
        let effects = if wanted { ivars.doc.borrow_mut().step(Event::Runtime(snapshot)) } else { Effects::none() };
        let delegate = self.delegate();
        for effect in effects {
            let Some(delegate) = &delegate else { break };
            // SAFETY: `UITextInputDelegate`'s methods, each taking the text input.
            unsafe {
                match effect {
                    Effect::TextChanged => {
                        let _: () = msg_send![&**delegate, textWillChange: self];
                        let _: () = msg_send![&**delegate, textDidChange: self];
                    }
                    // UIKit answers news of a selected range by collapsing it to its end (it
                    // draws no selection here to keep), so it hears only of a caret that moved
                    // and reads a range when it next needs one.
                    Effect::SelectionChanged if ivars.doc.borrow().selection().is_empty() => {
                        let _: () = msg_send![&**delegate, selectionWillChange: self];
                        let _: () = msg_send![&**delegate, selectionDidChange: self];
                    }
                    _ => {}
                }
            }
        }
        // SAFETY: `UIResponder` methods of these signatures.
        unsafe {
            let first: bool = msg_send![self, isFirstResponder];
            // A keyboard that attaches now reads the traits as it does; one that stays may
            // need to read them again.
            let mut reload = ivars.reload.get();
            let composing = ivars.doc.borrow().marked().is_some();
            let effects = reload.step(Frame { asked: traits, attached: wanted && first, composing });
            ivars.reload.set(reload);
            if wanted && !first {
                let _: bool = msg_send![self, becomeFirstResponder];
            } else if !wanted && first {
                let _: bool = msg_send![self, resignFirstResponder];
            } else {
                for ReloadEffect::Reload in effects {
                    let _: () = msg_send![self, reloadInputViews];
                }
            }
        }
    }
}
