//! `heimdall-driver` — drive an Android device through the Rust agent.
//!
//! ```text
//! heimdall-driver --serial emulator-5560 start [--agent path/to/libheimdall_agent.so]
//! heimdall-driver --serial emulator-5560 call '{"op":"tapOn","text":"Network & internet"}'
//! heimdall-driver --serial emulator-5560 stop
//! heimdall-driver --serial emulator-5560 bench [--appium http://127.0.0.1:4723] [--rounds 5]
//! ```

mod bench;
mod device;

use anyhow::{bail, Result};
use std::path::PathBuf;

fn main() -> Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let serial = take(&mut args, "--serial");
    let agent = take(&mut args, "--agent");
    let appium = take(&mut args, "--appium").unwrap_or_else(|| "http://127.0.0.1:4723".into());
    let rounds: usize = take(&mut args, "--rounds").map(|r| r.parse()).transpose()?.unwrap_or(5);
    let dev = device::Device::new(serial)?;

    match args.first().map(String::as_str) {
        Some("start") => {
            let so = agent.map(PathBuf::from).unwrap_or(default_agent(&dev.abi()?)?);
            dev.install(&so)?;
            dev.start()?;
            println!("agent ready on {}", dev.serial);
        }
        Some("stop") => dev.stop()?,
        Some("call") => {
            let req: serde_json::Value = serde_json::from_str(args.get(1).map(String::as_str).unwrap_or("{}"))?;
            let mut a = dev.start()?;
            println!("{}", serde_json::to_string_pretty(&a.call(&req)?)?);
        }
        Some("bench") => bench::run(&dev, &appium, rounds)?,
        _ => bail!("usage: heimdall-driver --serial <id> start|stop|call <json>|bench"),
    }
    Ok(())
}

fn take(args: &mut Vec<String>, flag: &str) -> Option<String> {
    let i = args.iter().position(|a| a == flag)?;
    args.remove(i);
    (i < args.len()).then(|| args.remove(i))
}

/// The library `cargo xtask agent` builds, for the device's ABI.
fn default_agent(abi: &str) -> Result<PathBuf> {
    let triple = match abi {
        "arm64-v8a" => "aarch64-linux-android",
        "x86_64" => "x86_64-linux-android",
        other => bail!("no agent build for ABI {other}"),
    };
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../target")
        .join(triple)
        .join("release/libheimdall_agent.so");
    if !p.exists() {
        bail!("{} is missing — run `cargo xtask agent` first", p.display());
    }
    Ok(p)
}
