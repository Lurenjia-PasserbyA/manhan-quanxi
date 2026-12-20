# 《满汉全席》整体架构（首轮定稿）

- 项目许可：Apache License 2.0
- 状态：首轮架构方案（不包含业务代码）
- 关联文档：[M1_PLAN.md](./M1_PLAN.md)

## 0. 已确认决策

| 决策项 | 结论 |
|---|---|
| M1 平台范围 | 仅原生桌面（Linux/Windows/macOS），wasm 延后到 M4/M5 |
| M1 贴图与材质 | 4 套程序化厨房 PBR：灶台、木、砖、金属（albedo + normal + ORM） |
| M1 资产库形态 | 本地 `assets/` + 清单元数据（source/license/hash/status），对象存储与审核服务延后到 M2/M4 |
| M1 默认视角 | 第三人称默认；第一人称、俯视/等距三视角均在 M1 实现并支持切换 |
| 交付形式 | 架构文档与 M1 计划分别落盘到 `docs/ARCHITECTURE.md`、`docs/M1_PLAN.md` |

全项目红线：无打分、无评审 NPC、无米其林星级、无结算、无结局、无排名、无排行榜、无完成度条、无氛围值公式、无贡献度数值、无节日/菜谱数值加成、无概率抽取或真实支付；客户端不可信；未审核资产不下发；不引入完整游戏引擎；AI Skill / 离线创作工具不进入运行时关键路径。

---

## 1. 整体架构图

```mermaid
flowchart LR
  subgraph Client["自研引擎客户端 (Rust + wgpu + winit)"]
    UI["输入/视角/UI<br/>第一人称 / 第三人称 / 俯视"]
    R["渲染/后处理<br/>PBR / CSM / 后处理"]
    P["本地预测/插值"]
    A["资产加载<br/>仅 approved / 本地清单"]
    MCP["Agent MCP stdio<br/>无头运行/截图/断言"]
  end

  subgraph Edge["接入层"]
    RP["反向代理 / TLS"]
    GW["网关 Gateway<br/>鉴权/协议版本/限流/连接迁移"]
  end

  subgraph Sim["房间模拟层 (headless 自研引擎)"]
    RM["房间管理<br/>长期存在/重连/持久化快照"]
    R1["房间实例 Room-A<br/>tick/输入队列/快照"]
    S1["模拟分片 Worker 1..N<br/>空间分区/跨区事件协调"]
  end

  subgraph Data["数据服务 (内网，不暴露公网)"]
    DS["数据服务器<br/>账号/菜谱/库存/收集/元数据/审核任务/举报"]
    DB[("PostgreSQL 生产<br/>SQLite MVP")]
    REV["审核服务<br/>扫描适配 + 人工审核队列"]
  end

  subgraph Store["对象存储 MinIO / S3"]
    RAW["raw/ 上传原始区"]
    SCAN["scanning/ 扫描中"]
    APP["approved/ 仅此区可下发"]
    QUA["quarantine/ 隔离区"]
  end

  subgraph Ops["运维"]
    MON["健康检查 / 指标 / tracing"]
    BAK["备份与恢复演练"]
  end

  UI & R & P & A --> RP --> GW
  GW <--> R1
  R1 --- S1
  RM --- R1
  R1 <--> DS
  S1 <--> DS
  DS --- DB
  DS --- REV
  REV --> RAW & SCAN & QUA
  REV --> APP
  DS --- Store
  A -. "只读 approved" .-> APP
  GW -. "指标/日志" .-> MON
  DS -. "指标/日志" .-> MON
  DS --- BAK
  MCP -. "本地开发/CI" .-> R
```

---

## 2. 模块边界

### 2.1 三端职责与不信任边界

| 端 | 职责 | 不可做 | 信任边界 |
|---|---|---|---|
| 客户端 | 渲染、输入采集、插值/预测、UI、资源加载、上传申请、发起视角/皮肤/地图/宴席请求 | 不计算配方属性、不裁决交互/归属合法性、不直连数据服务器、不读 raw/scanning/quarantine | 完全不可信 |
| 网关 | 连接、鉴权、协议版本、限流、转发、断线迁移 | 不做游戏逻辑裁决 | 半可信，内部网络 |
| 房间模拟层 | 固定 tick、输入队列、配方合法性、库存/物品归属、距离/速度校验、AOI、快照、氛围事件广播、皮肤/视角/地图/区域/节日状态权威、幂等与限流 | 不做分数/排名/结局；不直接操作对象存储明文 | 权威可信，内网 |
| 数据服务器 | 账号/游客令牌、菜谱、库存、收集、房间元数据、资产元数据、审核任务、举报、备份 | 不暴露公网；不存敏感个人信息；不下发未审核资产 | 权威可信，仅内网 |
| 审核服务 | 格式/哈希/风险扫描、人工审核状态机、approved 区写入 | 不直连客户端 | 内部服务 |
| 对象存储 | raw/scanning/approved/quarantine 隔离 | 客户端仅可读 approved；禁止任意路径访问 | 受控 |
| Agent MCP | 本地/CI 无头运行、场景断言、离屏截图、音频描述、回放 hash | 不进生产关键路径；AI 离线工具不进运行时 | 仅开发/测试环境 |

