//! Text entry on iOS: the keyboard's copy of the focused field (`doc`), one input session per
//! target that holds it (`session`), what the field asks of the keyboard as UIKit counts it
//! (`traits`), and the `UITextInput` responder that answers UIKit from them (`input`).

pub(crate) mod doc;
#[cfg(target_os = "ios")]
pub(crate) mod input;
pub(crate) mod session;
pub(crate) mod traits;
#[cfg(test)]
mod text_tests;

use crate::edit::Ime;
use crate::runtime::RuntimeCore;
use crate::{Key, KeyEvent, Mods};

use doc::Snapshot;
use session::Target;
use traits::Traits;

/// What the runtime says about text entry after a frame.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TextState {
    /// What takes the soft keyboard's text, if anything does.
    pub(crate) target: Option<Target>,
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
        let target = rt.keyboard_target();
        let snapshot = match rt.ime_text() {
            _ if traits.secure => Snapshot::Hidden,
            _ if rt.focused_preedit().is_some() => Snapshot::Composing,
            Some(text) => Snapshot::Field { text: text.text, start: text.start, selection: text.selection },
            None => Snapshot::Hidden,
        };
        TextState { target, snapshot, caret: rt.ime_area.map(|area| rt.to_window(area)), traits }
    }
}

/// A session that served a target closed: the composition the runtime still holds for it ends
/// there, since the keyboard that held it no longer can.
pub(crate) fn retired(rt: &mut RuntimeCore, target: Target) {
    rt.keyboard_closed(target);
}

/// Sends the runtime what an edit of the keyboard's copy of `target` asks of it. The runtime
/// applies each on its next frame, in order, and drops it unless `target` still takes text
/// then (`RuntimeCore::keyboard_key`).
pub(crate) fn apply(rt: &mut RuntimeCore, target: &Target, effect: doc::Effect) {
    let target = target.clone();
    match effect {
        doc::Effect::Key(key) => rt.keyboard_key(target, KeyEvent { key, mods: Mods::default() }),
        // A password takes no composition: what the keyboard commits is typed.
        doc::Effect::Commit(text) if rt.has_secure_focus() => {
            if rt.secure_text_allowed(&text) {
                rt.keyboard_key(target, KeyEvent { key: Key::Text(text), mods: Mods::default() });
            }
        }
        doc::Effect::Commit(text) => rt.keyboard_ime(target, Ime::Commit(text)),
        doc::Effect::Preedit(text, cursor) => rt.keyboard_ime(target, Ime::Preedit(text, cursor, Vec::new())),
        doc::Effect::Select(range) => rt.keyboard_ime(target, Ime::Select(range)),
        doc::Effect::TextChanged | doc::Effect::SelectionChanged => {}
    }
}
