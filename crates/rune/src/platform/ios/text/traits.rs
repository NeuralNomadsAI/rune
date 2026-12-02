//! What the focused field asks of the iOS keyboard, as UIKit's `UITextInputTraits` counts it:
//! the raw value of each enum, here so a host build can check every one.
//!
//! The keyboard reads the traits when it attaches, so a change under an attached keyboard
//! reloads it ([`Reload`]). Reloading ends a composition, so the reload waits for one to end.

use crate::InputMode;
use crate::machine::Effects;

/// The focused field's keyboard, as the runtime publishes it for mobile hosts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Traits {
    pub(crate) mode: InputMode,
    pub(crate) single_line: bool,
    /// A password: the keyboard learns nothing and shows no suggestions.
    pub(crate) secure: bool,
}

impl Traits {
    /// `UIKeyboardType`.
    pub(crate) fn keyboard_type(self) -> isize {
        match self.mode {
            InputMode::Text | InputMode::None => 0, // UIKeyboardTypeDefault
            InputMode::Url => 3,                    // UIKeyboardTypeURL
            InputMode::Numeric => 4,                // UIKeyboardTypeNumberPad
            InputMode::Tel => 5,                    // UIKeyboardTypePhonePad
            InputMode::Email => 7,                  // UIKeyboardTypeEmailAddress
            InputMode::Decimal => 8,                // UIKeyboardTypeDecimalPad
            InputMode::Search => 10,                // UIKeyboardTypeWebSearch
        }
    }

    /// `UIReturnKeyType`: Search for a search field, Done for one line, Return for many.
    pub(crate) fn return_key_type(self) -> isize {
        match self.mode {
            InputMode::Search => 6,         // UIReturnKeySearch
            _ if self.single_line => 9,     // UIReturnKeyDone
            _ => 0,                         // UIReturnKeyDefault
        }
    }

    /// Whether the field takes words: no capitals, corrections or spell checking for a
    /// password, an address or a number, as `InputMode` documents.
    fn prose(self) -> bool {
        !self.secure && matches!(self.mode, InputMode::Text | InputMode::Search | InputMode::None)
    }

    /// `UITextAutocorrectionType` and `UITextSpellCheckingType`, which count alike: the
    /// system's default (0) or no (1).
    pub(crate) fn correction_type(self) -> isize {
        if self.prose() { 0 } else { 1 }
    }

    /// `UITextAutocapitalizationType`: sentences (2) or none (0).
    pub(crate) fn autocapitalization_type(self) -> isize {
        if self.prose() { 2 } else { 0 }
    }
}

/// Whether the attached keyboard has read what the focused field asks of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Reload {
    /// No keyboard is attached, or it read these when it attached or was last reloaded.
    Read(Traits),
    /// It read `read` and the field has asked for something else since, while the keyboard
    /// was composing: it reloads when the composition ends.
    Held { read: Traits },
}

impl Default for Reload {
    fn default() -> Self { Reload::Read(Traits::default()) }
}

/// A frame's news for the keyboard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Frame {
    /// What the focused field asks now.
    pub(crate) asked: Traits,
    /// The responder was first responder before this frame and stays so. A keyboard that
    /// attaches this frame reads `asked` as it does.
    pub(crate) attached: bool,
    /// The keyboard has marked text open.
    pub(crate) composing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReloadEffect {
    /// `reloadInputViews`: the keyboard reads the traits again.
    Reload,
}

impl Reload {
    pub(crate) fn step(&mut self, frame: Frame) -> Effects<ReloadEffect> {
        let read = match *self {
            Reload::Read(read) | Reload::Held { read } => read,
        };
        if !frame.attached || read == frame.asked {
            // Asking again for what the keyboard shows leaves nothing to reload.
            *self = Reload::Read(frame.asked);
            Effects::none()
        } else if frame.composing {
            *self = Reload::Held { read };
            Effects::none()
        } else {
            *self = Reload::Read(frame.asked);
            Effects::one(ReloadEffect::Reload)
        }
    }
}

#[cfg(test)]
#[path = "traits_tests.rs"]
mod tests;
