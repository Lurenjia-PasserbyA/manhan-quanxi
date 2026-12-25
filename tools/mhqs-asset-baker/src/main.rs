// SPDX-License-Identifier: Apache-2.0
//! Offline asset baker: deterministic procedural audio (Chirrp) and PBR
//! texture synthesis (symbios-texture), KTX2 encoding, UI font subsetting and
//! official asset manifest generation. Never part of the runtime critical path.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use mhqs_asset::audio_synth::{sfx_seed_manifest, write_sfx_files, SFX_PRESETS};
use mhqs_asset::texture_synth::{generate_pbr_set, write_pbr_files, SurfaceKind};
use mhqs_asset::{sha256_hex, AssetKind, AssetManifest, AssetMetadata};
use mhqs_scene::MapDefinition;

const FONT_SOURCE: &str = "/usr/share/fonts/opentype/noto-cjk-otf/NotoSansCJKsc-Regular.otf";
const FONT_REL: &str = "assets/official/ui/NotoSansSC-subset.otf";
const CHARSET_REL: &str = "assets/official/ui/charset.txt";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(err) = run(&args) {
        eprintln!("mhqs-asset-baker: {err}");
        std::process::exit(1);
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let Some(command) = args.first().map(String::as_str) else {
        print_help();
        return Ok(());
    };
    let root = arg_value(args, "--root")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let seed = arg_value(args, "--seed")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(42);
    let size = arg_value(args, "--size")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(512);

    match command {
        "bake-all" => {
            bake_all(&root, seed, size)?;
        }
        "bake-audio" => {
            let out = arg_value(args, "--out")
                .map(PathBuf::from)
                .unwrap_or_else(|| root.join("assets/official/audio"));
            let written = write_sfx_files(&out, seed).map_err(|e| e.to_string())?;
            for (name, path) in written {
                println!("wrote {name} -> {}", path.display());
            }
            println!("wrote sfx_seeds.json in {}", out.display());
        }
        "gen-textures" => {
            let out = arg_value(args, "--out")
                .map(PathBuf::from)
                .unwrap_or_else(|| root.join("assets/official/kitchen"));
            gen_textures(&out, seed, size)?;
        }
        "compress-ktx2" => {
            // Textures are encoded to KTX2 (with Zstd supercompression) during
            // generation; this command re-encodes an existing output folder
            // deterministically from seed.
            let out = arg_value(args, "--output")
                .map(PathBuf::from)
                .unwrap_or_else(|| root.join("assets/official/kitchen"));
            gen_textures(&out, seed, size)?;
        }
        "subset-font" => {
            let charset = collect_charset(&root)?;
            let font = subset_font(&root, &charset)?;
            println!("wrote {}", font.display());
        }
        "manifest" => {
            write_manifest(&root, seed)?;
        }
        "verify" => {
            let manifest_path = root.join("assets/manifests/official_assets.json");
            let text = std::fs::read_to_string(&manifest_path)
                .map_err(|e| format!("failed to read {}: {e}", manifest_path.display()))?;
            let manifest: AssetManifest =
                serde_json::from_str(&text).map_err(|e| format!("bad manifest: {e}"))?;
            manifest.verify_files(&root).map_err(|e| e.to_string())?;
            manifest.validate().map_err(|e| e.to_string())?;
            println!("verified {} assets", manifest.assets.len());
        }
        "help" | "--help" | "-h" => print_help(),
        other => return Err(format!("unknown command `{other}`")),
    }
    Ok(())
}

fn print_help() {
    println!(
        "mhqs-asset-baker <command> [options]\n\n\
         commands:\n  \
         bake-all        bake audio, textures, font subset and manifest\n  \
         bake-audio      write 5 WAV sound effects + sfx_seeds.json\n  \
         gen-textures    synthesise 4 PBR sets and encode to KTX2\n  \
         compress-ktx2   re-encode KTX2 output from seeded synthesis\n  \
         subset-font     build UI charset and subset the CJK font\n  \
         manifest        regenerate assets/manifests/official_assets.json\n  \
         verify          verify manifest hashes\n\n\
         options:\n  \
         --root <dir>    repository root (default .)\n  \
         --seed <u64>    base seed (default 42)\n  \
         --size <u32>    texture size in pixels (default 512)\n  \
         --out <dir>     output directory for bake-audio/gen-textures"
    );
}

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn gen_textures(out_dir: &Path, seed: u64, size: u32) -> Result<(), String> {
    if size == 0 || !size.is_power_of_two() || size > 2048 {
        return Err(format!(
            "texture size must be a power of two between 1 and 2048, got {size}"
        ));
    }
    for surface in SurfaceKind::ALL {
        let set = generate_pbr_set(surface, size, seed);
        let paths = write_pbr_files(&set, out_dir, true).map_err(|e| e.to_string())?;
        for path in paths {
            println!("wrote {}", path.display());
        }
    }
    Ok(())
}

