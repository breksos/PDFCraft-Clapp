//! The document tools on the open tabs: an agent's edit lands in the document the person is looking at, as one step of the
//! undo history they share.
//!
//! The tools are `pdfcraft-automation`'s. This crate only knows them as [`DocTools`], which the desktop app supplies. What is
//! here is the window's side of a call: whose tab it works on, the person's unfinished typing, unsaved work, and bringing the
//! tabs up to date afterwards.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

use base64::Engine as _;
use pdfcraft_engine::{DocId, Edit, Session};
use serde_json::{Map, Value, json};

use crate::PdfCraftApp;
use crate::app::same_file;

/// The control method: `doc.call {tool, args}`.
pub const METHOD: &str = "doc.call";

/// The control method that describes the tools: `doc.tools {name?}`.
pub const LIST_METHOD: &str = "doc.tools";

/// One piece of a tool's result.
pub enum Output {
    Json(Value),
    Png { data: Vec<u8>, width: u32, height: u32 },
}

/// What the window needs to know of a tool before it runs.
#[derive(Clone, Copy, Debug)]
pub struct ToolFacts {
    /// Changes no document and no file.
    pub read_only: bool,
    /// Takes the document to work on as `doc`.
    pub takes_doc: bool,
}

/// A tool set that can work on the window's session.
pub trait DocTools {
    /// `None` when no tool has this name.
    fn facts(&self, tool: &str) -> Option<ToolFacts>;
    /// Every tool, or the one called `name`: `name`, `description`, `input_schema`, `read_only` and `destructive` of each.
    fn describe(&self, name: Option<&str>) -> Vec<Value>;
    fn call(&mut self, session: &mut Session, tool: &str, args: &Value) -> Result<Vec<Output>, String>;
}

/// The tool set as the app holds it: shared, so a panic in a tool doesn't lose it.
pub type Shared = Rc<RefCell<dyn DocTools>>;

/// What an edit is judged by afterwards.
struct Before {
    generation: u64,
    undo_depth: usize,
    undoes_redaction: bool,
    redoes_redaction: bool,
    path: Option<String>,
}

impl PdfCraftApp {
    /// The document tools, or the one called `name`.
    pub(crate) fn doc_tool_list(&self, name: Option<&str>) -> Result<Value, String> {
        let tools = self.doc_tools.as_ref().ok_or("this window has no document tools")?;
        let found = tools.try_borrow().map_err(|_| "another document tool is still running")?.describe(name);
        match name {
            Some(name) if found.is_empty() => Err(format!("unknown tool {name:?}")),
            _ => Ok(json!({ "tools": found })),
        }
    }

    /// Runs `tool` on an open tab: the one `args.doc` names, else the active one.
    pub(crate) fn call_doc_tool(&mut self, ctx: &egui::Context, tool: &str, args: &Value) -> Result<Value, String> {
        // The tools read and write paths themselves, past the window's own check of the agent folders.
        if crate::agent_scope::confined() {
            return Err("the document tools work on the open window only when PdfCraft was started with --control".into());
        }
        let tools = self.doc_tools.clone().ok_or("this window has no document tools")?;
        let mut tools = tools.try_borrow_mut().map_err(|_| "another document tool is still running")?;
        let facts = tools.facts(tool).ok_or_else(|| format!("unknown tool {tool:?}"))?;
        let mut args = match args {
            Value::Null => Map::new(),
            Value::Object(args) => args.clone(),
            _ => return Err("args must be an object".into()),
        };
        let doc = if facts.takes_doc { Some(self.tool_document(&mut args)?) } else { None };
        if !facts.read_only {
            if self.modal_open() {
                return Err("a dialog is open in the window; it has to be answered or closed before the document can change".into());
            }
            if let Some(id) = doc {
                self.finish_typing(ctx, id)?;
            }
        }
        match (tool, doc) {
            ("doc_open", _) => {
                if let Some(id) = self.focus_open_file(&args) {
                    return self.listed(&mut *tools, id);
                }
            }
            ("doc_close", Some(id)) => return self.close_for_agent(id),
            ("doc_save", Some(id)) => self.may_save(id, &args)?,
            _ => {}
        }
        let before = self.before_tool();
        let result = tools.call(&mut self.session, tool, &Value::Object(args));
        // Also after a failure: a tool of several steps may have made some of them.
        if !facts.read_only {
            self.after_tool(ctx, tool, doc, &before, result.is_ok());
        }
        let content: Vec<Value> = result?.into_iter().map(output_json).collect();
        Ok(json!({ "doc": doc.map(|id| id.0), "active": self.active_ids().map(|(_, id)| id.0), "content": content }))
    }

