# M2 验收报告

**里程碑**：M2 — 组合菜谱与描述性标签、SQLite 仓储、资产/地图工具化、KTX2 压缩切换  
**状态**：已完成（本地验收通过）  
**日期**：2026-12-25

## 1. 交付内容

| 模块 | 实现要点 |
|---|---|
| mhqs-game | 菜谱风格枚举 `CookingStyle`（清炖/红烧/清蒸/小炒/烩饭）；描述标签分类 `DescriptorCategory`（风味/口感/香气/色泽/场合/自定）与 `RecipeTagGroup`；16 种食材共 48 个标签全部带分类；`RecipeBlueprint` 新增可选自定标签（≤6 个、每个 ≤8 字），校验拒绝数字、百分号、控制字符与「分/星/级/评/榜/排名/最佳/第一/加成/完成度/贡献/概率/奖励/胜/赢/数值」等评分/排名词；生成文本仍无任何数字分数 |
| mhqs-data | `SqliteRepository`（rusqlite 0.41.1 bundled，SQLite 3.54.1）：`schema_migrations` 版本化迁移（v1 基础描述性表、v2 查询索引）、迁移校验和与名称校验、拒绝未知/未来版本；`players`/`recipes`/`rounds` 表仅含描述字段（测试断言无 score/rating/rank/star/achievement 等列）；字段限长与空 ID 校验；菜谱 UPSERT 保留首次烹饪 tick；`RecipeRecord::from_recipe` 转换；文件库重开读取测试 |
| mhqs-client | `SessionConfig.db_path` / CLI `--db <path>` 接入 SQLite；装盘事件自动保存菜谱；新增 `recipes` 脚本命令；状态摘要新增 `recipe.style`/`recipe.tag_groups` 与 `store.{enabled,path,error,recipes}`；持久化失败只记录错误不回滚游戏；无 `--db` 时保持纯内存、确定性输出不变 |
| mhqs-asset | `Ktx2EncodeOptions` 新增 `zstd_level`（1..=22，默认 3）、超压缩开启时校验等级并写入 `mhqs:zstd_level` KVD；`write_pbr_files_with_options` 支持显式压缩选项与元数据；新增压缩开关/等级/像素往返测试 |
| tools/mhqs-asset-baker | 命令新增 `lint`（清单结构/状态/许可、文件存在与 SHA-256、KTX2 解码与 mip 层数/超压缩 scheme、WAV RIFF、字体非空、地图 schema 与 map_id 文件名一致、配置 TOML/JSON 字段、地图/配置登记检查）、`list [--kind] [--json]`、`map-info [--map] [--json]`；`gen-textures`/`compress-ktx2` 新增 `--zstd on\|off`、`--quality fast\|balanced\|max`、`--zstd-level`；`bake-all` 默认 Zstd on / level 3 |
| scripts / CI | 新增 `scripts/lint_assets.sh`、`scripts/smoke_m2.sh`；`gen_textures.sh`/`ktx2_compress.sh` 透传参数；CI 增加 baker `lint` 步骤；README、AGENT_INTERFACE、ASSET_PIPELINE、THIRD_PARTY_NOTICES 更新 |
| 资产重烘焙 | 使用新 KVD（`mhqs:quality`、`mhqs:zstd_level`）重烘焙 12 个 KTX2 与清单；因菜谱/工具新增中文文案，重新裁剪字体子集（517 字符，210,792 字节） |

## 2. 验收对照

| M2 验收要点 | 证据 | 结果 |
|---|---|---|
| 生成保存菜谱重启可读 | `mhqs-data`：`sqlite_roundtrip_persists_across_reopen`（写入→关闭→重开读取，含最早 tick 保留）；`mhqs-client`：`cooked_recipe_persists_and_is_readable_after_restart`（会话 1 完成烹饪并写 SQLite，会话 2 重启读回菜谱）；`scripts/smoke_m2.sh` 两段独立进程验证 | 通过 |
| 标签无数字分数 | 单元测试枚举全部单食材（16）与两两组合（120）：名称/描述/标签无数字、百分号与评分词；标签唯一且与分类组一致；`RecipeBlueprint` 拒绝「满分/五星/第一/最佳/T0/S级/加成/排名」；SQLite 表结构测试断言无评分/排名/完成度列 | 通过 |
| 资产/地图配置可加载 | `baker lint --root .`：`25 asset(s), 12 texture(s) (12 zstd), 5 audio, 1 map(s), 3 config(s)` / `lint ok`；`baker verify --root .`：`verified 25 assets`；`map-info` 输出区域 3、出生点 2、工位 4、交互点 10、餐桌 1（4 座）、道具 8、三视角；客户端会话从清单读取地图与画质/动画配置完成渲染 | 通过 |
| KTX2 压缩切换与加载 | 单元测试：Zstd 开/关、等级 1/3/9 往返像素一致、`mhqs:zstd_level` 写入、非法等级 0/-1/23 拒绝、关闭压缩不写等级；128px 演示：未压缩 1,054,384 字节 vs `--quality max` 341,068 字节（约 68% 减少）；官方 12 个 Zstd KTX2 均通过解码/lint 并用于渲染 | 通过 |
| 回滚与合规 | 每个里程碑单提交打 tag；`cargo deny check` 全绿；新依赖 rusqlite/libsqlite3-sys 许可与公告已审阅并登记 | 通过 |

