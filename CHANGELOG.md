# 更新日志（Changelog）

本文件记录灯塔协议（Lighthouse Protocol）各版本的重要变更，格式参考 Keep a Changelog 惯例。

## [3.0] - 2026-12-27

灯塔协议 3.0（副名「超长工程解决方案」）原生 Rust 自包含发行版，面向 **Windows 上的 Kimi Code Desktop**，定位为超长工程流程治理解决方案：自动换窗接力是物理底座之一，不是全部能力。

### 新增
- **原生 Rust 自包含插件包**：10 个文件、2 个可执行文件（`lighthouse-mcp.exe` 与 `lighthouse-tool.exe`），不含 `.mjs`/`.py` 运行脚本、无需外部脚本运行时；面板副名为「灯塔协议 · 超长工程解决方案」。
- **意图闸与原话核验**：5 种分类、6 类缺口码、3 种决策；老板原话做机械子串核验（剔除 hook、系统 steer、接力包与通知文本，拒跨段拼接），区分老板直发指令与转贴素材。
- **老板需求账本与结构归纳**：真实用户消息自动记账、七栏归纳结构卡、交班前未闭环检查与交班代次保护；明确不做自然语言语义分类，机械核验与模型判断职责分离。
- **写集治理与硬禁止黑名单**：三级写集授权、批次申报与文件/LOC 预算、备份可逆性检查、默认六类 `deny_actions`（如 `git_push`/`reset_hard`/`delete_non_temp` 等）与受确认保护的删除豁免、支持 `advisory`/`strict` 分档执行。
- **风险确认与风险预授权闭环、持续指令**：风险预授权只免除重复询问，不关闭硬闸、不豁免硬底线；`until_done` 持续施工指令绑定目标与真原话，交班后仍可核验续行授权来源。
- **主会话来源凭据与子代理隔离/等待保护**：受保护工具要求 PreToolUse 凭据与对应 agent `wire.jsonl` 的 `tool_call_id` 归属一致，防子代理冒用父会话 `session_id` 交班、绑定或暂停；子代理运行时主窗口等待保护与明确并行授权通道。
- **只读取证与受控交班**：`trace_archive`/`trace_relay`/`trace_wire`/`trace_artifacts` 只读有界取证；`request_window_switch` 支持 `expected_current_handoff_id` 防重放与 head 代次推进、`adopt_handoff` 人工/失败接管核验、目标档案体量分档预算与主动换窗提醒。
- **仓库工程化配套**：简体中文与英文双语 README 互链、`CONTRIBUTING.md`、`SECURITY.md`、Issue 表单与 PR 模板、Windows CI（`cargo fmt --check` → `cargo clippy -D warnings` → `cargo test` → `selftest`）。

### 规模契约（保持不变）
- 默认 **17 个 MCP 工具**（按功能开关组合为 11/13/16）、**11 个 hook 通道**、3 个斜杠命令、`SYSTEM.md` 31,897 字节（仅白名单增补 `select_tools` 一项，仍低于 32,000 字节预算）。
- 原生自检 `selftest` 为 **302 PASS**（账 A 274 PASS ＋ R 账 28 PASS）；交接文件签名头、技术插件标识 `name`/`version`/`mcpServers` 保持稳定。

### 修复
- **反复提醒误报根因修复（R19，补丁版 `v3.0.1`）**：①宿主 `btw` 侧边追问（主代理忙时用户的只读分支问答，wire `variant:btw` 注入、`profile.bind` 为 `agent`）曾被按 `agents/` 目录扫描误当子代理，老板每次侧边追问都会让它「复活」并触发等待守卫 `/steer`、改写工具结果、跳过主会话 Stop 并拒绝交班；现以单一身份谓词统一供运行列表、终止对账回收与 L15 子代理计数使用（fork 子代理与 Swarm 成员仍正常识别）。②真实 wire v1.5 以 `turn.prompt` 开启回合而无 `turn.started`，旧生命周期读取漏掉它导致运行中子代理恒判 `Unknown`；现纳入 `turn.prompt` 起点（损坏 wire 含半截尾行仍 `parse_error` fail-closed 不变）。③前台 `Agent` 自身 PostToolUse 早于 `tool.result` 落盘，导致刚完成的 `Agent` 被当成 `call:tool_...` 运行中子代理自触发守卫；现守卫评估时排除本次刚完成的 `tool_call_id`（其他运行子代理仍正常拦截）。④纯加载工具定义的元工具 `select_tools` 加入等待白名单。⑤`Agent`/`AgentSwarm` 回执代理 ID 改为优先精确提取 `agent_id` 头字段与结构化字段，不再被报告正文提及的 `agent-N` 编号污染而卡永久 pending；`subagent_wait` 与 `boss_req` 的 `/steer` 增加对 L15 近发 `/steer` 的短窗口避让（12s/30s，走既有节流与退避重试，`updatedToolOutput` 与账本提醒不丢）。新增 11 项对抗集成测试。
- **MCP stdin EOF 排空竞态（CI 间歇失败根因）**：旧版服务端在 stdin 关闭后仅等待 2 秒就强制退出进程。当客户端按标准一次性管道方式（如 `spawnSync`）发完请求立即关 stdin、而慢请求（如交班在多事务刷盘/多请求并发下超过 2 秒）尚未完成时，在途 worker 线程被中途终止：既导致响应丢失（进程退出码 0 但 stdout 无对应响应，客户端拿到 `no response`），又可能把交班状态留在未完成阶段或在持有 `state.lock` 时留下孤儿锁文件，使后续 15 秒陈旧窗口内的状态写入连续超时失败。现改为与原始 Node 服务端一致的语义：stdin EOF 后等待所有在途请求处理完毕、响应写完并刷新后再退出。
- **`update_state` / `update_state_try` panic 泄锁**：原实现手工在闭包后释放 `state.lock`，若 `mutator` panic 展开则跳过释放。现引入私有 RAII 锁守卫，确保正常返回、`Err` 早退与 panic 展开路径均释放锁；15 秒陈旧锁 mtime 门槛与 3 秒默认锁超时合同保持不变。新增 4 个真实子进程与 panic 注入对抗测试。
- **测试隐私占位清理**：测试用例中的个人用户名路径全部替换为 `C:/Users/tester/` 中性占位，测试断言语义不变。
- **老板需求账本与原话核验排除插件 `/steer` 守卫通知**：宿主 `/steer` 通知在会话 wire 中以 `origin.kind="user"` 与 `origin.clientMetadata.lighthouse_guard` 落盘。旧过滤器只按少量文本前缀排除且未识别该结构化守卫标记，导致插件自身的写集治理提醒、上下文守卫提醒、子代理等待提醒与需求账本提醒被老板需求账本误当成「老板新输入」入账、触发重复提醒与收工首拦，并可能混入原话核验候选消息池。现于单一事实源收拢并扩展排除前缀表、新增 `lighthouse_guard` 元数据守卫判定（文本提取与候选池各入口统一跳过，需求账本在剥离元数据前对原始事件判守卫），同时保留真人插话、斜杠参数与正常元数据的识别，附 6 项独立对抗集成测试。

### 已知边界
- 完整体验仅支持 **Windows 上的 Kimi Code Desktop**；纯 CLI（`kimi -p`）无本地 HTTP 服务，`/steer` 等依赖本地服务的提醒通道不可用。
- 意图闸与风险确认基于机械原话核验与结构化字段校验，不做自然语言语义分类；默认写集治理模式为 `advisory`（记录与提醒），`strict` 需显式开启。
- 预授权与持续指令不覆盖：待用户拍板的非技术事项、权限审批闸、硬禁止规则与 5 类硬底线。
