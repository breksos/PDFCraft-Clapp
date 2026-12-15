//! `pdfcraft` in an agent's shell: the PDF the person has open in the PdfCraft window, for the agent beside them.
//!
//! Every command acts on the open window; there is no document without one. Edits show in the person's tab at once and go
//! into the undo history they share. The commands are the ones `clatch.json` declares, so a launcher can allow each on its own.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod args;
mod window;

use std::io::Write as _;
use std::path::{Path, PathBuf};

use args::Args;
use base64::Engine as _;
use serde_json::{Map, Value, json};
use window::Window;

const HELP: &str = "\
pdfcraft: work on the PDF open in the PdfCraft window, beside the person

Edits appear in the window at once and share its undo history. Nothing reaches the file until `save`.

usage: pdfcraft <command> [arguments] [--doc N]

  status                        the open documents, the page in view and what the person has selected
  open <file.pdf>               open a file in a tab, or bring its tab to the front
  goto <page>                   show a page of the document in front
  read [pages]                  the text of the document, or of pages such as 1,3,5-8
  find <text>                   where a phrase is, by page
  look [page] [--dpi 96] [--out file.png]
                                a page as a picture; prints the PNG's path
  comments [page]               the comments and highlights
  highlight <page> <text> [--all] [--color yellow] [--note TEXT]
                                highlight text on a page
  comment <page> <text> [--at x,y]
                                put a note on a page, at points from its top left
  fields                        the form's fields and their values
  fill <field=value>...         fill in form fields, as one step
  undo                          take back the last change, yours or the person's; prints what it was
  redo                          make the undone change again
  save [file.pdf]               save to the document's own file, or to a new one
  close                         close the document; refused while it has unsaved changes
  tools [word]                  the other document tools, or the ones about a word
  do <tool> [key=value]...      run one of them; `do <tool> --help` describes it

--doc N works on document N of `status`; without it, on the one in front.
";

fn main() {
    let code = match run(std::env::args().skip(1)) {
        Ok(text) => {
            // A reader that stopped early (`| head`) is no failure.
            let _ = writeln!(std::io::stdout().lock(), "{}", text.trim_end());
            0
        }
        Err(why) => {
            let _ = writeln!(std::io::stderr().lock(), "pdfcraft: {why}");
            1
        }
    };
    std::process::exit(code);
}

fn run(mut argv: impl Iterator<Item = String>) -> Result<String, String> {
    let command = argv.next().unwrap_or_default();
    if matches!(command.as_str(), "" | "-h" | "--help" | "help") {
        return Ok(HELP.into());
    }
    let mut args = Args::parse(argv)?;
    if args.help && command != "do" {
        return Ok(HELP.into());
    }
    let doc = args.number("doc")?;
    match command.as_str() {
        "status" => {
            args.finish()?;
            status(&mut Window::connect()?)
        }
        "open" => {
            let path = absolute(&args.next("a file")?)?;
            args.finish()?;
            tool("doc_open", None, json!({ "path": path }))
        }
        "goto" => {
            let page = page(&args.next("a page number")?)?;
            args.finish()?;
            goto(&mut Window::connect()?, doc, page)
        }
        "read" => {
            let pages = args.next_if_any().map(|pages| page_list(&pages)).transpose()?;
            args.finish()?;
            Ok(read(&Window::connect()?.tool_json("text_extract", on(doc, json!({ "pages": pages })))?))
        }
        "find" => {
            let query = args.next("the text to find")?;
            args.finish()?;
            tool("text_find", doc, json!({ "query": query }))
        }
        "look" => look(args, doc),
        "comments" => {
            let page = args.next_if_any().map(|p| page(&p)).transpose()?;
            args.finish()?;
            tool("comment_list", doc, json!({ "page": page }))
        }
        "highlight" => {
            let (page, find) = (page(&args.next("a page number")?)?, args.next("the text to highlight")?);
            let mark = json!({
                "type": "highlight", "page": page, "find": find, "all": args.flag("all").then_some(true),
                "color": args.option("color"), "contents": args.option("note"), "author": author(&mut args),
            });
            args.finish()?;
            tool("comment_add", doc, mark)
        }
        "comment" => {
            let (page, text) = (page(&args.next("a page number")?)?, args.next("the comment")?);
            let at = args.option("at").map(|at| point(&at)).transpose()?.unwrap_or([36.0, 36.0]);
            let note = json!({ "type": "note", "page": page, "at": at, "contents": text, "author": author(&mut args) });
            args.finish()?;
            tool("comment_add", doc, note)
        }
        "fields" => {
            args.finish()?;
            tool("form_fields", doc, json!({}))
        }
        "fill" => fill(args, doc),
        "undo" => {
            args.finish()?;
            tool("edit_undo", doc, json!({}))
        }
        "redo" => {
            args.finish()?;
            tool("edit_redo", doc, json!({}))
        }
        "save" => {
            let path = args.next_if_any().map(|path| absolute(&path)).transpose()?;
            args.finish()?;
            tool("doc_save", doc, json!({ "path": path }))
        }
        "close" => {
            args.finish()?;
            tool("doc_close", doc, json!({}))
        }
        "tools" => {
            let word = args.next_if_any().map(|w| w.to_lowercase());
            args.finish()?;
            tools(&mut Window::connect()?, word.as_deref())
        }
        "do" => run_tool(args, doc),
        _ => Err(format!("unknown command {command:?}: see `pdfcraft --help`")),
    }
}

