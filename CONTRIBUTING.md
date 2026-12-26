# 参与贡献（Contributing to Lighthouse）

感谢关注灯塔协议（Lighthouse Protocol）3.0。本插件面向 **Windows 上的 Kimi Code Desktop**，核心价值是把「老板原话约束、意图补全确认、老板需求账本防漏、写集权限、风险确认与预授权、证据结清、只读取证、持续施工授权与跨窗接力」做成机器可核验的状态合同。欢迎提交 Issue 与 PR 帮助改进。

## 安全漏洞请勿走公开 Issue

涉及凭据泄露、隐私数据、错误交接、未经允许的写操作或其它安全风险时：
- 请使用 GitHub 仓库 **Security → Report a vulnerability**（私密漏洞报告，已开启）；
- 或按 `SECURITY.md` 的指引处理，切勿在公开 Issue 中提交令牌、Cookie、真实会话记录原文或个人路径。

## 仓库结构与单一事实源

- `lighthouse/`：可直接安装的 3.0 插件包（**10 个文件、2 个原生 exe**，无 `.mjs`/`.py` 运行脚本、无 `node_modules`）。
  - `bin/lighthouse-mcp.exe`：MCP 服务二进制。
  - `bin/lighthouse-tool.exe`：钩子（hook）与 CLI（`selftest`、`deploy`、`rollback`、`audit-no-node`、`audit-intent-purity` 等）二进制。
  - `kimi.plugin.json`、`SYSTEM.md`、`README.md`、`assets/`、`commands/`、`skills/`：清单、协议注入、说明与配套资源。
- `lighthouse-rs/`：完整纯 Rust Cargo workspace（crates：`lh-core`、`lh-intent`、`lh-hook`、`lh-mcp`、`lh-tool`、`lh-cli`）。
- `.github/workflows/test.yml`：Windows CI 唯一质量门定义（`fmt` → `clippy` → `cargo test` → `selftest 302`）。

**单一事实源约定**：修改 `SYSTEM.md`、`README.md`、`kimi.plugin.json` 等由打包底本生成的文件时，必须改对应的打包底本/打包代码（`lh-cli` 内 `assets` 与 `package.rs` 等打包链）并重新打包生成，禁止只手改生成物造成底本与包内文件双套漂移。自检账项 `ledger.rs`/`ledger.tsv` 与 `r_ledger` 计数受 `selftest` 302 硬约束，调整自检项须同步说明账项变更并保持契约测试一致。

## 开发环境

- 操作系统：**Windows**（钩子与路径合同针对 Windows 验收）。
- Rust：`stable`（见 CI `dtolnay/rust-toolchain@stable`，含 `rustfmt`、`clippy` 组件）。
- 命令行环境：推荐 PowerShell 7（`pwsh`）或 Git Bash；仓库文本文件统一 LF 签出（`.gitattributes` 已配置 `* text=auto eol=lf`、`*.exe binary`）。

## 本地质量门（提交 PR 前必跑）

在仓库根目录执行（与 `.github/workflows/test.yml` 完全一致）：

```bash
cargo fmt --manifest-path lighthouse-rs/Cargo.toml --all -- --check
cargo clippy --manifest-path lighthouse-rs/Cargo.toml --workspace --all-targets --locked -- -D warnings
cargo test --manifest-path lighthouse-rs/Cargo.toml --workspace --all-targets --locked
cargo run --manifest-path lighthouse-rs/Cargo.toml -p lh-tool --bin lighthouse-tool --locked -- selftest
```

两条纯静态/包审计命令（只读，不写目标目录；下面路径按实际产物目录替换）：

```bash
# 7 项无外部脚本依赖审计（参数为插件包目录；仓库根目录下的 lighthouse/ 即为预构建包目录）
lighthouse-rs/target/debug/lighthouse-tool.exe audit-no-node "$PWD/lighthouse"

# 意图层纯度审计（参数为意图 crate 根目录）
lighthouse-rs/target/debug/lighthouse-tool.exe audit-intent-purity lighthouse-rs/crates/lh-intent
```

## 打包与部署自检

从源码构建 release 并生成 10 文件插件包的方法见 `README.md` 的「从源码构建与打包」一节（`cargo build --release --locked` + `build_package` 示例）。公开发布预构建 exe 推荐使用 `RUSTFLAGS="--remap-path-prefix=..."` 去除编译机用户路径，避免二进制内嵌本机用户名。

`deploy`（整包升级）与 `rollback`（整包回滚）会自带备份、MCP 冒烟与自检/失败回滚逻辑；部署完成后需在 Kimi Code Desktop 插件面板对 `lighthouse` **禁用再启用**（或执行 `/reload`）让长驻 MCP 进程换成新二进制。

## 隐私与脱敏红线（仓库级硬要求）

本仓库已配置 Secret scanning、Push protection 与 `.gitignore` 忽略规则，但**第一道防线是贡献者本人不提交敏感数据**：

1. **绝不提交本地运行产物与日志**：`.lighthouse/`（含 `state.json`、`caller_proofs/`、监控日志）、`~/.kimi-code/` 下任何文件、`wire.jsonl`、`monitor.log`、`*.log`、`.ops-store/`、`target/`、本地备份目录。
2. **绝不写入个人身份信息**：真实用户名路径（如 `C:/Users/<真实用户名>/...`）、本机主机名、私人项目名、私人会话 ID（`session_<真实uuid>`）一律不得出现在源码、测试用例或文档中。测试夹具路径请使用 `C:/Users/tester/...`、`D:/proj` 或系统临时目录动态生成，邮箱用 `test@example.com`。
3. **绝不提交凭据**：token、API key、私钥、Cookie、密码（包括测试里看似真实的硬编码凭据——测试请用 `test-token-...` 等一眼可辨的占位字符串）。
4. **提交前自查**：运行 `git status --short` 核对新增文件清单，确认没有把本地工作历史或临时复现目录误加进来。

## PR 流程与审查约定

1. Fork 或在本仓分支修改（直接改默认分支的提交需维护者权限）。
2. 按 `.github/PULL_REQUEST_TEMPLATE.md` 填齐测试证据与隐私自查清单。
3. CI 全绿是合并前提；涉及安全边界（来源凭据归属、`deny_actions` 解析、写集硬闸、删除豁免、`quote_verify`、`boss_reqs`、`risk_consent`）的改动，应附带独立构造的正向/对抗负向测试用例，证明安全合同没有被削弱。
