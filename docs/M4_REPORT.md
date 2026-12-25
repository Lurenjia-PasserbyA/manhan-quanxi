# M4 验收报告

**里程碑**：M4 — 100 人扩展、UGC 上传审核、节日外观、宴会地图分区、路人氛围、参与型收集、画质降级与 WebAssembly/GitHub Pages  
**状态**：已完成（本地与线上验收通过）  
**日期**：2026-12-25  
**网页演示**：<https://lurenjia-passerbya.github.io/manhan-quanxi/>

## 1. 交付内容

| 模块 | 实现要点 |
|---|---|
| mhqs-protocol | 错误码新增 `UploadRateLimited(5001)`、`ReportRateLimited(5002)`、`UploadUnsupportedFormat(6001)`、`UploadTooLarge(6002)`、`UploadHashConflict(6003)`、`UploadStorageFailed(6004)`、`AssetNotApproved(7001)`、`AssetNotFound(7002)`、`AssetTakenDown(7003)`、`RegionInvalid(8004)`；消息新增 `AssetUpload`/`AssetQuery`/`AssetFetch`/`AssetManifest`、`ReportSubmit`、`QualityReport`、`FestivalQuery`、`CollectionQuery`，服务端下行 `DeltaSnapshot`、`RegionState`、`AssetUploadStatus`/`AssetReviewStatus`/`AssetFetchResult`、`ReportReceipt`、`QualityAdvice`、`FestivalState`、`CollectionState`，消息 kind 共 38 种；`DeltaSnapshot` 含短字段重命名与 `deserialize_double_option`，可表达全量重同步与逐字段清除；全部新消息经 JSON 往返测试 |
| mhqs-scene / 内容 | `maps/banquet_hall.json`（64×44，8 区域 kitchen/pass/market/private_room/courtyard/viewing/dining_main/dining_south，4 工作站，18 桌 × 6 座，65 出生点，48 路人生成点）；`REGION_KINDS` 扩为 7 类、新增 `AMBIENT_NPC_KINDS` 与 `AmbientSpawnDef`；`MapDefinition::region_id_at/region_ids/region_id_at_or_default`；`configs/festivals.json`（schema `mhqs.festivals.v1`，6 个节日：spring_festival/lantern_festival/dragon_boat/mid_autumn/winter_solstice/laba，仅外观配置，`deny_unknown_fields` 拒绝 bonus 类字段）；baker 增加节日配置 lint（schema/时间窗口/重复 id/禁词 bonus/score/rating/gacha/reward/price）与 `map.banquet_hall`、`config.festivals` 清单项，字体子集因新增文案重裁，清单重烘为 27 项资产 |
| mhqs-game | `RoomSim` 上限 `MAX_ROOM_PLAYERS=100`，AOI 默认半径 4.0m、实体上限 150；`AmbientSim` 确定性路人状态机（wandering/watching/seated/toasting/photographing/lion_dance），响应 `open/together/toast/celebrate/close` 氛围事件与节日激活；`FestivalCatalog::official()` 内嵌官方配置，服务器时钟判定 active/upcoming（测试钩子 `clock_override_ms`），无数值加成；`CollectionBook` 参与型解锁（recipe/skin/map/festival），无完成度/分数/排名；区域追踪与迁移 |
| mhqs-data | 迁移 v3 新增 `assets`/`review_tasks`/`reports`/`collection_records` 表与索引；`UgcService` 本地目录 raw/scanning/approved/quarantine 与 SQLite 元数据；格式白名单 `image/png`、`image/jpeg`、`image/ktx2`，`UGC_MAX_BYTES=16 KiB`，hex 传输 + magic 校验 + SHA-256 去重（`HashConflict`）；扫描器标记 `embedded_script`/`embedded_url`/`server_code`/`event_handler`/`shebang`；流程 raw → scan（有风险标记或人工送审 → `pending_review`，文件移入 scanning/）→ review（approve → approved/，reject → quarantine/）→ takedown → quarantine；只有 `approved` 资产进入 manifest/fetch；举报落表但不自动下架；上传限流 3 次/10 分钟、举报 5 次/分钟 |
| mhqs-server | 大房模式：玩家数超过 `delta_snapshot_threshold`（默认 12）时每客户端 AOI 过滤 + 增量 `DeltaSnapshot`，快照频率降至 `large_room_snapshot_hz`（默认 15 Hz）；模式判定在 room 锁内完成，避免跨阈值瞬间发出超大全量快照；`SnapshotBaseline` 记录每客户端已发状态，ambient 变化阈值 0.5m/0.3rad，festival 仅在签名变化时下发，`try_send` 满时置 baseline 失效触发下一次全量 delta 重同步；全量广播对 ambient>8 不内联（上限 8），路人仅经 AOI join/delta 下发；`ServerMetrics` 记录 tick_us p95、snapshot_bytes p95、历史最大值与丢弃数；`quality_advice` 根据人数/平台/阈值/频率给 low/medium/high 与 wasm/WebGL 限制（关 motion blur/MSAA、阴影分辨率下调）；全部 M4 消息处理器（UGC 上传/查询/清单/获取、举报、画质建议、节日查询、收集查询）与连接级限流桶；新增 `--ugc-dir` 与 `--check` 的 `mode=m4-scale`/regions/ambient_npcs 字段 |
| mhqs-net | `NetClient` 增加字节计数 `bytes_received()/reset_bytes_received()` 供带宽统计 |
| mhqs-web（WebAssembly） | 新 crate `crates/mhqs-web`（cdylib+rlib，无 wasm-bindgen），显式导出 `mhqs_input_capacity/mhqs_input_ptr/mhqs_call/mhqs_output_ptr/mhqs_output_len/mhqs_abi_version(=4)`；JSON 命令桥 `new/advance/move/select/interact/banquet/theme/view/skin/festival/collection/state/simulate_scale`；内嵌 `banquet_hall.json` 与官方节日配置；浏览器内本地确定性机器人（无网络、无服务端）；`simulate_scale` 用确定性输入驱动 100 人 × 60 ticks 并输出耗时/AOI/指纹；该 crate 因 `#[no_mangle]` 单独放宽 `unsafe_code` lint（无任何 `unsafe` 块） |
| 网页演示与部署 | `web/index.html` + `web/app.js`：Canvas2D 顶视/第三人称/第一人称视图、分区/桌/工位/路人/玩家/节日叠加、WASD/方向键移动与 E 交互、开席/共食/举杯/庆祝/散席、主题/视角/厨衣切换、节日时钟（实时/模拟冬至/模拟春节）、收集册、100 人 × 60 ticks 规模模拟；`scripts/build_web.sh` 构建 wasm 并输出 `docs/{index.html,app.js,mhqs_web.wasm}` 与 `web/dist/`；GitHub Pages 由 `gh-pages` 分支根目录发布，`.github/workflows/pages.yml` 在 `docs/` 变更时将产物同步到该分支 |
| 测试与演示 | `crates/mhqs-server/tests/m4_features.rs`（UGC 审核门 + 举报 + 下架；节日/画质/分区/ambient/收集/大房 delta；大房重连恢复）；`crates/mhqs-server/tests/scale_100.rs`（100 人实机 TCP 压测）；`examples/m4_demo.rs`、`examples/scale_100.rs`；`scripts/smoke_m4.sh` |
| CI | `.github/workflows/ci.yml` 使用 `actions/checkout@v7`（支持仓库的 SHA-256 对象格式），安装 `wasm32-unknown-unknown` 目标并增加 `cargo build -p mhqs-web --release --target wasm32-unknown-unknown`；`.github/workflows/pages.yml` 发布 `gh-pages` 分支 |

