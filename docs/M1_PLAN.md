# 《满汉全席》M1 详细计划

- 项目许可：Apache License 2.0
- 关联文档：[ARCHITECTURE.md](./ARCHITECTURE.md)
- 状态：首轮计划（不包含业务代码）

## 1. 目标与范围边界

### 1.1 本轮目标

交付可运行的单机 3D 厨房最小闭环：

- 自研引擎能启动，核心循环、固定 tick、ECS/场景运行正常。
- wgpu 渲染器具备 PBR 前向光照、CSM 阴影、至少一档可选后处理，光影可见。
- 玩家可移动、切换第一人称/第三人称/俯视三视角，可完成一次基础烹饪、可上菜、可入座。
- 音频完成“Chirrp 种子烘焙 → WAV → kira 播放”闭环（切菜、下锅、上菜、碰杯、环境底噪）。
- 贴图完成“symbios-texture 生成 4 套厨房 PBR → KTX2 压缩 → 运行时转码 → 阴影下渲染可见”闭环。
- 资产本地清单可查询 source/license/hash/status。
- Agent 可无头运行场景、离屏截图、执行场景断言与回放 hash。
- 开源仓库基线齐全，依赖许可证审计基线通过。

### 1.2 已确认决策

| 决策项 | 结论 |
|---|---|
| M1 平台 | 仅原生桌面（Linux/Windows/macOS），wasm 延后到 M4/M5 |
| M1 贴图 | 4 套程序化厨房 PBR：灶台、木、砖、金属（albedo + normal + ORM） |
| M1 资产库 | 本地 `assets/` + 清单元数据（source/license/hash/status） |
| M1 视角 | 第三人称默认；第一人称与俯视/等距均在 M1 实现并支持切换 |
| 文档交付 | `docs/ARCHITECTURE.md` + `docs/M1_PLAN.md` |

### 1.3 明确不包含

- 服务器联机、房间同步、100 人压测。
- UGC 上传审核、对象存储、审核服务。
- 皮肤/节日完整系统、多主题宴会地图、数据库、部署。
- 任何分数/排名/评审/结算/结局/完成度条/成就数值系统。
- 网络 crate 仅做接口占位，不实现复制层。

---

## 2. Cargo workspace 结构

| crate | M1 状态 | 说明 |
|---|---|---|
| `crates/mhqs-core` | 实装 | 主循环、固定 tick、插件、资源、ECS、事件、对象池、确定性随机 |
| `crates/mhqs-scene` | 实装 | 场景图、父子变换、可见性、AOI 网格雏形、配置实例化 |
| `crates/mhqs-render` | 实装 | wgpu 设备/交换链、渲染图、PBR、CSM、后处理、离屏渲染 |
| `crates/mhqs-asset` | 实装 | 资产清单、异步加载、引用计数、热重载、KTX2 转码编排 |
| `crates/mhqs-animation` | 实装 | 骨骼采样/混合、JSON 状态机、事件、LOD |
| `crates/mhqs-physics` | 实装（最小） | AABB/胶囊/射线/触发区、移动碰撞 |
| `crates/mhqs-input` | 实装 | winit 输入适配、动作映射、输入缓冲 |
| `crates/mhqs-ui` | 实装（最小） | HUD、画质档、视角提示、交互提示、库存简表 |
| `crates/mhqs-audio` | 实装（最小） | kira 适配、总线、烘焙资产加载、触发 |
| `crates/mhqs-protocol` | 定义结构 | 消息信封、错误码、版本字段，无运行时网络 |
| `crates/mhqs-net` | 占位 | 接口占位，不实现同步 |
| `crates/mhqs-game` | 最小规则 | 配方规则、描述性标签、交互合法性、库存/归属、宴席事件领域模型 |
| `crates/mhqs-client` | 实装 | 客户端主程序、单机场景、三视角控制 |
| `crates/mhqs-server` | 占位 | headless 入口占位，无联机逻辑 |
| `crates/mhqs-data` | 占位 | 仓储 trait/接口占位，SQLite/对象存储延后 |
| `crates/mhqs-mcp` | 最小实装 | MCP stdio、无头运行、截图、断言、回放 hash |
| `crates/mhqs-testkit` | 实装 | 假时钟、确定性断言、截图基线与测试工具 |
| `tools/mhqs-asset-baker` | 实装 | Chirrp 烘焙、symbios-texture 生成、KTX2 压缩 |

依赖方向：低层不依赖高层；`mhqs-game` 纯逻辑、不依赖窗口/GPU/IO/系统时钟；客户端与服务器共享核心 crate，不共享平台层；`mhqs-render` 提供 headless feature，不创建窗口。

---

## 3. 目录结构建议

