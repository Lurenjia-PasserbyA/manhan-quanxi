// SPDX-License-Identifier: Apache-2.0
//! Offline asset baker: deterministic procedural audio (Chirrp) and PBR
//! texture synthesis (symbios-texture), KTX2 encoding, UI font subsetting,
//! official asset manifest generation, and asset/map/config lint tooling.
//! Never part of the runtime critical path.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use mhqs_asset::audio_synth::{sfx_seed_manifest, write_sfx_files, SFX_PRESETS};
use mhqs_asset::texture_synth::{generate_pbr_set, write_pbr_files_with_options, SurfaceKind};
use mhqs_asset::{
    decode_ktx2, sha256_hex, AssetKind, AssetManifest, AssetMetadata, AssetStatus,
    Ktx2EncodeOptions, DEFAULT_ZSTD_LEVEL, ZSTD_LEVEL_MAX, ZSTD_LEVEL_MIN,
};
use mhqs_scene::MapDefinition;

const FONT_SOURCE: &str = "/usr/share/fonts/opentype/noto-cjk-otf/NotoSansCJKsc-Regular.otf";
const FONT_REL: &str = "assets/official/ui/NotoSansSC-subset.otf";
const CHARSET_REL: &str = "assets/official/ui/charset.txt";
const MANIFEST_REL: &str = "assets/manifests/official_assets.json";
const ASSET_KINDS: [&str; 9] = [
    "texture",
    "normal_map",
    "orm_map",
    "audio",
    "model",
    "ui",
    "map",
    "config",
    "other",
];
const KNOWN_LICENSES: [&str; 4] = ["Apache-2.0", "OFL-1.1", "CC-BY-4.0", "CC0-1.0"];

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
            let options = compression_options(args)?;
            bake_all(&root, seed, size, &options)?;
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
            let options = compression_options(args)?;
            let out = arg_value(args, "--out")
                .map(PathBuf::from)
                .unwrap_or_else(|| root.join("assets/official/kitchen"));
            gen_textures(&out, seed, size, &options)?;
        }
        "compress-ktx2" => {
            // Textures are encoded to KTX2 during synthesis; this command
            // re-encodes the output folder with selectable compression options
            // (`--zstd on/off`, `--quality fast|balanced|max`, `--zstd-level N`).
            let options = compression_options(args)?;
            let out = arg_value(args, "--output")
                .or_else(|| arg_value(args, "--out"))
                .map(PathBuf::from)
                .unwrap_or_else(|| root.join("assets/official/kitchen"));
            gen_textures(&out, seed, size, &options)?;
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
            let manifest = load_manifest(&root)?;
            manifest.verify_files(&root).map_err(|e| e.to_string())?;
            manifest.validate().map_err(|e| e.to_string())?;
            println!("verified {} assets", manifest.assets.len());
        }
        "lint" => {
            let summary = lint_root(&root);
            if has_flag(args, "--json") {
                let json = serde_json::to_string_pretty(&summary.to_json())
                    .map_err(|e| format!("failed to encode lint JSON: {e}"))?;
                println!("{json}");
            } else {
                for issue in &summary.issues {
                    eprintln!("lint: {issue}");
                }
                println!(
                    "lint: {} asset(s), {} texture(s) ({} zstd), {} audio, {} map(s), {} config(s)",
                    summary.assets,
                    summary.textures,
                    summary.compressed_textures,
                    summary.audio,
                    summary.maps,
                    summary.configs
                );
                if summary.issues.is_empty() {
                    println!("lint ok");
                }
            }
            if !summary.issues.is_empty() {
                return Err(format!("{} lint issue(s) found", summary.issues.len()));
            }
        }
        "list" => {
            let manifest = load_manifest(&root)?;
            manifest.validate().map_err(|e| e.to_string())?;
            let filter = arg_value(args, "--kind");
            if let Some(kind) = &filter {
                if !ASSET_KINDS.contains(&kind.as_str()) {
                    return Err(format!(
                        "unknown kind `{kind}` (allowed: {})",
                        ASSET_KINDS.join(", ")
                    ));
                }
            }
            let selected: Vec<&AssetMetadata> = manifest
                .assets
                .iter()
                .filter(|asset| {
                    filter
                        .as_ref()
                        .is_none_or(|kind| asset.kind.as_str() == kind.as_str())
                })
                .collect();
            if has_flag(args, "--json") {
                let json = serde_json::to_string_pretty(&serde_json::json!({
                    "schema": manifest.schema,
                    "count": selected.len(),
                    "assets": selected,
                }))
                .map_err(|e| format!("failed to encode list JSON: {e}"))?;
                println!("{json}");
            } else {
                for asset in &selected {
                    let bytes = std::fs::metadata(root.join(&asset.path))
                        .map(|meta| meta.len())
                        .unwrap_or(0);
                    println!(
                        "{:<24} {:<10} {:<9} {:<10} {:>8}  {}  {}",
                        asset.id,
                        asset.kind.as_str(),
                        asset.status.as_str(),
                        asset.license,
                        bytes,
                        asset.path,
                        &asset.sha256[..12]
                    );
                }
                println!("{} asset(s)", selected.len());
            }
        }
        "map-info" => {
            let map_rel =
                arg_value(args, "--map").unwrap_or_else(|| "maps/basic_kitchen.json".to_string());
            let map_path = if Path::new(&map_rel).is_absolute() {
                PathBuf::from(&map_rel)
            } else {
                root.join(&map_rel)
            };
            let map = MapDefinition::load(&map_path).map_err(|e| e.to_string())?;
            if has_flag(args, "--json") {
                let json = serde_json::to_string_pretty(&map_info_json(&map))
                    .map_err(|e| format!("failed to encode map JSON: {e}"))?;
                println!("{json}");
            } else {
                print!("{}", map_info_text(&map));
            }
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
         compress-ktx2   re-encode KTX2 output with selectable compression\n  \
         subset-font     build UI charset and subset the CJK font\n  \
         manifest        regenerate assets/manifests/official_assets.json\n  \
         verify          verify manifest hashes\n  \
         lint            validate manifest, assets, maps and configs\n  \
         list            list manifest assets (optional --kind, --json)\n  \
         map-info        print a map summary (--map, --json)\n\n\
         options:\n  \
         --root <dir>          repository root (default .)\n  \
         --seed <u64>          base seed (default 42)\n  \
         --size <u32>          texture size in pixels (default 512)\n  \
         --out <dir>           output directory for bake-audio/gen-textures/compress-ktx2\n  \
         --zstd <on|off>       toggle Zstd KTX2 supercompression (default on)\n  \
         --no-zstd             shorthand for --zstd off\n  \
         --quality <tier>      compression quality fast|balanced|max (default balanced)\n  \
         --zstd-level <1..22>  explicit Zstd level (overrides --quality)\n  \
         --kind <kind>         filter for `list`\n  \
         --map <path>          map file for `map-info` (default maps/basic_kitchen.json)\n  \
         --json                machine-readable output for lint/list/map-info"
    );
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