### 2.2 Cargo workspace / crate 划分

| crate | 职责 | 依赖方向 | M1 |
|---|---|---|---|
| `mhqs-core` | 游戏循环、固定 tick、插件生命周期、资源容器、ECS/查询/调度、事件、对象池、时间、确定性随机 | 无上层依赖 | 实装 |
| `mhqs-scene` | 场景图、父子变换、可见性、AOI 网格/空间分区、配置实例化 | core | 实装 |
| `mhqs-render` | wgpu 设备/交换链、渲染图、前向 PBR、CSM、后处理链、Shader 管理、GPU 资源池、离屏渲染 | core, scene, asset | 实装 |
| `mhqs-asset` | 资产 ID/路径/哈希、异步加载、引用计数、热重载、预处理、KTX2 转码编排、元数据 | core | 实装 |
| `mhqs-animation` | 骨骼采样/混合、JSON 状态机/混合树、动画事件、LOD/降频 | core, scene, asset | 实装 |
| `mhqs-physics` | AABB/胶囊/射线/触发区、移动碰撞；rapier 可选封装接口 | core, scene | 实装（最小） |
| `mhqs-input` | winit 输入适配、动作映射、输入缓冲 | core | 实装 |
| `mhqs-ui` | 自研 HUD/菜单、布局、9-slice、配置皮肤；egui 仅调试 feature | core, render, asset | 实装（最小 HUD） |
| `mhqs-audio` | kira 适配、混音调度、总线/优先级/AOI 衰减、烘焙资产加载、音频描述数据 | core, asset | 实装（最小） |
| `mhqs-protocol` | 消息信封、消息定义、错误码、协议版本、序列化边界 | 无 | 定义结构 |
| `mhqs-net` | 传输抽象、编解码、快照/增量/AOI、背压、重连、限流 | core, protocol | 占位/接口 |
| `mhqs-game` | 配方规则、描述性标签、交互合法性、库存/归属、宴席氛围事件、皮肤/节日/地图/视角领域模型 | core, scene | 最小规则 |
| `mhqs-client` | 客户端主程序、场景装配、离线/单机模式、三视角控制 | 上述客户端模块 | 实装 |
| `mhqs-server` | headless 服务器主程序、房间管理、网关、模拟分片 | core, scene, game, protocol, net | 占位 |
| `mhqs-data` | 数据服务器、仓储 trait、SQLite/Postgres 适配、对象存储客户端 | protocol, game | 占位 |
| `mhqs-mcp` | MCP server（stdio）、无头运行/截图/断言工具 | core, scene, render, asset, audio | 最小实装 |
| `mhqs-testkit` | 测试脚手架、假时钟、确定性断言、截图基线 | 按需 | 实装 |

依赖规则：

- 低层不依赖高层；`mhqs-game` 保持纯逻辑、不依赖窗口/GPU/IO/系统时钟。
- `mhqs-server` 与 `mhqs-client` 共享核心 crate，但不共享平台层。
- `mhqs-render` 在 headless feature 下不创建窗口，仅使用离屏渲染。
- 视角逻辑属于客户端表现与请求；服务端最终权威校验交互距离与视角切换（M3 接入）。

### 2.3 自研与底层库边界

| 自研范围 | 允许底层库 |
|---|---|
| 主循环/固定 tick、插件、ECS、场景图、AOI、对象池、调度器 | — |
| 渲染图、前向 PBR、CSM、SSAO/VBAO、动态模糊、TAA、体积雾、后处理、GPU 资源池、Shader 变体 | wgpu、glam |
| 资产管线、异步加载、引用计数、热重载、预处理编排、KTX2 转码编排 | image、gltf、ktx2-rw、basisu、tokio、rayon |
| 动画采样/混合/状态机、动画 LOD | gltf |
| 物理 AABB/胶囊/射线/触发区 | 可选 rapier（自研接口封装） |
| UI 框架/HUD | egui 仅调试面板 |
| 音频调度/混音预算/AOI 衰减/分层广播 | kira/rodio、Chirrp（离线烘焙工具） |
| 复制层、快照/增量、限流、背压、重连、协议 | sdec 参考或自研位打包、postcard/bincode、tokio |
| 序列化协议与错误码、MCP/场景断言/截图/音频描述 | serde、tracing、tokio、wgpu 离屏 |

