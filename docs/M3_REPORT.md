# M3 验收报告

**里程碑**：M3 — 自研权威服务器、4–8 人联机、皮肤/视角/地图主题基础、氛围事件基础与重连  
**状态**：已完成（本地验收通过）  
**日期**：2026-12-25

## 1. 交付内容

| 模块 | 实现要点 |
|---|---|
| mhqs-protocol | 新增 `messages` 模块：`JoinRequest`/`JoinResponse`、`ReconnectRequest`/`SessionResumed`、`InputFrame`、`SelectIngredient`、`InteractRequest`/`InteractResult`、`ViewModeSet`/`ViewModeState`、`SkinSelect`/`SkinState`、`MapThemeSelect`/`MapThemeState`、`BanquetEventRequest`/`AtmosphereEventSnapshot`、`Ping`/`Pong`、`RoomSnapshot`/`PlayerSnapshot`/`StationSnapshot`/`TableDishSnapshot`/`RoomStateView`；稳定消息 kind 常量；错误码补充房间（3000–3004）、地图/主题/皮肤/视角（8000–8003）、氛围事件（9001–9002）区间；全部消息经 Envelope JSON 往返测试 |
| mhqs-game | 新增 `room` 模块（纯逻辑、无 I/O）：`RoomSim` 多厨师权威模拟，`RoomPlayer` 每玩家位置/朝向/携带/菜盘/入座/视角/皮肤/输入序号/重连窗口；共享工位（取料/切配/烹饪/装盘/上菜）与餐桌菜品；服务器侧校验移动输入（有限值、模长 ≤1.5 拒绝、按 30 Hz 固定步长与碰撞滑墙积分、旧序号拒绝）、交互实际距离（显式交互点与最近点）、入座占位（跳过已占座位，满座 `SeatTaken`）、皮肤/主题/视角目录校验、宴席意图冷却（每人 90 tick=3s、全房 30 tick=1s）、重连令牌与 120s 窗口、过期清理；`AtmosphereEvent`（开席/共食/散席/庆祝/举杯）仅描述文本，无分数/加成/完成度；状态指纹确定性 |
| mhqs-net | 帧解码器新增 `try_next`；新增异步 TCP 客户端 `NetClient`（连接、hello 握手、发送/接收、超时、按条件等待、关闭写端）；`NetError` 扩展 Io/Timeout/Protocol |
| mhqs-server | 新增库 `spawn_server`/`RunningServer`/`ServerConfig`：tokio TCP 监听、`30 Hz` 固定 tick（默认）、`20 Hz` 快照广播（默认）、握手超时前需 hello；每连接独立 Push 队列与顺序号、backpressure 有界通道、已加入门控；输入限流 60/s、交互限流 10/s（TokenBucket）；广播快照/视角/皮肤/主题/氛围事件；校验失败返回稳定错误码；断线保留成员状态并支持令牌重连；CLI 支持 `--addr/--room/--max-players/--tick-hz/--snapshot-hz/--reconnect-seconds/--check`；新增 `examples/room_demo.rs`（8 客户端实机演示） |
| mhqs-scene | `MapDefinition` 新增可选 `allowed_themes`（默认回退 `[theme_id]`），校验非空/去重/包含默认主题；`basic_kitchen.json` 允许 `default`/`farm_banquet`/`tang_banquet`/`night_market` 四主题；baker `map-info` 输出主题列表 |
| 资产与脚本 | 因新增主题/氛围中文文案重裁字体子集（579 字符，230,812 字节）并重写清单；新增 `scripts/smoke_m3.sh`；`THIRD_PARTY_NOTICES` 补充 tokio/mio/socket2/signal-hook-registry/tokio-macros |

## 2. 验收对照

