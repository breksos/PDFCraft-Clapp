//! Running a tool on a session someone else owns: the open window's, whose tabs are then what the tool reads and edits,
//! with one undo history for both.

use super::{Automation, Content, Session, Value, error::Result};

/// The host's session while a tool works on it. Dropping gives it back, also when the tool panics: the window's last-resort
/// guard keeps running after a panic, and must still hold its documents.
struct Lent<'a> {
    tools: &'a mut Automation,
    host: &'a mut Session,
}

impl<'a> Lent<'a> {
    fn new(tools: &'a mut Automation, host: &'a mut Session) -> Self {
        std::mem::swap(&mut tools.session, host);
        Self { tools, host }
    }
}

impl Drop for Lent<'_> {
    fn drop(&mut self) {
        std::mem::swap(&mut self.tools.session, self.host);
    }
}

impl Automation {
    /// [`call`](Self::call) on `host`'s documents instead of this tool set's own. What the tools remember between calls is kept
    /// by document id, so one `Automation` must serve only one host session.
    pub fn call_on(&mut self, host: &mut Session, name: &str, args: &Value) -> Result<Vec<Content>> {
        let lent = Lent::new(self, host);
        lent.tools.forget_closed();
        lent.tools.call(name, args)
    }

    /// Drop what is remembered of documents the host has closed since the last call.
    fn forget_closed(&mut self) {
        let session = &self.session;
        self.renderers.retain(|id, _| session.get(*id).is_some());
        self.texts.retain_docs(|id| session.get(id).is_some());
        self.listed.retain(|(id, _), _| session.get(*id).is_some());
        self.evicted.retain(|id| session.get(*id).is_some());
        self.ocr_reviews.retain(|id, _| session.get(*id).is_some());
    }
}
