# 更新日志（Changelog）

本文件记录灯塔协议（Lighthouse Protocol）各版本的重要变更，格式参考 Keep a Changelog 惯例。

## [3.0.3] - 2027-01-02

补丁版本 `v3.0.3`（面向 Windows 上的 Kimi Code Desktop）：为意图闸补全「对话模式 A/B 与质量风险裁决」。`kimi.plugin.json` 的 `version`/`name`、工具总数（17）、302 项自检口径保持不变；`SYSTEM.md` 更新为 31,981 字节（仍 <32,000 字节预算）。

### 新增
- **意图闸对话模式 `dialogue_mode`（`A`/`B`）**：`record_intent_review` 新增可选参数 `dialogue_mode`，省略时保留 3.0.2 旧真值表兼容。
  - **模式 A（纯问答）**：只允许 `classification=complete`、`decision=continue`、`gaps=[]`，直接解释后等待用户下一步；含执行意图时须按模式 B 申报。
  - **模式 B（含执行意图）**：默认补全后执行——`continue` 必填 `refined_requirement`（补全后的完整要求/优质完成形态）；`material_gap+continue` 仅限非三硬码且不含 `G-CONFIRM`，须完整 `assumptions`（每条非空 `basis`/`impact_if_wrong`）＋`refined_requirement`；`G-CONFIRM` 需确认走 `ask`。
  - **质量风险 `classification=quality_risk`**：无明显错误但按当前理解执行会致效果差/品质差；`error`/`conflict`/`overreach`/`quality_risk` 只许 `stop`。模式 B 下任意 `decision=stop` 必填 `adjudication{issue,recommendation,options[]}`（issue、recommendation 非空；options 若有每项非空白），停止时向用户说明问题点、意见与建议选项供其裁决。
  - 状态落盘新增 `state.sessions[sid].intent.dialogue_mode`（意图白名单 8 字段）；MCP schema 的 `classification` enum 增 `quality_risk`，新增 `dialogue_mode`/`refined_requirement`/`adjudication` 属性（`required` 仍 `["session_id","classification","decision"]`）。
  - 提醒文案（`lh-core::copy` 的 `INTENT_GATE_REMINDER` 与 `INTENT_MISSING_REMINDER`）、`hard_stop` Stop 文案（追加「说明时讲清问题点、你的意见与建议选项，供用户裁决。」）、`SYSTEM.md`、README、SKILL 已同步。

### 测试
- 新增 `lh-intent/tests/dialogue_mode_rules.rs`（10 项真值表与旧口径兼容单测）；lh-core `l10_governance` 新增 4 项工具级用例（dialogue_mode 持久化与非法值拒绝、quality_risk+adjudication、旧口径 quality_risk 只许 stop、B material_gap+continue 在 ask 配置放行）；同步 lh-mcp r12/r13 schema 断言、lh-hook hard_stop 文案断言与 lh-cli 打包断言（SYSTEM.md 31,981 字节，added_section_lines=51 不变）。全量 `cargo test --workspace --all-targets --locked` 全绿、`lighthouse-tool.exe selftest` 302 PASS、`audit-no-node` 7/7。

## [3.0.2] - 2026-12-27

补丁版本 `v3.0.2`（面向 Windows 上的 Kimi Code Desktop）：集中修复提醒与子代理计数/时机、heredoc 解析的四类误报根因。`kimi.plugin.json` 的 `version`/`name`、`SYSTEM.md`（31,897 字节）与 302 项自检口径保持不变。