fn zstd_enabled(args: &[String]) -> Result<bool, String> {
    if has_flag(args, "--no-zstd") {
        return Ok(false);
    }
    match arg_value(args, "--zstd") {
        None => Ok(true),
        Some(raw) => match raw.to_ascii_lowercase().as_str() {
            "on" | "true" | "1" | "yes" => Ok(true),
            "off" | "false" | "0" | "no" => Ok(false),
            other => Err(format!("invalid --zstd value `{other}` (expected on|off)")),
        },
    }
}

fn compression_options(args: &[String]) -> Result<Ktx2EncodeOptions, String> {
    let zstd_supercompress = zstd_enabled(args)?;
    let quality = arg_value(args, "--quality").unwrap_or_else(|| "balanced".to_string());
    let quality_level = match quality.as_str() {
        "fast" => 1,
        "balanced" => DEFAULT_ZSTD_LEVEL,
        "max" => 12,
        other => {
            return Err(format!(
                "unknown compression quality `{other}` (allowed: fast, balanced, max)"
            ))
        }
    };
    let explicit_level = match arg_value(args, "--zstd-level") {
        Some(raw) => Some(
            raw.parse::<i32>()
                .map_err(|_| format!("invalid --zstd-level `{raw}`: expected 1..=22"))?,
        ),
        None => None,
    };
    if let Some(level) = explicit_level {
        if !(ZSTD_LEVEL_MIN..=ZSTD_LEVEL_MAX).contains(&level) {
            return Err(format!(
                "zstd level {level} is out of range {ZSTD_LEVEL_MIN}..={ZSTD_LEVEL_MAX}"
            ));
        }
    }
    let zstd_level = explicit_level.unwrap_or(quality_level);
    Ok(Ktx2EncodeOptions {
        writer: "mhqs-asset-baker".to_string(),
        zstd_supercompress,
        zstd_level,
        kvd: vec![("mhqs:quality".to_string(), quality)],
    })
}

