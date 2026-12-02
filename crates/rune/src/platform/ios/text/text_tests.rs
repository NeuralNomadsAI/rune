//! What a `RuneView` reads from the runtime after a frame, and the keyboard's edits reaching a
//! field through the keyboard's copy, on a host runtime.

use super::doc::{Document, Event, Snapshot};
use super::traits::Traits;
use super::{TextState, apply};
use crate::edit::TextEdit;
use crate::{Cx, El, Env, InputMode, Runtime, TextStyle, TouchPhase, col, text_input};

#[derive(Default)]
struct Form {
    note: TextEdit,
    pin: TextEdit,
    quiet: TextEdit,
}

fn form_view(s: &Form, _: &mut Cx<Form>) -> El {
    let st = TextStyle::new(14.0, 400.0);
    col()
        .size(390.0, 844.0)
        .child(text_input(&s.note, st).key("note").size(280.0, 36.0).on_edit(|f: &mut Form| &mut f.note))
        .child(
            text_input(&s.pin, st)
                .key("pin")
                .single_line()
                .input_mode(InputMode::Numeric)
                .size(280.0, 36.0)
                .on_edit(|f: &mut Form| &mut f.pin)
                .on_submit(|_: &mut Form, tx: &mut crate::Tx| tx.focus("quiet", false)),
        )
        .child(
            text_input(&s.quiet, st)
                .key("quiet")
                .input_mode(InputMode::None)
                .size(280.0, 36.0)
                .on_edit(|f: &mut Form| &mut f.quiet),
        )
}

fn form() -> Runtime<Form> {
    let state = Form { pin: TextEdit::new("").secure(), ..Form::default() };
    let mut rt = Runtime::new(state, form_view, (390.0, 844.0), Env::new(true, 3.0));
    rt.frame(0.0);
    rt
}

fn tap(rt: &mut Runtime<Form>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.touch(1, TouchPhase::Started, x, y, 0.0);
    rt.frame(0.016);
    rt.touch(1, TouchPhase::Ended, x, y, 0.04);
    rt.frame(0.016);
}

/// The keyboard edits its copy; the runtime hears of it and draws a frame; the copy is
/// reconciled with what the runtime then holds.
fn keyboard(rt: &mut Runtime<Form>, doc: &mut Document, event: Event) {
    let field = TextState::of(rt.core()).field;
    for effect in doc.step(event) {
        apply(rt.core_mut(), field.as_deref(), effect);
    }
    rt.frame(0.016);
    let _ = doc.step(Event::Runtime(TextState::of(rt.core()).snapshot));
}

#[test]
fn nothing_focused_wants_no_keyboard() {
    let rt = form();
    let state = TextState::of(rt.core());
    assert!(!state.wanted);
    assert_eq!(state.snapshot, Snapshot::Hidden);
}

#[test]
fn a_focused_field_wants_the_keyboard_with_its_text_caret_and_traits() {
    let mut rt = form();
    tap(&mut rt, "note");
    let state = TextState::of(rt.core());
    assert!(state.wanted);
    assert_eq!(state.snapshot, Snapshot::Field { text: String::new(), start: 0, selection: 0..0 });
    assert!(state.caret.is_some(), "the field publishes its caret");
    assert_eq!(state.traits, Traits { mode: InputMode::Text, single_line: false, secure: false });
}

#[test]
fn a_password_hides_its_text_from_the_keyboard() {
    let mut rt = form();
    tap(&mut rt, "pin");
    let state = TextState::of(rt.core());
    assert!(state.wanted);
    assert_eq!(state.snapshot, Snapshot::Hidden);
    assert_eq!(state.traits, Traits { mode: InputMode::Numeric, single_line: true, secure: true });
}

#[test]
fn a_field_without_a_soft_keyboard_wants_none() {
    let mut rt = form();
    tap(&mut rt, "quiet");
    assert!(!TextState::of(rt.core()).wanted);
}

