//! What a `RuneView` reads from the runtime after a frame, and the keyboard's edits reaching a
//! field through an input session, on a host runtime.

use super::doc::{Effect, Event, Snapshot};
use super::session::{Session, Target};
use super::traits::Traits;
use super::{TextState, apply};
use crate::edit::TextEdit;
use crate::{Cx, El, Env, InputMode, Runtime, TextStyle, TouchPhase, Tx, col, el, text, text_input};

#[derive(Default)]
struct Form {
    note: TextEdit,
    pin: TextEdit,
    quiet: TextEdit,
    /// "note" takes no soft keyboard.
    locked: bool,
    /// The app draws its own editor's caret (`El::ime_cursor`).
    caret: bool,
    /// The caret is in the app's second editor.
    second: bool,
    /// The caret sits in an overlay anchored to an element that is not there.
    stray: bool,
    /// The caret sits in inline content a one-line text cuts off.
    clipped: bool,
    /// What `App::on_ime` heard.
    heard: Vec<String>,
}

fn form_view(s: &Form, _: &mut Cx<Form>) -> El {
    let st = TextStyle::new(14.0, 400.0);
    let note_mode = if s.locked { InputMode::None } else { InputMode::Text };
    col()
        .size(390.0, 844.0)
        .child(text_input(&s.note, st).key("note").input_mode(note_mode).size(280.0, 36.0).on_edit(|f: &mut Form| &mut f.note))
        .child(
            text_input(&s.pin, st)
                .key("pin")
                .single_line()
                .input_mode(InputMode::Numeric)
                .size(280.0, 36.0)
                .on_edit(|f: &mut Form| &mut f.pin)
                .on_submit(|_: &mut Form, tx: &mut Tx| tx.focus("quiet", false)),
        )
        .child(
            text_input(&s.quiet, st)
                .key("quiet")
                .input_mode(InputMode::None)
                .size(280.0, 36.0)
                .on_edit(|f: &mut Form| &mut f.quiet),
        )
        .children(s.caret.then(|| el().key(if s.second { "caret-2" } else { "caret" }).size(2.0, 18.0).ime_cursor()))
        .children(s.stray.then(|| el().key("stray").above("missing", 4.0).child(el().key("stray-caret").size(2.0, 18.0).ime_cursor())))
        .children(s.clipped.then(|| {
            text("A long introductory sentence before the trailing button ").key("clipped").w(160.0).font(st).wrap().max_lines(1).inline(
                56,
                crate::InlineBox::new(4.0, 18.0),
                el().key("clipped-caret").size(2.0, 18.0).ime_cursor(),
            )
        }))
}

fn form() -> Runtime<Form> {
    let state = Form { pin: TextEdit::new("").secure(), ..Form::default() };
    let mut rt = Runtime::new(state, form_view, (390.0, 844.0), Env::new(true, 3.0));
    rt.hooks.on_ime = Some(|s, ev, _| {
        s.heard.push(format!("{ev:?}"));
        true
    });
    rt.frame(0.0);
    rt
}

/// As `RuneView` after a frame: a session that closes ends what the runtime composed for it.
fn sync_view(rt: &mut Runtime<Form>, session: &mut Session) {
    let before = session.target().cloned();
    sync(rt, session);
    if let Some(before) = before.filter(|before| session.target() != Some(before)) {
        super::retired(rt.core_mut(), before);
        rt.frame(0.016);
    }
}

fn tap(rt: &mut Runtime<Form>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.touch(1, TouchPhase::Started, x, y, 0.0);
    rt.frame(0.016);
    rt.touch(1, TouchPhase::Ended, x, y, 0.04);
    rt.frame(0.016);
}

/// After a frame, as `RuneTextInput::sync`: the session follows what takes text.
fn sync(rt: &Runtime<Form>, session: &mut Session) {
    let state = TextState::of(rt.core());
    let _ = session.frame(state.target, state.snapshot);
}

/// The keyboard edits the open session's copy, and the runtime hears of it for the session's
/// target, without a frame in between.
fn send(rt: &mut Runtime<Form>, session: &mut Session, event: Event) {
    if let Some((target, effects)) = session.edit(event) {
        for effect in effects {
            apply(rt.core_mut(), &target, effect);
        }
    }
}