    /// The tab `args.doc` names. Without one, the active tab's document, which `args` then names.
    fn tool_document(&self, args: &mut Map<String, Value>) -> Result<DocId, String> {
        let id = match args.get("doc") {
            Some(doc) => DocId(doc.as_u64().ok_or("doc must be a document id from doc_list")?),
            None => self.active_ids().map(|(_, id)| id).ok_or("no document is in front: open one, or name a doc from doc_list")?,
        };
        if !self.views.iter().any(|v| v.id == id) {
            return Err(format!("no open tab has document {} (see doc_list)", id.0));
        }
        args.insert("doc".into(), json!(id.0));
        Ok(id)
    }

    /// What the person has typed but not finished becomes an edit of its own, before the agent's: nothing typed is lost, and
    /// no open editor is left naming a paragraph the agent's edit moves. The same tab stays in front.
    fn finish_typing(&mut self, ctx: &egui::Context, id: DocId) -> Result<(), String> {
        let front = self.active.and_then(|i| self.views.get(i)).map(|v| v.pane.key);
        let tabs: Vec<u64> = self.views.iter().filter(|v| v.id == id).map(|v| v.pane.key).collect();
        let mut finished = self.commit_typing_in(ctx, id);
        for key in tabs {
            if let Some(i) = self.tab_with_key(key).filter(|_| finished) {
                self.active = Some(i);
                finished = self.close_text_editors(ctx, i, id);
            }
        }
        // Typing that is refused stays in front, with the reason beside it.
        if !finished {
            return Err("the person is typing something the document can't take yet; it has to be fixed or cleared in the window first".into());
        }
        self.active = front.and_then(|key| self.tab_with_key(key));
        // It was the person who typed it.
        self.note_person_edits();
        Ok(())
    }

    /// Brings the tab of the file `doc_open` names to the front, if it has one: a file is open once.
    fn focus_open_file(&mut self, args: &Map<String, Value>) -> Option<DocId> {
        let path = args.get("path")?.as_str()?;
        let tab = self.views.iter().position(|v| self.session.get(v.id).and_then(|d| d.path.as_deref()).is_some_and(|open| same_file(open, path)))?;
        self.active = Some(tab);
        self.views.get(tab).map(|v| v.id)
    }

    /// `doc_open`'s result for a document that already had a tab.
    fn listed(&mut self, tools: &mut dyn DocTools, id: DocId) -> Result<Value, String> {
        let found = tools.call(&mut self.session, "doc_list", &json!({}))?.into_iter().find_map(|piece| match piece {
            Output::Json(list) => list["documents"].as_array()?.iter().find(|d| d["doc"] == json!(id.0)).cloned(),
            Output::Png { .. } => None,
        });
        let mut summary = found.unwrap_or_else(|| json!({ "doc": id.0 }));
        summary["already_open"] = json!(true);
        Ok(json!({ "doc": id.0, "active": id.0, "content": [{ "json": summary }] }))
    }

    /// Closes the document's tabs. Never with unsaved work, whatever the arguments say: it may be the person's.
    fn close_for_agent(&mut self, id: DocId) -> Result<Value, String> {
        if (0..self.views.len()).any(|i| self.views[i].id == id && self.has_unsaved_work(i)) {
            return Err("the document has unsaved changes: save it first, or let the person close it".into());
        }
        while let Some(i) = self.views.iter().position(|v| v.id == id) {
            self.close_tab(i);
        }
        Ok(json!({ "doc": id.0, "active": self.active_ids().map(|(_, id)| id.0), "content": [{ "json": { "closed": id.0 } }] }))
    }

    /// Whether the agent's save may go ahead: it never replaces another file, nor a version of its own file it hasn't seen.
    fn may_save(&self, id: DocId, args: &Map<String, Value>) -> Result<(), String> {
        let Some(doc) = self.session.get(id) else { return Ok(()) };
        let own = doc.path.as_deref();
        let target = args.get("path").and_then(Value::as_str);
        if let Some(target) = target.filter(|t| !own.is_some_and(|own| same_file(own, t))) {
            if Path::new(target).exists() {
                return Err(format!("{target} already exists: choose a name that is free"));
            }
            return Ok(());
        }
        let Some(own) = own else { return Err("the document has no file yet: pass a path".into()) };
        if let Some(reason) = self.needs_new_file(id) {
            return Err(format!("{reason}: save it under a new name by passing a path"));
        }
        let changed = std::fs::read(own).is_ok_and(|now| now != *doc.saved_bytes());
        if changed || self.views.iter().any(|v| v.id == id && v.disk_changed) {
            return Err("the file changed on disk since it was opened: save under a new name by passing a path, or let the person decide".into());
        }
        Ok(())
    }