```text
/
├── Cargo.toml / Cargo.lock / rust-toolchain.toml
├── LICENSE / NOTICE / README.md / CONTRIBUTING.md / CODE_OF_CONDUCT.md / SECURITY.md
├── THIRD_PARTY_NOTICES / ASSETS_LICENSE.md / ASSET_PIPELINE.md / AGENT_INTERFACE.md
├── .github/
│   ├── ISSUE_TEMPLATE/
│   ├── PULL_REQUEST_TEMPLATE.md
│   └── workflows/ci.yml
├── crates/
│   ├── mhqs-core/        (src/, tests/)
│   ├── mhqs-scene/
│   ├── mhqs-render/
│   ├── mhqs-asset/
│   ├── mhqs-animation/
│   ├── mhqs-physics/
│   ├── mhqs-input/
│   ├── mhqs-ui/
│   ├── mhqs-audio/
│   ├── mhqs-protocol/
│   ├── mhqs-net/
│   ├── mhqs-game/
│   ├── mhqs-client/
│   ├── mhqs-server/
│   ├── mhqs-data/
│   ├── mhqs-mcp/
│   └── mhqs-testkit/
├── assets/
│   ├── official/
│   │   ├── kitchen/      (4 套 PBR 贴图源 + ktx2/)
│   │   ├── models/       (低多边形角色、厨房设施)
│   │   ├── audio/        (Chirrp 烘焙 WAV)
│   │   ├── textures/
│   │   ├── ui/
│   │   └── maps/
│   └── manifests/        (资产元数据: source/license/hash/status)
├── configs/
│   ├── engine.toml
│   ├── quality.toml
│   ├── input.toml
│   ├── audio.toml
│   ├── texture.toml
│   ├── skins/            (M1 占位)
│   ├── festivals/        (M1 占位)
│   └── ambience/         (M1 占位)
├── maps/
│   ├── basic_kitchen.json
│   └── themes/           (M1 占位)
├── tests/
│   ├── integration/
│   ├── determinism/
│   └── screenshots/      (基线图)
├── scripts/
│   ├── bake_audio.sh
│   ├── gen_textures.sh
│   └── ktx2_compress.sh
├── tools/
│   ├── mhqs-asset-baker/
│   └── mcp-smoke/
└── skills/               (AI Skill 工作流登记，不参与运行时)
```

---

## 4. 任务拆分

| 编号 | 任务 | 产出 | 验收 |
|---|---|---|---|
| M1-01 | Workspace 与开源基线 | Cargo workspace、rust-toolchain、LICENSE/NOTICE/README/CONTRIBUTING/CODE_OF_CONDUCT/SECURITY、PR/Issue 模板、SPDX 头、CI（fmt/clippy/check/test/deny） | `cargo check --workspace` 通过；开源文件齐全；依赖许可证基线通过 |
| M1-02 | 核心循环与固定 tick | `mhqs-core`：时钟、固定 tick 调度、插件生命周期、资源容器、阶段划分（输入/模拟/渲染/快照占位） | 单测验证 tick 步长与确定性；无头模式可运行 |
| M1-03 | ECS/场景/对象池 | 实体、组件存储、查询、系统调度；场景图父子变换；AOI 网格雏形；对象池 | ECS 查询/变换/对象池复用单测通过 |
| M1-04 | wgpu 渲染器骨架 | 设备/队列/交换链、渲染图、资源绑定与管线缓存、Shader 管理、离屏目标 | 客户端可开窗清屏；离屏渲染可用 |
| M1-05 | PBR 前向 + CSM 阴影 | GGX 金属度/粗糙度、法线贴图、IBL、方向光、CSM 2-3 级、点光补光 | 厨房场景可见光照与阴影；贴图在阴影下可见 |
| M1-06 | 后处理可选链路 | 色调映射、Bloom、SSAO/VBAO、动态模糊、TAA、体积雾接口与至少一档完整后处理 | 画质档可切；后处理开关生效；低档可降级 |
| M1-07 | winit 窗口与输入 | 窗口、事件循环整合、输入映射、输入缓冲 | 键盘/鼠标可控制；无卡顿 |
| M1-08 | 资产加载与清单 | 资产 ID/哈希、清单加载、异步加载、引用计数、热重载、source/license/hash/status 元数据 | 资产可加载/卸载；元数据可查 |
| M1-09 | 基础厨房/餐厅地图模板 | `maps/basic_kitchen.json`、场景套件、工位、交互点、出生点、区域配置 | 配置驱动加载；场景可重建；配置错误明确报错 |
| M1-10 | 玩家控制器与三视角相机 | 移动、碰撞；第三人称跟随（默认）、第一人称（手部/工具模型与遮挡裁剪）、俯视/等距（可旋转缩放）；视角切换与防穿模 | 三视角均可切换且稳定；相机不穿模；固定 tick 移动一致 |
| M1-11 | 基础角色与动画 | 低多边形角色、glTF 骨骼采样/混合、JSON 状态机（待机/行走/烹饪/上菜/入座） | 动画状态切换正确；事件触发正确 |
| M1-12 | 交互系统与烹饪闭环 | 交互检测、拿取食材、切/下锅/烹饪/上菜、入座/共食基础动作 | 可完成一次基础烹饪并上菜、可入座 |
| M1-13 | 基础 UI 与配置 | HUD（交互提示/库存简表/画质档/视角切换提示）、配置加载、`quality.toml` | UI 可切换画质档与视角；配置错误可见报错；无分数/结算 UI |
| M1-14 | 音频最小闭环 | kira 播放、总线、Chirrp 离线烘焙 5 个音效、种子清单、运行时触发 | 切菜/下锅/上菜/碰杯/环境音可播放；种子复现一致 |
| M1-15 | 贴图最小闭环 | symbios-texture 生成 4 套厨房 PBR（灶台/木/砖/金属）、KTX2 压缩、运行时转码加载、确定性测试 | 字节确定性通过；KTX2 加载成功；阴影下材质可见 |
| M1-16 | 资产元数据与许可登记 | `assets/manifests/*.json`、`ASSET_PIPELINE.md`、`ASSETS_LICENSE.md`、`THIRD_PARTY_NOTICES` 基线 | 元数据可查询；许可完整；无未登记资产 |
| M1-17 | Agent MCP 最小雏形 | `mhqs-mcp` stdio：`scene_run`、`screenshot`、`assert_entity`、`assert_screen_nonblank`、`replay_hash` 雏形；`AGENT_INTERFACE.md` | Agent 可无头启动场景并截图；断言返回结构化结果 |
| M1-18 | 测试与质量门禁 | 单测、集成测试、冒烟、截图基线、确定性测试、手动清单、`cargo deny` | 全部通过；可回滚 |