## 2. 验收对照

| M4 验收要点 | 证据 | 结果 |
|---|---|---|
| 100 人同房与 AOI | `tests/scale_100.rs`：100 个真实 TCP 客户端加入，101 人返回 `RoomFull`；每客户端 AOI 最大可见实体 12（预算 150）；`examples/scale_100.rs` 与 `m4_demo` 通过 | 通过 |
| 性能与带宽预算 | 最近一次 `examples/scale_100.rs`：tick p95 **0.086 ms**（预算 ≤12 ms），snapshot p95 **325 B**（预算 ≤3 KiB，硬上限 8 KiB），峰值 6634 B（小房 join 响应），平均带宽 **38.75 kbps**（预算 ≤48），峰值 **91.37 kbps**（预算 ≤128），稳态无全量 delta，丢弃 0，错误 0 | 通过 |
| 增量快照与降级 | 大房客户端收到 `DeltaSnapshot` 约 14.1–15.5 Hz；`FULL_SNAPSHOT_AMBIENT_CAP=8` 限制全量内联路人；快照通道满时 baseline 失效并触发全量 delta 重同步；`QualityAdvice` 在 >50 人强制 low、>阈值限 medium、wasm/WebGL 限 medium 并关后处理；`--check` 与测试覆盖 | 通过 |
| UGC 未审核不下发 | `tests/m4_features.rs` + `m4_demo`：上传后为 `pending_review`/`rejected` 时 manifest 不含该资产、获取返回 `AssetNotApproved`/`AssetTakenDown`；审核 approve 后 manifest 可见且 fetch SHA-256 与上传一致；拒审、下架、举报流程与限流通过；扫描风险标记命中即进入人工审核 | 通过 |
| 节日仅服务器时间外观 | `configs/festivals.json` 6 节日；`clock_override_ms=WINTER_NOW_MS` 时 active=`winter_solstice`、upcoming=`laba/spring_festival/lantern_festival`；`FESTIVAL_QUERY` 返回 `FestivalState`；lint 禁止 bonus/score/rating/gacha/reward/price；无任何数值加成或概率逻辑 | 通过 |
| 宴会地图分区与路人氛围 | `banquet_hall` 8 区域/18 桌/65 出生点/48 路人生成点校验通过；`RoomSim` 区域迁移广播 `RegionState`；`AmbientSim` 响应氛围事件切换状态并做确定性动画；快照/状态摘要包含 ambient；前端渲染分区与路人 | 通过 |
| 参与型收集 | 加入解锁地图、节日激活解锁节日、装盘/上桌解锁菜谱、开席解锁 `chef_jade`、庆祝解锁 `chef_gold`；`CollectionState` 无完成度/分数/排名；SQLite 持久化并在重连/重开后恢复 | 通过 |
| 大房重连 | `tests/m4_features.rs` 大房客户端断开后以令牌重连，恢复连接并继续收到增量快照，baseline 失效后首帧为全量 delta | 通过 |
| WebAssembly 演示 | `cargo build -p mhqs-web --release --target wasm32-unknown-unknown` 产出 643,195 字节 wasm；本地浏览器实测（headless Chromium）：标题/Canvas 分区渲染正常、显示 `wasm 加载成功（ABI v4，mhqs-web）`、开席切换状态并解锁 `青玉厨衣`、100 人 × 60 ticks 模拟耗时 5.6 ms（平均 0.093 ms/tick）、控制台 0 error / 0 warning | 通过 |
| GitHub Pages 部署 | 由 `gh-pages` 分支根目录发布（产物来自 `docs/`，`pages.yml` 自动同步）；线上 URL <https://lurenjia-passerbya.github.io/manhan-quanxi/> 实测：`index.html`/`app.js`/`mhqs_web.wasm` 均 200，浏览器实测 Canvas/分区/wasm ABI v4/100 人模拟（6.2 ms，0.103 ms/tick）正常，控制台 0 error | 通过 |
| 红线自查 | 无打分/评审 NPC/星级/结算/结局/排名/排行榜/完成度条/氛围值公式/贡献度/成就数值/节日菜谱数值加成/概率抽取/真实支付；客户端不可信（全部操作经服务器校验）；未审核资产不下发；未引入完整引擎；AI Skill/离线工具不进入运行时关键路径；Apache-2.0（字体 OFL-1.1） | 通过 |

