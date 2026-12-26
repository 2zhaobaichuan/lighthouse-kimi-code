## 改动摘要

<!-- 简要说明本 PR 改了什么、为什么改。 -->

## 关联问题 / 规格

<!-- 关联 Issue 编号或对应规格段落（如有）。 -->

## 测试与质量门证据

<!-- 在 Windows 本机运行并贴结果摘要（命令见 CONTRIBUTING.md 与 .github/workflows/test.yml）： -->
- [ ] `cargo fmt --manifest-path lighthouse-rs/Cargo.toml --all -- --check` 通过
- [ ] `cargo clippy --manifest-path lighthouse-rs/Cargo.toml --workspace --all-targets --locked -- -D warnings` 通过
- [ ] `cargo test --manifest-path lighthouse-rs/Cargo.toml --workspace --all-targets --locked` 通过
- [ ] `lighthouse-tool` `selftest` 全量自检通过（当前基线 302 PASS：账 A 274 + R 账 28，若改动自检请说明账项变更理由）
- [ ] `audit-no-node <插件包目录>`（7/7）与 `audit-intent-purity lighthouse-rs/crates/lh-intent` 通过（包内无脚本运行时依赖、意图层纯度合规）

## 硬边界与兼容性核对

- [ ] 未破坏技术插件标识：`name`/`mcpServers` 键、签名头 `由换窗助手生成`、11 个 hook 注册、工具数量契约（默认 17，开关组合 11/13/16）。
- [ ] 诚实边界未夸大：不把默认 `advisory` 写成默认全硬拦，不声称做自然语言语义分类，不声称预授权豁免硬闸或 5 类硬底线。
- [ ] 若修改 `lighthouse/` 插件包内非二进制文件，已同步打包底本与打包链生成物（单一事实源，不手改生成物双套漂移）。

## 隐私与脱敏自查（必查）

- [ ] 改动中**不含** `.lighthouse/`、`~/.kimi-code/`、`state.json`、`wire.jsonl`、`monitor.log`、`caller_proofs` 等本地运行产物或日志。
- [ ] 改动与提交信息中**不含**真实令牌/密钥/Cookie、个人用户名路径（如 `C:/Users/<真实用户名>`）、本机主机名或私人项目内容；测试夹具一律使用 `tester`/`example.com` 等中性占位。
