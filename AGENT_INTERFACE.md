# Agent Interface

The engine exposes a local/CI-only agent interface so coding agents can run
scenes headlessly, inspect structured state, capture screenshots, and verify
deterministic replay hashes.

## Constraints

- Transport: MCP server over stdio (newline-delimited JSON-RPC 2.0), binary `mhqs-mcp`.
- Scope: local development and CI only; never exposed to production clients.
- No AI Skill or offline creative tool enters the runtime critical path.
- Agent outputs are observation/verification data; they must not introduce
  scoring, ranking, settlement, or ending systems.

## Launch

```bash
cargo build -p mhqs-mcp
VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json ./target/debug/mhqs-mcp --root .
```

Options: `--root <dir>`（仓库根目录，默认 `.`）、`--map <asset-id>`（默认 `map.basic_kitchen`）、`--stdio` / `--headless`（兼容 MCP 客户端启动参数，可省略）。

## MCP methods

`initialize`（返回 `protocolVersion: 2024-11-05`、`serverInfo.name: mhqs-mcp`）、`ping`、`tools/list`、`tools/call`、`resources/list`、`prompts/list`。
未带 `id` 的通知（如 `notifications/initialized`）不返回响应。未知方法返回 `-32601`，解析失败返回 `-32700`。

## Tools (M1–M5)

| Tool | Arguments | Result |
|---|---|---|
| `scene_run` | `script?`, `map?`, `view?`, `quality?`, `width?`, `height?` | 执行脚本并渲染一帧，返回 `outputs`、`state`（player/recipe/served/log/fingerprint/animation_state/audio 等）与 `frames` |
| `screenshot` | `path`（必填）, 其余同上 | 渲染并保存 PNG，返回尺寸、`ImageStats` 与状态摘要 |
| `assert_entity` | `target`（点分路径，如 `player.seated`、`recipe.name`、`served.0.name`、`audio.mode`）, `script?`, `equals?` / `non_empty?` / `contains?` | `passed`、`actual`、`expectations` |
| `assert_screen_nonblank` | `script?`, `path?`, `min_variance?`, `view?`, `quality?`, `map?` | 渲染一帧并校验亮度方差、动态范围与变化像素比例，返回 `passed` 与 `stats` |
| `replay_hash` | `script`（必填）, `map?`, `view?`, `quality?` | 两次全新无头会话回放同一脚本，比较状态指纹、输出与完整摘要，返回 `passed`/`fingerprint` |
| `audio_describe` | `script?` | `audio.mode`（`device`/`silent`）、已加载音效（采样率/帧数/时长/总线/循环）、播放日志 |
| `festival_describe` | `now_ms?` | 服务器时钟下当前节日外观（id/名称/颜色/装饰/叠加层）与即将到来的节日；仅外观，无数值加成 |
| `room_simulate` | `players?`（2–100）, `ticks?`（1–300）, `map?` | 确定性房间模拟：区域列表、路人生成点、AOI 最大可见数（半径 4m/上限 150）、状态指纹 |
| `ugc_review_flow` | 无 | 临时目录端到端验证 UGC 审核门：风险上传拒绝、未审核不下发、approve 后可取且哈希一致、收集解锁、举报与下架 |
| `ops_backup_drill` | 无 | 临时目录演练备份→校验→恢复演练→改动→还原，返回备份哈希、完整性、表记录数与恢复结果 |

工具结果以 MCP `content: [{type: "text", text: "<JSON>"}]` 返回，结构化字段在 JSON 内；未知工具返回错误码 `-32602`。
M4/M5 工具均为观察/验证数据，不写入线上数据，不引入评分、排名、结算或概率逻辑。

## Script commands (shared with `mhqs-client --headless --script`)

以换行或 `;` 分隔，`#` 开头为注释：

| Command | Effect |
|---|---|
| `wait <seconds>` / `advance_ticks <n>` | 推进固定 30 Hz 模拟 |
| `move_to <x> <z>` | 按导航网格寻路并行走，返回是否到达 |
| `interact` | 在当前位置交互（取料/切配/下锅/装盘/上桌/入座/举杯） |
| `select <ingredient>` | 选择食材（`cabbage`/`chicken` 等 16 种） |
| `cycle [step]` / `cycle_ingredient [step]` | 切换备选食材 |
| `set_view <first_person\|third_person\|top_down>` | 切换视角 |
| `set_quality <low\|medium\|high>` | 切换画质档 |
| `orbit <degrees>` / `zoom <factor>` | 俯视相机旋转 / 缩放 |
| `render` / `screenshot [path]` | 渲染一帧 / 保存 PNG |
| `recipes` | 列出 SQLite 仓储中已保存的菜谱（未启用 `--db` 时为空数组） |
| `state` | 返回完整状态摘要 JSON（含 `recipe.style`/`recipe.tag_groups` 与 `store.recipes`） |

## Recipe persistence (M2)

`mhqs-client --db <path>` 启用 SQLite 仓储（`mhqs-data::SqliteRepository`）：装盘生成菜谱时自动保存，重启后通过 `recipes` 命令或状态摘要 `store.recipes` 读取。`mhqs-mcp` 保持无状态内存会话，不写数据库。

## M4/M5 end-to-end workflow

`scripts/smoke_m5.sh` 启动真实 `mhqs-mcp` 进程，依次验证握手、10 个工具列表、`festival_describe`、两次 `room_simulate` 指纹一致、`ugc_review_flow` 审核门与 `ops_backup_drill` 备份还原。工具均不依赖 GPU，可在 CI 无头环境运行。

## Example (JSON-RPC over stdio)

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"replay_hash","arguments":{"script":"select cabbage; move_to -4.9 -4.4; interact"}}}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"assert_entity","arguments":{"script":"select cabbage; move_to -4.9 -4.4; interact","target":"player.carried","equals":["白菜"]}}}
```

## Notes

- 每个工具调用创建全新无头会话，天然隔离且可复现；无音频设备时音频为静音模式但完整记录触发日志。
- 画面统计与基线比较辅助位于 `mhqs-testkit`（`ImageStats`、`DiffReport`、`deterministic_replay`）。
- 集成测试：`crates/mhqs-mcp/tests/stdio.rs` 启动真实二进制并覆盖握手、工具列表、错误码与全部 10 个工具。