/// An edit, then the frame that applies it and the sync after it.
fn keyboard(rt: &mut Runtime<Form>, session: &mut Session, event: Event) {
    send(rt, session, event);
    rt.frame(0.016);
    sync(rt, session);
}

fn focused(rt: &mut Runtime<Form>, key: &str) -> Session {
    tap(rt, key);
    let mut session = Session::default();
    sync(rt, &mut session);
    session
}

#[test]
fn nothing_focused_wants_no_keyboard() {
    let rt = form();
    let state = TextState::of(rt.core());
    assert_eq!(state.target, None);
    assert_eq!(state.snapshot, Snapshot::Hidden);
}

#[test]
fn a_focused_field_is_the_target_with_its_text_caret_and_traits() {
    let mut rt = form();
    tap(&mut rt, "note");
    let state = TextState::of(rt.core());
    assert!(matches!(&state.target, Some(Target::Field { path, .. }) if path.ends_with("note")));
    assert_eq!(state.snapshot, Snapshot::Field { text: String::new(), start: 0, selection: 0..0 });
    assert!(state.caret.is_some(), "the field publishes its caret");
    assert_eq!(state.traits, Traits { mode: InputMode::Text, single_line: false, secure: false });
}

#[test]
fn a_password_hides_its_text_from_the_keyboard() {
    let mut rt = form();
    tap(&mut rt, "pin");
    let state = TextState::of(rt.core());
    assert!(state.target.is_some());
    assert_eq!(state.snapshot, Snapshot::Hidden);
    assert_eq!(state.traits, Traits { mode: InputMode::Numeric, single_line: true, secure: true });
}

#[test]
fn a_field_without_a_soft_keyboard_is_no_target() {
    let mut rt = form();
    tap(&mut rt, "quiet");
    assert_eq!(TextState::of(rt.core()).target, None);
}

#[test]
fn typing_marking_and_deleting_reach_the_field() {
    let mut rt = form();
    let mut session = focused(&mut rt, "note");
    keyboard(&mut rt, &mut session, Event::Insert("Rune ".into()));
    keyboard(&mut rt, &mut session, Event::SetMarked { text: "にほ".into(), selection: 2..2 });
    assert_eq!(TextState::of(rt.core()).snapshot, Snapshot::Composing);
    assert_eq!(session.doc().string(), "Rune にほ");
    keyboard(&mut rt, &mut session, Event::SetMarked { text: "日本".into(), selection: 2..2 });
    keyboard(&mut rt, &mut session, Event::Unmark);
    keyboard(&mut rt, &mut session, Event::DeleteBackward);
    assert_eq!(rt.state.note.text, "Rune 日");
    assert_eq!(session.doc().string(), "Rune 日");
    assert_eq!(session.doc().selection(), 6..6);
}

#[test]
fn an_autocorrection_replaces_the_word_in_the_field() {
    let mut rt = form();
    let mut session = focused(&mut rt, "note");
    keyboard(&mut rt, &mut session, Event::Insert("teh cat".into()));
    keyboard(&mut rt, &mut session, Event::Replace { range: 0..3, text: "the".into() });
    assert_eq!(rt.state.note.text, "the cat");
}

#[test]
fn a_password_takes_what_the_keyboard_types() {
    let mut rt = form();
    let mut session = focused(&mut rt, "pin");
    keyboard(&mut rt, &mut session, Event::Insert("1234".into()));
    keyboard(&mut rt, &mut session, Event::DeleteBackward);
    assert_eq!(rt.state.pin.text, "123");
    assert_eq!(session.doc().string(), "", "the keyboard's copy of a password stays empty");
}

