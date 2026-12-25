// SPDX-License-Identifier: Apache-2.0
//! 《满汉全席》 client entry point. Default: interactive windowed kitchen.
//! `--headless` runs the deterministic offscreen session for automation.

use std::path::PathBuf;

use mhqs_client::{run_windowed, HeadlessSession, SessionConfig, ViewMode};

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        .init();
    if let Err(err) = run() {
        eprintln!("mhqs-client error: {err}");
        std::process::exit(1);
    }
}

fn usage() -> &'static str {
    "mhqs-client [options]\n\n\
     options:\n  \
     --root <dir>                repository root (default .)\n  \
     --map <asset-id>            map asset id (default map.basic_kitchen)\n  \
     --view <mode>               first_person | third_person | top_down\n  \
     --quality <tier>            low | medium | high\n  \
     --width <px> --height <px>  window / offscreen size (default 1280x720)\n  \
     --shadow-resolution <px>    shadow map size (default 1024)\n  \
     --headless                  run offscreen without opening a window\n  \
     --audio                     enable audio device in headless mode\n  \
     --script \"<commands>\"       run inline command script (implies --headless)\n  \
     --script-file <path>        run command script from file (implies --headless)\n  \
     --screenshot <path>         render and save a PNG screenshot\n  \
     --state                     print JSON state summary after running\n  \
     --exit-after <seconds>      close the window after N seconds (smoke tests)\n  \
     --db <path>                 persist generated recipes to a SQLite database\n  \
     --json                      print JSON output for scripts\n  \
     --help                      show this help"
}

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if has_flag(&args, "--help") || has_flag(&args, "-h") {
        println!("{}", usage());
        return Ok(());
    }
    let root = arg_value(&args, "--root")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let width = arg_value(&args, "--width")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(1280);
    let height = arg_value(&args, "--height")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(720);
    let shadow_resolution = arg_value(&args, "--shadow-resolution")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(1024);
    let view = match arg_value(&args, "--view") {
        Some(name) => Some(ViewMode::parse(&name).ok_or_else(|| {
            format!("unknown view `{name}` (first_person | third_person | top_down)")
        })?),
        None => None,
    };
    let quality = arg_value(&args, "--quality");
    let inline_script = arg_value(&args, "--script");
    let script_file = arg_value(&args, "--script-file");
    let screenshot = arg_value(&args, "--screenshot");
    let print_state = has_flag(&args, "--state") || has_flag(&args, "--json");
    let headless = has_flag(&args, "--headless")
        || inline_script.is_some()
        || script_file.is_some()
        || screenshot.is_some();

    let audio_device = if headless {
        has_flag(&args, "--audio")
    } else {
        !has_flag(&args, "--no-audio")
    };

    let config = SessionConfig {
        root,
        map_id: arg_value(&args, "--map").unwrap_or_else(|| "map.basic_kitchen".into()),
        width,
        height,
        shadow_resolution,
        view,
        quality,
        audio_device,
        backends: match arg_value(&args, "--backend").as_deref() {
            Some("vulkan") => wgpu::Backends::VULKAN,
            Some("gl") => wgpu::Backends::GL,
            Some("metal") => wgpu::Backends::METAL,
            Some("dx12") => wgpu::Backends::DX12,
            _ => wgpu::Backends::all(),
        },
        exit_after_s: arg_value(&args, "--exit-after").and_then(|v| v.parse::<f32>().ok()),
        db_path: arg_value(&args, "--db").map(PathBuf::from),
    };

    if !headless {
        run_windowed(config, "满汉全席 · 基础厨房")?;
        return Ok(());
    }

    let mut session = HeadlessSession::new(config)?;
    let has_script = inline_script.is_some() || script_file.is_some();
    let script = match (inline_script, script_file) {
        (Some(inline), _) => Some(inline),
        (None, Some(path)) => Some(std::fs::read_to_string(&path)?),
        _ => None,
    };
    if let Some(script) = script {
        let results = session.run_script(&script)?;
        for result in &results {
            if has_flag(&args, "--json") {
                println!("{}", serde_json::to_string(result)?);
            } else {
                let command = result["command"].as_str().unwrap_or("?");
                let ok = result["ok"].as_bool().unwrap_or(true);
                println!("{command}: {}", if ok { "ok" } else { "failed" });
            }
        }
    }
    if let Some(path) = screenshot {
        let written = session.screenshot(&path)?;
        if !has_flag(&args, "--json") {
            println!("screenshot -> {}", written.display());
        } else {
            println!(
                "{}",
                serde_json::json!({"command":"screenshot","ok":true,"path": written.display().to_string()})
            );
        }
    } else if !has_script || has_flag(&args, "--state") {
        session.render_frame()?;
    }
    if print_state {
        println!("{}", serde_json::to_string_pretty(&session.summary())?);
    }
    Ok(())
}