| M3 验收要点 | 证据 | 结果 |
|---|---|---|
| 多客户端同房同步 | `crates/mhqs-server/tests/room_sync.rs`：8 个真实 TCP 客户端全部加入同一房间；第 9 人返回 `RoomFull`；客户端 0 发送 6 帧移动输入后，8 个客户端在快照中看到相同的权威位置（`last_input_seq=6`，位置逐字节一致）；`room_demo` 输出 `movement.all_clients_identical=true`、`snapshots_received=8` | 通过 |
| 服务端裁决一致 | 单元测试：输入模长 2.0/NaN/∞/seq=0/重复 seq 全部拒绝；单步位移严格等于 `PLAYER_SPEED/30`；斜向输入夹紧为 1.0；断线玩家不可操作；交互按真实距离判定（客户端谎报 `expected_distance=0.1` 仍返回 4004 `OutOfRange`）；网络测试验证重复序号与超限输入返 `InvalidInput`、非单调 Envelope 序号返 `BadRequest`、输入/交互限流；房间满员返回 `RoomFull` | 通过 |
| 视角/皮肤/地图状态同步 | 客户端 1 `view_set=top_down`、客户端 2 `skin_select=chef_jade`、客户端 3 `map_theme_select=farm_banquet`，8 个客户端均收到广播且后续快照中 `view/skin/room.theme_id` 一致；非法值分别返回 `ViewNotAllowed`/`SkinUnavailable`/`ThemeUnavailable`；地图 4 主题校验测试 | 通过 |
| 氛围事件同步 | 客户端 5 发送 `banquet_event open`，8 个客户端均收到 `banquet_event_broadcast`（kind=open、table_1、消息无数字）；立即再次请求返回 `BanquetCooldown`（每人 3s/全房 1s）；玩家举杯产出 `toast` 氛围事件并受 1s 举杯冷却；`AtmosphereEvent` 仅描述文本 | 通过 |
| 重连 | 断开客户端 1（玩家 2）后，其他客户端快照观察到 `connected=false`；错误令牌返回 `ReconnectExpired`；正确令牌返回 `session_resumed`，保留视角 `top_down`、房间主题与玩家状态并可继续接收快照；单元测试覆盖 120s 窗口过期后清理成员并释放名额 | 通过 |
| 无结算界面 / 红线 | 快照与氛围事件序列化文本断言不含 `score/rating/ranking/settlement/winner` 字段；无完成度阈值/奖励/概率逻辑；客户端 HUD 保持无结算界面 | 通过 |
| 工具链与合规 | `scripts/smoke_m3.sh` 输出 server probe 与 8 客户端 demo JSON；`baker verify`/`lint` 全绿；字体子集与清单已重烘焙 | 通过 |

## 3. 质量门禁

| 项目 | 命令 | 结果 |
|---|---|---|
| 格式 | `cargo fmt --all -- --check` | 通过 |
| 静态检查 | `CARGO_TERM_COLOR=never cargo clippy --workspace --all-targets -- -D warnings` | 通过（0 warning） |
| 测试 | `VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json cargo test --workspace` | **156 passed, 0 failed**（M2 为 143；新增 13 项） |
| 合规 | `cargo deny check` | `advisories ok, bans ok, licenses ok, sources ok` |
| 资产完整性 | `mhqs-asset-baker verify --root .` / `lint --root .` | `verified 25 assets` / `lint ok` |
| M3 实机演示 | `./scripts/smoke_m3.sh` | 8 客户端加入/同步/广播/裁决/重连全部通过 |

### 演示输出摘要（`./scripts/smoke_m3.sh`）

- 服务端：room 1、30 Hz tick、20 Hz 快照、8 人上限、4 套可切换主题。
- 8 个真实 TCP 客户端：移动后 8 端位置一致（`all_clients_identical: true`）；视角 `top_down`、皮肤 `chef_jade`、主题 `farm_banquet` 全员同步。
- 裁决：越距交互 `ok:false, error_code:4004, message:"附近没有可交互的物件"`。
- 氛围事件：`open` 开席事件 `event_id:1, table_id:"table_1", message:"开席：众人入座，堂内灯火渐暖。"`。
- 重连：玩家 7 丢弃连接后以令牌恢复成功（`resumed: true`，保留视角）。

## 4. 验证过程中修复的问题

1. **`ServerError` 命名冲突**：协议载荷类型 `mhqs_protocol::ServerError` 与服务端启动错误同名；服务端启动错误改名为 `ServerStartError`。
2. **房间容量与断线重连窗口**：断线成员在重连窗口内仍占用名额（防止新玩家占满后原玩家无法恢复），过期清理后释放；测试分别覆盖满员拒绝与窗口过期释放。
3. **多人座位归属**：单机逻辑直接选择最近座位；多人房间改为排除已被其他玩家占用的 `table/seat`，满座返回 `SeatTaken`。
4. **广播与响应交错**：加入响应前会收到快照广播，测试客户端使用 `recv_until` 按消息类型/条件读取，避免假设消息顺序。
5. **地图主题配置与字体**：新增主题文案触发字体子集重裁（579 字符）；地图新增 `allowed_themes` 后重写清单哈希并复验。

## 5. 已知限制与后续

- 窗口客户端目前仍是单机渲染；M3 交付的联机能力由真实 TCP `NetClient`、权威服务器与 8 客户端集成测试/演示覆盖。M4 将接入 wasm 浏览器端与远程玩家渲染。
- 当前快照为全房广播（8 人规模）；100 人扩展、AOI 实体过滤（150 上限）、增量快照与背压降级在 M4 实现。
- 传输为长度前缀 JSON over TCP；TLS/反向代理网关、WebSocket 传输与浏览器兼容在 M4/M5 落地。
- 重连令牌由服务器时间/进程号盐值 + SHA-256 生成，尚未接入正式账号鉴权服务；令牌有效期/吊销在后续账号体系补齐。
- 服务器房间仍在内存运行，SQLite 仓储暂仅服务客户端菜谱持久化；房间快照持久化与恢复演练在 M5 运维阶段接入。