禁止事项：Bevy/Fyrox/Godot/Unity/Unreal；强 copyleft 进入核心可执行文件未评审；AI Skill/离线创作工具进入运行时关键路径。

---

## 3. 协议草案

### 3.1 消息信封（二进制，postcard/bincode）

| 字段 | 类型 | 说明 |
|---|---|---|
| magic | `[u8;4]` | `MHQS` |
| protocol_version | `u16` | 主版本；不兼容即拒绝 |
| msg_type | `u16` | 消息类型枚举 |
| flags | `u8` | bit0=响应, bit1=压缩, bit2=幂等重放 |
| request_id | `u64` | 请求关联/幂等键 |
| room_id | `u64` | 0=非房间消息 |
| player_id | `u64` | 未鉴权为 0 |
| tick | `u32` | 服务端 tick 或客户端输入 tick |
| timestamp_ms | `u64` | 发送时间 |
| payload_len | `u32` | 载荷字节数上限校验 |
| error_code | `u16` | 响应错误码，0=成功 |
| payload | bytes | 消息体 |

### 3.2 主要消息类型

| 方向 | 类型 | 说明 |
|---|---|---|
| C2S | `InputFrame` | 移动向量、按键位图、视角（第一人称/第三人称/俯视）、输入序号、客户端 tick |
| C2S | `InteractRequest` | 拿取/切/烹饪/上菜/入座/举杯，目标实体、槽位、预期距离 |
| C2S | `ChatSend` | 消息内容（限长）、频道 |
| C2S | `RecipeSave` | 配方字段、规则版本、幂等键 |
| C2S | `AssetUploadRequest` / `AssetUploadStatus` | 申请上传、元数据、哈希、查询审核状态 |
| C2S | `ReportSubmit` | 目标类型/ID、原因、说明 |
| C2S | `Reconnect` | 会话令牌、最后确认 tick |
| C2S | `SkinSelect` / `ViewModeSet` / `MapThemeSelect` / `RegionSwitchRequest` | 皮肤、视角、地图主题、区域切换请求 |
| C2S | `FestivalQuery` / `QualityReport` / `AssetManifestRequest` | 节日查询、画质档上报、资产清单请求 |
| C2S | `BanquetEventRequest` | 发起开席/共食/散席/庆祝；仅意图，无完成度/分数 |
| C2S | `Emote` / `Seat` / `Toast` / `Ping` | 表情、入座、举杯、心跳 |
| S2C | `Snapshot` / `DeltaSnapshot` | 全量/增量，含 ack_tick、base_tick、实体增量 |
| S2C | `RecipeValidationResult` | 合法性、配方版本、描述性标签、程序化外观参数；无数字分数 |
| S2C | `BanquetEventBroadcast` | 开席/共食/散席/庆祝氛围事件，按区域/优先级分层 |
| S2C | `RoomState` / `RegionState` / `MapThemeState` / `SkinState` / `ViewModeState` / `FestivalState` | 权威状态同步 |
| S2C | `AssetReviewStatus` / `AssetManifest` | 审核状态、approved 资产清单 |
| S2C | `ChatBroadcast` / `InteractResult` / `QualityAdvice` / `Error` / `Pong` / `SessionResumed` | 广播与响应 |

### 3.3 错误码分类

| 区间 | 分类 | 示例 |
|---|---|---|
| 0 | 成功 | OK |
| 1000-1999 | 协议 | 版本不兼容、消息过载、解码失败、未知类型 |
| 2000-2999 | 鉴权 | 令牌无效/过期、会话被撤销、重复登录 |
| 3000-3999 | 房间 | 房间不存在/已满、未加入、成员状态冲突、重连过期 |
| 4000-4999 | 校验 | 配方非法、距离超限、物品不属于玩家、速度异常、库存不足 |
| 5000-5999 | 限流 | 输入/聊天/交互/上传/举报/开席事件超频 |
| 6000-6999 | 上传 | 格式不允许、超大小、哈希冲突、存储失败 |
| 7000-7999 | 审核 | 未通过、审核中、已下架、禁止引用 raw 资产 |
| 8000-8999 | 地图/主题 | 地图不可用、主题未解锁、区域无效、视角不允许 |
| 9000-9999 | 氛围事件 | 冷却中、区域不允许、事件类型非法 |
| 10000+ | 内部 | 超时、依赖失败、未知内部错误 |

