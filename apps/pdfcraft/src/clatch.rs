//! PdfCraft as a clapp: started by the Clatch launcher (`pdfcraft app`), beside the person's agent.
//!
//! The launcher's control pipe tells the app when to end, and carries to the agent what the person does in the window
//! (`pdfcraft_ui_egui::person`). The agent works on the open tabs through `pdfcraft-agent`, which finds this window's control
//! channel by the connection file in the data folder the launcher gives every app.
//!
//! The window is PdfCraft's own, with its settings in that data folder, so an installed PdfCraft is left alone.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use clapp_pipe::{Client, SignalDecl, SignalType};
use craft::control::agents::{Connection, TOKEN_FILE, remove_connection, write_connection};
use pdfcraft_ui_egui::PdfCraftApp;
use pdfcraft_ui_egui::person::{EDITED, VIEW};
use serde_json::Value;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// The app's name in `clatch.json`.
const APP_ID: &str = "com.breksos.pdfcraft";
/// The argument `clatch.json` starts the app with.
const APP_MODE: &str = "app";
/// How long the launcher may take to answer before the window opens.
const HANDSHAKE: Duration = Duration::from_secs(10);

/// The link to the launcher, while the app runs.
#[derive(Clone)]
pub struct Link {
    data_dir: PathBuf,
    reports: UnboundedSender<(&'static str, Value)>,
    /// The launcher asked the app to end, or is gone.
    quit: Arc<AtomicBool>,
    /// Wakes the window, once there is one.
    window: Arc<OnceLock<egui::Context>>,
}

/// Connects to the launcher when `argv` says the app was started for it: `None` for an ordinary launch. Started that way by
/// anyone else, it has the launcher start the app and ends this process. Call it before any other thread runs: the token
/// the launcher passed is taken out of the environment.
pub fn connect(argv: &[std::ffi::OsString]) -> Result<Option<Link>, String> {
    if argv.first().is_none_or(|first| first != APP_MODE) {
        return Ok(None);
    }
    if clapp_pipe::clatch_init(APP_ID).map_err(|e| e.to_string())? {
        std::process::exit(0);
    }
    let data_dir = std::env::var_os("CLATCH_DATA_DIR").filter(|dir| !dir.is_empty()).map(PathBuf::from);
    let data_dir = data_dir.filter(|dir| dir.is_absolute()).ok_or("Clatch gave no data folder (CLATCH_DATA_DIR)")?;
    std::fs::create_dir_all(&data_dir).map_err(|e| format!("{}: {e}", data_dir.display()))?;
    let identity = clapp_pipe::Identity::from_env().ok_or("Clatch gave no address to connect to")?;
    let (reports, outgoing) = unbounded_channel();
    let link = Link { data_dir, reports, quit: Arc::default(), window: Arc::default() };
    let (connected, handshake) = sync_channel(1);
    let pipe = link.clone();
    std::thread::Builder::new()
        .name("clatch".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(runtime) => runtime,
                Err(e) => return drop(connected.send(Err(e.to_string()))),
            };
            runtime.block_on(async {
                match Client::connect(identity, &signals()).await {
                    Ok(client) => {
                        let _ = connected.send(Ok(()));
                        serve(client, outgoing).await;
                        pipe.ask_to_quit();
                    }
                    Err(e) => drop(connected.send(Err(e.to_string()))),
                }
            });
        })
        .map_err(|e| e.to_string())?;
    handshake.recv_timeout(HANDSHAKE).map_err(|_| "Clatch didn't answer".to_string())??;
    Ok(Some(link))
}

/// The signals `clatch.json` declares.
fn signals() -> [SignalDecl; 2] {
    let signal = |id: &str, signal_type| SignalDecl { id: id.into(), signal_type };
    [signal(VIEW, SignalType::Buffered), signal(EDITED, SignalType::Context)]
}

/// Answers the launcher and passes the reports on, until the launcher ends the app or is gone.
async fn serve(mut client: Client, mut outgoing: UnboundedReceiver<(&'static str, Value)>) {
    loop {
        tokio::select! {
            ended = client.serve() => {
                if let Err(e) = ended {
                    log::warn!("Clatch: {e}");
                }
                return;
            }
            Some((signal, report)) = outgoing.recv() => {
                if let Err(e) = client.signal(signal, report).await {
                    log::warn!("Clatch: the {signal} signal wasn't sent: {e}");
                }
            }
        }
    }
}

impl Link {
    /// The folder for everything the app keeps.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// A control channel on a free port, with a new token in a file only the person's account can read.
    pub fn control(&self) -> Result<(u16, String), String> {
        let file = self.token_file();
        match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{}: {e}", file.display())),
            _ => {}
        }
        let token = craft::automation::security::server_token(None, Some(&file)).map_err(|e| e.to_string())?;
        Ok((0, token))
    }

    fn token_file(&self) -> PathBuf {
        self.data_dir.join(TOKEN_FILE)
    }

    /// Joins the window to the launcher: its control channel listens on `port`.
    pub fn attach(&self, ctx: &egui::Context, app: &mut PdfCraftApp, port: u16) -> Result<(), String> {
        let connection = Connection::new(port, self.token_file(), env!("CARGO_PKG_VERSION"));
        write_connection(&self.data_dir, &connection).map_err(|e| e.to_string())?;
        let _ = self.window.set(ctx.clone());
        app.quit_asked = Some(Arc::clone(&self.quit));
        let reports = self.reports.clone();
        app.listen_to_person(Box::new(move |signal, report| {
            // The pipe's end is gone only once the app has been asked to end.
            let _ = reports.send((signal, report));
        }));
        Ok(())
    }

    /// The window is closing: agents find no window any more.
    pub fn detach(&self) {
        remove_connection(&self.data_dir, std::process::id());
    }

    /// Asks the window to close as the person would: it asks about unsaved work first.
    fn ask_to_quit(&self) {
        self.quit.store(true, Ordering::Relaxed);
        if let Some(ctx) = self.window.get() {
            ctx.request_repaint();
        }
    }
}
