# 满汉全席 (Manhan Quanxi)

多人 3D UGC 烹饪经营游戏，纯自由集体宴席：一起做宴席、一起开席、一起吃、一起整活。

- 许可：Apache License 2.0（见 [LICENSE](LICENSE)）
- 架构：[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
- M1 计划：[docs/M1_PLAN.md](docs/M1_PLAN.md)

## 项目红线

- 无评分、无评审 NPC、无米其林星级、无结算、无结局、无排名、无排行榜。
- 无完成度条、无氛围值公式、无贡献度数值、无成就数值。
- 无节日/菜谱数值加成、无概率抽取、无真实支付。
- 客户端不可信；服务端权威校验合法性；未审核资产不下发。

## 当前状态

**M1-01：Cargo workspace 与开源仓库基线**。

当前仓库包含：

- 17 个引擎/客户端/服务器/工具 crate 的骨架与依赖方向定义。
- 开源治理文件、Issue/PR 模板、CI 工作流、cargo-deny 配置。
- 架构与 M1 计划文档。
- 占位入口，尚无游戏功能；核心循环、渲染、资产、音频、贴图、Agent 接口从后续任务开始实现。

## 环境要求

- Rust 1.92.0（由 `rust-toolchain.toml` 固定）
- rustfmt、clippy
- cargo-deny（用于许可证与依赖审计；可执行 `cargo install cargo-deny --locked` 安装）

## 常用命令

```bash
cargo check --workspace --all-targets
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo deny check
```

## 目录结构

```text
crates/                 自研引擎与游戏 crate
  mhqs-core/            核心循环、固定 tick、ECS、资源
  mhqs-scene/           场景图、AOI
  mhqs-render/          wgpu 渲染、PBR、CSM、后处理
  mhqs-asset/           资产加载、清单、KTX2 转码编排
  mhqs-animation/       骨骼动画、状态机
  mhqs-physics/         碰撞与触发区
  mhqs-input/           输入映射
  mhqs-ui/              HUD 与菜单
  mhqs-audio/           kira 混音调度
  mhqs-protocol/        协议信封与错误码
  mhqs-net/             复制层（占位）
  mhqs-game/            配方规则、交互合法性、宴席领域模型
  mhqs-client/          客户端入口
  mhqs-server/          服务器入口（占位）
  mhqs-data/            数据服务（占位）
  mhqs-mcp/             Agent MCP 接口
  mhqs-testkit/         测试工具
tools/mhqs-asset-baker/ 离线音频/贴图烘焙工具
assets/                 官方资产与清单
configs/                配置
maps/                   地图配置
docs/                   架构与计划文档
```

## 参与贡献

请阅读 [CONTRIBUTING.md](CONTRIBUTING.md)、[CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) 与 [SECURITY.md](SECURITY.md)。

## 许可证

除非另有说明，本项目源码以 Apache License 2.0 授权。依赖与离线工具记录于
[THIRD_PARTY_NOTICES](THIRD_PARTY_NOTICES)，资产许可记录于
[ASSETS_LICENSE.md](ASSETS_LICENSE.md)。