/// Runs one tool on document `doc` and prints its result.
fn tool(name: &str, doc: Option<u64>, args: Value) -> Result<String, String> {
    Window::connect()?.tool_json(name, on(doc, args)).map(|result| pretty(&result))
}

/// What the agent needs of the window, without the parts that only aim a pointer.
fn status(window: &mut Window) -> Result<String, String> {
    let state = window.call("ui.state", json!({}))?;
    let front = &state["active"];
    let documents: Vec<Value> = state["documents"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|d| json!({ "doc": d["doc"], "name": d["name"], "path": d["path"], "pages": d["pages"], "unsaved": d["dirty"] }))
        .collect();
    let view = if front.is_null() { Value::Null } else { json!({ "doc": front["doc"], "page": front["page"], "selection": front["selection"] }) };
    Ok(pretty(&json!({ "documents": documents, "in_front": view, "dialog": state["dialog"] })))
}

fn goto(window: &mut Window, doc: Option<u64>, page: u64) -> Result<String, String> {
    let state = window.call("ui.state", json!({}))?;
    let front = state["active"]["doc"].as_u64().ok_or("no document is open")?;
    if let Some(doc) = doc.filter(|doc| *doc != front) {
        return Err(format!("document {doc} isn't in front: `pdfcraft open` its file first"));
    }
    let pages = state["documents"].as_array().into_iter().flatten().find(|d| d["doc"] == json!(front)).and_then(|d| d["pages"].as_u64());
    if let Some(pages) = pages.filter(|pages| page > *pages) {
        return Err(format!("the document has {pages} pages"));
    }
    window.call("ui.set", json!({ "key": "page", "value": page.to_string() }))?;
    Ok(format!("page {page}"))
}

fn read(result: &Value) -> String {
    let mut text = String::new();
    for page in result["pages"].as_array().into_iter().flatten() {
        text.push_str(&format!("--- page {}\n{}\n", page["page"], page["text"].as_str().unwrap_or_default()));
        if page["truncated"] == json!(true) {
            text.push_str("(the rest of this page couldn't be read)\n");
        }
    }
    text
}

fn look(mut args: Args, doc: Option<u64>) -> Result<String, String> {
    let page = args.next_if_any().map(|p| page(&p)).transpose()?;
    let dpi = args.number("dpi")?.unwrap_or(96);
    let out = args.option("out").map(|out| absolute(&out)).transpose()?;
    args.finish()?;
    let mut window = Window::connect()?;
    let page = match page {
        Some(page) => page,
        // The page the person is looking at, which only the document in front has.
        None => {
            let state = window.call("ui.state", json!({}))?;
            let front = &state["active"];
            if doc.is_some_and(|doc| front["doc"] != json!(doc)) {
                return Err("name a page: that document isn't the one in front".into());
            }
            front["page"].as_u64().ok_or("no document is open")?
        }
    };
    show(&window.tool("page_render", on(doc, json!({ "page": page, "dpi": dpi })))?, out.as_deref())
}

fn fill(mut args: Args, doc: Option<u64>) -> Result<String, String> {
    let mut given = vec![args.next("field=value")?];
    given.extend(std::iter::from_fn(|| args.next_if_any()));
    args.finish()?;
    let mut window = Window::connect()?;
    let form = window.tool_json("form_fields", on(doc, json!({})))?;
    let values = field_values(&form, &given)?;
    window.tool_json("form_fill", on(doc, json!({ "values": values }))).map(|result| pretty(&result))
}