#[test]
fn typing_marking_and_deleting_reach_the_field() {
    let mut rt = form();
    tap(&mut rt, "note");
    let mut doc = Document::default();
    let _ = doc.step(Event::Runtime(TextState::of(rt.core()).snapshot));
    keyboard(&mut rt, &mut doc, Event::Insert("Rune ".into()));
    keyboard(&mut rt, &mut doc, Event::SetMarked { text: "にほ".into(), selection: 2..2 });
    assert_eq!(TextState::of(rt.core()).snapshot, Snapshot::Composing);
    assert_eq!(doc.string(), "Rune にほ");
    keyboard(&mut rt, &mut doc, Event::SetMarked { text: "日本".into(), selection: 2..2 });
    keyboard(&mut rt, &mut doc, Event::Unmark);
    keyboard(&mut rt, &mut doc, Event::DeleteBackward);
    assert_eq!(rt.state.note.text, "Rune 日");
    assert_eq!(doc.string(), "Rune 日");
    assert_eq!(doc.selection(), 6..6);
}

#[test]
fn an_autocorrection_replaces_the_word_in_the_field() {
    let mut rt = form();
    tap(&mut rt, "note");
    let mut doc = Document::default();
    let _ = doc.step(Event::Runtime(TextState::of(rt.core()).snapshot));
    keyboard(&mut rt, &mut doc, Event::Insert("teh cat".into()));
    keyboard(&mut rt, &mut doc, Event::Replace { range: 0..3, text: "the".into() });
    assert_eq!(rt.state.note.text, "the cat");
}

#[test]
fn an_edit_behind_a_tap_on_another_field_reaches_neither() {
    let mut rt = form();
    tap(&mut rt, "note");
    let mut doc = Document::default();
    let _ = doc.step(Event::Runtime(TextState::of(rt.core()).snapshot));
    keyboard(&mut rt, &mut doc, Event::Insert("teh cat".into()));
    let field = TextState::of(rt.core()).field;
    // The tap on "quiet" is queued, then the autocorrection worked out for "note" arrives.
    let (x, y) = rt.find("quiet").unwrap();
    rt.touch(1, TouchPhase::Started, x, y, 0.0);
    rt.touch(1, TouchPhase::Ended, x, y, 0.04);
    for effect in doc.step(Event::Replace { range: 0..3, text: "the".into() }) {
        apply(rt.core_mut(), field.as_deref(), effect);
    }
    rt.frame(0.016);
    rt.frame(0.016);
    assert_eq!(rt.state.note.text, "teh cat");
    assert_eq!(rt.state.quiet.text, "");
}

#[test]
fn an_edit_behind_a_submit_that_moves_focus_stays_with_its_field() {
    let mut rt = form();
    tap(&mut rt, "pin");
    let mut doc = Document::default();
    let _ = doc.step(Event::Runtime(TextState::of(rt.core()).snapshot));
    // Return submits "pin", whose handler focuses "quiet"; the keyboard types on before the frame.
    let field = TextState::of(rt.core()).field;
    for event in [Event::Insert("\n".into()), Event::Insert("7".into())] {
        for effect in doc.step(event) {
            apply(rt.core_mut(), field.as_deref(), effect);
        }
    }
    rt.frame(0.016);
    rt.frame(0.016);
    assert!(TextState::of(rt.core()).field.is_some_and(|f| f.ends_with("quiet")), "the submit moved focus");
    assert_eq!(rt.state.quiet.text, "");
}

#[test]
fn a_password_takes_what_the_keyboard_types() {
    let mut rt = form();
    tap(&mut rt, "pin");
    let mut doc = Document::default();
    let _ = doc.step(Event::Runtime(TextState::of(rt.core()).snapshot));
    keyboard(&mut rt, &mut doc, Event::Insert("1234".into()));
    keyboard(&mut rt, &mut doc, Event::DeleteBackward);
    assert_eq!(rt.state.pin.text, "123");
    assert_eq!(doc.string(), "", "the keyboard's copy of a password stays empty");
}
