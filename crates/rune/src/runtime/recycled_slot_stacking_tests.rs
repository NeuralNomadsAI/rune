//! Layers opened after a list shrinks reuse its low slots; stacking must follow the document.
use crate::{El, Env, Key, Runtime, col, el, text};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Modal,
    RaisedModal,
    Popover,
}

struct App {
    kind: Kind,
    rows: bool,
    back: bool,
    front: bool,
    closed: Vec<&'static str>,
}

fn layer(key: &'static str, kind: Kind) -> El {
    let d = el()
        .key(key)
        .absolute(20.0, 20.0)
        .w(200.0)
        .h(100.0)
        .child(text(key));
    match kind {
        Kind::Popover => d.on_escape(move |s: &mut App, _| s.closed.push(key)),
        Kind::Modal => d.modal(true, move |s: &mut App| s.closed.push(key)),
        Kind::RaisedModal => d.modal(true, move |s: &mut App| s.closed.push(key)).raise(),
    }
}

fn view(s: &App) -> El {
    let mut root = col().w_full().h_full();
    if s.rows {
        for i in 0..20 {
            root = root.child(el().key(format!("row-{i}")).child(text(format!("row {i}"))));
        }
    }
    if s.back {
        root = root.child(layer("back", s.kind));
    }
    if s.front {
        root = root.child(layer("front", s.kind));
    }
    root
}

fn escape_closes(kind: Kind) -> Vec<&'static str> {
    let app = App {
        kind,
        rows: true,
        back: false,
        front: false,
        closed: Vec::new(),
    };
    let mut rt = Runtime::new(app, |s, _| view(s), (400.0, 300.0), Env::new(false, 1.0));
    let settle = |rt: &mut Runtime<App>| (0..4).for_each(|_| drop(rt.frame(1.0 / 60.0)));
    settle(&mut rt);
    rt.update(|s, _| s.back = true);
    settle(&mut rt);
    rt.update(|s, _| s.rows = false);
    settle(&mut rt);
    rt.update(|s, _| s.front = true);
    settle(&mut rt);
    rt.key(Key::Escape.into());
    rt.key_up(Key::Escape.into());
    settle(&mut rt);
    std::mem::take(&mut rt.state.closed)
}

#[test]
fn escape_reaches_the_front_layer_when_slots_are_recycled() {
    for (name, kind) in [
        ("modal", Kind::Modal),
        ("raised modal", Kind::RaisedModal),
        ("popover", Kind::Popover),
    ] {
        assert_eq!(escape_closes(kind), ["front"], "{name}");
    }
}