/// The `field=value` pairs as `form_fill` takes them, by the fields `form_fields` listed.
fn field_values(form: &Value, given: &[String]) -> Result<Map<String, Value>, String> {
    let mut values = Map::new();
    for pair in given {
        // A field's name may itself have an `=` in it: the longest name that fits is meant.
        let fitting = form["fields"].as_array().into_iter().flatten().filter_map(|field| {
            let name = field["name"].as_str()?;
            Some((name, field["type"].as_str().unwrap_or_default(), pair.strip_prefix(name)?.strip_prefix('=')?))
        });
        let (name, kind, value) =
            fitting.max_by_key(|(name, ..)| name.len()).ok_or_else(|| format!("{pair:?} names no field as field=value: see `pdfcraft fields`"))?;
        let value = match (kind, value.to_lowercase().as_str()) {
            ("checkbox", "true" | "yes" | "on") => json!(true),
            ("checkbox", "false" | "no" | "off" | "") => json!(false),
            ("list", _) => serde_json::from_str::<Vec<String>>(value).map_or_else(|_| json!(value), |options| json!(options)),
            _ => json!(value),
        };
        values.insert(name.into(), value);
    }
    Ok(values)
}

fn tools(window: &mut Window, word: Option<&str>) -> Result<String, String> {
    let list = window.call("doc.tools", json!({}))?;
    let mut text = String::new();
    for tool in list["tools"].as_array().into_iter().flatten() {
        let (name, about) = (tool["name"].as_str().unwrap_or_default(), tool["description"].as_str().unwrap_or_default());
        if word.is_some_and(|word| !name.contains(word) && !about.to_lowercase().contains(word)) {
            continue;
        }
        let first = about.split_inclusive(". ").next().unwrap_or_default().trim_end();
        text.push_str(&format!("{name}{}  {first}\n", if tool["read_only"] == json!(true) { "" } else { " *" }));
    }
    if text.is_empty() {
        return Err("no tool is about that: `pdfcraft tools` lists them all".into());
    }
    text.push_str("\n* changes a document or writes a file. `pdfcraft do <tool> --help` says what a tool takes.");
    Ok(text)
}

fn run_tool(mut args: Args, doc: Option<u64>) -> Result<String, String> {
    let name = args.next("a tool: see `pdfcraft tools`")?;
    let mut window = Window::connect()?;
    let found = window.call("doc.tools", json!({ "name": name }))?;
    let tool = &found["tools"][0];
    let schema = &tool["input_schema"];
    if args.help {
        // The document in front is the one when none is named.
        let required: Vec<&Value> = schema["required"].as_array().into_iter().flatten().filter(|key| *key != "doc").collect();
        return Ok(format!(
            "{name}\n\n{}\n\nrequired: {}\narguments: {}",
            tool["description"].as_str().unwrap_or_default(),
            json!(required),
            pretty(&schema["properties"])
        ));
    }
    let mut values = Map::new();
    while let Some(given) = args.next_if_any() {
        match given.split_once('=') {
            Some((key, value)) if !given.starts_with('{') => {
                let property = schema["properties"].get(key).ok_or_else(|| format!("{name} takes no {key}: see `pdfcraft do {name} --help`"))?;
                values.insert(key.into(), args::typed(property, value));
            }
            _ => match serde_json::from_str(&given) {
                Ok(Value::Object(object)) => values.extend(object),
                _ => return Err(format!("{given:?} is neither key=value nor a JSON object")),
            },
        }
    }
    // Words that are also options here, such as `color`, are given as key=value.
    args.finish()?;
    absolute_paths(&mut values)?;
    let doc = doc.filter(|_| !schema["properties"]["doc"].is_null());
    show(&window.tool(&name, on(doc, Value::Object(values)))?, None)
}

/// A tool's result as text. Pictures go to files, as an agent reads those.
fn show(pieces: &[Value], out: Option<&str>) -> Result<String, String> {
    let mut text = String::new();
    for (i, piece) in pieces.iter().enumerate() {
        if let Some(value) = piece.get("json") {
            text.push_str(&pretty(value));
        } else if let Some(png) = piece["png"].as_str() {
            let png = base64::engine::general_purpose::STANDARD.decode(png).map_err(|e| format!("the picture can't be read: {e}"))?;
            let path = match out {
                Some(out) => PathBuf::from(out),
                None => picture_path(i)?,
            };
            // Never over a file that is there.
            let written = std::fs::File::create_new(&path).and_then(|mut file| file.write_all(&png));
            written.map_err(|e| format!("{}: {e}", path.display()))?;
            text.push_str(&path.display().to_string());
        }
        text.push('\n');
    }
    Ok(text)
}

