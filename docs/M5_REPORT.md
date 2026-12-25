# M5 验收报告

**里程碑**：M5 — 部署、日志、监控、备份 + 100 人回归 + 开源发布合规 + Agent 工作流完善  
**状态**：已完成（本地与 CI 验收通过）  
**日期**：2026-12-25  
**网页演示**：<https://lurenjia-passerbya.github.io/manhan-quanxi/>

## 1. 交付内容

| 模块 | 实现要点 |
|---|---|
| 一键部署 | `scripts/start_server.sh`：默认构建/启动 `mhqs-server --release`，游戏端口 `127.0.0.1:7777`、admin `127.0.0.1:7778`、100 人上限、宴会厅地图、UGC 数据/日志/备份目录；环境变量 `MHQS_RUN_DIR/MHQS_ADDR/MHQS_ADMIN_ADDR/MHQS_MAX_PLAYERS/MHQS_MAP` 可覆盖 |
| 健康检查与监控 | `mhqs-server --admin-addr` 启动只读 HTTP 服务：`GET /healthz` 返回 `status/room_id/map_id/tick/tick_hz/snapshot_hz/players/connected/clients/max_players/ugc_enabled/log_enabled/degraded/metrics/budgets`；`GET /metrics` 返回指标、预算与 `degraded`；非 GET 返回 405，未知路径 404；`scripts/healthcheck.sh` 轮询并在非 `ok` 时退出非零 |
| 结构化日志 | `mhqs-server/src/observability.rs`：JSON 行日志 `server.log`；tick 1% 采样（每 100 tick），错误/事件全量尝试；脱敏 IPv4、邮箱、≥32 位十六进制 token 与 `token=/secret=/password=/authorization=/credential=` 值；单行上限 480 字节；每房间每秒 2048 字节上限（超限计入 dropped）；`--log-max-bytes` 达到阈值轮转到 `server.log.1`；`server_start`/`join`/`join_rejected`/`reconnect`/`reconnect_rejected`/`asset_upload`/`asset_upload_rejected`/`upload_rate_limited`/`report_submit`/`report_rejected`/`report_rate_limited`/`tick_sample`/`accept_error` 均已接入；session token 不进日志（有测试断言） |
| 备份与恢复 | `mhqs-data` 迁移 v4 新增 `backup_metadata` 表与索引；`backup.rs`：`create_backup`（SQLite `VACUUM INTO` + SHA-256 + 完整性/模式版本校验 + 写元数据）、`verify_backup`（哈希/大小/`PRAGMA integrity_check`/schema/各表计数）、`restore_drill`（拷贝到临时库、按迁移路径重开、校验计数、清理）、`restore_backup`（校验 → 临时副本哈希复核 → 清理 `-wal/-shm` → 原子替换 → 重新迁移校验）；`mhqs-server --backup-now/--backup-verify/--restore-drill/--restore --yes`（无 `--yes` 拒绝）；备份元数据含 `created_at_ms/verified_at_ms/restore_drill_at_ms` |
| 100 人回归 | `crates/mhqs-server/tests/scale_100.rs` 保持在 workspace 测试中；`scripts/smoke_m5.sh` 与 CI 新增 `cargo run -p mhqs-server --example scale_100` 回归步骤；沿用 tick p95 ≤ 12ms、快照 p95 ≤ 3KiB/硬 8KiB、AOI ≤ 150、平均 ≤ 48kbps/峰值 ≤ 128kbps 断言 |
| 开源发布合规 | `scripts/check_release.sh`：必需文件（LICENSE/NOTICE/THIRD_PARTY_NOTICES/ASSETS_LICENSE/README/CONTRIBUTING/CODE_OF_CONDUCT/SECURITY/AGENT_INTERFACE/ASSET_PIPELINE/Cargo.lock/字体 OFL/清单/文档/网页产物/脚本）、全部 Rust 源码 SPDX-Apache-2.0 头、密钥/私钥模式扫描、Apache 许可文本、baker `verify`/`lint`；`scripts/make_release_bundle.sh` 构建四个 release 二进制并打包 `bin/`、许可证与声明、`assets/official`、`configs/`、`maps/`、`docs/`（含 wasm 演示与报告），生成 `.tar.gz` 与 `.sha256` |
| Agent 工作流 | `mhqs-mcp` 从 6 个工具扩展为 10 个：新增 `festival_describe`（服务器时钟节日外观）、`room_simulate`（最多 100 人确定性房间模拟、AOI/区域/指纹）、`ugc_review_flow`（审核门全链路观察）、`ops_backup_drill`（备份→校验→演练→恢复演练）；`AGENT_INTERFACE.md` 更新；`scripts/smoke_m5.sh` 启动真实 MCP 进程完成端到端验证；`tests/stdio.rs` 覆盖 10 个工具 |
| CI | `.github/workflows/ci.yml` 增加 100 人回归示例与 `scripts/check_release.sh` 步骤；`actions/checkout@v7` 支持 SHA-256 仓库；Pages workflow 继续发布 `gh-pages` |

