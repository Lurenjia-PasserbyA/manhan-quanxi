<!-- SPDX-License-Identifier: Apache-2.0 -->

## 变更说明

<!-- 描述变更动机、范围与实现要点 -->

## 关联 Issue

<!-- 关联 Issue 或任务编号，如 M1-01 -->

## 测试结果

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo check --workspace --all-targets`
- [ ] `cargo test --workspace`
- [ ] `cargo deny check`
- [ ] 手动验收（如有）

补充说明：

## 许可证声明

- [ ] 新增源码文件已包含 `SPDX-License-Identifier: Apache-2.0`
- [ ] 新增依赖许可证兼容，并已登记 `THIRD_PARTY_NOTICES`
- [ ] 未引入未评审的强 copyleft 依赖

## 资产来源声明

- [ ] 无新增资产
- [ ] 新增资产已登记 `ASSETS_LICENSE.md` 与 `ASSET_PIPELINE.md`，包含来源、作者、许可、版本、哈希
- [ ] 未提交未授权、盗用或含第三方商标/肖像/版权的资产
- [ ] AI 生成资产已记录工具、提示词/参数与许可声明

## 安全影响

<!-- 描述安全边界、输入校验、权限、上传审核、日志脱敏等影响；无则写“无” -->

## 项目红线检查

- [ ] 未引入评分、评审 NPC、星级、排名、结算、结局、完成度条等设计
- [ ] 未让客户端裁决核心合法性或未审核资产下发
- [ ] 未引入真实支付、概率抽取、敏感个人信息存储
- [ ] 未硬编码密钥；日志已脱敏