建议实施顺序：M1-01 → M1-02/03/04 最小冒烟 → M1-07/08/09/10 → M1-05/06 → M1-11/12/13 → M1-14/15/16 → M1-17/18。

---

## 5. 运行与测试命令

```bash
# 构建与检查
cargo check --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check

# 运行客户端（单机厨房）
cargo run -p mhqs-client -- --config configs/engine.toml --map maps/basic_kitchen.json

# 指定视角启动（可选）
cargo run -p mhqs-client -- --config configs/engine.toml --map maps/basic_kitchen.json --view third_person
cargo run -p mhqs-client -- --config configs/engine.toml --map maps/basic_kitchen.json --view first_person
cargo run -p mhqs-client -- --config configs/engine.toml --map maps/basic_kitchen.json --view top_down

# 测试
cargo test --workspace
cargo test -p mhqs-core total_tick_determinism
cargo test -p mhqs-asset texture_bytes_deterministic
cargo test -p mhqs-audio chirrp_seed_reproducible

# 资产烘焙与贴图生成
cargo run -p mhqs-asset-baker -- bake-audio --preset kitchen_basic --seed 42
cargo run -p mhqs-asset-baker -- gen-textures --preset kitchen_basic --size 1024
cargo run -p mhqs-asset-baker -- compress-ktx2 --input assets/official/kitchen --output assets/official/kitchen/ktx2

# Agent 无头
cargo run -p mhqs-mcp -- --stdio --headless --map maps/basic_kitchen.json

# 许可证基线
cargo deny check licenses advisories bans sources
```

---

## 6. 测试方法

| 测试类型 | 内容 | 通过标准 |
|---|---|---|
| 手动测试清单 | 启动、移动、三视角切换、交互、完成烹饪、上菜、入座、画质档切换、阴影/后处理可见 | 全部步骤通过，无卡死/崩溃 |
| 引擎/规则单元测试 | 固定 tick 步长、ECS 查询、场景变换、配方规则、交互合法性、库存/归属 | `cargo test --workspace` 全通过 |
| 冒烟测试 | 无头启动场景、离屏渲染一帧、截图非空 | 截图生成且尺寸/非空断言通过 |
| 确定性测试 | 同种子 Chirrp 输出字节一致；同配置 symbios-texture 输出字节一致（并行/串行一致） | 哈希一致 |
| KTX2 测试 | 压缩产物可被运行时转码并创建 GPU 纹理 | 加载成功，材质可见 |
| Agent 无头回归 | MCP 工具启动场景、截图、场景断言、回放 hash | 工具返回结构化成功结果 |
| 截图基线 | 厨房场景固定相机/固定种子截图对比阈值 | 差异在阈值内 |
| 许可证基线 | `cargo deny check` | 无禁止许可证/漏洞基线失败 |
| 手动视觉检查 | 阴影、PBR、后处理画质档差异 | 目视可见且无严重噪点/闪烁 |