## 3. 质量门禁

| 项目 | 命令 | 结果 |
|---|---|---|
| 格式 | `cargo fmt --all -- --check` | 通过 |
| 静态检查 | `CARGO_TERM_COLOR=never cargo clippy --workspace --all-targets -- -D warnings` | 通过（0 warning） |
| 测试 | `VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json cargo test --workspace` | **143 passed, 0 failed**（M1 为 128；新增 15 项） |
| 合规 | `cargo deny check` | `advisories ok, bans ok, licenses ok, sources ok` |
| 资产完整性 | `mhqs-asset-baker verify --root .` | `verified 25 assets` |
| 资产/地图/配置 Lint | `mhqs-asset-baker lint --root .` | `lint ok`（25 资产 / 12 KTX2 / 5 音频 / 1 地图 / 3 配置） |
| 持久化冒烟 | `./scripts/smoke_m2.sh` | 首次会话生成 `recipe:cabbage+chicken`（白菜鸡肉清炖，first_cooked_tick=341），重启后 `recipes` 读回 id/名称/食材/标签/描述一致 |
| 渲染与截图 | llvmpipe 软件 Vulkan，1280×720 | 非空白；HUD 显示分类/扁平标签且无缺字（见 `.screenshots/m2_recipe.png`） |
| 确定性 | `quality_switching_and_deterministic_replay` | 两次全新会话输出/指纹/摘要一致（含 `store` 字段） |

### 截图

- `.screenshots/m2_recipe.png`：装盘上菜后的第三人称画面，HUD 展示新成菜品「白菜鸡肉清炖」及描述标签（`清甜、脆嫩、爽口、鲜嫩、醇香、家常、清爽、宴席…`），字体子集已包含新增文案。

## 4. 验证过程中修复的问题

1. **`libsqlite3-sys 0.30` 安全公告（RUSTSEC-2026-0459 / CVE-2026-119375）**：rusqlite 0.32 捆绑的 SQLite 3.53.2 存在恶意 `-wal` 文件导致未初始化页缓存返回的漏洞；升级到 `rusqlite 0.41.1` + `libsqlite3-sys 0.39.1`（SQLite 3.54.1）后 `cargo deny check` 恢复全绿，API 与本项目用法完全兼容。
2. **菜谱标签组与扁平标签一致性**：扁平 `tags` 必须等于分类组内容的无重复并集且组按类别稳定排序，新增断言覆盖全部单/双食材组合。
3. **SQLite 字段检查误报**：`started_tick` 含子串 `star`，评分列检查改为按 `_` 分词精确匹配，避免把普通时间字段误判为星级/排名列。
4. **字体子集缺字风险**：新增菜谱/工具中文文案后重跑 `bake-all`，字体子集由旧字符集扩展到 517 字符，截图确认无豆腐块。
5. **KTX2 元数据变更导致资产哈希变化**：KVD 新增 `mhqs:zstd_level`/`mhqs:quality` 后重新烘焙全部 KTX2 并重写清单，`verify`/`lint` 均通过。

## 5. 已知限制与后续

- 远端 GitHub 仓库创建/推送与此前的凭据阻塞仍在；M4 的 GitHub Pages 部署仍需先解决凭据或改用其他发布通道。
- SQLite 当前仅承载 players/recipes/rounds 三张描述性表与 MVP 迁移；账号令牌、资产审核、举报、房间持久化等表在 M3/M4 落地。
- `compress-ktx2` 仍是「按种子重新生成并编码」的确定性离线流程，不直接读取已有 KTX2 做二次转码；运行时解码同时支持 Zstd 与未压缩产出。
- KTX2 压缩档只影响资产体积与解码路径，不影响像素结果；渲染画质档（low/medium/high）沿用 M1 的 `configs/quality.toml` 开关。
- MCP 会话保持无状态内存模式（`db_path = None`），不写用户数据库。
