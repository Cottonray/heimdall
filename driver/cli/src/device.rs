//! Getting the agent onto a device and a connection to it.
//!
//! The device is always named explicitly. A phone left plugged into the machine must never
//! receive what was meant for an emulator.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const BOOT_DEX: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/boot.dex"));
const BOOT_CLASS: &str = "heimdall.Boot";
const DIR: &str = "/data/local/tmp/heimdall";
pub const SOCKET: &str = "heimdall-agent";

pub struct Device {
    pub serial: String,
}

impl Device {
    pub fn new(serial: Option<String>) -> Result<Self> {
        let serial = serial
            .or_else(|| std::env::var("ANDROID_SERIAL").ok())
            .ok_or_else(|| anyhow!("name the device: --serial <id> or ANDROID_SERIAL (see `adb devices`)"))?;
        Ok(Self { serial })
    }

    pub fn adb(&self, args: &[&str]) -> Result<String> {
        let out = Command::new("adb")
            .arg("-s")
            .arg(&self.serial)
            .args(args)
            .output()
            .context("running adb")?;
        if !out.status.success() {
            bail!("adb {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    pub fn abi(&self) -> Result<String> {
        self.adb(&["shell", "getprop", "ro.product.cpu.abi"])
    }

    /// Push the boot dex and the agent library for this device's ABI.
    pub fn install(&self, agent_so: &std::path::Path) -> Result<()> {
        let dex = std::env::temp_dir().join(format!("heimdall-boot-{}.dex", std::process::id()));
        std::fs::write(&dex, BOOT_DEX)?;
        self.adb(&["shell", "mkdir", "-p", DIR])?;
        self.adb(&["push", dex.to_str().unwrap(), &format!("{DIR}/boot.dex")])?;
        self.adb(&["push", agent_so.to_str().unwrap(), &format!("{DIR}/libheimdall_agent.so")])?;
        std::fs::remove_file(dex).ok();
        Ok(())
    }

    /// Start the agent in the background unless one already answers. Returns a connection.
    pub fn start(&self) -> Result<Agent> {
        let port = self.forward()?;
        if let Ok(mut a) = Agent::connect(port) {
            if a.call(&serde_json::json!({"op": "ping"})).is_ok() {
                return Ok(a);
            }
        }
        let cmd = format!(
            "CLASSPATH={DIR}/boot.dex nohup app_process / {BOOT_CLASS} {DIR}/libheimdall_agent.so {SOCKET} \
             > {DIR}/agent.log 2>&1 &"
        );
        Command::new("adb")
            .args(["-s", &self.serial, "shell", &cmd])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        let until = Instant::now() + Duration::from_secs(15);
        loop {
            if let Ok(mut a) = Agent::connect(port) {
                if a.call(&serde_json::json!({"op": "ping"})).is_ok() {
                    return Ok(a);
                }
            }
            if Instant::now() > until {
                let log = self.adb(&["shell", "cat", &format!("{DIR}/agent.log")]).unwrap_or_default();
                bail!("the agent did not come up. agent.log:\n{log}");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// `adb forward tcp:0 localabstract:<socket>`, reusing an existing forward.
    fn forward(&self) -> Result<u16> {
        let list = self.adb(&["forward", "--list"])?;
        let want = format!("localabstract:{SOCKET}");
        for line in list.lines() {
            let parts: Vec<_> = line.split_whitespace().collect();
            if parts.len() == 3 && parts[0] == self.serial && parts[2] == want {
                if let Some(p) = parts[1].strip_prefix("tcp:") {
                    return Ok(p.parse()?);
                }
            }
        }
        Ok(self.adb(&["forward", "tcp:0", &want])?.parse()?)
    }

    /// Ask the agent to quit and wait until its process is gone, so the device's single
    /// UiAutomation slot is free for whoever comes next.
    pub fn stop(&self) -> Result<()> {
        let port = self.forward()?;
        if let Ok(mut a) = Agent::connect(port) {
            let _ = a.call(&serde_json::json!({"op": "quit"}));
        }
        let until = Instant::now() + Duration::from_secs(5);
        while self.running()? {
            if Instant::now() > until {
                self.adb(&["shell", "pkill", "-f", BOOT_CLASS]).ok();
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }

    fn running(&self) -> Result<bool> {
        Ok(!self.adb(&["shell", &format!("pgrep -f {BOOT_CLASS} || true")])?.is_empty())
    }
}

/// A connection to a running agent.
pub struct Agent {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
}

impl Agent {
    pub fn connect(port: u16) -> Result<Self> {
        let s = TcpStream::connect(("127.0.0.1", port))?;
        s.set_nodelay(true)?;
        s.set_read_timeout(Some(Duration::from_secs(60)))?;
        Ok(Self { reader: BufReader::new(s.try_clone()?), writer: s })
    }

    /// Send one request; `Err` when the agent reports a failure.
    pub fn call(&mut self, req: &Value) -> Result<Value> {
        writeln!(self.writer, "{req}")?;
        let mut line = String::new();
        if self.reader.read_line(&mut line)? == 0 {
            bail!("the agent closed the connection");
        }
        let reply: Value = serde_json::from_str(&line)?;
        if reply["ok"] == true {
            Ok(reply["value"].clone())
        } else {
            bail!("{}", reply["error"].as_str().unwrap_or("agent error"))
        }
    }
}