fn gen_textures(
    out_dir: &Path,
    seed: u64,
    size: u32,
    options: &Ktx2EncodeOptions,
) -> Result<(), String> {
    if size == 0 || !size.is_power_of_two() || size > 2048 {
        return Err(format!(
            "texture size must be a power of two between 1 and 2048, got {size}"
        ));
    }
    for surface in SurfaceKind::ALL {
        let set = generate_pbr_set(surface, size, seed);
        let paths =
            write_pbr_files_with_options(&set, out_dir, options).map_err(|e| e.to_string())?;
        for path in paths {
            println!("wrote {}", path.display());
        }
    }
    let compression = if options.zstd_supercompress {
        format!("zstd level {}", options.zstd_level)
    } else {
        "uncompressed".to_string()
    };
    println!(
        "encoded {} PBR sets ({compression}) in {}",
        SurfaceKind::ALL.len(),
        out_dir.display()
    );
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

fn bake_all(root: &Path, seed: u64, size: u32, options: &Ktx2EncodeOptions) -> Result<(), String> {
    let audio_dir = root.join("assets/official/audio");
    write_sfx_files(&audio_dir, seed).map_err(|e| e.to_string())?;
    println!(
        "baked {} sound effects in {}",
        SFX_PRESETS.len(),
        audio_dir.display()
    );

    let tex_dir = root.join("assets/official/kitchen");
    gen_textures(&tex_dir, seed, size, options)?;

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
    println!("wrote {MANIFEST_REL}");
    Ok(())
}

fn load_manifest(root: &Path) -> Result<AssetManifest, String> {
    let path = root.join(MANIFEST_REL);
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("bad manifest: {e}"))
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
    add(
        "map.banquet_hall",
        AssetKind::Map,
        "maps/banquet_hall.json",
        "mhqs:official",
        apache,
        None,
        Some("长街宴宴会厅分区地图（多区域/多主题/路人氛围）"),
    )?;
    for (id, rel, desc) in [
        ("config.engine", "configs/engine.toml", "引擎配置"),
        ("config.quality", "configs/quality.toml", "画质档配置"),
        (
            "config.animation",
            "configs/animation.json",
            "动画状态机配置",
        ),
        (
            "config.festivals",
            "configs/festivals.json",
            "节日外观配置（无数值加成）",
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
    let path = root.join(MANIFEST_REL);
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

#[derive(Debug, Default)]
struct LintSummary {
    assets: usize,
    textures: usize,
    compressed_textures: usize,
    audio: usize,
    maps: usize,
    configs: usize,
    issues: Vec<String>,
}

impl LintSummary {
    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "ok": self.issues.is_empty(),
            "assets": self.assets,
            "textures": self.textures,
            "compressed_textures": self.compressed_textures,
            "audio": self.audio,
            "maps": self.maps,
            "configs": self.configs,
            "issues": self.issues,
        })
    }
}

