//! One JSON object per line in, one per line out, over an abstract Unix socket.
//!
//! Requests are handled one at a time on the JNI thread: the device has one screen, and
//! serializing the actions is what a test wants anyway.

use crate::jni::Env;
use crate::ui::{Ui, UiNode};
use regex::Regex;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::android::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::time::{Duration, Instant};

pub const DEFAULT_SOCKET: &str = "heimdall-agent";

/// After an action of ours, the screen counts as settled once no accessibility event has
/// come for this long. Appium (UiAutomator) uses 500 ms before every lookup; 80 ms after an
/// action is enough for a transition to start reporting, and lookups retry on their own.
const QUIET_MS: i64 = 30;
const SETTLE_MAX_MS: i64 = 3_000;
/// How often a lookup retries while it waits for its node.
const POLL: Duration = Duration::from_millis(20);
/// After an action, how long to wait for the screen to differ from what it was before.
/// A tap that starts an activity leaves the old screen up, silent, for a while; without
/// this the next lookup could match something on the screen we are leaving. A tap that
/// changes nothing at all pays this once.
const REACT_MAX: Duration = Duration::from_millis(1_500);
const REACT_POLL: Duration = Duration::from_millis(10);

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
enum Request {
    Ping,
    Dump,
    Find { #[serde(flatten)] by: Selector, #[serde(default)] timeout: u64 },
    TapOn { #[serde(flatten)] by: Selector, #[serde(default = "default_timeout")] timeout: u64 },
    Tap { x: f32, y: f32 },
    Swipe { from: (f32, f32), to: (f32, f32), #[serde(default = "default_swipe_ms")] ms: i64 },
    SetText { text: String, #[serde(default = "default_timeout")] timeout: u64 },
    Key { code: i32 },
    Settle { #[serde(default = "default_quiet")] quiet: i64, #[serde(default = "default_settle_max")] max: i64 },
    Quit,
}

fn default_timeout() -> u64 { 5_000 }
fn default_swipe_ms() -> i64 { 250 }
fn default_quiet() -> i64 { QUIET_MS }
fn default_settle_max() -> i64 { SETTLE_MAX_MS }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Selector {
    text: Option<String>,
    id: Option<String>,
}

impl Selector {
    /// Maestro's rule, as the Studio runner applies it: the text (or content description)
    /// is exactly the needle, or the needle as a regex matches the whole of it.
    fn matcher(&self) -> Result<Box<dyn Fn(&UiNode) -> bool>, String> {
        if let Some(id) = &self.id {
            let id = id.clone();
            return Ok(Box::new(move |n| n.id == id));
        }
        let needle = self.text.clone().ok_or("give text or id")?;
        let re = Regex::new(&format!("^(?s:{needle})$")).ok();
        Ok(Box::new(move |n| {
            n.text == needle
                || n.desc == needle
                || re.as_ref().is_some_and(|re| re.is_match(&n.text) || re.is_match(&n.desc))
        }))
    }
}

pub fn serve(env: Env, name: &str) -> Result<(), String> {
    let ui = Ui::connect(env).map_err(|e| format!("UiAutomation: {e}"))?;
    let addr = SocketAddr::from_abstract_name(name).map_err(|e| e.to_string())?;
    let listener = UnixListener::bind_addr(&addr).map_err(|e| format!("bind @{name}: {e}"))?;
    eprintln!("heimdall-agent: ready on @{name}");
    // Release the slot and leave: the looper thread is not a daemon, so returning to Java
    // would keep the process (and the registration) alive.
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        if session(&ui, stream) {
            break;
        }
    }
    ui.disconnect();
    std::process::exit(0);
}

/// Serve one client until it hangs up. Returns `true` when asked to quit.
fn session(ui: &Ui, stream: UnixStream) -> bool {
    let mut out = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return false,
    };
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { return false };
        if line.trim().is_empty() {
            continue;
        }
        let started = Instant::now();
        let (reply, quit) = match serde_json::from_str::<Request>(&line) {
            Ok(Request::Quit) => (Ok(Value::Null), true),
            Ok(req) => (handle(ui, req), false),
            Err(e) => (Err(format!("bad request: {e}")), false),
        };
        let us = started.elapsed().as_micros() as u64;
        let msg = match reply {
            Ok(value) => json!({ "ok": true, "value": value, "us": us }),
            Err(error) => json!({ "ok": false, "error": error, "us": us }),
        };
        if writeln!(out, "{msg}").is_err() {
            return false;
        }
        if quit {
            return true;
        }
    }
    false
}

fn to_json(v: impl serde::Serialize) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

fn handle(ui: &Ui, req: Request) -> Result<Value, String> {
    match req {
        Request::Ping => Ok(json!({ "agent": env!("CARGO_PKG_VERSION") })),
        Request::Dump => to_json(ui.dump()?),
        Request::Find { by, timeout } => to_json(wait_for(ui, &by, timeout)?),
        Request::TapOn { by, timeout } => {
            let node = wait_for(ui, &by, timeout)?.ok_or("not found")?;
            let (x, y) = node.bounds.center();
            act(ui, || ui.tap(x, y))?;
            to_json(node)
        }
        Request::Tap { x, y } => act(ui, || ui.tap(x, y)).map(|_| Value::Null),
        Request::Swipe { from, to, ms } => act(ui, || ui.swipe(from, to, ms)).map(|_| Value::Null),
        Request::SetText { text, timeout } => {
            act(ui, || ui.set_text(&text, Duration::from_millis(timeout))).map(|_| Value::Null)
        }
        Request::Key { code } => act(ui, || ui.key(code)).map(|_| Value::Null),
        Request::Settle { quiet, max } => {
            ui.settle(quiet, max);
            Ok(Value::Null)
        }
        Request::Quit => unreachable!(),
    }
}

/// Do an action, then return once the screen has reacted to it and gone quiet.
/// The answer says how long the reaction took (`null`: nothing changed within REACT_MAX).
fn act(ui: &Ui, action: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    let before = ui.signature()?;
    let started = Instant::now();
    action()?;
    while ui.signature()? == before && started.elapsed() < REACT_MAX {
        std::thread::sleep(REACT_POLL);
    }
    ui.settle(QUIET_MS, SETTLE_MAX_MS);
    Ok(())
}

/// Look for the node until it shows up or `timeout_ms` passes. The first look is immediate.
fn wait_for(ui: &Ui, by: &Selector, timeout_ms: u64) -> Result<Option<UiNode>, String> {
    let pred = by.matcher()?;
    let until = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        if let Some(n) = ui.find(&*pred)? {
            return Ok(Some(n));
        }
        if Instant::now() >= until {
            return Ok(None);
        }
        std::thread::sleep(POLL);
    }
}