### 修复
- **老板需求账本 `/steer` 并发重复提醒**：`boss_req_steer` 原复查锁在 HTTP 发送与写 `last_sent_at` 之前释放，并行 Post 进程可在几十毫秒窗口内同时通过检查造成双发（实测 72ms 内两条，历史另有 14ms）。现改为锁内先写入带唯一 `claim_id` 的占用再释放锁；明确失败（HTTP 失败码/发送前检查未过）仅在 `claim_id` 仍为当前认领者时回滚原值并保留 30s 失败退避；HTTP 超时（服务端可能已收到）在认领归属校验下记录以 `u` 前缀标识的未闭环条目集合指纹（写入既有 sidecar 字段 `unconfirmed_batch_hash`）并保留 30s `last_attempt_at` 退避，同一未闭环条目集合不再重投（普通批与压缩重投批跨形式同集合同样去重），新需求使批次哈希变化后仍可发送，不改 R13 新 hash 120s 既定策略。
- **运行中子代理数量重复计数**：`running_subagents_excluding_call` 原把钩子标记键（类型名）、wire 目录 ID（`agent-N`）与未落回执 `Agent` 调用占位（`call:...`）直接按字符串取并集，1 个子代理可被算成多个并污染等待守卫与 Stop/交班计数。现解析主 wire `subagent.spawned`（`parentToolCallId`/`subagentId`/`subagentName`/`runInBackground`）关联真实代理，统一由 `build_running_units` 先合并真实 ID 运行单元（保留前台/步骤元数据，同 ID marker 不覆盖）再按 marker `count` 扣除已确认运行与近期已终结槽位、只补未解释余量（半行未解析调用不多扣），已终结关联代理不再误算 pending；排除单个父工具调用只排除无 linked 占位而保留仍存活 linked 子代理，近期终结槽位按真实终结代理 ID 去重且仅在终结证据成立时扣除；`running_subagents*` 各入口共用同一单元构建器。
- **子代理等待提醒送达时机错（前台阻塞 + 宿主延迟投递）**：前台子代理阻塞主循环至返回，宿主把 `/steer` 压到 `turn.ended` 后才落盘，导致子代理完成后才收到「子代理尚未返回」。现 Post 守卫跳过显式前台子代理与同一 step 并行派生的兄弟工具；`user-prompt-submit` 新增等待提醒送达时刻实时复核（无后台子代理则提示上条已失效作废，有则给出实时准确数量与 ID），且复核后 steer 载荷统一静默早退、不再叠意图闸/写集/激活提醒；`is_steer_payload` 与等待复核共用同一来源判定：识别 `is_steer`、`lighthouse_guard` 元数据与 `lh-wait-`/`lh-bossreq-`/`lh-l10gov-` 前缀 ID，对带非插件 `prompt_id`（如宿主真人 `msg_…`）的真人输入不再仅凭守卫样式文本前缀改判 steer 或进入等待复核，避免守卫 steer 叠加提醒的同时不误吞老板本人手打的新需求。
- **Bash heredoc 正文误解析与安全防绕过**：原分词器把 heredoc 正文当 shell 行扫描，把 Python `len(s) > 600:` 解析成重定向写文件 `600:`（产生幽灵未申报写文件），也可能把正文里的 `git push` 误当 shell 命令段。现识别 `<<`/`<<-`（区分 `<<<`），定界符复用主分词器同一套 `QuoteMode` 状态机与转义解码函数（支持 `E'OF'`、`$'EOF'`、`$"…"`、双引号内 `\` 仅在 `$`/反引号/`"`/`\`/换行前特殊处理、反斜杠拼接、`<<''` 空定界符空行结束，以及未展开 `$(…)`/`${…}`/反引号平衡组按 Bash 字面定界词处理）做符合 Bash 规则的 shell 引号移除，换行（含注释行尾换行）后按定界行跳过正文；定界符无法无歧义解析为单行词时不登记跳过（fail-closed 继续逐行扫描，不吞后续真实 `git push` 或重定向）。命令行自身重定向（`> out.txt`）与后续/命令段末 `git push` 照常捕获。

### 测试
- 新增 3 个独立测试文件共 26 项回归测试（`r20_heredoc_scan.rs` 9 项、`r20_subagent_dedup.rs` 7 项、`r20_reminder_falsepos.rs` 10 项，含 9 项基础误报复现与 17 项独立审查对抗加固），基础复现经独立审查在基线 `fe741dd` 上验证先红后绿；既有测试断言 0 删改；`cargo fmt --check`、`cargo clippy -D warnings` 与全工作区串行测试（125 个测试目标、1,185 passed / 0 failed）全绿。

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