fn lint_root(root: &Path) -> LintSummary {
    let mut summary = LintSummary::default();
    let manifest_path = root.join(MANIFEST_REL);
    let text = match std::fs::read_to_string(&manifest_path) {
        Ok(text) => text,
        Err(err) => {
            summary.issues.push(format!(
                "failed to read manifest `{}`: {err}",
                manifest_path.display()
            ));
            return summary;
        }
    };
    let manifest: AssetManifest = match serde_json::from_str(&text) {
        Ok(manifest) => manifest,
        Err(err) => {
            summary
                .issues
                .push(format!("failed to parse manifest JSON: {err}"));
            return summary;
        }
    };
    if let Err(err) = manifest.validate() {
        summary.issues.push(err.to_string());
    }
    summary.assets = manifest.assets.len();

    let mut seen_paths: HashMap<String, String> = HashMap::new();
    let mut manifest_paths: HashSet<String> = HashSet::new();
    for asset in &manifest.assets {
        if let Some(previous) = seen_paths.insert(asset.path.clone(), asset.id.clone()) {
            summary.issues.push(format!(
                "assets `{previous}` and `{}` share path `{}`",
                asset.id, asset.path
            ));
        }
        manifest_paths.insert(asset.path.clone());
        if asset.status != AssetStatus::Approved {
            summary.issues.push(format!(
                "asset `{}` has status `{}` (official manifest must only contain approved assets)",
                asset.id,
                asset.status.as_str()
            ));
        }
        if !KNOWN_LICENSES.contains(&asset.license.as_str()) {
            summary.issues.push(format!(
                "asset `{}` has unrecognised license `{}`",
                asset.id, asset.license
            ));
        }
        let full = root.join(&asset.path);
        let bytes = match std::fs::read(&full) {
            Ok(bytes) => bytes,
            Err(err) => {
                summary.issues.push(format!(
                    "asset `{}` is missing/unreadable at `{}`: {err}",
                    asset.id, asset.path
                ));
                continue;
            }
        };
        let actual = sha256_hex(&bytes);
        if actual != asset.sha256 {
            summary.issues.push(format!(
                "asset `{}` hash mismatch: expected {}, got {}",
                asset.id, asset.sha256, actual
            ));
        }
        match asset.kind {
            AssetKind::Texture | AssetKind::NormalMap | AssetKind::OrmMap => {
                summary.textures += 1;
                if !asset.path.ends_with(".ktx2") {
                    summary.issues.push(format!(
                        "texture asset `{}` must be a .ktx2 file, got `{}`",
                        asset.id, asset.path
                    ));
                    continue;
                }
                match decode_ktx2(&bytes) {
                    Ok(texture) => {
                        if !texture.width.is_power_of_two() || !texture.height.is_power_of_two() {
                            summary.issues.push(format!(
                                "texture `{}` dimensions {}x{} are not powers of two",
                                asset.id, texture.width, texture.height
                            ));
                        }
                        let expected_levels =
                            texture.width.max(texture.height).trailing_zeros() as usize + 1;
                        if texture.levels.len() != expected_levels {
                            summary.issues.push(format!(
                                "texture `{}` has {} mip levels, expected {expected_levels}",
                                asset.id,
                                texture.levels.len()
                            ));
                        }
                        if let Some(first) = texture.levels.first() {
                            let expected = (texture.width as usize) * (texture.height as usize) * 4;
                            if first.len() != expected {
                                summary.issues.push(format!(
                                    "texture `{}` base level is {} bytes, expected {expected}",
                                    asset.id,
                                    first.len()
                                ));
                            }
                        }
                        if bytes.len() >= 48 {
                            let scheme =
                                u32::from_le_bytes([bytes[44], bytes[45], bytes[46], bytes[47]]);
                            match scheme {
                                0 => {}
                                2 => summary.compressed_textures += 1,
                                other => summary.issues.push(format!(
                                    "texture `{}` uses unknown supercompression scheme {other}",
                                    asset.id
                                )),
                            }
                        } else {
                            summary.issues.push(format!(
                                "texture `{}` is too short to contain a KTX2 header",
                                asset.id
                            ));
                        }
                    }
                    Err(err) => summary
                        .issues
                        .push(format!("texture `{}` failed KTX2 decode: {err}", asset.id)),
                }
            }
            AssetKind::Audio => {
                summary.audio += 1;
                if !asset.path.ends_with(".wav") {
                    summary.issues.push(format!(
                        "audio asset `{}` must be a .wav file, got `{}`",
                        asset.id, asset.path
                    ));
                } else if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
                    summary.issues.push(format!(
                        "audio asset `{}` is not a RIFF/WAVE file",
                        asset.id
                    ));
                }
            }
            AssetKind::Map => match MapDefinition::load(&full) {
                Ok(map) => {
                    if Path::new(&asset.path).file_stem().and_then(|s| s.to_str())
                        != Some(map.map_id.as_str())
                    {
                        summary.issues.push(format!(
                            "map asset `{}` file name does not match map_id `{}`",
                            asset.id, map.map_id
                        ));
                    }
                }
                Err(err) => summary
                    .issues
                    .push(format!("map asset `{}` failed validation: {err}", asset.id)),
            },
            AssetKind::Config => lint_config_file(&asset.path, &full, &mut summary.issues),
            AssetKind::Ui | AssetKind::Model => {
                if bytes.is_empty() {
                    summary
                        .issues
                        .push(format!("asset `{}` is empty", asset.id));
                }
            }
            AssetKind::Other => {
                if bytes.is_empty() {
                    summary
                        .issues
                        .push(format!("asset `{}` is empty", asset.id));
                }
            }
        }
    }

    scan_maps(root, &manifest_paths, &mut summary);
    scan_configs(root, &manifest_paths, &mut summary);
    summary
}

