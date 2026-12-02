//! Text entry on iOS: the keyboard's copy of the focused field (`doc`), what the field asks of
//! the keyboard as UIKit counts it (`traits`), and the `UITextInput` responder that answers
//! UIKit from both (`input`).

pub(crate) mod doc;
#[cfg(target_os = "ios")]
pub(crate) mod input;
pub(crate) mod traits;
#[cfg(test)]
mod text_tests;

use crate::edit::Ime;
use crate::runtime::RuntimeCore;
use crate::{InputMode, Key, KeyEvent, Mods};

use doc::Snapshot;
use traits::Traits;

/// What the runtime says about text entry after a frame.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TextState {
    /// A field (or an `El::ime_cursor` surface) takes the soft keyboard's text.
    pub(crate) wanted: bool,
    pub(crate) snapshot: Snapshot,
    /// The caret's rect in the view's points, where the field draws one.
    pub(crate) caret: Option<[f32; 4]>,
    pub(crate) traits: Traits,
    /// The focused element: the keyboard's edits are worked out against it, and the runtime
    /// drops one that arrives once focus has moved elsewhere.
    pub(crate) field: Option<String>,
}

impl TextState {
    /// Read from the runtime after a frame, as Android's `EditorInfo` is: an editable field
    /// with its keyboard, or an `El::ime_cursor` surface with the default one. A field whose
    /// input mode is `InputMode::None` takes no soft keyboard.
    pub(crate) fn of(rt: &RuntimeCore) -> Self {
        let field = rt.focused_editable_input();
        let traits = field.map_or_else(Traits::default, |(mode, single_line, secure)| Traits { mode, single_line, secure });
        let wanted = match field {
            Some((mode, ..)) => mode != InputMode::None,
            None => rt.ime_area.is_some(),
        };
        let snapshot = match rt.ime_text() {
            _ if traits.secure => Snapshot::Hidden,
            _ if rt.focused_preedit().is_some() => Snapshot::Composing,
            Some(text) => Snapshot::Field { text: text.text, start: text.start, selection: text.selection },
            None => Snapshot::Hidden,
        };
        TextState { wanted, snapshot, caret: rt.ime_area.map(|area| rt.to_window(area)), traits, field: rt.focused_field() }
    }
}

/// Sends the runtime what an edit of the keyboard's copy of `field` asks of it. The runtime
/// applies each on its next frame, in order, and only while `field` still has focus.
pub(crate) fn apply(rt: &mut RuntimeCore, field: Option<&str>, effect: doc::Effect) {
    match effect {
        doc::Effect::Key(key) => send_key(rt, field, key),
        // A password takes no composition: what the keyboard commits is typed.
        doc::Effect::Commit(text) if rt.has_secure_focus() => {
            if rt.secure_text_allowed(&text) {
                send_key(rt, field, Key::Text(text));
            }
        }
        doc::Effect::Commit(text) => send_ime(rt, field, Ime::Commit(text)),
        doc::Effect::Preedit(text, cursor) => send_ime(rt, field, Ime::Preedit(text, cursor, Vec::new())),
        doc::Effect::Select(range) => send_ime(rt, field, Ime::Select(range)),
        doc::Effect::TextChanged | doc::Effect::SelectionChanged => {}
    }
}

fn send_key(rt: &mut RuntimeCore, field: Option<&str>, key: Key) {
    let ev = KeyEvent { key, mods: Mods::default() };
    match field {
        Some(field) => rt.field_key(field.to_owned(), ev),
        None => rt.key(ev),
    }
}

fn send_ime(rt: &mut RuntimeCore, field: Option<&str>, ev: Ime) {
    match field {
        Some(field) => rt.field_ime(field.to_owned(), ev),
        None => rt.ime(ev),
    }
}
