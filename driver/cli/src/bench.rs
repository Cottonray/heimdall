//! The same scenario through Appium (UiAutomator2) and through the Rust agent, on the
//! same device, step by step.
//!
//! The Appium side makes exactly the calls the Studio server's `appium.ts` makes for each
//! step (find by UiSelector text then click, `element/active` + `value`, `/back`, `/source`),
//! so the comparison is with the lane we actually run, not with a tuned Appium.
//! Each round starts from a freshly started Settings app; that reset is not timed.

use crate::device::{Agent, Device};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
enum Step {
    TapOn(&'static str),
    Assert(&'static str),
    Back,
    Source,
    Type(&'static str),
}

const SCENARIO: &[Step] = &[
    Step::TapOn("Network & internet"),
    Step::Assert("Internet"),
    Step::Back,
    Step::TapOn("Display & touch"),
    Step::Assert("Brightness level"),
    Step::Back,
    Step::Source,
    Step::TapOn("Search Settings"),
    Step::Type("wifi 와이파이"),
    Step::Back,
    Step::Back,
    Step::Assert("Network & internet"),
];

impl Step {
    fn label(&self) -> String {
        match self {
            Step::TapOn(t) => format!("tapOn {t}"),
            Step::Assert(t) => format!("assert {t}"),
            Step::Back => "back".into(),
            Step::Source => "source".into(),
            Step::Type(t) => format!("type {t}"),
        }
    }
}

const FIND_TIMEOUT: Duration = Duration::from_secs(10);

pub fn run(dev: &Device, appium_url: &str, rounds: usize) -> Result<()> {
    // Settings search lives in its own package and outlives a restart of Settings.
    let reset = || {
        dev.adb(&["shell", "am force-stop com.google.android.settings.intelligence; am start -S -W -n com.android.settings/.Settings"])
            .map(|_| ())
    };

    // ── Rust agent ──
    dev.stop()?;
    let t = Instant::now();
    let mut agent = dev.start()?;
    let rust_start = t.elapsed();
    let rust = rounds_of(rounds, &reset, |step| rust_step(&mut agent, step))?;
    drop(agent);
    dev.stop()?; // the device has one UiAutomation slot; Appium needs it next

    // ── Appium ──
    let mut wd = WebDriver::new(appium_url)?;
    let t = Instant::now();
    wd.open(&dev.serial)?;
    let appium_start = t.elapsed();
    let appium = rounds_of(rounds, &reset, |step| appium_step(&mut wd, step));
    wd.close();
    let appium = appium?;

    println!("device {} · {} rounds · median per step (ms)\n", dev.serial, rounds);
    println!("{:<28} {:>9} {:>9} {:>7}", "step", "appium", "rust", "ratio");
    let (mut ta, mut tr) = (0.0, 0.0);
    for (i, step) in SCENARIO.iter().enumerate() {
        let a = median(appium.iter().map(|r| r[i]).collect());
        let r = median(rust.iter().map(|r| r[i]).collect());
        ta += a;
        tr += r;
        println!("{:<28} {:>9.1} {:>9.1} {:>6.1}x", step.label(), a, r, a / r);
    }
    println!("{:<28} {:>9.1} {:>9.1} {:>6.1}x", "scenario total", ta, tr, ta / tr);
    let (sa, sr) = (appium_start.as_secs_f64() * 1e3, rust_start.as_secs_f64() * 1e3);
    println!("{:<28} {:>9.1} {:>9.1} {:>6.1}x", "session start", sa, sr, sa / sr);
    Ok(())
}

/// Run the scenario `rounds` times; returns milliseconds per step per round.
fn rounds_of(
    rounds: usize,
    reset: &dyn Fn() -> Result<()>,
    mut step: impl FnMut(Step) -> Result<()>,
) -> Result<Vec<Vec<f64>>> {
    let mut all = Vec::new();
    for _ in 0..rounds {
        reset()?;
        let mut times = Vec::new();
        for s in SCENARIO {
            let t = Instant::now();
            step(*s).map_err(|e| anyhow!("{}: {e}", s.label()))?;
            times.push(t.elapsed().as_secs_f64() * 1e3);
        }
        all.push(times);
    }
    Ok(all)
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn rust_step(a: &mut Agent, step: Step) -> Result<()> {
    let ms = FIND_TIMEOUT.as_millis() as u64;
    match step {
        Step::TapOn(t) => a.call(&json!({"op": "tapOn", "text": t, "timeout": ms}))?,
        Step::Assert(t) => {
            let hit = a.call(&json!({"op": "find", "text": t, "timeout": ms}))?;
            if hit.is_null() {
                bail!("not visible");
            }
            hit
        }
        Step::Back => a.call(&json!({"op": "key", "code": 4}))?,
        Step::Source => a.call(&json!({"op": "dump"}))?,
        Step::Type(t) => a.call(&json!({"op": "setText", "text": t}))?,
    };
    Ok(())
}

fn appium_step(wd: &mut WebDriver, step: Step) -> Result<()> {
    match step {
        Step::TapOn(t) => {
            let el = wd.wait_text(t)?;
            wd.post(&format!("/element/{el}/click"), json!({}))?;
        }
        Step::Assert(t) => {
            wd.wait_text(t)?;
        }
        Step::Back => {
            wd.post("/back", json!({}))?;
        }
        Step::Source => {
            wd.get("/source")?;
        }
        Step::Type(t) => {
            // The field gets focus a moment after the search screen opens; wait for it the
            // way the runner waits for anything (every 250 ms), as the agent does on its side.
            let until = Instant::now() + FIND_TIMEOUT;
            let el = loop {
                if let Some(el) = wd.get("/element/active").ok().as_ref().and_then(element_id) {
                    break el;
                }
                if Instant::now() > until {
                    bail!("no active element");
                }
                std::thread::sleep(Duration::from_millis(250));
            };
            wd.post(&format!("/element/{el}/value"), json!({"text": t}))?;
        }
    }
    Ok(())
}

fn element_id(v: &Value) -> Option<String> {
    v.get("element-6066-11e4-a52e-4f735466cecf").or_else(|| v.get("ELEMENT")).and_then(|v| v.as_str()).map(String::from)
}

/// Just enough W3C WebDriver over HTTP/1.1 for the benchmark (no HTTP crate needed).
struct WebDriver {
    host: String,
    port: u16,
    session: String,
}

impl WebDriver {
    fn new(url: &str) -> Result<Self> {
        let rest = url.strip_prefix("http://").ok_or_else(|| anyhow!("only http:// Appium URLs"))?;
        let (host, port) = rest.trim_end_matches('/').split_once(':').unwrap_or((rest, "4723"));
        Ok(Self { host: host.into(), port: port.parse()?, session: String::new() })
    }

    fn open(&mut self, serial: &str) -> Result<()> {
        // The capabilities appium.ts opens its session with.
        let caps = json!({"capabilities": {"alwaysMatch": {
            "platformName": "Android",
            "appium:automationName": "UiAutomator2",
            "appium:udid": serial,
            "appium:noReset": true,
            "appium:newCommandTimeout": 300,
            "appium:disableWindowAnimation": true,
            "appium:ignoreHiddenApiPolicyError": true,
        }, "firstMatch": [{}]}});
        let v = self.http("POST", "/session", Some(caps))?;
        self.session = v["sessionId"].as_str().ok_or_else(|| anyhow!("no session id: {v}"))?.into();
        Ok(())
    }

    fn close(&mut self) {
        let path = format!("/session/{}", self.session);
        let _ = self.http("DELETE", &path, None);
    }

    fn get(&mut self, path: &str) -> Result<Value> {
        let p = format!("/session/{}{path}", self.session);
        self.http("GET", &p, None)
    }

    fn post(&mut self, path: &str, body: Value) -> Result<Value> {
        let p = format!("/session/{}{path}", self.session);
        self.http("POST", &p, Some(body))
    }

    /// `appium.ts` findText, retried every 250 ms like the runner's `waitFor`.
    fn wait_text(&mut self, needle: &str) -> Result<String> {
        let until = Instant::now() + FIND_TIMEOUT;
        loop {
            if let Some(id) = self.find_text(needle)? {
                return Ok(id);
            }
            if Instant::now() > until {
                bail!("not found");
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    fn find_text(&mut self, needle: &str) -> Result<Option<String>> {
        let lit = needle.replace('\\', "\\\\").replace('"', "\\\"");
        let full = format!("^(?:{needle})$").replace('\\', "\\\\").replace('"', "\\\"");
        for expr in [
            format!("new UiSelector().text(\"{lit}\")"),
            format!("new UiSelector().description(\"{lit}\")"),
            format!("new UiSelector().textMatches(\"{full}\")"),
            format!("new UiSelector().descriptionMatches(\"{full}\")"),
        ] {
            if let Ok(v) = self.post("/element", json!({"using": "-android uiautomator", "value": expr})) {
                if let Some(id) = element_id(&v) {
                    return Ok(Some(id));
                }
            }
        }
        Ok(None)
    }

    fn http(&mut self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let mut s = TcpStream::connect((self.host.as_str(), self.port))?;
        s.set_read_timeout(Some(Duration::from_secs(240)))?;
        write!(
            s,
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.host,
            body.len()
        )?;
        let mut raw = Vec::new();
        s.read_to_end(&mut raw)?;
        let text = String::from_utf8_lossy(&raw);
        let (head, payload) = text.split_once("\r\n\r\n").ok_or_else(|| anyhow!("bad HTTP reply"))?;
        let status: u16 = head.split_whitespace().nth(1).unwrap_or("0").parse()?;
        let payload = if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
            dechunk(payload)
        } else {
            payload.to_string()
        };
        let v: Value = serde_json::from_str(&payload).map_err(|e| anyhow!("{e}: {payload:.200}"))?;
        if status >= 400 {
            bail!("{} {}", status, v["value"]["message"].as_str().unwrap_or("").lines().next().unwrap_or(""));
        }
        Ok(v["value"].clone())
    }
}

fn dechunk(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some((size, tail)) = rest.split_once("\r\n") {
        let n = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
        if n == 0 || tail.len() < n {
            break;
        }
        out.push_str(&tail[..n]);
        rest = &tail[n..].trim_start_matches("\r\n");
    }
    out
}