fn collect_source_files(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().and_then(|n| n.to_str()) == Some("target") {
                continue;
            }
            collect_source_files(&path, out)?;
        } else if matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("rs" | "json" | "toml" | "wgsl")
        ) {
            out.push(path);
        }
    }
    Ok(())
}

/// Union of printable ASCII and every non-ASCII character used by gameplay,
/// UI and map/config text.
fn collect_charset(root: &Path) -> Result<String, String> {
    let mut files = Vec::new();
    for rel in [
        "crates/mhqs-game/src",
        "crates/mhqs-ui/src",
        "crates/mhqs-client/src",
        "crates/mhqs-mcp/src",
        "maps",
        "configs",
    ] {
        collect_source_files(&root.join(rel), &mut files)
            .map_err(|e| format!("failed to scan {}: {e}", rel))?;
    }
    let mut chars: BTreeSet<char> = (' '..='~').collect();
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        for ch in text.chars() {
            if !ch.is_ascii() && !ch.is_control() {
                chars.insert(ch);
            }
        }
    }
    let mut out: String = chars.into_iter().collect();
    out.push('\n');
    Ok(out)
}

fn subset_font(root: &Path, charset: &str) -> Result<PathBuf, String> {
    let ui_dir = root.join("assets/official/ui");
    std::fs::create_dir_all(&ui_dir).map_err(|e| format!("create {}: {e}", ui_dir.display()))?;
    let charset_path = root.join(CHARSET_REL);
    std::fs::write(&charset_path, charset)
        .map_err(|e| format!("write {}: {e}", charset_path.display()))?;
    let out_path = root.join(FONT_REL);

    let source = std::env::var("MHQS_FONT_SOURCE").unwrap_or_else(|_| FONT_SOURCE.to_string());
    let status = Command::new("pyftsubset")
        .arg(&source)
        .arg(format!("--text-file={}", charset_path.display()))
        .arg(format!("--output-file={}", out_path.display()))
        .arg("--layout-features=*")
        .arg("--no-hinting")
        .arg("--desubroutinize")
        .status()
        .map_err(|e| {
            format!("failed to run pyftsubset (install fonttools or set MHQS_FONT_SOURCE): {e}")
        })?;
    if !status.success() {
        return Err(format!("pyftsubset exited with {status}"));
    }
    Ok(out_path)
}

fn bake_all(root: &Path, seed: u64, size: u32) -> Result<(), String> {
    let audio_dir = root.join("assets/official/audio");
    write_sfx_files(&audio_dir, seed).map_err(|e| e.to_string())?;
    println!(
        "baked {} sound effects in {}",
        SFX_PRESETS.len(),
        audio_dir.display()
    );

    let tex_dir = root.join("assets/official/kitchen");
    gen_textures(&tex_dir, seed, size)?;

    let charset = collect_charset(root)?;
    let charset_path = root.join(CHARSET_REL);
    let font = subset_font(root, &charset)?;
    println!(
        "subset font -> {} ({} chars, {} bytes)",
        font.display(),
        charset.trim_end().chars().count(),
        std::fs::metadata(&font).map(|m| m.len()).unwrap_or(0)
    );
    let _ = charset_path;

    write_manifest(root, seed)?;
    println!("wrote assets/manifests/official_assets.json");
    Ok(())
}