### 3.4 超时、重试、幂等、限流、快照

- 连接握手超时 3s；重连窗口 120s；普通请求超时 5s；上传走异步任务 ID。
- 仅幂等消息重试：指数退避 200/400/800ms，最多 3 次；幂等键复用 `request_id`，服务端 5 分钟去重窗口。
- 快照以新覆盖旧，不重试；增量基于客户端 `ack_tick` 与未确认基线；过期基线触发全量重同步。
- 输入 60/s；交互 10/s；聊天 5 条/5s；菜谱保存 6/min；上传 3/10min；举报 5/min；氛围事件每人 3s 冷却、同房间 1/s 全局节流。
- 模拟 tick 30Hz；快照 20Hz（加入/重连/失步时全量，否则增量），单玩家 AOI 实体上限 150，单快照 p95 ≤ 3KB、硬上限 8KB。

---

## 4. 数据库表草案

SQLite MVP 与 PostgreSQL 通过仓储 trait 抽象。无分数表、排行榜表、结算表、成就数值表。

| 表 | 关键字段 |
|---|---|
| `players` | player_id, display_name, is_guest, locale, flags, created_at, updated_at |
| `sessions` | session_id, player_id, token_hash, issued_at, expires_at, last_seen_at, revoked_at |
| `recipe_blueprints` | blueprint_id, owner_id, name, visibility, current_version_id, created_at, deleted_at |
| `recipe_versions` | version_id, blueprint_id, version, ingredients, techniques, seasonings, heat, plating, tags, rules_version, seed, content_hash, created_at |
| `inventory_items` | player_id, item_def_id, quantity, source, updated_at |
| `collection_records` | player_id, collection_type, target_id, unlocked_at, source_ref（只记录解锁，不存完成度） |
| `rooms` | room_id, map_id, theme_id, festival_overlay, region_state, quality_policy, state, tick, persisted_snapshot_key, created_at, updated_at |
| `room_members` | room_id, player_id, session_id, region_id, joined_at, last_seen_at, reconnect_until, state |
| `assets` | asset_id, owner_id, source(official/procedural/ai_generated/user_upload), type, mime, size, hash, storage_key, status(pending/scanning/approved/rejected/takedown), version, license, license_statement, reviewer, created_at, updated_at, deleted_at |
| `review_tasks` | task_id, asset_id, status, risk_flags, scanner_report_key, reviewer_id, decision, notes, created_at, decided_at |
| `reports` | report_id, reporter_id, target_type, target_id, reason, details, status, created_at, handled_at, action |
| `skins` | skin_id, type, source, asset_ref, unlock_condition, active_from, active_to, status, version, owner_id |
| `festivals` | festival_id, name, starts_at, ends_at, theme_color, asset_pack, overlays, ui_theme, bgm_ref, status |
| `map_themes` | map_id, theme_id, name, template_id, regions, workstations, interaction_points, banquet_tables, spawn_points, aoi_grid, lighting_weather_bgm, allowed_views, festival_slots, budgets, unlock_condition, source, owner_id, status, version, reviewer |
| `schema_migrations` | version, checksum, applied_at |
| `backup_metadata` | backup_id, scope, storage_key, hash, created_at, verified_at, restore_drill_at |

约束：字段限长；资产按 `hash` 去重；软删除与审核状态不可绕过；不存敏感个人信息；大文件只存 `storage_key` 与元数据。

---

## 5. 性能预算（单房间 100 人）