## 2. 验收对照

| M5 验收要点 | 证据 | 结果 |
|---|---|---|
| 一键启动 | `scripts/start_server.sh` 在 `scripts/smoke_m5.sh` 中启动 100 人宴会厅 + UGC + 日志 + admin，`/healthz` 返回 `status=ok`、`max_players=100`、`map_id=banquet_hall`、`ugc_enabled=true`、`log_enabled=true`、`degraded=false` | 通过 |
| 健康检查 | `tests/m5_ops.rs`：`/healthz`、`/metrics` 返回 200 与预期字段/预算；`/nope` 返回 404；`POST /healthz` 返回 405；`scripts/healthcheck.sh` 冒烟通过 | 通过 |
| 日志脱敏与限额 | 单元测试 `sanitize_redacts_ips_emails_tokens_and_hex`、`tick_sampling_is_one_percent`、`rolling_log_enforces_rate_cap_redaction_and_rotation`；集成测试验证日志为 JSON 行、含 `server_start`/`join`/`join_rejected`、不含 session token | 通过 |
| 备份与恢复演练 | `crates/mhqs-data` 单元测试 `backup_verify_restore_drill_and_restore_roundtrip`、`corrupted_or_missing_backups_are_rejected`；`tests/m5_ops.rs` CLI 往返：备份→校验→演练→无 `--yes` 拒绝→`--restore --yes` 后数据回到备份时刻；损坏备份被拒绝 | 通过 |
| 100 人回归 | `scripts/smoke_m5.sh` 中 `scale_100` 输出 `result: PASS`；CI 同步执行该步骤 | 通过 |
| 开源发布合规 | `scripts/check_release.sh` 输出 `release-check: ok`；`scripts/make_release_bundle.sh` 产出 tar.gz + sha256（含二进制/许可证/清单/地图配置/网页演示） | 通过 |
| Agent 端到端 | `tests/stdio.rs` 覆盖 10 个工具；`scripts/smoke_m5.sh` 真实 MCP 进程：握手、`festival_describe` 命中 `winter_solstice`、两次 `room_simulate` 指纹一致、`ugc_review_flow` 通过、`ops_backup_drill` 通过 | 通过 |
| 红线自查 | 无打分/评审 NPC/星级/结算/结局/排名/排行榜/完成度条/氛围值公式/贡献度/成就数值/节日菜谱数值加成/概率抽取/真实支付；客户端不可信；未审核资产不下发；无硬编码密钥；日志脱敏；危险恢复操作要求 `--yes`；未引入完整引擎；AI Skill/离线工具不进入运行时关键路径；Apache-2.0（字体 OFL-1.1） | 通过 |

## 3. 质量门禁

| 项目 | 命令 | 结果 |
|---|---|---|
| 格式 | `cargo fmt --all -- --check` | 通过 |
| 静态检查 | `CARGO_TERM_COLOR=never cargo clippy --workspace --all-targets -- -D warnings` | 通过（0 warning） |
| 测试 | `VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json cargo test --workspace` | **190 passed, 0 failed, 1 ignored**（M4 为 183；新增 7 项） |
| 合规 | `cargo deny check` | `advisories ok, bans ok, licenses ok, sources ok` |
| 资产完整性 | `mhqs-asset-baker verify --root .` / `lint --root .` | `verified 27 assets` / `lint ok` |
| 发布合规 | `./scripts/check_release.sh` | `release-check: ok` |
| M5 冒烟 | `./scripts/smoke_m5.sh` | 部署/健康/指标/日志/备份恢复/100 人回归/Agent/发布包全部通过 |
| 远端 CI | GitHub Actions `CI`（fmt/clippy/check/verify/lint/wasm/100 人回归/发布合规/测试 + cargo-deny） | 通过 |