fn scan_maps(root: &Path, manifest_paths: &HashSet<String>, summary: &mut LintSummary) {
    let dir = root.join("maps");
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(err) => {
            summary.issues.push(format!(
                "maps directory `{}` is unreadable: {err}",
                dir.display()
            ));
            return;
        }
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    files.sort();
    for path in files {
        summary.maps += 1;
        let rel = format!(
            "maps/{}",
            path.file_name().unwrap_or_default().to_string_lossy()
        );
        if !manifest_paths.contains(&rel) {
            summary
                .issues
                .push(format!("map file `{rel}` is not registered in manifest"));
            if let Err(err) = MapDefinition::load(&path) {
                summary
                    .issues
                    .push(format!("map `{rel}` failed validation: {err}"));
            }
        }
    }
}

fn scan_configs(root: &Path, manifest_paths: &HashSet<String>, summary: &mut LintSummary) {
    let dir = root.join("configs");
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(err) => {
            summary.issues.push(format!(
                "configs directory `{}` is unreadable: {err}",
                dir.display()
            ));
            return;
        }
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();
    files.sort();
    for path in files {
        summary.configs += 1;
        let rel = format!(
            "configs/{}",
            path.file_name().unwrap_or_default().to_string_lossy()
        );
        if !manifest_paths.contains(&rel) {
            summary
                .issues
                .push(format!("config file `{rel}` is not registered in manifest"));
            lint_config_file(&rel, &path, &mut summary.issues);
        }
    }
}

fn lint_config_file(rel: &str, path: &Path, issues: &mut Vec<String>) {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    match ext {
        "toml" => {
            let parsed = std::fs::read_to_string(path)
                .map_err(|e| e.to_string())
                .and_then(|text| toml::from_str::<toml::Value>(&text).map_err(|e| e.to_string()));
            match parsed {
                Ok(value) => {
                    if rel.ends_with("quality.toml") {
                        validate_quality_toml(rel, &value, issues);
                    }
                    if rel.ends_with("engine.toml") {
                        for section in ["engine", "window"] {
                            if value.get(section).and_then(|v| v.as_table()).is_none() {
                                issues
                                    .push(format!("config `{rel}` is missing section [{section}]"));
                            }
                        }
                    }
                }
                Err(err) => issues.push(format!("config `{rel}` failed to parse TOML: {err}")),
            }
        }
        "json" => {
            let parsed = std::fs::read_to_string(path)
                .map_err(|e| e.to_string())
                .and_then(|text| {
                    serde_json::from_str::<serde_json::Value>(&text).map_err(|e| e.to_string())
                });
            match parsed {
                Ok(value) => {
                    if rel.ends_with("animation.json") {
                        for key in ["schema", "initial", "states", "transitions"] {
                            if value.get(key).is_none() {
                                issues.push(format!("config `{rel}` is missing field `{key}`"));
                            }
                        }
                    }
                    if rel.ends_with("festivals.json") {
                        validate_festivals_json(rel, &value, issues);
                    }
                }
                Err(err) => issues.push(format!("config `{rel}` failed to parse JSON: {err}")),
            }
        }
        other => issues.push(format!(
            "config `{rel}` has unsupported extension `{other}`"
        )),
    }
}