## 3. 质量门禁

| 项目 | 命令 | 结果 |
|---|---|---|
| 格式 | `cargo fmt --all -- --check` | 通过 |
| 静态检查 | `CARGO_TERM_COLOR=never cargo clippy --workspace --all-targets -- -D warnings` | 通过（0 warning） |
| 测试 | `VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json cargo test --workspace` | **183 passed, 0 failed, 1 ignored**（M3 为 156；新增 27 项） |
| 合规 | `cargo deny check` | `advisories ok, bans ok, licenses ok, sources ok` |
| 资产完整性 | `mhqs-asset-baker verify --root .` / `lint --root .` | `verified 27 assets` / `lint ok` |
| wasm 构建 | `cargo build -p mhqs-web --release --target wasm32-unknown-unknown` + `./scripts/build_web.sh` | 通过 |
| M4 冒烟 | `./scripts/smoke_m4.sh` | server probe、m4_demo、scale_100、build_web 全部通过 |

### 演示输出摘要（`./scripts/smoke_m4.sh`）

- `m4_demo`：分区 8、路人 10、节日 `winter_solstice`、画质建议、开席与收集册、delta `full=true` 载荷约 3 KB、UGC 全链路（`rejected`/`pending_review`/`not_approved`/`approved`/fetch hash 一致/`report`/`takedown`），输出 `M4 DEMO: PASS`。
- `scale_100`：100 客户端加入耗时 44 ms，tick p95 0.086 ms，snapshot p95 325 B / 峰值 6634 B，AOI 最大 12，增量 14.1–15.5 Hz，平均 38.75 kbps / 峰值 91.37 kbps，错误 0，输出 `result: PASS`。
- 浏览器实测截图见本报告附注（本地 `http://127.0.0.1:8099/index.html` 与线上 Pages 同源产物）。