#[test]
fn an_edit_behind_a_tap_on_another_field_reaches_neither() {
    let mut rt = form();
    let mut session = focused(&mut rt, "note");
    keyboard(&mut rt, &mut session, Event::Insert("teh cat".into()));
    // The tap on "quiet" is queued, then the autocorrection worked out for "note" arrives.
    let (x, y) = rt.find("quiet").unwrap();
    rt.touch(1, TouchPhase::Started, x, y, 0.0);
    rt.touch(1, TouchPhase::Ended, x, y, 0.04);
    send(&mut rt, &mut session, Event::Replace { range: 0..3, text: "the".into() });
    rt.frame(0.016);
    rt.frame(0.016);
    assert_eq!(rt.state.note.text, "teh cat");
    assert_eq!(rt.state.quiet.text, "");
}

#[test]
fn an_edit_behind_a_submit_that_moves_focus_stays_with_its_field() {
    let mut rt = form();
    let mut session = focused(&mut rt, "pin");
    // Return submits "pin", whose handler focuses "quiet"; the keyboard types on before the frame.
    send(&mut rt, &mut session, Event::Insert("\n".into()));
    send(&mut rt, &mut session, Event::Insert("7".into()));
    rt.frame(0.016);
    rt.frame(0.016);
    assert!(matches!(TextState::of(rt.core()).target, None), "the submit moved focus to a field without a keyboard");
    assert_eq!((rt.state.pin.text.as_str(), rt.state.quiet.text.as_str()), ("", ""));
}

#[test]
fn an_edit_for_a_field_that_stopped_taking_a_keyboard_is_dropped() {
    let mut rt = form();
    let mut session = focused(&mut rt, "note");
    // A frame turns "note" keyboard-less at the same path before the session hears of it.
    rt.state.locked = true;
    rt.invalidate();
    rt.frame(0.016);
    send(&mut rt, &mut session, Event::Insert("x".into()));
    rt.frame(0.016);
    assert_eq!(rt.state.note.text, "");
}

#[test]
fn a_field_taking_text_from_the_app_ends_the_apps_composition() {
    let mut rt = form();
    let mut session = app_session(&mut rt);
    keyboard(&mut rt, &mut session, Event::SetMarked { text: "か".into(), selection: 1..1 });
    tap(&mut rt, "note");
    sync_view(&mut rt, &mut session);
    assert!(matches!(session.target(), Some(Target::Field { .. })));
    keyboard(&mut rt, &mut session, Event::SetMarked { text: "に".into(), selection: 1..1 });
    keyboard(&mut rt, &mut session, Event::Unmark);
    assert_eq!(rt.state.note.text, "に");
    assert_eq!(rt.state.heard.last().map(String::as_str), Some("Commit(\"か\")"), "{:?}", rt.state.heard);
}

#[test]
fn an_edit_for_the_app_surface_does_not_reach_a_focused_field() {
    let mut rt = form();
    let _ = focused(&mut rt, "note");
    apply(rt.core_mut(), &Target::App { caret: "caret".into() }, Effect::Commit("x".into()));
    apply(rt.core_mut(), &Target::App { caret: "caret".into() }, Effect::Key(crate::Key::Text("y".into())));
    rt.frame(0.016);
    assert_eq!(rt.state.note.text, "");
}

/// The app's editor draws its caret, with no field focused: the keyboard's session is the app's.
fn app_session(rt: &mut Runtime<Form>) -> Session {
    rt.state.caret = true;
    rt.invalidate();
    rt.frame(0.016);
    let mut session = Session::default();
    sync(rt, &mut session);
    assert!(matches!(session.target(), Some(Target::App { .. })));
    session
}

#[test]
fn a_field_edit_goes_to_the_field_while_the_app_still_composes() {
    let mut rt = form();
    let mut app = app_session(&mut rt);
    keyboard(&mut rt, &mut app, Event::SetMarked { text: "か".into(), selection: 1..1 });
    tap(&mut rt, "note");
    let mut session = Session::default();
    sync(&rt, &mut session);
    keyboard(&mut rt, &mut session, Event::SetMarked { text: "x".into(), selection: 1..1 });
    keyboard(&mut rt, &mut session, Event::Unmark);
    assert_eq!(rt.state.note.text, "x");
    assert!(!rt.state.heard.iter().any(|ev| ev.contains('x')), "{:?}", rt.state.heard);
}