/// A free name in the temporary folder.
fn picture_path(i: usize) -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join("pdfcraft-pages");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    Ok(dir.join(format!("page-{now}-{}-{i}.png", std::process::id())))
}

/// `args` for document `doc`, or for the one in front, without what wasn't given.
fn on(doc: Option<u64>, args: Value) -> Value {
    let mut args = match args {
        Value::Object(args) => args,
        _ => Map::new(),
    };
    args.retain(|_, value| !value.is_null());
    if let Some(doc) = doc {
        args.insert("doc".into(), json!(doc));
    }
    Value::Object(args)
}

/// Who a comment is from: the person tells the agent's from their own.
fn author(args: &mut Args) -> String {
    args.option("author").unwrap_or_else(|| "Agent".into())
}

fn page(text: &str) -> Result<u64, String> {
    text.parse().ok().filter(|page| *page > 0).ok_or_else(|| format!("{text:?} is not a page number"))
}

/// `1,3,5-8` as page numbers.
fn page_list(text: &str) -> Result<Vec<u64>, String> {
    let mut pages = Vec::new();
    for part in text.split(',') {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        let (first, last) = (page(first.trim())?, page(last.trim())?);
        if first > last || last - first > 10_000 {
            return Err(format!("{part:?} is not a range of pages"));
        }
        pages.extend(first..=last);
    }
    Ok(pages)
}

fn point(text: &str) -> Result<[f64; 2], String> {
    let parsed = text.split_once(',').and_then(|(x, y)| Some([x.trim().parse().ok()?, y.trim().parse().ok()?]));
    parsed.ok_or_else(|| format!("{text:?} is not a point such as 72,144"))
}

/// The window has a working folder of its own, so a path it gets has to be whole.
fn absolute(path: &str) -> Result<String, String> {
    std::path::absolute(Path::new(path)).map(|p| p.to_string_lossy().into_owned()).map_err(|e| format!("{path:?}: {e}"))
}

/// Makes the files and folders among a tool's arguments whole.
fn absolute_paths(values: &mut Map<String, Value>) -> Result<(), String> {
    for (key, value) in values {
        match (key.as_str(), value) {
            ("path" | "file" | "folder" | "out" | "out_dir" | "input" | "output", Value::String(path)) => *path = absolute(path)?,
            ("paths" | "files" | "directories", Value::Array(paths)) => {
                for path in paths {
                    match path {
                        Value::String(path) => *path = absolute(path)?,
                        Value::Object(entry) => absolute_paths(entry)?,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn page_lists_take_numbers_and_ranges_and_refuse_anything_else() {
        assert_eq!(page_list("1,3,5-8"), Ok(vec![1, 3, 5, 6, 7, 8]));
        for bad in ["", "0", "3-1", "a", "1-99999999"] {
            assert!(page_list(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_tools_relative_files_are_made_whole_and_other_arguments_kept() {
        let mut values = object(json!({ "path": "a.pdf", "files": [{ "input": "b.pdf" }], "find": "a.pdf" }));
        absolute_paths(&mut values).unwrap();
        assert!(Path::new(values["path"].as_str().unwrap()).is_absolute());
        assert!(Path::new(values["files"][0]["input"].as_str().unwrap()).is_absolute());
        assert_eq!(values["find"], "a.pdf");
        // A bookmark's path is numbers, no file.
        let mut bookmark = object(json!({ "path": [1, 2] }));
        absolute_paths(&mut bookmark).unwrap();
        assert_eq!(bookmark["path"], json!([1, 2]));
    }

    #[test]
    fn fields_take_values_of_their_own_kind() {
        let form = json!({ "fields": [
            { "name": "agree", "type": "checkbox" }, { "name": "code", "type": "text" }, { "name": "code=b", "type": "text" },
        ] });
        let given = ["agree=yes", "code=true", "code=b=1"].map(String::from);
        assert_eq!(Value::Object(field_values(&form, &given).unwrap()), json!({ "agree": true, "code": "true", "code=b": "1" }));
        assert!(field_values(&form, &["other=1".into()]).is_err());
    }
}
