# 满汉全席 (Manhan Quanxi)

多人 3D UGC 烹饪经营游戏，纯自由集体宴席：一起做宴席、一起开席、一起吃、一起整活。

- 许可：Apache License 2.0（见 [LICENSE](LICENSE)），字体子集为 SIL OFL 1.1（见 [assets/official/ui/OFL.txt](assets/official/ui/OFL.txt)）
- 架构：[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
- M1 计划：[docs/M1_PLAN.md](docs/M1_PLAN.md) · M1 验收报告：[docs/M1_REPORT.md](docs/M1_REPORT.md)
- M2 验收报告：[docs/M2_REPORT.md](docs/M2_REPORT.md)
- M3 验收报告：[docs/M3_REPORT.md](docs/M3_REPORT.md)
- M4 验收报告：[docs/M4_REPORT.md](docs/M4_REPORT.md)
- M5 验收报告：[docs/M5_REPORT.md](docs/M5_REPORT.md)
- 网页演示（wasm）：<https://lurenjia-passerbya.github.io/manhan-quanxi/>
- Agent 接口：[AGENT_INTERFACE.md](AGENT_INTERFACE.md)
- 资产管线：[ASSET_PIPELINE.md](ASSET_PIPELINE.md) · 资产许可：[ASSETS_LICENSE.md](ASSETS_LICENSE.md) · 第三方声明：[THIRD_PARTY_NOTICES](THIRD_PARTY_NOTICES)

## 项目红线

- 无评分、无评审 NPC、无米其林星级、无结算、无结局、无排名、无排行榜。
- 无完成度条、无氛围值公式、无贡献度数值、无成就数值。
- 无节日/菜谱数值加成、无概率抽取、无真实支付。
- 客户端不可信；服务端权威校验合法性；未审核资产不下发。

## 当前状态

**M5 已完成：一键部署、健康检查/指标、脱敏结构化日志、备份与恢复演练、100 人回归、开源发布合规与 Agent 工作流完善（M1–M5 全部完成）。**

- 核心：固定 30 Hz 整数纳秒时钟、确定性 ECS/调度/对象池、xoshiro256** RNG。
- 场景与物理：地图 schema `mhqs.map.v1`（新增可选 `allowed_themes`）、AOI 栅格、AABB/扫掠滑墙碰撞、射线与触发区。
- 渲染（wgpu 0.20，自研）：前向 PBR（GGX/法线/ORM）、方向光 + 2 级 CSM + PCF、最多 4 点光、SSAO 近似、雾、动态模糊、Bloom、ACES、暗角、HUD overlay；无头与窗口双路径。
- 资产：4 套程序化厨房 PBR（stove/wood/brick/metal，各 albedo/normal/orm）+ 5 个 WAV 音效（chop/sizzle/serve/clink/ambience）+ Noto Sans SC 子集字体，全部经 `tools/mhqs-asset-baker` 确定性烘焙并登记在 `assets/manifests/official_assets.json`（SHA-256 校验，仅 `approved` 可读）。
- 玩法（M1 基线）：取料 → 切配 → 下锅 → 装盘 → 上桌 → 入席 → 举杯 完整闭环；16 种食材，1–4 种组合生成描述性菜谱（无任何数值评分）；状态指纹可重放。
- 菜谱与标签（M2）：固定风格规则（清炖/红烧/清蒸/小炒/烩饭）+ 分类描述标签组（风味/口感/香气/色泽/场合/自定），自定标签校验禁止数字、百分号与评分/排名词；无数字分数、无加成、无概率。
- 持久化（M2）：`mhqs-data` SQLite 仓储（rusqlite bundled；版本化迁移与校验和检测、仅描述性表结构），客户端 `--db <path>` 在装盘时自动保存菜谱，重启后通过 `recipes` 命令或状态摘要读取。
- 资产与地图工具（M2）：baker 新增 `lint`、`list`（按 kind 过滤/JSON）、`map-info`（地图摘要，含主题列表）；KTX2 支持 `--zstd on|off`、`--quality fast|balanced|max`、`--zstd-level`。
- 权威联机（M3）：`mhqs-game::room` 多厨师权威模拟（移动步长/输入序号/交互距离/座位占用/皮肤/主题/视角/宴席冷却/重连窗口/过期清理）；`mhqs-server` tokio TCP 服务器（30 Hz tick、20 Hz 快照、hello 握手、输入 60/s 与交互 10/s 限流、广播快照/状态/氛围事件）；`mhqs-net::NetClient` 异步 TCP 客户端；`mhqs-protocol` 完整房间消息与错误码；`examples/room_demo` 8 客户端联机演示。
- 角色与动画：12 骨骼人形骨架、5 个程序化动画（idle/walk/cook/serve/sit）、状态机交叉淡入（`configs/animation.json`）。
- 视角：第一人称（隐藏自身模型避免自遮挡）、第三人称（相机防穿墙）、俯视等距（可旋转缩放）。
- 交互：WASD/方向键移动、E/Space 交互、R/Q 切换食材、Tab 与 1/2/3 切视角、G 切画质、F 调试、Esc 退出。
- 音频：kira 0.9 播放烘焙 WAV（main/sfx/ambience 总线），无设备时静音降级并记录日志。
- 工具：`mhqs-asset-baker`、`mhqs-mcp`（stdio JSON-RPC：`scene_run`/`screenshot`/`assert_entity`/`assert_screen_nonblank`/`replay_hash`/`audio_describe`）、`mhqs-testkit`。
- 100 人扩展（M4）：`RoomSim` 上限 100 人；大房阈值（默认 12 人）以上启用每客户端 AOI（半径 4m、上限 150 实体）+ 增量 `DeltaSnapshot`，快照频率降至 15 Hz；`ServerMetrics` 记录 tick/快照 p95 与历史峰值；`QualityAdvice` 给出低/中/高档与 wasm/WebGL 限制（关模糊/MSAA、阴影降档）；`scale_100` 实测 tick p95 0.086 ms、快照 p95 325 B、平均 38.75 kbps。
- UGC 审核门（M4）：迁移 v3 新增 assets/review_tasks/reports/collection_records；格式白名单 PNG/JPEG/KTX2、16 KiB 上限、SHA-256 去重、风险标记扫描；流程 raw → scan → pending_review → approve/reject → takedown；仅 `approved` 进入清单与下发；举报落表不自动下架；上传 3 次/10 分钟、举报 5 次/分钟限流。
- 节日与内容（M4）：`configs/festivals.json` 6 个节日（仅外观配置，lint 禁止数值加成/概率/价格词），服务器时钟判定 active/upcoming；`maps/banquet_hall.json` 8 分区、18 桌 × 6 座、65 出生点、48 路人生成点；`AmbientSim` 确定性路人反应（开席/共食/举杯/庆祝/散席）；`CollectionBook` 参与型收集（菜谱/皮肤/地图/节日），无完成度/分数/排名；资产清单重烘为 27 项。
- WebAssembly 与部署（M4）：`crates/mhqs-web` 无 wasm-bindgen 显式导出（ABI v4）与 JSON 命令桥；`web/` Canvas2D 演示页（分区/路人/交互/开席/节日/收集/100 人模拟）；`scripts/build_web.sh` 构建到 `docs/`；GitHub Pages 由 `gh-pages` 分支发布（`pages.yml` 在 `docs/` 变更时自动同步）。
- 部署与运维（M5）：`scripts/start_server.sh` 一键启动（默认 100 人宴会厅、UGC 数据、日志与备份目录）；`--admin-addr` 提供只读 HTTP `/healthz` 与 `/metrics`（含预算与 `degraded` 标记），`scripts/healthcheck.sh` 轮询；`--log-dir` 输出 JSON 行日志（1% tick 采样、错误全量、IP/邮箱/长十六进制 token/key=value 脱敏、2 KB/s/房间限流、按大小轮转）。
- 备份与恢复（M5）：迁移 v4 新增 `backup_metadata`；`mhqs-data::backup` 提供 `create_backup`（`VACUUM INTO` + SHA-256 + 完整性校验）、`verify_backup`、`restore_drill`（临时副本重开演练）与 `restore_backup`（校验后原子替换）；`mhqs-server --backup-now/--backup-verify/--restore-drill/--restore --yes` 提供 CLI。
- 100 人回归与发布（M5）：`scripts/smoke_m5.sh` 覆盖发布合规、一键启动/健康/指标/日志、备份/校验/演练/恢复、100 人压测回归、Agent 端到端与发布包打包；`scripts/check_release.sh` 检查许可证/声明文件、SPDX 头、密钥扫描与资产清单；`scripts/make_release_bundle.sh` 生成含二进制、许可证、资产清单、地图配置与 wasm 演示的 tar.gz 与 SHA-256。
- Agent 工作流（M5）：`mhqs-mcp` 扩展至 10 个工具，新增 `festival_describe`、`room_simulate`、`ugc_review_flow`、`ops_backup_drill`，均为无 GPU 依赖的观察/验证工具；`scripts/smoke_m5.sh` 对真实 MCP 进程做端到端验证。
- 合规：`cargo fmt --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、`cargo deny check`、baker `verify`/`lint`、`scripts/check_release.sh` 全部通过；无结算界面、无分数/排名/概率/支付。

## 截图（无头软件 Vulkan 渲染）

运行 `./scripts/smoke_headless.sh` 可重新生成到 `.screenshots/`：

- 第三人称：`.screenshots/m1_third_person.png`
- 第一人称：`.screenshots/m1_first_person.png`
- 俯视等距：`.screenshots/m1_top_down.png`

## 环境要求

- Rust 1.92.0（`rust-toolchain.toml` 固定）、rustfmt、clippy、cargo-deny 0.21+
- Linux 桌面运行/无头渲染：Vulkan 驱动（软件渲染可用 `mesa-vulkan-drivers` + `VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json`）
- 窗口模式：X11/Wayland 与 `libxkbcommon-x11-0`（无头窗口冒烟可用 `xvfb-run`）
- 音频：`libasound2-dev`（编译）, `libasound2`（运行）；无音频设备自动静音降级
- 重新烘焙字体：`fonttools`（`pyftsubset`）与 `fonts-noto-cjk`（可用 `MHQS_FONT_SOURCE` 指向 OTF 路径）

## 常用命令

```bash
# 质量门禁
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check

# 资产烘焙与校验（结果已提交，一般无需重复执行）
./scripts/bake_all.sh
cargo run -p mhqs-asset-baker --release -- verify --root .
cargo run -p mhqs-asset-baker --release -- lint --root .
cargo run -p mhqs-asset-baker --release -- list --root . --kind texture
cargo run -p mhqs-asset-baker --release -- map-info --root .

# KTX2 压缩切换（输出到临时目录时不会改动已提交资产）
./scripts/ktx2_compress.sh --out target/ktx2_raw --zstd off
./scripts/ktx2_compress.sh --out target/ktx2_zstd --quality max

# 无头运行与截图
VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json \
  cargo run -p mhqs-client -- --headless --root . \
  --script "select cabbage; move_to -4.9 -4.4; interact; state" --json --state
./scripts/smoke_headless.sh
./scripts/smoke_m2.sh

# 菜谱持久化（装盘时写入 SQLite，重启后仍可读取）
VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json \
  cargo run -p mhqs-client -- --headless --root . --db target/m2_smoke/recipes.sqlite \
  --script "recipes" --json

# 权威服务器（M3/M4）
cargo run -p mhqs-server -- --root . --addr 127.0.0.1:7777 --max-players 8
# 8 客户端联机演示（同步/裁决/视角/皮肤/主题/氛围事件/重连）
./scripts/smoke_m3.sh
# M4 冒烟：分区/节日/路人/收集/UGC 审核门/100 人压测/wasm 构建
./scripts/smoke_m4.sh
# 启用 UGC 本地存储（上传/审核/举报/收集持久化）
cargo run -p mhqs-server -- --root . --ugc-dir target/ugc
# 本地预览网页演示（产物在 docs/）
python3 -m http.server 8099 --bind 127.0.0.1 --directory docs

# 一键部署/运维（M5）
./scripts/start_server.sh                      # 游戏 127.0.0.1:7777 + admin 127.0.0.1:7778，100 人宴会厅
./scripts/healthcheck.sh                       # 轮询 /healthz（MHQS_ADMIN_URL 可覆盖）
./scripts/healthcheck.sh /metrics              # 查看指标/预算/degraded
target/release/mhqs-server --ugc-dir target/run/data --backup-now target/run/backups
target/release/mhqs-server --backup-verify target/run/backups/backup-<ts>-0.sqlite3
target/release/mhqs-server --restore-drill target/run/backups/backup-<ts>-0.sqlite3
target/release/mhqs-server --restore <backup-file> --ugc-dir target/run/data --yes
./scripts/check_release.sh                     # 开源发布合规检查
./scripts/make_release_bundle.sh               # 生成发布包 tar.gz + sha256
./scripts/smoke_m5.sh                          # M5 全链路冒烟（部署/备份/100 人/Agent/发布）

# 交互窗口（本机桌面）
cargo run -p mhqs-client -- --root .

# MCP stdio 服务 / 服务器健康探针
cargo run -p mhqs-mcp -- --root .
cargo run -p mhqs-server -- --check --root .
```

## 目录结构

```text
crates/                 自研引擎与游戏 crate
  mhqs-core/            核心循环、固定 tick、ECS、资源、事件、对象池、RNG
  mhqs-scene/           场景图、变换、AOI、地图 schema
  mhqs-render/          wgpu 渲染、相机、网格、画质档、PBR/阴影/后处理/UI shader
  mhqs-asset/           哈希、清单与资产库、KTX2 编解码、程序化贴图与音效合成
  mhqs-animation/       骨骼、动画片段、状态机、glTF 动画导入
  mhqs-physics/         AABB 碰撞、扫掠移动、射线、触发区
  mhqs-input/           按键、动作映射、输入状态
  mhqs-ui/              fontdue 图集与 HUD 绘制
  mhqs-audio/           kira 播放、总线、静音降级
  mhqs-protocol/        协议信封、版本协商、错误码与 M3 房间消息
  mhqs-net/             长度前缀分帧、限流、异步 TCP 客户端（M3）
  mhqs-game/            食材、菜谱生成、厨房/多人房间规则、导航、布局
  mhqs-client/          客户端库与可执行（无头脚本会话 + winit 窗口）
  mhqs-server/          权威服务器：30 Hz tick / 20 Hz 快照，大房 15 Hz AOI 增量（M3/M4）
  mhqs-web/             WebAssembly 演示导出（无 wasm-bindgen，ABI v4，M4）
  mhqs-data/            仓储 trait、内存实现与 SQLite 仓储（M2）
  mhqs-testkit/         截图统计、差异比较、确定性回放辅助
  mhqs-mcp/             MCP（stdio）Agent 接口服务
tools/mhqs-asset-baker/ 离线资产烘焙器
assets/                 官方资产（KTX2/WAV/字体/清单）
maps/ configs/          地图与画质/动画/引擎配置
scripts/                烘焙与冒烟脚本
docs/  skills/          架构、计划、验收报告与 Agent Skill 草稿
```
