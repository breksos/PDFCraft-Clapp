//! What the person at the window does, told to whoever listens (an agent host): the document in front, what they selected, and
//! the edits they made.
//!
//! Only the person's own actions are told. The window compares what it shows with what it last told or an agent last changed
//! ([`PdfCraftApp::as_agent`]), so an agent never hears of its own edits. Nothing is told until it has settled: a drag
//! across a paragraph is one selection, and a run of quick edits is one report.

use std::collections::HashMap;
use std::time::Duration;

use pdfcraft_engine::DocId;
use serde_json::{Value, json};
use web_time::Instant;

use crate::PdfCraftApp;

/// What the person has in front of them changed: the document, the page, or what is selected. One report holds all of it, as
/// a listener may keep only the last.
pub const VIEW: &str = "view";
/// The person changed a document.
pub const EDITED: &str = "edited";

/// How long something stays as it is before it is told.
const SETTLED: Duration = Duration::from_millis(600);
/// The most selected text told; the agent can read the rest from the page.
const MAX_TEXT: usize = 2000;
/// The most edits named in one report.
const MAX_CHANGES: usize = 20;

/// Takes one report: its name ([`VIEW`] or [`EDITED`]) and its details.
pub type Listener = Box<dyn FnMut(&'static str, Value)>;

/// A value the window shows, and what of it has been told.
#[derive(Default)]
struct Followed<T> {
    told: T,
    /// What it is now, and since when, while that hasn't been told.
    now: Option<(T, Instant)>,
}

impl<T: PartialEq + Clone> Followed<T> {
    /// Takes the value as it is. True once a change has settled, which then counts as told.
    fn settled(&mut self, value: T, now: Instant) -> bool {
        if value == self.told {
            self.now = None;
            return false;
        }
        match &self.now {
            Some((seen, since)) if *seen == value => {
                if now.saturating_duration_since(*since) < SETTLED {
                    return false;
                }
                self.told = value;
                self.now = None;
                true
            }
            _ => {
                self.now = Some((value, now));
                false
            }
        }
    }

    /// The value is an agent's doing: nothing to tell.
    fn adopt(&mut self, value: T) {
        self.told = value;
        self.now = None;
    }
}

/// The document in front and its page (0-based).
type Front = Option<(DocId, usize)>;

/// What is selected, as it is told.
#[derive(Clone, PartialEq)]
enum Picked {
    Text(craft::pages::ui::TextSelection, DocId),
    Comment(DocId, usize, usize),
}

/// Edits of one document not yet told.
struct Pending {
    changes: Vec<String>,
    more: usize,
    since: Instant,
}

/// What the window has told of the person's doings.
#[derive(Default)]
pub(crate) struct Watch {
    listener: Option<Listener>,
    view: Followed<(Front, Option<Picked>)>,
    /// Each document's edits already accounted for: its edit generation and undo depth.
    edits: HashMap<DocId, (u64, usize)>,
    pending: HashMap<DocId, Pending>,
}

impl PdfCraftApp {
    /// Tells `listener` what the person does from now on.
    pub fn listen_to_person(&mut self, listener: Listener) {
        self.person.listener = Some(listener);
        self.account_for_edits();
    }

    /// Runs `act` for an agent: what it changes is no news. What the person did before it is still told.
    pub(crate) fn as_agent<R>(&mut self, act: impl FnOnce(&mut Self) -> R) -> R {
        if self.person.listener.is_none() {
            return act(self);
        }
        self.note_person_edits();
        let before = (self.front(), self.picked());
        let result = act(self);
        let after = (self.front(), self.picked());
        if after != before {
            self.person.view.adopt(after);
        }
        self.account_for_edits();
        result
    }

    /// The documents as they are now are no news.
    fn account_for_edits(&mut self) {
        self.person.edits = self.session.docs().iter().map(|d| (d.id, (d.edit_generation(), d.undo_depth()))).collect();
    }

    fn front(&self) -> Front {
        let (i, id) = self.active_ids()?;
        self.views.get(i).map(|v| (id, v.current()))
    }

    fn picked(&self) -> Option<Picked> {
        let (i, id) = self.active_ids()?;
        let session = &self.views.get(i)?.session;
        let text = session.text.selection.map(|s| Picked::Text(s, id));
        text.or_else(|| session.comments.primary().map(|(page, index)| Picked::Comment(id, page, index)))
    }

    /// Takes down the edits made since the last look, as the person's.
    pub(crate) fn note_person_edits(&mut self) {
        if self.person.listener.is_none() {
            return;
        }
        let label = |label: Option<&pdfcraft_engine::Label>| label.map(ToString::to_string);
        let docs = self.session.docs().iter();
        let open: Vec<_> = docs.map(|d| (d.id, d.edit_generation(), d.undo_depth(), label(d.undo_label()), label(d.redo_label()))).collect();
        self.person.edits.retain(|id, _| open.iter().any(|d| d.0 == *id));
        self.person.pending.retain(|id, _| open.iter().any(|d| d.0 == *id));
        let now = Instant::now();
        for (id, generation, depth, undo, redo) in open {
            // A document seen for the first time is as it was opened.
            let Some((old_generation, old_depth)) = self.person.edits.insert(id, (generation, depth)) else { continue };
            if old_generation == generation {
                continue;
            }
            let change = if depth < old_depth { redo.map(|label| format!("Undid: {label}")) } else { undo };
            let Some(change) = change else { continue };
            let pending = self.person.pending.entry(id).or_insert_with(|| Pending { changes: Vec::new(), more: 0, since: now });
            pending.since = now;
            if pending.changes.len() < MAX_CHANGES {
                pending.changes.push(change);
            } else {
                pending.more = pending.more.saturating_add(1);
            }
        }
    }

    /// Each pass: tells what the person did, once it has settled.
    pub(crate) fn tell_person(&mut self, ctx: &egui::Context) {
        if self.person.listener.is_none() {
            return;
        }
        let now = Instant::now();
        let mut reports: Vec<(&'static str, Value)> = Vec::new();
        self.note_person_edits();
        let settled: Vec<DocId> =
            self.person.pending.iter().filter(|(_, p)| now.saturating_duration_since(p.since) >= SETTLED).map(|(id, _)| *id).collect();
        for id in settled {
            if let (Some(p), Some(doc)) = (self.person.pending.remove(&id), self.session.get(id)) {
                let mut report = json!({ "doc": id.0, "name": doc.name, "changes": p.changes, "unsaved": doc.dirty });
                if p.more > 0 {
                    report["more_changes"] = json!(p.more);
                }
                reports.push((EDITED, report));
            }
        }
        let seen = (self.front(), self.picked());
        // A drag still under way hasn't selected anything yet.
        if !ctx.input(|i| i.pointer.any_down()) && self.person.view.settled(seen, now) {
            reports.push((VIEW, self.view_report()));
        }
        if !self.person.pending.is_empty() || self.person.view.now.is_some() {
            ctx.request_repaint_after(SETTLED / 2);
        }
        if let Some(listener) = self.person.listener.as_mut() {
            for (name, report) in reports {
                listener(name, report);
            }
        }
    }

    /// The document in front, its page and what is selected.
    fn view_report(&self) -> Value {
        match self.front().and_then(|(id, page)| Some((self.session.get(id)?, page))) {
            Some((doc, page)) => json!({
                "doc": doc.id.0, "name": doc.name, "path": doc.path, "page": page + 1, "pages": doc.info.pages.len(),
                "selection": self.selection_report(),
            }),
            None => json!({ "doc": null }),
        }
    }

    /// What is selected in the document in front: text, a comment or nothing.
    pub(crate) fn selection_report(&self) -> Value {
        let nothing = json!({ "selected": null });
        let Some((i, id)) = self.active_ids() else { return nothing };
        let (Some(view), Some(doc)) = (self.views.get(i), self.session.get(id)) else { return nothing };
        // What a protected document doesn't let the person copy isn't passed on either.
        let copying = doc.check_copying().is_ok();
        if let Some(selection) = view.session.text.selection {
            let pages = selection.pages();
            let mut report = json!({ "selected": "text", "page": pages.start() + 1, "last_page": pages.end() + 1 });
            match view.selected_text().filter(|_| copying) {
                Some(text) => {
                    let short: String = text.chars().take(MAX_TEXT).collect();
                    report["truncated"] = json!(short.len() < text.len());
                    report["text"] = json!(short);
                }
                None => report["text_withheld"] = json!(!copying),
            }
            return report;
        }
        let comment =
            view.session.comments.primary().and_then(|(page, index)| doc.info.annotations.iter().find(|a| a.page == page && a.index == index));
        match comment {
            Some(a) => json!({
                "selected": "comment", "page": a.page + 1, "index": a.index + 1,
                "type": a.subtype, "author": a.author, "contents": a.contents,
            }),
            None => nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_told_once_after_it_settles_and_never_when_an_agent_made_it() {
        let start = Instant::now();
        let mut page = Followed { told: 1, now: None };
        assert!(!page.settled(2, start));
        assert!(!page.settled(3, start + SETTLED), "still moving");
        assert!(page.settled(3, start + SETTLED * 2));
        assert!(!page.settled(3, start + SETTLED * 4), "told already");
        page.adopt(7);
        assert!(!page.settled(7, start + SETTLED * 8));
    }
}