    fn before_tool(&self) -> HashMap<DocId, Before> {
        let redaction = (Edit::ApplyRedactions { pages: None }).label();
        self.session
            .docs()
            .iter()
            .map(|d| {
                let before = Before {
                    generation: d.edit_generation(),
                    undo_depth: d.undo_depth(),
                    undoes_redaction: d.undo_label() == Some(&redaction),
                    redoes_redaction: d.redo_label() == Some(&redaction),
                    path: d.path.clone(),
                };
                (d.id, before)
            })
            .collect()
    }

    /// Brings the window in line with what a tool did to the session.
    fn after_tool(&mut self, ctx: &egui::Context, tool: &str, target: Option<DocId>, before: &HashMap<DocId, Before>, succeeded: bool) {
        // A document the tool opened or made gets a tab.
        let shown: HashSet<DocId> = self.views.iter().map(|v| v.id).collect();
        let new: Vec<_> = self
            .session
            .docs()
            .iter()
            .filter(|d| !shown.contains(&d.id) && !before.contains_key(&d.id))
            .map(|d| (d.id, d.name.clone(), d.path.clone(), d.bytes.len()))
            .collect();
        for (id, name, path, size) in new {
            if let Err(e) = self.show_opened(ctx, id, &name, path, size, true) {
                self.notify(e);
            }
        }
        for (id, was) in before {
            let Some(doc) = self.session.get(*id) else {
                // The tool closed it: a tab can't show a document that is gone.
                while let Some(i) = self.views.iter().position(|v| v.id == *id) {
                    self.close_tab(i);
                }
                continue;
            };
            let edited = doc.edit_generation() != was.generation;
            if !edited && target != Some(*id) {
                continue;
            }
            for view in self.views.iter_mut().filter(|v| v.id == *id) {
                // Nothing picked or half done in the tab may go on naming what the edit moved; the reader's place stays.
                // What the save rules go by is the document's, not the view's: it outlives the fresh start.
                let kept = (
                    view.redactions_applied,
                    view.redactions_undone_after_save,
                    view.saved_redactions_cut_off,
                    view.redactions_downloaded,
                    view.disk_changed,
                );
                view.follow_document(ctx, &doc.info);
                (
                    view.redactions_applied,
                    view.redactions_undone_after_save,
                    view.saved_redactions_cut_off,
                    view.redactions_downloaded,
                    view.disk_changed,
                ) = kept;
                if edited {
                    count_redactions(view, was, doc.undo_depth(), tool == "redact_apply");
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            if succeeded && (tool == "doc_save" && target == Some(*id) || doc.path != was.path) {
                // The tool's own write isn't a change on disk to reload or to ask about.
                if let Some(path) = doc.path.clone() {
                    let path = std::path::PathBuf::from(path);
                    self.watch.known_as(*id, &path, craft::platform::watch::FileStamp::at(&path));
                }
            }
            if succeeded && tool == "doc_save" && target == Some(*id) {
                self.saved_now(*id);
            }
        }
        // What the document's scripts said is the person's to see, for the document in front.
        if let Some((_, id)) = self.active_ids().filter(|(_, id)| target == Some(*id)) {
            let out = self.session.take_js_output(id);
            self.handle_js(ctx, id, out);
        }
        self.wake.wake();
    }
}

/// Keeps the count of applied redactions the save rules go by, as the window's own Apply, Undo and Redo keep it.
fn count_redactions(view: &mut crate::DocView, was: &Before, depth: usize, applied_now: bool) {
    if applied_now {
        let delivered_undone = view.redactions_applied < view.redactions_downloaded;
        view.redactions_applied = view.redactions_applied.saturating_add(1);
        if view.redactions_undone_after_save > 0 || delivered_undone {
            view.redactions_undone_after_save = 0;
            view.saved_redactions_cut_off = true;
        }
    } else if depth < was.undo_depth && was.undoes_redaction {
        view.redaction_stepped(true);
    } else if depth > was.undo_depth && was.redoes_redaction {
        view.redaction_stepped(false);
    }
}

fn output_json(piece: Output) -> Value {
    match piece {
        Output::Json(value) => json!({ "json": value }),
        Output::Png { data, width, height } => {
            json!({ "png": base64::engine::general_purpose::STANDARD.encode(data), "width": width, "height": height })
        }
    }
}