---

## 7. 验收标准

- [ ] 客户端可启动，进入基础厨房/餐厅场景。
- [ ] 玩家可移动、视角跟随稳定、相机不穿模。
- [ ] 第一人称、第三人称（默认）、俯视/等距三视角均可切换且运行稳定。
- [ ] 可拿取食材、完成一次基础烹饪并上菜。
- [ ] 可入座并做基础共食动作。
- [ ] 场景有 PBR 光照与可见 CSM 阴影；PBR 贴图在阴影下可见。
- [ ] 低/中/高画质档可切换，后处理/阴影开关生效。
- [ ] Chirrp 烘焙 5 个音效可播放，种子复现测试通过。
- [ ] symbios-texture 生成 4 套厨房 PBR 贴图，字节确定性测试通过，KTX2 加载成功。
- [ ] 资产元数据（source/license/hash/status）可查询，许可登记完整。
- [ ] 基础地图配置可加载，配置错误有明确报错。
- [ ] Agent 可无头运行场景、截图、执行场景断言与回放 hash。
- [ ] 开源基线文件齐全，SPDX 头、cargo deny 基线通过。
- [ ] 全仓 `cargo test` 通过，手动清单通过，可回滚。
- [ ] 无任何分数/排名/结算/结局 UI 或字段。

---

## 8. 风险与回滚

| 风险 | 缓解 | 回滚触发/方式 |
|---|---|---|
| wgpu 原生后端差异（Vulkan/Metal/DX12） | 最小特性集；按平台选择后端；CI 原生冒烟 | 切换后端配置；关闭 post feature；回退上一 tag |
| Shader 编译失败 | WGSL 模块化 + 启动校验 + 友好错误 | 回退 shader 版本；禁用对应 pass |
| 阴影/后处理性能不达标 | 预算门禁 + 画质档自动降级 | 关闭动态模糊/SSAO/体积雾；降 CSM 级联 |
| 动态模糊与 MSAA 兼容 | 原生/wasm 分开配置；互斥规则（wasm 后置） | 自动关闭动态模糊 |
| 第一人称穿模/手部遮挡异常 | 近裁剪、遮挡裁剪、相机碰撞、独立手部层 | 回退相机参数；临时禁用第一人称切换 |
| 俯视相机裁剪/操控问题 | 正交投影参数化、缩放限制、边界约束 | 回退俯视参数；恢复第三人称默认 |
| KTX2 转码失败 | 启动校验 + 开发期回退未压缩纹理路径 | 回退加载原始贴图；切换 transcode feature |
| 音频设备差异/无设备 | 初始化失败降级静音并提示；CI 无头不依赖设备 | 禁用音频 output；保留逻辑测试 |
| Chirrp 烘焙内存/耗时 | 限制预设与采样率；离线按需生成 | 回退预烘焙 WAV 产物 |
| 资产加载失败/配置错误 | 清单校验、哈希校验、明确错误码与日志 | 回退上一资产清单 |
| 输入卡顿/对象池泄漏 | 输入缓冲、调试计数、集成测试 | 回退控制器/池参数 |
| 动画状态机异常 | 状态机校验、集成测试、事件日志 | 回退动画配置版本 |
| Agent 接口不稳定 | 工具 schema 固定、输出结构化、回归测试 | 禁用可选工具；回退 MCP 版本 |
| 开源合规风险 | cargo deny 门禁、依赖白名单、NOTICE 登记 | 移除违规依赖；回退依赖 lock |

回滚原则：每个里程碑打 tag；配置与资产清单版本化；Shader/配置/资产失败时回退上一已验收版本；代码变更保持单提交可 revert。

---

## 9. 本轮变更文件清单

| 文件 | 变更 |
|---|---|
| `docs/ARCHITECTURE.md` | 新增：整体架构、模块边界、协议/数据库草案、性能预算、渲染/音频/贴图/美术/玩法/开源/Agent 规划 |
| `docs/M1_PLAN.md` | 新增：M1 详细计划、workspace/目录、任务拆分、验收、测试、风险与回滚 |

本轮仅文档，无业务代码变更。

---

## 10. 下一轮建议

下一轮从最小冒烟开始：**M1-01 + M1-02 + M1-04**。

1. 建立 Cargo workspace、rust-toolchain、开源基线文件与 CI。
2. 实现 `mhqs-core` 固定 tick 与最小插件/资源容器，附确定性单测。
3. 实现 `mhqs-render` wgpu 初始化、开窗清屏与离屏渲染/截图。
4. 保持无头模式可运行，验证 `cargo check/test` 与截图链路后，再进入 PBR/CSM 与三视角实现。