## 4. 验证过程中修复的问题

1. **大房跨阈值瞬间的超大快照**：快照循环原先在等待前判定模式，加入第 13 人后仍按小房模式发全量（约 24 KB）；改为在 room 锁内判定模式并下发，最大快照降至 6634 B。
2. **指标历史峰值被环形缓冲淘汰**：`ServerMetrics` 原先仅从 4096 容量的 ring 估算 p95，早期大样本被淘汰后最大值失真；新增原子量 `max_tick_us`/`max_snapshot_bytes` 记录历史峰值。
3. **全量快照内联 48 个路人导致超 8 KB**：`room_snapshot_with` 在 ambient>8 时不再内联，路人仅经 AOI join/delta 下发。
4. **带宽超预算**：初始平均约 65 kbps；通过 AOI 半径收紧到 4.0m、ambient 下发阈值 0.5m/0.3rad、机器人移动占空比调整降至约 39 kbps。
5. **`mhqs-web` 的 `#[no_mangle]` 与 workspace `unsafe_code = forbid` 冲突**：仅在该 crate 放宽 lint 并注明无 `unsafe` 块。
6. **`RoomSim::available_regions` 与测试顺序**：补充可用区域查询；`set_festival_active` 需在 `open` 前调用才能产生舞狮路人。
7. **clippy 门禁**：修复 `map_entry`、`large_enum_variant`（`Delivery::Small(Box<RoomSnapshot>)`）、`option_map_unit_fn`、`manual_is_multiple_of` 与多余 `as u64` 转换。

## 5. 已知限制与后续

- wasm 演示为单机确定性模拟（内嵌宴会厅地图与本地机器人），尚未通过 WebSocket 接入远程服务器；浏览器端远程渲染与 WebSocket 传输列为 M5 之后的扩展项。
- 前端为 Canvas2D 顶视/近似视图，非 wgpu WebGPU 渲染路径；`QualityAdvice` 中的 wasm 降级规则已给出并在模拟中应用。
- 网页演示在浏览器中只运行本地确定性模拟，不连接远程服务器；线上页面仅加载静态 wasm/JS，无后端依赖。
- 远端仓库采用 SHA-256 对象格式：`actions/checkout` 需 v7 及以上，Pages 通过 `gh-pages` 分支发布（`actions/deploy-pages` 在 SHA-256 仓库上创建 Pages 站点会被 API 拒绝）。
- UGC 扫描为本地启发式风险标记 + 人工审核，无自动内容识别模型；16 KiB 上限与 PNG/JPEG/KTX2 白名单按架构约束实现。
- 房间状态仍在内存运行；持久化/备份/恢复演练、日志与监控接入、100 人回归纳入 CI 与开源发布合规检查在 M5 落地。
