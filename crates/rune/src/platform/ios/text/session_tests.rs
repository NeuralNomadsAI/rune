use super::*;

fn field(text: &str) -> Snapshot {
    Snapshot::Field { text: text.into(), start: 0, selection: text.len()..text.len() }
}

fn a() -> Option<Target> {
    Some(Target::Field { path: "#0/a".into(), focus: 1, composition: 0 })
}

fn b() -> Option<Target> {
    Some(Target::Field { path: "#0/b".into(), focus: 2, composition: 0 })
}

#[test]
fn with_no_session_open_an_edit_changes_nothing() {
    let mut session = Session::default();
    assert!(session.edit(Event::Insert("x".into())).is_none());
    assert!(session.edit(Event::Unmark).is_none());
}

#[test]
fn a_target_opens_a_session_on_its_text() {
    let mut session = Session::default();
    let (changed, effects) = session.frame(a(), field("note"));
    assert!(changed);
    assert_eq!(effects.into_iter().collect::<Vec<_>>(), [Effect::TextChanged]);
    assert_eq!(session.doc().string(), "note");
    let (target, effects) = session.edit(Event::Insert("s".into())).unwrap();
    assert_eq!(Some(target), a());
    assert_eq!(effects.into_iter().collect::<Vec<_>>(), [Effect::Key(crate::Key::Text("s".into()))]);
}

#[test]
fn the_same_target_keeps_its_session_and_reconciles() {
    let mut session = Session::default();
    let _ = session.frame(a(), field("note"));
    let id = session.id();
    let (changed, effects) = session.frame(a(), field("notes"));
    assert!(!changed);
    assert_eq!(session.id(), id);
    assert_eq!(effects.into_iter().collect::<Vec<_>>(), [Effect::TextChanged]);
    assert_eq!(session.doc().string(), "notes");
}

#[test]
fn another_target_retires_the_session_and_its_marked_text() {
    let mut session = Session::default();
    let _ = session.frame(a(), field("a"));
    let _ = session.edit(Event::SetMarked { text: "か".into(), selection: 1..1 });
    let old = session.id();
    let (changed, _) = session.frame(b(), field("b"));
    assert!(changed);
    assert_ne!(session.id(), old, "positions from the old session no longer read");
    assert_eq!(session.doc().marked(), None);
    assert_eq!(session.doc().string(), "b");
    // The keyboard commits its old marked text late: the new session has none to commit.
    let (target, effects) = session.edit(Event::Unmark).unwrap();
    assert_eq!(Some(target), b());
    assert!(effects.into_iter().next().is_none());
}

#[test]
fn giving_up_the_keyboard_closes_the_session_before_uikit_answers() {
    let mut session = Session::default();
    let _ = session.frame(a(), field("a"));
    let _ = session.edit(Event::SetMarked { text: "か".into(), selection: 1..1 });
    let (changed, _) = session.frame(None, Snapshot::Hidden);
    assert!(changed);
    assert!(session.edit(Event::Unmark).is_none(), "resigning commits nothing anywhere");
}

#[test]
fn no_two_sessions_share_a_number() {
    let (mut one, mut other) = (Session::default(), Session::default());
    let _ = one.frame(a(), field("a"));
    let _ = other.frame(a(), field("a"));
    assert_ne!(one.id(), other.id(), "a range from one view's session never reads in another's");
}

#[test]
fn an_app_surface_is_a_target_of_its_own() {
    let mut session = Session::default();
    let _ = session.frame(Some(Target::App { caret: "#0/caret".into() }), Snapshot::Hidden);
    let old = session.id();
    let (changed, _) = session.frame(a(), field("a"));
    assert!(changed);
    assert_ne!(session.id(), old);
}
