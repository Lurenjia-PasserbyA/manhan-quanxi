# M1 验收报告

**里程碑**：M1 — 原生桌面单一玩法闭环基线  
**状态**：已完成（本地验收通过）  
**日期**：2026-12-25

## 1. 交付内容

| 模块 | 实现要点 |
|---|---|
| mhqs-core | 固定 30 Hz 整数纳秒时钟、`World` 稀疏槽 ECS、`Resources`/`EventQueue`/`ObjectPool`、xoshiro256** RNG、`App` 阶段调度（Input/FixedUpdate/Update/Render/PostRender） |
| mhqs-scene | `Transform`(-Z 朝向)、场景图与世界变换、AOI 栅格、地图 schema `mhqs.map.v1`（严格校验与中文错误） |
| mhqs-physics | AABB、扫掠轴分离 `move_and_slide_xz`、`raycast_aabb`/`raycast_any`、`TriggerTracker` |
| mhqs-render | wgpu 0.20 无头/窗口双路径；前向 PBR（GGX + normal + ORM）、方向光 + 2 级 CSM + PCF3×3、最多 4 点光、SSAO 近似、距离雾、相机重投影动态模糊、Bloom、ACES、暗角；HUD overlay；`capture_rgba8`/`save_png`；`configs/quality.toml` low/medium/high |
| mhqs-asset | SHA-256 元数据与清单（`mhqs.assets.v1`，仅 `approved` 可读）、`AssetLibrary` 引用计数与热重载轮询、自研 KTX2 容器（含 mip 链、Zstd 超压缩）、4 套 PBR 确定性合成、5 个 WAV 确定性合成 |
| mhqs-game | 16 种食材、1–4 种组合生成描述性菜谱（名称/标签/步骤/描述均无数值）、`KitchenSim` 完整闭环（取/切/炒/装盘/上桌/入座/举杯）、交互点与碰撞布局、`NavGrid` BFS + 视线平滑、SHA-256 状态指纹 |
| mhqs-animation | 12 骨骼人形骨架、5 个程序化片段（idle/walk/cook/serve/sit）、`mhqs.anim.v1` 状态机与 0.15s 交叉淡入、glTF 动画导入 |
| mhqs-input | 14 条默认动作映射（WASD/方向键、E/Space、R/Q、Tab、1/2/3、G、F、Esc）、鼠标增量/滚轮 |
| mhqs-ui | fontdue 1024² 图集（子集字体）、`UiFont` 排版/裁剪、HUD（标题、视角/画质、交互提示、携带物、备选食材、菜品说明、操作提示）——无进度条/分值/结算控件 |
| mhqs-audio | kira 0.9 设备输出 + `sfx`/`ambience` 总线 + 循环环境音；无设备时静音降级并记录触发日志 |
| mhqs-client | 场景构建（房间/工位/餐桌/道具/灯位/刚体分件角色）、三视角相机（第一人称隐藏自身、第三人称防穿墙、俯视轨道旋转缩放）、无头脚本会话（`move_to`/`interact`/`select`/`wait`/`set_view`/`set_quality`/`orbit`/`zoom`/`screenshot`/`state`）、winit 0.30 交互窗口、`--headless` CLI |
| mhqs-mcp | stdio JSON-RPC MCP 服务：`scene_run`、`screenshot`、`assert_entity`、`assert_screen_nonblank`、`replay_hash`、`audio_describe` |
| mhqs-protocol / net / server / data | 协议信封与版本协商、错误码数值序列化；长度前缀分帧与令牌桶；服务器探针（地图/模拟/指纹）；仓储 trait + 内存实现 |
| tools/mhqs-asset-baker | `bake-all`/`bake-audio`/`gen-textures`/`compress-ktx2`/`subset-font`/`manifest`/`verify`，生成 25 项官方资产并写入清单 |
| mhqs-testkit | `ImageStats`、`DiffReport`、`deterministic_replay`、PNG 读取与产物目录辅助 |

