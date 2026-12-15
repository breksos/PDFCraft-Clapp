//! The document tools the window runs on its open tabs (`pdfcraft_ui_egui::live_tools`): the ones `pdfcraft-cli run` has.

use std::cell::RefCell;
use std::rc::Rc;

use pdfcraft_automation::{Automation, Content};
use pdfcraft_engine::Session;
use pdfcraft_ui_egui::live_tools::{DocTools, Output, Shared, ToolFacts};
use serde_json::{Value, json};

struct Tools(Automation);

/// The window's tool set. It keeps what it remembers between calls by document, so the window has one.
pub fn shared() -> Shared {
    Rc::new(RefCell::new(Tools(Automation::new())))
}

impl DocTools for Tools {
    fn facts(&self, tool: &str) -> Option<ToolFacts> {
        let def = pdfcraft_automation::tool(tool)?;
        Some(ToolFacts { read_only: def.read_only, takes_doc: !def.input_schema["properties"]["doc"].is_null() })
    }

    fn describe(&self, name: Option<&str>) -> Vec<Value> {
        pdfcraft_automation::tools()
            .iter()
            .filter(|t| name.is_none_or(|name| t.name == name))
            .map(|t| {
                json!({
                    "name": t.name, "description": t.description, "input_schema": t.input_schema,
                    "read_only": t.read_only, "destructive": t.destructive,
                })
            })
            .collect()
    }

    fn call(&mut self, session: &mut Session, tool: &str, args: &Value) -> Result<Vec<Output>, String> {
        let content = self.0.call_on(session, tool, args).map_err(|e| e.to_string())?;
        let output = |piece| match piece {
            Content::Json(value) => Output::Json(value),
            Content::Png { data, width, height } => Output::Png { data, width, height },
        };
        Ok(content.into_iter().map(output).collect())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::mpsc::{Sender, channel};
    use std::time::{Duration, Instant};

    use craft::automation::{ControlChannel, ControlRequest};
    use egui_kittest::Harness;
    use pdfcraft_ui_egui::PdfCraftApp;
    use pdfcraft_ui_egui::person::EDITED;
    use serde_json::{Value, json};

    /// A window on a page reading "Total due", and what it tells of the person.
    struct Window {
        harness: Harness<'static, PdfCraftApp>,
        requests: Sender<ControlRequest>,
        told: Rc<RefCell<Vec<(&'static str, Value)>>>,
    }

    impl Window {
        fn open(path: Option<String>) -> Self {
            let (requests, incoming) = channel();
            let told = Rc::new(RefCell::new(Vec::new()));
            let mut app = crate::startup::test_app();
            app.doc_tools = Some(super::shared());
            app.attach_control(ControlChannel::new(incoming), None);
            app.open_bytes(&egui::Context::default(), "bill.pdf", path, bill()).unwrap();
            let heard = Rc::clone(&told);
            app.listen_to_person(Box::new(move |signal, report| heard.borrow_mut().push((signal, report))));
            let mut harness = crate::startup::shown(app);
            harness.run_steps(4);
            Self { harness, requests, told }
        }

        fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
            let (request, reply) = ControlRequest::new(method, params);
            assert!(self.requests.send(request).is_ok());
            for _ in 0..200 {
                self.harness.step();
                if let Ok(reply) = reply.try_recv() {
                    let mut reply = serde_json::to_value(&reply).unwrap();
                    return match reply["ok"] == json!(true) {
                        true => Ok(reply["result"].take()),
                        false => Err(reply["error"].to_string()),
                    };
                }
            }
            panic!("{method} was not answered");
        }

        fn tool(&mut self, tool: &str, args: Value) -> Result<Value, String> {
            self.call("doc.call", json!({ "tool": tool, "args": args })).map(|mut r| r["content"][0]["json"].take())
        }

        fn highlight(&mut self) {
            self.tool("comment_add", json!({ "page": 1, "type": "highlight", "find": "Total due" })).unwrap();
        }

        fn comments(&mut self) -> Value {
            self.tool("comment_list", json!({})).unwrap()["count"].take()
        }

        fn edits_told(&self) -> Vec<Value> {
            self.told.borrow().iter().filter(|(signal, _)| *signal == EDITED).map(|(_, report)| report.clone()).collect()
        }

        /// Runs frames until `done`, or long enough for anything unsettled to be told.
        fn wait(&mut self, done: impl Fn(&Self) -> bool) {
            let until = Instant::now() + Duration::from_secs(3);
            while !done(self) && Instant::now() < until {
                self.harness.step();
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    fn bill() -> Vec<u8> {
        let text = "BT /F1 24 Tf 20 150 Td (Total due) Tj ET";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [4 0 R] /Count 1 /MediaBox [0 0 200 300] >>".into(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
            "<< /Type /Page /Parent 2 0 R /Contents 5 0 R /Resources << /Font << /F1 3 0 R >> >> >>".into(),
            format!("<< /Length {} >>\nstream\n{text}\nendstream", text.len()),
        ];
        let mut pdf = "%PDF-1.7\n".to_string();
        let mut offsets = Vec::new();
        for (i, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf += &format!("{} 0 obj\n{object}\nendobj\n", i + 1);
        }
        let xref = pdf.len();
        pdf += "xref\n0 6\n0000000000 65535 f \n";
        for offset in offsets {
            pdf += &format!("{offset:010} 00000 n \n");
        }
        pdf += &format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n");
        pdf.into_bytes()
    }

    #[test]
    fn an_agents_edit_is_a_step_the_person_can_undo_and_only_the_persons_doing_is_told() {
        let mut w = Window::open(None);
        w.highlight();
        assert_eq!(w.comments(), json!(1));
        w.wait(|w| !w.edits_told().is_empty());
        assert_eq!(w.edits_told(), Vec::<Value>::new(), "the agent knows what it did");

        // The person presses Undo in the window.
        w.harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        w.wait(|w| !w.edits_told().is_empty());
        assert_eq!(w.comments(), json!(0));
        let told = w.edits_told();
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0]["changes"][0].as_str().is_some_and(|change| change.contains("highlight")), "{told:?}");
    }

    #[test]
    fn an_agent_neither_drops_unsaved_work_nor_replaces_another_file() {
        let dir = std::env::temp_dir().join(format!("pdfcraft-live-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (own, other) = (dir.join("bill.pdf"), dir.join("other.pdf"));
        std::fs::write(&own, bill()).unwrap();
        std::fs::write(&other, "mine").unwrap();

        let mut w = Window::open(Some(own.to_string_lossy().into_owned()));
        w.highlight();
        assert!(w.tool("doc_close", json!({})).is_err(), "unsaved work is not the agent's to drop");
        assert!(w.tool("doc_save", json!({ "path": other })).is_err());
        assert_eq!(std::fs::read(&other).unwrap(), b"mine");

        w.tool("doc_save", json!({})).unwrap();
        assert_ne!(std::fs::read(&own).unwrap(), bill(), "the highlight reached the file");
        assert!(w.tool("doc_close", json!({})).is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_agents_save_leaves_a_file_changed_by_another_program_alone() {
        let path = std::env::temp_dir().join(format!("pdfcraft-live-changed-{}.pdf", std::process::id()));
        std::fs::write(&path, bill()).unwrap();
        let mut w = Window::open(Some(path.to_string_lossy().into_owned()));
        w.highlight();
        std::fs::write(&path, "newer").unwrap();
        assert!(w.tool("doc_save", json!({})).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"newer");
        std::fs::remove_file(&path).unwrap();
    }
}
