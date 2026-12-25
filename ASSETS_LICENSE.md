# Asset License Registry

This file records official assets, procedural assets, AI-generated assets, and
user-uploaded assets that are distributed with the project.

## Rules

- Official project assets are released under Apache-2.0, CC-BY 4.0, or CC0-1.0.
- Every asset record must include: asset ID, source (`official`, `procedural`,
  `ai_generated`, `user_upload`), author, license, version, hash, and review
  status.
- AI-generated assets must record the tool, prompt/source reference, and
  license declaration.
- User uploads require a license statement and agreement to the project asset
  license; review and takedown records must remain traceable.
- Assets without verified authorization must not be added.

## Machine-readable source of truth

`assets/manifests/official_assets.json`（schema `mhqs.assets.v1`）由 `mhqs-asset-baker manifest` 生成，逐项记录 `id`、`kind`、`path`、`source`、`license`、`version`、`seed`、`sha256`、`description`、`status`（全部为 `approved`）。`cargo test -p mhqs-asset` 与该清单校验一致；运行时只加载 `approved` 资产并校验哈希。

## M1 official assets

| 资产组 | ID 规则 | 数量 | 来源 / 作者 | 许可 | 生成参数 |
|---|---|---|---|---|---|
| 厨房 PBR 贴图（KTX2，512²，含 mip 与 Zstd 超压缩） | `tex.{stove,wood,brick,metal}.{albedo,normal,orm}` | 12 | `procedural:mhqs-asset-baker/texture_synth`（The Manhan Quanxi Contributors） | Apache-2.0 | `seed=42`（每套 `seed ^ surface.base_seed()`），`size=512` |
| 音效（WAV，48 kHz 单声道 16-bit） | `sfx.{chop,sizzle,serve,clink,ambience}` | 5 | `procedural:mhqs-asset-baker/chirrp`（The Manhan Quanxi Contributors） | Apache-2.0 | `seed=42 ^ salt`，确定性合成 |
| 音效种子清单 | `data.sfx_seeds` | 1 | `procedural:mhqs-asset-baker/chirrp` | Apache-2.0 | schema `mhqs.sfx.v1` |
| HUD 字体子集（OTF，约 15 万字节） | `font.ui` | 1 | Noto Sans CJK SC Regular（Google / Adobe），`pyftsubset` 裁剪 | **OFL-1.1** | 字符集见 `assets/official/ui/charset.txt` |
| 字体许可文本 | `font.ui.license` | 1 | SIL Open Font License 1.1 原文 | OFL-1.1 | `assets/official/ui/OFL.txt` |
| HUD 字符集 | `data.ui_charset` | 1 | `derived:source-charset-scan` | Apache-2.0 | 扫描源码/地图/配置非 ASCII 字符 |
| 官方地图 | `map.basic_kitchen` | 1 | `mhqs:official` | Apache-2.0 | `maps/basic_kitchen.json` |
| 官方配置 | `config.{engine,quality,animation}` | 3 | `mhqs:official` | Apache-2.0 | `configs/*` |

合计 25 项资产（`assets/official/kitchen/`、`assets/official/audio/`、`assets/official/ui/`、`maps/`、`configs/`）。

## Notes

- 以上均为程序化生成或经许可的开源字体；**没有 AI 生成资产**、没有用户上传资产。
- 字体以 OFL-1.1 单独分发，不适用项目 Apache-2.0 许可；`OFL.txt` 随字体一同保存，未使用 Reserved Font Name 作为衍生字体名（文件名为 `NotoSansSC-subset.otf` 仅作说明用途，如后续需要再调整）。
- 新增或替换资产必须更新 `mhqs-asset-baker` 的登记表并重新生成 `official_assets.json`。