| 域 | 指标 | 预算 | 降级策略 |
|---|---|---|---|
| 服务器 tick | tick 频率 / 单房间 tick 耗时 | 30Hz；p95 ≤ 12ms（33ms 周期），输入 ≤ 3ms、模拟 ≤ 10ms、快照 ≤ 8ms | 分片拆分；AOI 缩小；事件合并；降快照至 15Hz |
| 房间资源 | 服务器资源 | 房间 worker 2 vCPU、内存 ≤ 512MB；网关每连接 ≤ 200KB | 多 worker 按区域分片；空闲房间休眠快照 |
| 网络 | 下行/上行每客户端 | 平均 ≤ 48 kbps，峰值 ≤ 128 kbps；上行 ≤ 16 kbps | 增量/位打包；不可靠丢弃旧快照；背压队列 64KB 软/256KB 硬 |
| 广播 | 氛围事件 | 每区域 ≤ 5 事件/s；事件流量 ≤ 快照流量 2% | 按区域分层；客户端种子合成特效/音效 |
| 数据库 | 写入/延迟 | 每房间 ≤ 20 次/秒批量异步写；p95 ≤ 50ms；不进 tick 路径 | 合并写；快照持久化 60s 或离房；失败重试队列 |
| 对象存储 | 元数据/下载 | 元数据 p95 ≤ 100ms；approved 资源签名/CDN 下载；raw 不下发 | 本地缓存 hash+version；跨房间复用 |
| 日志 | 采样 | 常规 tick 1% 采样，错误 100%；≤ 2KB/s/房间；脱敏 | 降采样；滚动清理 |
| 重连 | 恢复时长 | 会话恢复 ≤ 10s；成员位保留 120s | 全量快照重同步 |
| 客户端帧率 | 目标/最低 | 1080p 中档 60 FPS（16.6ms）；低档 ≥ 30 FPS | 降 LOD/阴影/后处理/粒子；关动态模糊与体积雾 |
| 同屏渲染 | 角色/灯光/粒子 | 详细角色 ≤ 32，其余 LOD/名字牌分级；动态光 8-16；粒子 2-5k；氛围路人 40-80（LOD） | 按距离降频动画 30/15/5Hz；实例化/合批/图集 |
| 阴影/后处理 | GPU 帧预算 | 阴影 3-4ms、主渲染 6ms、后处理 4ms；CSM 2-3 级 1024/2048；SSAO/动态模糊半分辨率；雾 1/4 分辨率 | 低档关动态模糊/SSR/体积雾，SSAO 低或关，CSM 降级 |
| 贴图 | 显存/流式加载 | 低 1GB / 中 1.5GB / 高 3GB；区域流式加载 200-500ms；KTX2 转码异步 ≤ 50ms/张 | 降 mip；AOI 外卸载；每材质纹理数 ≤ 6 |
| 音频 | 混音 | 总 60 声部；每区域 24；每玩家 16；混音 CPU ≤ 2ms；48kHz，不重采样；回调不分配 | 远距静音/降级；分层广播而非逐人广播事件 |
| 备份 | 恢复目标 | 每日备份 + 恢复演练；RPO ≤ 24h，RTO ≤ 1h | 快照持久化降频 |

---

## 6. 渲染与光影规划

渲染阶段：

`可见性/AOI 裁剪 → CSM 阴影 Pass → 深度预 Pass（可选） → 前向 PBR 不透明 → 天空/IBL 环境光 → 透明/粒子 → SSAO/VBAO → 运动矢量 → TAA → 动态模糊 → Bloom → DoF → 色调映射/色彩分级 → UI 叠加`

- **PBR 与光照**：Cook-Torrance GGX 金属度/粗糙度、法线贴图、IBL（预过滤环境图 + BRDF LUT）、方向光主光 + 局部点光/聚光；按区域限制动态光源；风格化卡通渲染作为 Shader 变体（色阶/边缘光）保留 PBR 基线。低多边形 + 传统色彩板：中国红、鎏金、青花蓝、墨黑、米白。
- **CSM 阴影**：2-4 级联、1024/2048、对数分割、纹素对齐防闪烁；静态场景可用光照贴图；低档减少级联/分辨率或使用接触阴影贴花。
- **SSAO/VBAO**：半分辨率深度/法线、16 采样、蓝噪声、双边模糊；低档低质量或关闭。
- **动态模糊**：基于深度 + 上一帧视图投影 + 上一帧变换/骨骼运动的运动矢量；8/16 采样、可配置快门角度；低档关闭。
- **TAA**：Halton 抖动、历史颜色裁剪、运动矢量重投影；中/高档可选；低档用 FXAA。
- **体积雾/大气散射**：1/4 分辨率 raymarch + 高度雾 + 光源散射，主题配置；低档关闭。
- **其他后处理**：双滤波 Bloom、DoF、Color Grading LUT、Chromatic Aberration，全部按画质档与主题开关。

### 6.1 三视角支持

| 视角 | M1 实现 | 渲染/相机要点 | 后续权威同步 |
|---|---|---|---|
| 第一人称（沉浸烹饪） | 实现并支持切换 | 手部/工具模型、近裁剪、遮挡裁剪、防穿模；相机与角色头部绑定 | 视角切换请求经服务端校验并广播；交互距离仍由服务端裁决 |
| 第三人称（默认联机） | 默认视角 | 弹簧跟随、相机碰撞/防穿模、AOI 与角色 LOD 配合 | 服务端广播视角状态 |
| 俯视/等距（经营/观席） | 实现并支持切换 | 正交或低 FOV 投影、可旋转/缩放、宴席全景、观席模式 | 服务端广播视角状态；不得绕过交互距离校验 |

M1 单机模式下切换在本地生效并记录状态；M3 接入 `ViewModeSet` 消息后由服务端权威记录与广播。