fn validate_festivals_json(rel: &str, value: &serde_json::Value, issues: &mut Vec<String>) {
    if value.get("schema").and_then(|v| v.as_str()) != Some("mhqs.festivals.v1") {
        issues.push(format!(
            "config `{rel}` must use schema `mhqs.festivals.v1`"
        ));
    }
    let Some(festivals) = value.get("festivals").and_then(|v| v.as_array()) else {
        issues.push(format!("config `{rel}` is missing `festivals` array"));
        return;
    };
    if festivals.is_empty() {
        issues.push(format!("config `{rel}` has no festivals"));
    }
    let banned = ["bonus", "score", "rating", "gacha", "reward", "price"];
    let mut seen = HashSet::new();
    for (index, festival) in festivals.iter().enumerate() {
        let Some(object) = festival.as_object() else {
            issues.push(format!(
                "config `{rel}` festivals[{index}] must be an object"
            ));
            continue;
        };
        for key in object.keys() {
            let lower = key.to_ascii_lowercase();
            if let Some(word) = banned.iter().find(|word| lower.contains(**word)) {
                issues.push(format!(
                    "config `{rel}` festivals[{index}] uses forbidden numeric-bonus key `{key}` ({word})"
                ));
            }
        }
        for field in [
            "festival_id",
            "name",
            "theme_color",
            "asset_pack",
            "ui_theme",
            "bgm_ref",
            "map_overlay",
        ] {
            match object.get(field).and_then(|v| v.as_str()) {
                Some(text) if !text.trim().is_empty() => {}
                _ => issues.push(format!(
                    "config `{rel}` festivals[{index}] missing non-empty `{field}`"
                )),
            }
        }
        let starts = object.get("starts_at_ms").and_then(|v| v.as_u64());
        let ends = object.get("ends_at_ms").and_then(|v| v.as_u64());
        match (starts, ends) {
            (Some(starts), Some(ends)) if ends > starts => {}
            _ => issues.push(format!(
                "config `{rel}` festivals[{index}] must have ends_at_ms > starts_at_ms"
            )),
        }
        if let Some(id) = object.get("festival_id").and_then(|v| v.as_str()) {
            if !seen.insert(id.to_string()) {
                issues.push(format!("config `{rel}` duplicate festival_id `{id}`"));
            }
        }
    }
}

fn validate_quality_toml(rel: &str, value: &toml::Value, issues: &mut Vec<String>) {
    let tier_fields = [
        "shadows",
        "shadow_cascades",
        "shadow_pcf",
        "ssao",
        "bloom",
        "motion_blur",
        "fog",
        "taa",
    ];
    let default = value.get("default").and_then(|v| v.as_str());
    match default {
        Some(tier) if ["low", "medium", "high"].contains(&tier) => {}
        Some(other) => issues.push(format!(
            "config `{rel}` default tier `{other}` is not low/medium/high"
        )),
        None => issues.push(format!("config `{rel}` is missing string `default`")),
    }
    for tier in ["low", "medium", "high"] {
        let Some(table) = value.get(tier).and_then(|v| v.as_table()) else {
            issues.push(format!("config `{rel}` is missing table [{tier}]"));
            continue;
        };
        for field in tier_fields {
            if !table.contains_key(field) {
                issues.push(format!("config `{rel}` [{tier}] is missing `{field}`"));
            }
        }
    }
}

