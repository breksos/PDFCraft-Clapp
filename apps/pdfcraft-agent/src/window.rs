//! The open PdfCraft window, found by the connection file it keeps in its data folder.

use std::net::SocketAddr;
use std::path::PathBuf;

use craft::automation::args::{EnvNames, FlagNames};
use craft::automation::client::{ConnectError, ControlClient};
use craft::automation::security::client_token;
use craft::control::agents::read_connection;
use serde_json::{Value, json};

/// The app's name in `clatch.json`, which names its data folder.
const APP_ID: &str = "com.breksos.pdfcraft";
const NOT_RUNNING: &str = "PdfCraft is not running: start it with `clatch run com.breksos.pdfcraft`, or ask the person to open it in Clatch";

pub struct Window(ControlClient);

impl Window {
    pub fn connect() -> Result<Self, String> {
        let dir = data_dir().ok_or("no home folder to look for PdfCraft's data in")?;
        let connection = read_connection(&dir).map_err(|e| e.to_string())?.ok_or(NOT_RUNNING)?;
        let token =
            client_token(None, Some(&connection.token_file), &FlagNames::default(), &EnvNames::for_app("PDFCRAFT")).map_err(|e| e.to_string())?;
        match ControlClient::connect(SocketAddr::from(([127, 0, 0, 1], connection.port)), &token) {
            Ok(client) => Ok(Self(client)),
            // A file a crashed window left: nothing listens there now.
            Err(ConnectError::Transport(_)) => Err(NOT_RUNNING.into()),
            Err(e) => Err(format!("PdfCraft refused the connection: {e}")),
        }
    }

    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.0.call(method, params)
    }

    /// Runs a document tool on the open tabs and gives the pieces of its result.
    pub fn tool(&mut self, name: &str, args: Value) -> Result<Vec<Value>, String> {
        let mut reply = self.call("doc.call", json!({ "tool": name, "args": args }))?;
        match reply.get_mut("content").map(Value::take) {
            Some(Value::Array(pieces)) => Ok(pieces),
            _ => Err(format!("{name}: the window's reply has no content")),
        }
    }

    /// A tool's result, when it is one JSON value.
    pub fn tool_json(&mut self, name: &str, args: Value) -> Result<Value, String> {
        let piece = self.tool(name, args)?.into_iter().find_map(|mut piece| piece.get_mut("json").map(Value::take));
        piece.ok_or_else(|| format!("{name}: no result"))
    }
}

/// The folder the launcher gives the app. An agent's shell has no variable for it, and looks where the launcher keeps it.
fn data_dir() -> Option<PathBuf> {
    let set = |name| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    set("CLATCH_DATA_DIR").or_else(|| {
        let home = if cfg!(windows) { set("USERPROFILE") } else { set("HOME") };
        home.map(|home| home.join(".clatch").join("appdata").join(APP_ID))
    })
}