### 6.2 画质档位矩阵

| 项目 | 低 | 中 | 高 |
|---|---|---|---|
| 阴影 | CSM 1-2 级 1024 或假阴影 | CSM 2-3 级 2048 | CSM 3-4 级 2048/4096 |
| SSAO | 关/极低 | 半分辨率中 | 半分辨率高 |
| 动态模糊 | 关 | 低采样 | 高采样 |
| TAA | 关/FXAA | 开 | 开 |
| 体积雾/大气 | 关 | 可选低 | 开 |
| SSR | 关 | 关/低 | 可选 |
| Bloom/DoF/分级 | 基础 | 开 | 全开 |
| 动态光/粒子 | 低 | 中 | 高 |
| MSAA | 原生可选 | 原生可选 | 原生可选 |

### 6.3 平台差异与降级

- 原生桌面（M1）：wgpu 后端按平台选择，CI 做至少一个原生后端冒烟。
- wasm/WebGL（M4/M5）：MSAA 与动态模糊不叠加，wasm 默认关动态模糊或关 MSAA；降低阴影与纹理档位。
- headless 服务器：编译不启用渲染 feature；测试/截图工具走离屏 wgpu。
- 100 人房间默认中/低档；区域外卸载光源与特效；根据 `QualityAdvice` 自动降级；观战/单人可高档。

---

## 7. 引擎模块规划

| 模块 | 首轮设计 | 自研/库边界 |
|---|---|---|
| 核心循环 | 事件泵 → 固定 tick（模拟） → 渲染帧（插值）→ 后处理 → 呈现；分阶段调度输入/模拟/快照/网络；插件注册与生命周期 | 全自研 |
| ECS/场景 | 实体 ID、组件存储、查询迭代、系统调度、资源容器；场景图父子变换；AOI 网格；对象池 | 全自研 |
| 渲染 | 设备/队列/交换链、渲染图、前向 PBR、CSM、后处理、Shader 变体/热重载、GPU 资源池 | wgpu、glam |
| 资产 | 资产 ID/哈希/路径、异步加载、引用计数、热重载、预处理、KTX2 转码编排、元数据 | tokio、rayon、image、gltf、ktx2-rw、basisu |
| 动画 | 骨骼采样/混合、JSON 状态机与混合树热加载、事件、LOD 降频 | gltf |
| 物理 | AABB/胶囊/射线/触发区、移动碰撞；服务端权威校验接口 | 可选 rapier 封装 |
| UI | 自研 HUD/菜单、配置皮肤、9-slice；调试 egui 不进入发布 HUD | egui 仅调试 |
| 音频 | kira 适配、总线/优先级/AOI、烘焙资产加载、音频描述数据 | kira/rodio、Chirrp 离线 |
| 网络复制 | 信封/协议版本/错误码、增量/AOI/背压/重连/幂等/限流；传输抽象 | sdec 参考、postcard/bincode、tokio |
| Agent 接口 | MCP server stdio、场景断言、离屏截图、确定性回放 hash、音频描述 | wgpu 离屏、tokio |

---

## 8. 音频与贴图管线规划

### 8.1 音频

- 分层：运行时层（kira 混音/通道/tween/有限空间音频 + 自研调度、总线、优先级、AOI 衰减、混音预算）；离线烘焙层（Chirrp 确定性程序化音效为主，sfx-skill/genny/earshot/vss-sound-mcp 仅离线创作，产物审核登记后入库）。
- M1 链路：Chirrp 烘焙 5 个音效（切菜、下锅、上菜、碰杯、环境底噪）→ 种子清单 JSON → WAV/PCM（48kHz、统一响度）→ 落盘元数据（seed、source、license、hash）→ 运行时 kira 播放；验证“种子 → WAV → 播放”确定性。
- 100 人预算：总声部 60、区域 24、每玩家 16；长 BGM/氛围用 OGG；短音效 PCM；不做运行时重采样/实时合成；开席/庆祝采用分层广播 + 客户端本地叠加；远距强制降级/静音配置化。

### 8.2 贴图

- 三层：程序化 PBR（symbios-texture + Rusteria，构建期）→ AI 生成（审核后入库）→ UGC 上传（格式白名单、哈希去重、扫描、人工审核、举报下架）。
- M1 链路：symbios-texture 生成 4 套厨房表面 PBR（灶台、木、砖、金属；albedo sRGB / normal / ORM）→ CPU mipmap → KTX2 压缩（ktx2-rw/basisu）→ 运行时转码加载 → 接入 PBR 材质并验证阴影下可见。贴图字节确定性测试（相同配置/尺寸/种子 → 相同字节，rayon 并行与串行一致）。
- UGC：`raw → scanning → approved`，客户端只读取 approved；元数据记录来源/作者/许可/状态/版本/哈希。
- 预算：按区域流式加载、AOI 外卸载、LOD 降 mip；每材质纹理数 ≤ 6；KTX2 缓存按 hash+version 跨房间复用。