fn map_info_json(map: &MapDefinition) -> serde_json::Value {
    serde_json::json!({
        "schema": map.schema,
        "map_id": map.map_id,
        "name": map.name,
        "theme_id": map.theme_id,
        "allowed_themes": map.available_themes(),
        "room": {"min": map.room.min, "max": map.room.max},
        "regions": map.regions.iter().map(|r| serde_json::json!({"id": r.id, "kind": r.kind})).collect::<Vec<_>>(),
        "spawn_points": map.spawn_points.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
        "workstations": map.workstations.iter().map(|w| serde_json::json!({"id": w.id, "kind": w.kind})).collect::<Vec<_>>(),
        "interaction_points": map.interaction_points.iter().map(|p| serde_json::json!({"id": p.id, "kind": p.kind, "radius": p.radius, "target_id": p.target_id})).collect::<Vec<_>>(),
        "banquet_tables": map.banquet_tables.iter().map(|t| serde_json::json!({
            "id": t.id,
            "radius": t.radius,
            "seats": t.seats.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "props": map.props.iter().map(|p| serde_json::json!({"kind": p.kind, "position": p.position})).collect::<Vec<_>>(),
        "ambient_spawns": map.ambient_spawns.iter().map(|s| serde_json::json!({"id": s.id, "kind": s.kind})).collect::<Vec<_>>(),
        "allowed_views": map.allowed_views,
        "default_view": map.default_view,
    })
}

fn map_info_text(map: &MapDefinition) -> String {
    let join_ids = |ids: Vec<&str>| {
        if ids.is_empty() {
            "-".to_string()
        } else {
            ids.join(", ")
        }
    };
    let mut out = String::new();
    out.push_str(&format!(
        "map {} 「{}」 (schema {}, theme {})\n",
        map.map_id, map.name, map.schema, map.theme_id
    ));
    out.push_str(&format!(
        "  themes: {} (default {})\n",
        map.available_themes().join(", "),
        map.theme_id
    ));
    out.push_str(&format!(
        "  room: {:?} .. {:?}\n",
        map.room.min, map.room.max
    ));
    out.push_str(&format!(
        "  regions ({}): {}\n",
        map.regions.len(),
        join_ids(map.regions.iter().map(|r| r.kind.as_str()).collect())
    ));
    out.push_str(&format!(
        "  spawn_points ({}): {}\n",
        map.spawn_points.len(),
        join_ids(map.spawn_points.iter().map(|s| s.id.as_str()).collect())
    ));
    out.push_str(&format!(
        "  workstations ({}): {}\n",
        map.workstations.len(),
        join_ids(map.workstations.iter().map(|w| w.kind.as_str()).collect())
    ));
    out.push_str(&format!(
        "  interaction_points: {}\n",
        map.interaction_points.len()
    ));
    out.push_str(&format!("  ambient_spawns: {}\n", map.ambient_spawns.len()));
    let seats: usize = map.banquet_tables.iter().map(|t| t.seats.len()).sum();
    out.push_str(&format!(
        "  banquet_tables ({}), seats: {}\n",
        map.banquet_tables.len(),
        seats
    ));
    out.push_str(&format!("  props: {}\n", map.props.len()));
    out.push_str(&format!(
        "  views: {} (default {})\n",
        map.allowed_views_fmt(),
        map.default_view
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn repository_assets_pass_lint() {
        let summary = lint_root(&repo_root());
        assert!(
            summary.issues.is_empty(),
            "lint issues: {:?}",
            summary.issues
        );
        assert!(summary.assets >= 25);
        assert!(summary.textures >= 12);
        assert_eq!(summary.audio, 5);
        assert_eq!(summary.maps, 2);
        assert_eq!(summary.configs, 4);
    }

    #[test]
    fn lint_reports_missing_files_and_bad_maps() {
        let dir = std::env::temp_dir().join(format!("mhqs-baker-lint-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("assets/manifests")).unwrap();
        let mut manifest = AssetManifest::new("test");
        manifest.push(AssetMetadata {
            id: "tex.missing.albedo".into(),
            kind: AssetKind::Texture,
            path: "assets/official/kitchen/missing_albedo.ktx2".into(),
            source: "test".into(),
            license: "Apache-2.0".into(),
            sha256: "0".repeat(64),
            status: AssetStatus::Approved,
            version: 1,
            seed: None,
            description: None,
        });
        std::fs::write(
            dir.join(MANIFEST_REL),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("maps")).unwrap();
        std::fs::write(dir.join("maps/broken.json"), r#"{"schema":"mhqs.map.v0"}"#).unwrap();
        let summary = lint_root(&dir);
        assert!(
            summary
                .issues
                .iter()
                .any(|issue| issue.contains("missing/unreadable")),
            "{:?}",
            summary.issues
        );
        assert!(
            summary
                .issues
                .iter()
                .any(|issue| issue.contains("broken.json")),
            "{:?}",
            summary.issues
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
