# Asset Pipeline Registry

This file records offline asset tools, AI Skills, generation parameters, and
how their outputs enter the asset library. Tools listed here are not part of
the runtime critical path.

## Pipeline Principles

- Offline tools generate assets deterministically where possible (seed and
  configuration recorded).
- Generated outputs are stored with metadata: source, license, hash, version,
  status.
- UGC assets follow `raw -> scanning -> approved` (client only loads approved).
- AI Skills and offline creative tools never run inside the shipped game
  runtime.

## Implemented M1 Pipeline Tools

All official assets are produced by `tools/mhqs-asset-baker`（纯 Rust，离线构建工具，不参与运行时）：

| Command | Output | Details |
|---|---|---|
| `bake-all --root . --seed 42 --size 512` | 全部官方资产 + 清单 | 依次执行下述步骤 |
| `bake-audio --seed 42 --out assets/official/audio` | 5 个 WAV + `sfx_seeds.json` | Chirrp 风格确定性合成：`chop`/`sizzle`/`serve`/`clink`/`ambience`，48 kHz 单声道 16-bit；每个音效种子 = `base_seed ^ salt`；`sfx_seed_manifest` 记录 schema `mhqs.sfx.v1` |
| `gen-textures --seed 42 --size 512 --out assets/official/kitchen` | 4 套 PBR × 3 图 = 12 个 KTX2 | symbios-texture 风格确定性 CPU 合成：`stove`(铸铁灶)/`wood`(木纹)/`brick`(青砖)/`metal`(拉丝金属)；albedo(sRGB)+normal(线性)+orm(R=AO,G=roughness,B=metallic)；全 mip 链，rayon 并行与串行结果一致 |
| `compress-ktx2 --seed 42 --size 512` | 同上 | 以相同参数重新生成并经 Zstd 超压缩（scheme=2）写入 KTX2（80 字节头 + 24×L 级别索引 + DFD + KVD + 8 字节对齐）|
| `subset-font` | `assets/official/ui/NotoSansSC-subset.otf` + `charset.txt` | 扫描 `crates/mhqs-{game,ui,client,mcp}/src`、`maps/`、`configs/` 中所有非 ASCII 字符 + 可打印 ASCII，调用 `pyftsubset` 裁剪 Noto Sans CJK SC，生成约 15 万字节子集；`MHQS_FONT_SOURCE` 可指定源字体 |
| `manifest` | `assets/manifests/official_assets.json` | schema `mhqs.assets.v1`；登记全部资产 id/kind/path/source/license/seed/description/version/status=approved 与 SHA-256；写盘前执行 `validate()` + `verify_files()` |
| `verify --root .` | 校验结果 | 按清单校验所有文件哈希 |

脚本封装：`scripts/bake_all.sh`、`scripts/bake_audio.sh`、`scripts/gen_textures.sh`、`scripts/ktx2_compress.sh`。

## Runtime Consumption

- 运行时只通过 `mhqs_asset::AssetLibrary` / `AssetManifest::read_approved` 读取 `status == Approved` 的资产，并校验 SHA-256。
- 纹理以 KTX2 容器存入资产目录，运行时 `decode_ktx2` 解码（含 Zstd 超压缩）后上传 wgpu；材质顺序为 albedo/normal/orm + base_color/roughness/metallic/emissive 缩放因子。
- 音效由 `mhqs-audio` 解析 WAV 后构造 kira `StaticSoundData`，按 `sfx`/`ambience` 总线混音；`ambience` 循环播放。
- HUD 字体由 `mhqs-ui`（fontdue）栅格化进 1024×1024 图集，绘制进入 `UiDrawList`。

## Offline Creative Tools (future, not in runtime)

| Tool | Domain | Role | Enters Core? |
|---|---|---|---|
| Rusteria | Texture | Shader-style procedural material scripts | Build/tooling only |
| basisu / ktx2-rw | Texture | 外部 KTX2/Basis 压缩工具（当前由自研 KTX2 编码器覆盖） | Runtime transcode (M2+) |
| sfx-skill, genny, earshot, vss-sound-mcp | Audio | 离线创作工具 | Offline creation only |
| ShaderAgent, feather-texture-lab, dsh-pbr-material | Texture | 离线创作工具 | Offline creation only |

上述工具目前均未接入；若后续接入，必须在此登记版本、种子与产出清单，并保持“不进入运行时关键路径”。