---

## 9. 美术与内容规划

- **风格**：低多边形 + 中国传统美学 + 风格化卡通渲染；角色默认 Q 版 2.5-3 头身（可配置写实比例档）；模块化场景套件；重点表现灯光、蒸汽、灯笼、烟火气、街市人声、碰杯、孩童奔跑、围观路人。
- **角色与 NPC**：玩家可定制体型/面部/发型/服装槽位/配饰/手持物；NPC 仅为纯氛围路人（街坊、食客、宾客、孩童、摊贩），行为含闲逛、围观、入座、举杯、赞叹、拍照、奔跑，不打分/不评审/不给星级/不参与数值。
- **皮肤**：角色/厨房/餐厅/UI/摆盘/表情气泡/宴会主题皮肤；来源 official/节日限定/宴会限定/收集解锁/UGC 审核；纯外观，无付费加成。
- **节日**：春节、元宵、端午、中秋、七夕、冬至、腊八等配置化；服务器时间控制起止、主题色、限定资产包、装饰/UI/地图叠加、氛围特效与 BGM；无节日数值加成、无概率抽取。
- **视角**：第一人称（沉浸烹饪）、第三人称（默认联机）、俯视/等距（经营/观席）；M1 三视角全部实现并支持切换；服务端校验并广播视角状态；交互距离仍由服务端裁决。
- **地图/主题**：模板 + 主题包 + 区域分区 + 配置驱动；区域类型含厨房、备菜、烹饪、传菜、餐厅/宴会厅、院坝、包间、观席、街市；首批主题：农家宴、满唐宴、宫廷满汉全席、市井夜宴、赛博宴；支持节日叠加与 100 人分区。M1 仅做基础厨房/餐厅模板。
- **氛围表现**：蒸汽、火光、灯笼、烟花、粒子与音效按 AOI 与画质档降级；所有氛围只做表现，不产生分数或结算。

---

## 10. 纯自由宴席玩法规划

- **流程**：自由备席（采买/备菜/烹饪/摆盘/传菜/布置/聊天/围观/划水）→ 自由开席（玩家发起或房间约定，服务端广播氛围事件）→ 自由共食（入座/举杯/享用/聊天/拍照/表情/整活）→ 自由散席（玩家发起或约定）→ 自由继续（房间永存，可继续做菜/吃/聊/再开席）。
- **事件规则**：开席/共食/散席/庆祝/节庆为纯氛围事件，由服务端广播、按区域与优先级分层，客户端本地表现；无准备度阈值、无完成度条、无数值判定、无结算、无结局。
- **路人氛围**：NPC 反应只驱动表现（靠近黑暗料理捂鼻、好菜围观拍照、开席入座举杯、节庆舞狮围观）；可变体/换装/节日替换；不参与核心数值。
- **自由分工**：一人主厨、多人帮厨、流水席、分桌协作、传菜、布置、只吃、只围观均允许；服务端只校验交互合法性（距离/归属/速度/频率），不统计贡献、不排名、不奖励。
- **收集向**：菜谱图鉴、皮肤解锁、地图解锁、节日收集；纯展示与收集，无完成度百分比、无排名、无分数、无成就数值；解锁条件可为参与型（如参加过一次开席、上传过一份菜谱）。
- **明确不存在**：评审 NPC、米其林星级、评委席、评分表演、数字分数、排行榜、最佳菜品、终局结算、胜负、氛围值公式、贡献度数值、节日/菜谱数值加成、概率抽取。

---

## 11. 开源治理规划（Apache-2.0）

