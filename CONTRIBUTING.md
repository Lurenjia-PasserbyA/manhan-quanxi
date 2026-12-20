# Contributing to Manhan Quanxi

感谢参与《满汉全席》。提交贡献前请阅读以下约定。

## 开发环境

- Rust 1.92.0（`rust-toolchain.toml` 固定）
- 组件：`rustfmt`、`clippy`
- 许可证审计：`cargo-deny`（建议 `cargo install cargo-deny --locked`）

## 分支与提交

- 默认分支为 `main`；功能与修复使用短生命周期分支。
- 提交信息清晰描述变更动机与范围，推荐 Conventional Commits 风格。
- 所有提交必须包含 DCO 签署：

```bash
git commit -s -m "feat(core): add fixed tick scheduler"
```

提交即表示你同意 [Developer Certificate of Origin 1.1](https://developercertificate.org/)。
项目默认采用 DCO，暂不引入 CLA。

## PR 检查项

提交 PR 前请确认：

- [ ] `cargo fmt --all -- --check` 通过
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` 通过
- [ ] `cargo check --workspace --all-targets` 通过
- [ ] `cargo test --workspace` 通过
- [ ] `cargo deny check` 通过
- [ ] 新增源码文件包含 `SPDX-License-Identifier: Apache-2.0`
- [ ] 变更说明、测试结果、许可证声明、资产来源声明、安全影响已填写
- [ ] 未引入完整游戏引擎、强 copyleft 依赖或未授权资产
- [ ] 未引入评分、评审、排名、结算、结局等被禁止的设计
- [ ] 未绕过审核下发未批准资产；未提交密钥或敏感信息

## 代码风格

- 使用 `rustfmt` 与 `clippy`；保持模块边界与依赖方向清晰。
- 组件保持数据导向；避免不可维护的超大文件。
- 配置驱动优先；固定 tick 与渲染分离；确定性逻辑避免系统时间与非注入随机。
- 新增公开 API 需有文档注释与测试。

## 资产与离线工具

- AI 生成资产与离线工具产物必须登记到 [ASSET_PIPELINE.md](ASSET_PIPELINE.md) 与
  [ASSETS_LICENSE.md](ASSETS_LICENSE.md)。
- 提交资产时声明来源、作者、许可、生成参数/种子与哈希。
- 禁止提交未授权、盗用或含第三方商标/肖像/版权的资产。
- 离线工具与 AI Skill 不得进入运行时关键路径。

## 安全披露

安全问题请勿公开提交 Issue，按 [SECURITY.md](SECURITY.md) 私下报告。

## 行为准则

参与项目即表示同意遵守 [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md)。
