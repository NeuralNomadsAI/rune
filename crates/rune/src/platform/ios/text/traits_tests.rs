use super::*;

fn traits(mode: InputMode, single_line: bool, secure: bool) -> Traits {
    Traits { mode, single_line, secure }
}

#[test]
fn each_input_mode_picks_its_keyboard() {
    let kinds = [
        (InputMode::Text, 0),
        (InputMode::Url, 3),
        (InputMode::Numeric, 4),
        (InputMode::Tel, 5),
        (InputMode::Email, 7),
        (InputMode::Decimal, 8),
        (InputMode::Search, 10),
    ];
    for (mode, keyboard) in kinds {
        assert_eq!(traits(mode, true, false).keyboard_type(), keyboard, "{mode:?}");
    }
}

#[test]
fn the_return_key_says_search_done_or_return() {
    assert_eq!(traits(InputMode::Search, false, false).return_key_type(), 6);
    assert_eq!(traits(InputMode::Text, true, false).return_key_type(), 9);
    assert_eq!(traits(InputMode::Text, false, false).return_key_type(), 0);
}

#[test]
fn only_prose_is_capitalized_and_corrected() {
    let prose = traits(InputMode::Text, false, false);
    assert_eq!((prose.autocapitalization_type(), prose.correction_type()), (2, 0));
    for other in [traits(InputMode::Text, true, true), traits(InputMode::Email, true, false), traits(InputMode::Numeric, true, false)] {
        assert_eq!((other.autocapitalization_type(), other.correction_type()), (0, 1), "{other:?}");
    }
}

fn frame(asked: Traits, attached: bool, composing: bool) -> Frame {
    Frame { asked, attached, composing }
}

#[test]
fn an_attached_keyboard_reloads_when_the_field_asks_for_another() {
    let email = traits(InputMode::Email, true, false);
    let mut reload = Reload::default();
    assert!(reload.step(frame(Traits::default(), true, false)).is_empty());
    assert_eq!(reload.step(frame(email, true, false)), Effects::one(ReloadEffect::Reload));
    assert!(reload.step(frame(email, true, false)).is_empty(), "once read, asking again changes nothing");
}

#[test]
fn a_keyboard_that_attaches_reads_the_traits_itself() {
    let mut reload = Reload::default();
    assert!(reload.step(frame(traits(InputMode::Url, true, false), false, false)).is_empty());
    assert!(reload.step(frame(traits(InputMode::Url, true, false), true, false)).is_empty());
}

#[test]
fn a_reload_waits_for_the_composition_to_end() {
    let password = traits(InputMode::Text, true, true);
    let mut reload = Reload::default();
    assert!(reload.step(frame(password, true, true)).is_empty());
    assert_eq!(reload, Reload::Held { read: Traits::default() });
    assert_eq!(reload.step(frame(password, true, false)), Effects::one(ReloadEffect::Reload));
}