- **仓库文件**：`LICENSE`（Apache-2.0 全文）、`NOTICE`、`README.md`、`CONTRIBUTING.md`、`CODE_OF_CONDUCT.md`（Contributor Covenant）、`SECURITY.md`、`.github/ISSUE_TEMPLATE/`、`.github/PULL_REQUEST_TEMPLATE.md`；源码建议加 `SPDX-License-Identifier: Apache-2.0`。
- **贡献流程**：默认 DCO（Signed-off-by），暂不引入 CLA；PR 检查项含变更说明、测试结果、许可证声明、资产来源声明、安全影响；安全披露走私下渠道，不走公开 issue。
- **依赖审计**：`cargo deny` / `cargo about`；锁定 `Cargo.lock`；生成 `THIRD_PARTY_NOTICES`；禁止强 copyleft 进核心可执行文件（除非隔离为可选外部服务并经评审）；离线工具（ctt 等）按工具依赖登记。
- **资产许可**：官方资产 Apache-2.0/CC-BY 4.0/CC0，登记 `ASSETS_LICENSE.md`；AI 资产记录工具、提示词来源、许可声明；UGC 上传者声明授权并同意项目资产许可，记录审核/下架；`ASSET_PIPELINE.md` 登记 AI Skill 与工具。
- **发布物**：附 LICENSE/NOTICE/THIRD_PARTY_NOTICES/ASSETS_LICENSE；镜像内保留许可证文件；商标规则单独说明；默认不收集敏感遥测。

---

## 12. Agent Skill 集成规划

| 类别 | 进入工作流 | 仅参考 | 不进核心 |
|---|---|---|---|
| 渲染/引擎 | wgpu-renderer、WebGPU-Claude-Skill-Package | Tickora（MCP/无头范式）、awesome-gamedev-agent-skills、bevy-ecs、skeletal_animation、seldom_state | 任何完整引擎 |
| 网络 | — | sdec、RustingEngine networking docs | — |
| 音频 | — | — | Chirrp（构建/工具链）、sfx-skill、genny、earshot、vss-sound-mcp（离线创作） |
| 贴图/材质 | — | — | symbios-texture、Rusteria、ShaderAgent、feather-texture-lab、genpark、dsh-pbr-material、Meowa、Effigy、GameFactory-3A、pixling、agsb3d、imaginu、kiln、img2threejs、universal-modder（离线创作/工具链） |
| 压缩/转码 | ktx2-rw、basisu（核心转码） | — | 其他 |

约束：AI/离线工具不进入运行时关键路径；产物必须审核与许可登记；Agent 接口层为项目自研（MCP stdio + 场景断言 + 无头截图 + 音频描述 + 确定性回放 hash）。

---

## 13. 里程碑 M1-M5 总览

| 里程碑 | 核心目标 | 验收要点 |
|---|---|---|
| M1 | 自研引擎骨架 + 单机 3D 厨房 + 基础烹饪 + 光影基线 + 三视角 + 音频/贴图最小闭环 + Agent 最小接口 + 开源基线 | 可启动、可移动、可交互、完成一次基础烹饪、可入座、三视角可切换且稳定、阴影/光影可见、画质档可切、烘焙音效播放、PBR 贴图在阴影下可见、元数据可查、无头运行并截图、开源文件齐全、可回滚 |
| M2 | 组合菜谱生成 + 描述性标签 + SQLite + 资产库/地图配置雏形 + KTX2 压缩切换 | 生成保存菜谱重启可读；标签无数字分数；资产/地图配置可加载；KTX2 加载 |
| M3 | 自研权威服务器 + 4-8 人联机 + 皮肤/视角/地图主题基础 + 氛围事件基础 | 多客户端同房同步、服务端裁决一致、视角/皮肤/地图状态同步、氛围事件同步、重连、无结算界面 |
| M4 | 100 人扩展 + UGC 上传审核 + 节日 + 宴会地图分区 + 路人氛围 + 收集 + 降级 | 100 人压测达标、未审核不下发、节日/地图/路人/收集可用、降级后帧率与预算达标 |
| M5 | 部署、日志、监控、备份 + 100 人回归 + 开源发布合规 + Agent 工作流完善 | 一键启动、健康检查、备份恢复、100 人回归、Agent 端到端验证、发布物合规 |

---

## 14. 默认假设

- Rust 原生优先（M1 仅原生桌面，wasm 后置）。
- M1 资产走本地 `assets/` + 清单元数据，不接对象存储。
- M1 服务器/数据/网络 crate 仅占位。
- 第三人称为默认视角，第一人称与俯视/等距在 M1 均实现并支持切换。
- M1 基础地图为单张厨房/餐厅模板；多主题宴会地图在 M4 落地。
- 音频 48kHz；SQLite 为 MVP 存储；AI Skill 仅离线创作并登记，不进运行时。
- NPC 为纯氛围路人，不参与任何核心数值裁决。
- 菜谱属性只做描述性标签与表现输入，不比较、不排名、不结算、不产生数字分数。

## 15. 质量门禁

`cargo check` / `cargo test` 通过；可运行；手测清单通过；可回滚；无硬编码密钥；日志脱敏；危险操作人工确认；未审核资产不下发；许可证与资产许可声明完整；无评审 NPC、无打分、无结算、无结局、无排名；音频/贴图管线参数化且可降级；Agent 接口可用。