#[test]
fn closing_the_apps_session_leaves_the_next_fields_composition_open() {
    let mut rt = form();
    let app = app_session(&mut rt);
    let mut session = focused(&mut rt, "note");
    keyboard(&mut rt, &mut session, Event::SetMarked { text: "に".into(), selection: 1..1 });
    super::retired(rt.core_mut(), app.target().cloned().unwrap());
    rt.frame(0.016);
    assert_eq!(TextState::of(rt.core()).snapshot, Snapshot::Composing);
    assert_eq!(rt.state.note.text, "");
}

#[test]
fn the_apps_composition_stays_out_of_its_next_editor() {
    let mut rt = form();
    let mut session = app_session(&mut rt);
    keyboard(&mut rt, &mut session, Event::SetMarked { text: "か".into(), selection: 1..1 });
    rt.state.second = true;
    rt.invalidate();
    rt.frame(0.016);
    sync_view(&mut rt, &mut session);
    assert!(matches!(session.target(), Some(Target::App { caret }) if caret.ends_with("caret-2")));
    assert!(!rt.state.heard.iter().any(|ev| ev.starts_with("Commit")), "{:?}", rt.state.heard);
    assert!(rt.state.heard.last().is_some_and(|ev| ev.starts_with("Preedit(\"\"")), "{:?}", rt.state.heard);
}

#[test]
fn a_caret_painting_leaves_out_takes_no_keyboard() {
    let mut rt = form();
    rt.update(|s, _| s.stray = true);
    rt.frame(0.016);
    assert_eq!(rt.ime_area, None, "painting leaves the overlay out");
    assert_eq!(TextState::of(rt.core()).target, None);
    rt.update(|s, _| (s.stray, s.clipped) = (false, true));
    rt.frame(0.016);
    assert_eq!(rt.ime_area, None, "truncation elides the caret");
    assert_eq!(TextState::of(rt.core()).target, None);
}

#[test]
fn an_app_session_closed_before_the_app_changes_editor_drops_its_composition() {
    let mut rt = form();
    let mut app = app_session(&mut rt);
    keyboard(&mut rt, &mut app, Event::SetMarked { text: "か".into(), selection: 1..1 });
    tap(&mut rt, "note");
    // The view closes the app's session; the app moves its editor before the next frame.
    super::retired(rt.core_mut(), app.target().cloned().unwrap());
    rt.update(|s, _| s.second = true);
    rt.frame(0.016);
    assert!(!rt.state.heard.iter().any(|ev| ev.starts_with("Commit")), "{:?}", rt.state.heard);
    assert!(rt.state.heard.last().is_some_and(|ev| ev.starts_with("Preedit(\"\"")), "{:?}", rt.state.heard);
}

#[test]
fn an_edit_behind_a_press_in_its_composing_field_is_dropped() {
    let mut rt = form();
    let mut session = focused(&mut rt, "note");
    keyboard(&mut rt, &mut session, Event::SetMarked { text: "か".into(), selection: 1..1 });
    // A press in "note" makes the composition text, then UIKit commits its copy of it.
    let (x, y) = rt.find("note").unwrap();
    rt.touch(1, TouchPhase::Started, x, y, 0.0);
    rt.touch(1, TouchPhase::Ended, x, y, 0.04);
    send(&mut rt, &mut session, Event::Unmark);
    rt.frame(0.016);
    rt.frame(0.016);
    assert_eq!(rt.state.note.text, "か");
}

#[test]
fn an_edit_from_a_fields_last_focus_misses_its_next_focus() {
    let mut rt = form();
    let mut session = focused(&mut rt, "note");
    keyboard(&mut rt, &mut session, Event::SetMarked { text: "か".into(), selection: 1..1 });
    // Taps on "quiet" and back on "note" are queued, then UIKit commits the old composition.
    for key in ["quiet", "note"] {
        let (x, y) = rt.find(key).unwrap();
        rt.touch(1, TouchPhase::Started, x, y, 0.0);
        rt.touch(1, TouchPhase::Ended, x, y, 0.04);
    }
    send(&mut rt, &mut session, Event::Unmark);
    rt.frame(0.016);
    rt.frame(0.016);
    assert_eq!(rt.state.note.text, "か", "leaving \"note\" kept its composition once");
}
