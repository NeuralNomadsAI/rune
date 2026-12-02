//! One input session per target of the soft keyboard, as Android opens an `InputConnection`
//! per focused editor. The keyboard edits its copy of the target's text (`doc`) and holds
//! positions and ranges into it. A session serves one target for its whole life; when another
//! target takes text, or none does, the responder that held it retires with it (`input`), so
//! nothing the keyboard still holds or sends late can reach the next target.

use std::sync::atomic::{AtomicU64, Ordering};

use super::doc::{Document, Effect, Event, Snapshot};
use crate::machine::Effects;

/// What takes the soft keyboard's text, as the runtime names it.
pub(crate) use crate::runtime::KeyboardTarget as Target;

/// Numbers every session of every view, so a position or range from any other session (an
/// earlier one, or another view's) never reads as this one's.
static NEXT: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Default)]
pub(crate) struct Session {
    id: u64,
    target: Option<Target>,
    doc: Document,
}

impl Session {
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    pub(crate) fn target(&self) -> Option<&Target> {
        self.target.as_ref()
    }

    pub(crate) fn doc(&self) -> &Document {
        &self.doc
    }

    /// An edit the keyboard made: the open session's copy takes it, and returns what to send
    /// the runtime for the session's target. With no session open it changes nothing, as an
    /// `unmarkText` UIKit sends a retired responder.
    pub(crate) fn edit(&mut self, event: Event) -> Option<(Target, Effects<Effect>)> {
        let target = self.target.clone()?;
        Some((target, self.doc.step(event)))
    }

    /// After a frame `target` takes text, holding `snapshot`; none takes it when `target` is
    /// none. The same target keeps the session, whose copy is reconciled with the snapshot;
    /// another closes it and opens a new one on the snapshot. Returns whether the session
    /// changed, and what to tell the keyboard.
    pub(crate) fn frame(&mut self, target: Option<Target>, snapshot: Snapshot) -> (bool, Effects<Effect>) {
        if target == self.target {
            let effects = if target.is_some() { self.doc.step(Event::Runtime(snapshot)) } else { Effects::none() };
            return (false, effects);
        }
        self.close();
        if target.is_some() {
            let _ = self.doc.step(Event::Runtime(snapshot));
        }
        self.target = target;
        (true, Effects::one(Effect::TextChanged))
    }

    /// Ends the session: its copy, its marked text and its number are retired.
    pub(crate) fn close(&mut self) {
        self.id = NEXT.fetch_add(1, Ordering::Relaxed);
        self.target = None;
        self.doc = Document::default();
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