fn write_manifest(root: &Path, seed: u64) -> Result<(), String> {
    let mut manifest = AssetManifest::new("mhqs-asset-baker");
    let apache = "Apache-2.0";

    // Validate the map before registering it.
    let map_path = root.join("maps/basic_kitchen.json");
    let map = MapDefinition::load(&map_path).map_err(|e| e.to_string())?;
    let _ = map;

    let mut add = |id: &str,
                   kind: AssetKind,
                   rel: &str,
                   source: &str,
                   license: &str,
                   seed: Option<u64>,
                   description: Option<&str>|
     -> Result<(), String> {
        let mut meta = AssetMetadata::from_file(id, kind, rel, source, license, root)
            .map_err(|e| e.to_string())?;
        meta.seed = seed;
        meta.description = description.map(str::to_string);
        meta.version = 1;
        manifest.push(meta);
        Ok(())
    };

    // Textures: 4 PBR sets x 3 maps.
    for surface in SurfaceKind::ALL {
        let name = surface.as_str();
        let base_seed = surface.base_seed();
        let desc = surface.description();
        for (suffix, kind) in [
            ("albedo", AssetKind::Texture),
            ("normal", AssetKind::NormalMap),
            ("orm", AssetKind::OrmMap),
        ] {
            let rel = format!("assets/official/kitchen/{name}_{suffix}.ktx2");
            let id = format!("tex.{name}.{suffix}");
            let source = format!("procedural:mhqs-asset-baker/texture_synth ({suffix})");
            add(
                &id,
                kind,
                &rel,
                &source,
                apache,
                Some(base_seed),
                Some(desc),
            )?;
        }
    }

    // Audio: 5 WAVs + seed manifest.
    for preset in SFX_PRESETS {
        let rel = format!("assets/official/audio/{}.wav", preset.name);
        let id = format!("sfx.{}", preset.name);
        let sound_seed = seed ^ preset.salt;
        add(
            &id,
            AssetKind::Audio,
            &rel,
            "procedural:mhqs-asset-baker/chirrp",
            apache,
            Some(sound_seed),
            Some(preset.description),
        )?;
    }
    let sfx_manifest = sfx_seed_manifest(seed).map_err(|e| e.to_string())?;
    let sfx_manifest_path = root.join("assets/official/audio/sfx_seeds.json");
    std::fs::write(&sfx_manifest_path, sfx_manifest)
        .map_err(|e| format!("write {}: {e}", sfx_manifest_path.display()))?;
    add(
        "data.sfx_seeds",
        AssetKind::Other,
        "assets/official/audio/sfx_seeds.json",
        "procedural:mhqs-asset-baker/chirrp",
        apache,
        Some(seed),
        Some("Chirrp 种子清单"),
    )?;

    // Font subset (OFL-1.1) + charset.
    add(
        "font.ui",
        AssetKind::Ui,
        FONT_REL,
        "google:noto-sans-cjk-sc (subset by mhqs-asset-baker)",
        "OFL-1.1",
        None,
        Some("HUD 字体（Noto Sans CJK SC 子集）"),
    )?;
    add(
        "font.ui.license",
        AssetKind::Other,
        "assets/official/ui/OFL.txt",
        "google:noto-sans-cjk-sc (license text)",
        "OFL-1.1",
        None,
        Some("HUD 字体许可（SIL OFL 1.1）"),
    )?;
    add(
        "data.ui_charset",
        AssetKind::Other,
        CHARSET_REL,
        "derived:source-charset-scan",
        apache,
        None,
        Some("HUD 字符集"),
    )?;

    // Maps and configs.
    add(
        "map.basic_kitchen",
        AssetKind::Map,
        "maps/basic_kitchen.json",
        "mhqs:official",
        apache,
        None,
        Some("基础厨房/餐厅地图"),
    )?;
    for (id, rel, desc) in [
        ("config.engine", "configs/engine.toml", "引擎配置"),
        ("config.quality", "configs/quality.toml", "画质档配置"),
        (
            "config.animation",
            "configs/animation.json",
            "动画状态机配置",
        ),
    ] {
        add(
            id,
            AssetKind::Config,
            rel,
            "mhqs:official",
            apache,
            None,
            Some(desc),
        )?;
    }

    manifest.validate().map_err(|e| e.to_string())?;
    manifest.verify_files(root).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    let path = root.join("assets/manifests/official_assets.json");
    std::fs::write(&path, json + "\n").map_err(|e| format!("write {}: {e}", path.display()))?;
    // Sanity: every generated file must be listed; report its hash for logs.
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    println!(
        "manifest {} ({} assets, sha256 {})",
        path.display(),
        manifest.assets.len(),
        &sha256_hex(&bytes)[..12]
    );
    Ok(())
}