## 2. 验收结果

| 项目 | 命令 | 结果 |
|---|---|---|
| 格式 | `cargo fmt --all -- --check` | 通过 |
| 静态检查 | `cargo clippy --workspace --all-targets -- -D warnings` | 通过（0 warning） |
| 测试 | `VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json cargo test --workspace` | **128 passed, 0 failed** |
| 合规 | `cargo deny check` | `advisories ok, bans ok, licenses ok, sources ok`（3 条传递公告已审阅豁免，见 THIRD_PARTY_NOTICES） |
| 资产完整性 | `mhqs-asset-baker verify --root .` | `verified 25 assets` |
| 烘焙复现性 | `bake-audio` 同种子两次字节一致；`generate_pbr_set` 并行/串行一致 | 单元测试通过 |
| 渲染 | 无头 llvmpipe（`llvmpipe (LLVM 20.1.2, 256 bits) (Vulkan)`）渲染 960×540 / 1280×720 | 非空白（亮度方差、动态范围达标） |
| 窗口模式 | `xvfb-run … mhqs-client --exit-after 1.5` | 1.5s 内 52 帧 / 47 tick，无 panic |
| 完整闭环 | `./scripts/smoke_headless.sh` | 取料→切配→下锅→装盘→上桌→入座→举杯全链路成功，生成三视角截图 |
| MCP | `crates/mhqs-mcp/tests/stdio.rs` | 握手、工具列表、错误码与 6 个工具全部通过 |
| 确定性 | 集成测试与 MCP `replay_hash` | 两次全新会话状态指纹/输出/摘要完全一致 |

### 截图（`.screenshots/`，由 `scripts/smoke_headless.sh` 生成）

- `m1_third_person.png`：上桌后的第三人称视角（HUD 显示新成菜品描述标签、交互提示、携带状态）
- `m1_first_person.png`：切配完成后的第一人称视角（隐藏自身模型，无自遮挡）
- `m1_top_down.png`：俯视等距（30° 旋转 + 0.9 缩放），完整厨房布局

## 3. 验证过程中修复的问题

1. **法线贴图过强导致地面条带**：`texture_synth` 的强度系数 ×10 使法线接近水平，mip 平均后地面出现整条暗带；调整为 ×1.4 并对斜率夹紧，重新烘焙后条带消失。
2. **第一人称自遮挡**：镜头位于角色头部模型内部；第一人称时隐藏角色刚体分件并保留手中物品。
3. **HUD 缺字与重叠**：子集字体在写完所有中文文案后重新裁剪；操作提示移入左上信息面板避免与底部面板重叠。
4. **俯视被顶梁遮挡**：移除顶部木梁装饰，保证俯视视野干净。
5. **glTF 1.4 API 差异**：无 `Node::parent()`，改为遍历 children 构建父节点表；导入片段默认不循环。
6. **serde `deny_unknown_fields` 与 `flatten` 冲突**：`TransitionDef` 去掉该属性。
7. **`ErrorCode` 序列化**：改为数值（4000–5000）以符合协议错误码约定。

## 4. 已知限制与后续

- 远端仓库 `github.com/Lurenjia-PasserbyA/manhan-quanxi` 的创建/推送因当前 GitHub 认证缺少 `CreateRepository` 权限而阻塞；M4 的 GitHub Pages 部署需要先解决该凭据问题。
- `ringbuf 0.3`（经 kira 0.9）存在 Drop-panic 场景下的双释放公告，已在 `deny.toml` 记录理由并计划随 kira 升级移除。
- 本环境为 2 核软件 Vulkan（llvmpipe），窗口模式仅通过 Xvfb 冒烟；未在真实 GPU 桌面做帧率评估。
- 服务器/网络/数据层在 M1 仅提供协议、分帧、探针与内存仓储基线，权威联机在 M3 实现。
- 当前仓库内未执行 `git push` / 打远端 tag。
