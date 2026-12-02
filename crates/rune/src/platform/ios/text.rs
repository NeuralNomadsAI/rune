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
use crate::{InputMode, KeyEvent, Mods};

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
        TextState { wanted, snapshot, caret: rt.ime_area.map(|area| rt.to_window(area)), traits }
    }
}

/// Sends the runtime what an edit of the keyboard's copy asks of it. The runtime applies each
/// on its next frame, in order.
pub(crate) fn apply(rt: &mut RuntimeCore, effect: doc::Effect) {
    match effect {
        doc::Effect::Key(key) => rt.key(KeyEvent { key, mods: Mods::default() }),
        // A password takes no composition: what the keyboard commits is typed.
        doc::Effect::Commit(text) if rt.has_secure_focus() => {
            rt.commit_secure_text(text);
        }
        doc::Effect::Commit(text) => rt.ime(Ime::Commit(text)),
        doc::Effect::Preedit(text, cursor) => rt.ime(Ime::Preedit(text, cursor, Vec::new())),
        doc::Effect::Select(range) => rt.ime(Ime::Select(range)),
        doc::Effect::TextChanged | doc::Effect::SelectionChanged => {}
    }
}