### M5 演示输出摘要（`./scripts/smoke_m5.sh`）

- **发布合规**：`release-check: ok`（文件、SPDX 头、密钥扫描、27 资产 verify/lint、网页产物）。
- **一键启动**：`/healthz` 返回 `status=ok`、`room_id=1`、`max_players=100`、`map_id=banquet_hall`、`ugc_enabled=true`、`log_enabled=true`、`degraded=false`；`/metrics` 返回预算 `tick_p95_ms=12.0`、`snapshot_hard_max_bytes=8192`、`aoi_entity_cap=150`；`server.log` 含 `server_start` 结构化 JSON 行。
- **备份与恢复**：生成 `backup:<ts>:backup-<ts>-0.sqlite3`（110,592 字节，SHA-256 64 位），`backup verify: ok`、`restore drill: ok`、`restore: ok`。
- **100 人回归**：加入 45 ms，tick 111 ticks p95 **0.102 ms** / max 0.150 ms，snapshot p95 **325 B** / max 6634 B，AOI 最大 12，增量 14.1–15.8 Hz，平均 **39.74 kbps** / 峰值 92.95 kbps，0 错误，`result: PASS`。
- **Agent 端到端**：`agent smoke: PASS`——`festival=winter_solstice`、`room_simulate` 100 人 AOI 最大可见 6、指纹 `648ff0de…`（两次一致）、`ugc_passed=true`、`backup_passed=true`。
- **发布包**：`target/release-bundle/manhan-quanxi-0.1.0-linux-x86_64.tar.gz`（16 MB，SHA-256 `8617bc097b145049a515ea44332514db9a332e6884582d8b1ac91a3a7b32fd2e`），包含 4 个二进制、LICENSE/NOTICE/THIRD_PARTY_NOTICES/ASSETS_LICENSE、字体 OFL、官方清单、configs/maps 与 wasm 演示。

## 4. 验证过程中修复的问题

1. **`VACUUM INTO` 参数绑定与备份测试**：确认 rusqlite 参数化 `VACUUM INTO ?1` 可用；备份损坏测试改为破坏 SQLite 文件头以确保触发完整性失败；损坏元数据默认字节翻转可能仍是合法 SQLite 文件，仅哈希变化，因此恢复以完整性/模式为准，并额外记录备份 SHA-256 供审计。
2. **入房拒绝日志遗漏**：房间号不匹配的 `RoomNotFound` 分支早于 `RoomSim::add_player`，未写 `join_rejected`；补充日志后集成测试通过。
3. **迁移 v4 测试期望**：`schema_is_descriptive_only` 需加入 `backup_metadata` 表与 `idx_backup_created` 索引。
4. **Agent 工具细节**：`takedown` 签名为 3 参数（无 reason）；`report` 原因白名单为 `offensive/copyright/spam/other`，测试改用 `offensive`。
5. **CI checkout 与 SHA-256 仓库**：`actions/checkout@v4` 无法获取 SHA-256 仓库引用；升级到 `actions/checkout@v7` 后 CI 全绿。

## 5. 已知限制与后续

- 生产部署仍以单房间进程 + SQLite MVP 为目标，未引入 PostgreSQL/对象存储/Kubernetes；架构中的生产拓扑可在同一接口下替换。
- 监控为只读 HTTP JSON（`/healthz`、`/metrics`），未接入 Prometheus/OpenTelemetry 采集器；指标字段已稳定可直接映射。
- 备份为本地目录快照 + SHA-256 + 恢复演练（RPO 由调用频率决定，RTO 为秒级恢复）；未实现定时调度器，由外部 cron/运维脚本触发 `--backup-now`。
- 日志为本地滚动 JSON 行（1 MiB 默认单文件轮转一份 `.1`）；未做集中式日志收集。
- 发布包为 Linux 当前架构 tar.gz，未签名/公证；Windows/macOS 打包与代码签名留待正式发行流程。
- 网页演示为本地确定性 wasm 模拟，不连接远程服务器；跨端联机 wasm 客户端尚未实现。
