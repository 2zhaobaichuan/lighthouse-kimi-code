# Lighthouse 协议（灯塔协议）3.0 · 插件包说明

> **2.8.0（2026-11-22）修复「嵌套根交班事故」**：支持当前已绑定目标向嵌套子项目根安全迁移，目标注册异常不再停用测量/Stop；API dry-run 与正式交班共享有效模型预检，宿主不暴露 `agent_config.model` 时可采用 wire 实际模型；失败恢复来源会话全部目标字段，明确区分 `not_created` / `needs_recovery` / `unknown`；新增 `adopt_handoff` 让人工窗口凭正式交接ID继承目标；剪贴板增加 PowerShell 回退且所有回执按真实结果生成。
>
> **2.7.2（2026-11-13）修复「上下文测量冻结与过期假健康」**：按 measured/turn_recorded/usage 三类事件取最新测量；缓存绑定会话与 wire，过期返回 stale/healthy=null，活跃会话测量失效可提醒和拦截。
>
> **2.7.1（2026-11-05）修复「子代理运行标记残留」**：子代理 completed/cancelled/异常退出或 SubagentStop 丢失时，按 agents/*/wire.jsonl 的结构化终止事件与 Agent 回执安全回收残留；Start/Stop、心跳、状态查询、监控及交班前校验共用同一判据。真实运行、后台未完成、同名并发未全部结束、损坏或无终止证据时继续 fail-closed，不用 TTL/重启规避。
>
> **2.7.0（2026-11-05）新增「分档提醒与简明指令」**：换窗通知改为短句编号步骤，明确保存、写进度、调用工具和 ok:true 完成标准，不使用情绪化威胁。超阈值后每上升 5 个百分点再次提醒；从首个新档位起，即使 enforce=once 也持续 Stop 拦截（20 秒防刷屏），直到交接成功或用户明确叫停并调用 defer_handoff。新增 soft_band/last_soft_pct/soft_count 状态与提醒日志。
>
> **2.6.0（2026-11-04）新增「全局默认与目标档案隔离」**：插件面板开启即对所有项目生效，无需档案、`.lighthouse/enabled` 或逐项目 init；仅 `.lighthouse/disabled` 与 `excluded_paths` 可显式关闭。每个新目标默认分配 `.lighthouse/goals/` 下的独立档案，已有绑定与接力继承不变；仅凭 cwd 不能确定目标时拒绝猜读。修复显式切换目标时误带当前会话档案的问题。
>
> **2.5.0（2026-11-04）新增「多目标与可核实交接」**：同项目不同会话默认有独立 `goal_id`；接力继承目标ID/标题/说明/档案。首条消息增加自动生效指令，API 创建后立即注册目标会话并注入其自身 session_id；`get_context_status`/`get_relay_context` 支持 goal_id。歧义查询 fail-closed，原样模板不再被当成 production+continue，API 非 2xx/断连不再被假报成功或盲目重放，交接记录显示 preparing/created/delivered/failed 等真实状态。
>
> **2.4.0（2026-10-22）新增「子代理隔离」**：子代理与主会话共用 session_id，旧版会把子代理的 Stop 当成主窗口超阈值、并允许子代理用父会话 id 触发交班（2026-10-22 事故）。2.4 用 `SubagentStart`/`SubagentStop` 维护运行标记：子代理回合不提醒、Stop 不拦截；`request_window_switch` / `defer_handoff` 只接受主会话调用（有子代理运行、或会话 wire 里查不到主会话刚发起的同名 `tool.call` → 拒绝，fail-closed）。
>
> **2.2.0（2026-10-18）新增「工作线与复工闸」**：接力包最前面声明本轮 `work_line`（production / toolchain / maintenance / research / mixed）与 `handoff_intent`（continue / await_user / await_decision / closed）。`work_line` 只定动作允许域（`toolchain` 不写小说正文）；新窗口是否直接续行看插件生成的 `resume_decision`（本轮用户消息授权 > 生效持续指令 > `handoff_intent` > 保守默认）：`proceed=true` 时按「下一步」直接开工，`proceed=false`（`default_ask`）时先验签、汇报并确认。
>
> **2.1.1（2026-10-17）修复**：Windows 下 API 换窗的 `metadata.cwd` 先发原生反斜杠路径（与 workspace root 同格式），服务端拒绝时再回退正斜杠；修复 `40001 metadata.cwd must equal workspace root`。

三层功能，一个插件，助手代码、生命周期钩子与自检全部内置为 **Rust 原生可执行文件**（Windows 包自包含，无需安装外部脚本运行时）。

## 第一层：灯塔协议 2.8（全局默认，按目标读档）

`SYSTEM.md` 注入每个窗口；插件在面板开启后即全局生效，不再识别档案或 `.lighthouse/enabled` 作为启用前提。最近一级 `.lighthouse/disabled` 或本机 `excluded_paths` 可显式排除目录。首条用户消息会下发【灯塔自动生效】、本窗口 session_id、当前目标ID、目标档案和验签格式；档案不存在时按当前任务补建当前目标档案。

生效时强制：

- **复工判定**：按插件生成的 `resume_decision` 执行（本轮用户消息授权 > 生效持续指令 > `handoff_intent` > 保守默认 `default_ask`）：`proceed=true`（directive/user_message/production+continue）时验签确认后直接按「五」开工；`proceed=false` 时先验签汇报确认；`work_line` 只定允许域（`toolchain` 不写小说正文），待拍板/权限/硬禁止照常停；
- **目标识别**：接力先读目标ID与目标档案；否则按 session_id/goal_id 查当前目标。新目标默认使用 `.lighthouse/goals/` 下的独立档案；已有显式绑定保持不变，无关目标不得混用；
- **验签**：回复以「灯塔已亮：当前进度＝…，下一步＝…。验签：…」开头；
- 八条硬纪律保持不变；
- **消费交接**：cli/none 验签名、核对正式交接ID/目标ID并调用 `adopt_handoff` 绑定后才归档执行；api 执行首条接力包；`.lighthouse/relay/` 记录无论状态都只是审计证据，禁止执行。人工文件不得仿助手签名，也不得混用 dry-run ID；
- **接力确认**：目标身份、复工判定、所需能力与用户长期指令逐项确认，缺项先问用户。

`/lighthouse:init` 仅用于按需补建或修复当前目标档案，不负责启用项目，也不创建 `.lighthouse/enabled` 或改写 `AGENTS.md`。

## 第二层：目标化接力包（2.8）

`request_window_switch` 组装并携带：

1. **目标身份与交接ID**：`goal_id` 缺省继承当前会话；`goal_title` / `goal_objective` 区分工作；`goal_archive` 使用当前目标已绑定档案，新目标自动分配项目内独立 `.md`。显式切到另一目标时只继承那个目标，不带当前会话档案。既有目标禁止跨项目串接；2.8 仅允许当前已绑定目标向后来出现的子项目根迁移，档案必须留在新项目根内。
2. **工作线与接管意图**：`work_line` + `handoff_intent`，另带 `changed_scope` / `next_action` / `do_not`。续行由 `resume_decision` 统一判定（缺省无授权时保守 `default_ask`）；`work_line` 只定允许域；可用 `relay_require_work_line:true` 强制

- **L09 状态与交班合同边界**：dry-run 的 `last_user_prompt_at` 快照在状态锁内一致读取与写入；快照为 `0` 表示 dry-run 时尚无用户输入（2.8.0 行为对等的 0 哨兵边界：其后用户输入推进时间戳并改变正式文本时不按时间戳判 stale，非零快照则任何新消息均判 stale 拒绝），此为正式合同边界。`expected_current_handoff_id` 在同会话同目标复活后再次交班时强制必填且须等于当前 head、主动传入时必校验相等；非复活普通正式交班未传时不强制必填。，且该闸不被 allow_missing_context 绕过。
3. **所需能力与用户长期指令**：参数优先，当前目标档案兜底；缺失默认拒绝，显式 allow_missing_context 才会带警告放行。
4. 上一窗口交接正文与新窗口确认模板。

`get_relay_context` 可按 session_id 或 goal_id 读取当前目标档案；`get_monitor_state` 列出目标注册表与每个会话的 activation_status。`available` 只是本机能力清单，不代表会话已加载。只传 cwd 且存在多个候选时会拒绝，不会猜读项目根或其他目标档案。

- **api**：dry-run 与正式交班共享服务、来源会话和有效模型只读预检；`agent_config.model` 缺失时使用 wire 实际模型，仍无法确定才拒绝。兼容宿主顶层 `cwd` 与 `metadata.cwd`。创建后立即注册目标会话，首条消息携带自身 session_id + 交接ID；审计记录按 preparing/created/delivered/failed 更新，禁止执行。失败完整恢复来源目标身份；`not_created` 可修复后重试，`needs_recovery`/`unknown` 先核实，不盲目重放。
- **cli/none**：写项目根消费文件 + 剪贴板，文件绑定交接ID/目标ID；未消费文件和同项目并发交接会阻止覆盖。

## 第三层：通用换窗助手（内置，非独立程序）

**监视**：钩子读取 `~/.kimi-code/sessions/*/…/agents/main/wire.jsonl`，按位置最新取 `token_counting.measured` / `token_counting.turn_recorded` / `usage.record`，阈值默认 50%。目标注册异常会单独报告，不再中断测量与 Stop。

- 测量带**增量缓存**：只读上次之后的新尾部；读不到新测量时返回上次已知值 + `stale`，避免长会话动辄 `unknown`。
- 模型上限按会话 `modelAlias` 从 `config.toml` 解析并钉住；解析不到时标记 `limit unknown`，**不猜、不按百分比误报**，只提示设置 `model_limit`。

**提醒**（超阈值时）：

- **子代理隔离边界（2.4 与工具治理）**：`SubagentStart`/`SubagentStop` 维护运行标记，有真实 agentId 优先；子代理回合不发换窗提醒、`Stop` 不做换窗拦截，交班/暂停/人工绑定工具仅主会话可调；**安全黑名单与写集治理对所有工具调用（含子代理）一律生效**，真实 PreToolUse/PostToolUse 不因运行中或残留子代理标记跳过 `deny_actions` 与写集审计（仅 L15 换窗提醒对真实活跃子代理按精确判据跳过）。2.7.1 按终止证据自动回收 completed/cancelled/异常退出与缺失 Stop 的残留。
- 首条用户消息包含 session_id、自动生效指令、目标ID和目标档案。显式 disabled/排除目录的心跳、Stop、压缩不测量 wire、不写周期状态。
- **2.7 分档提醒**：通知使用短句编号步骤；超阈值后每上升 5 个百分点再次提醒，同档不重复。可用 `reminder_step_pct` 调整步长。
- Stop 支持 once/every-turn；once 在首档只拦一次，进入首个 +5% 新档后持续拦截（20 秒防刷屏）。用户叫停调用 `defer_handoff`；PreCompact/PostCompact 与上下文回落会重置提醒。
- 测量不到返回 `unknown`，不会谎报健康；已交班窗口提示勿重复交班。

**换窗**（模型收到提醒后）：

1. 仅主会话可交班/暂停；子代理运行中或调用来源不明一律拒绝。
2. 更新当前目标档案，`get_relay_context(session_id 或 goal_id)` 核对清单。
3. 调 `request_window_switch`，携带 session_id、目标参数、工作线/意图、能力与用户指令。
4. `api` 创建并注册新会话后注入接力包；只在明确 2xx/API 接受或断连后核实到同一交接ID时算成功，否则停止并给恢复提示。`cli` 需用户粘贴；`none` 只写文件与剪贴板。
5. 旧窗口收工；新窗口按目标继续或等待用户。

**状态安全**：写入使用带随机所有者的文件锁，旧持有者不能删新锁；活进程持锁不会仅因超过 15 秒被抢。锁内重读合并，关键交班落盘强制成功。状态损坏优先读 `.bak`，状态与备份均不可读或配置损坏时 fail-closed。日志 2MB × 3 份轮转。

## 安装 / 生效

```text
/plugins install <插件目录>
/reload
```

安装并在面板打开后，对所有未明确排除的项目生效，无需逐项目初始化。也可把目录复制/压缩到别处安装；本地安装会被拷贝到 `~/.kimi-code/plugins/managed/lighthouse/`，改源目录后需重装。

> **让改动生效（2026-10-15 实测）**：客户端的 MCP 服务进程是长寿命的——重装/改文件后，**旧进程仍会被新会话复用**（不会热更新）。生效办法：`/reload`（当前会话）或 `/new`（新会话）；想立即重建 MCP 进程，对插件做一次「禁用 → 启用」即可（`POST /api/v1/plugins/lighthouse:disable` + `:enable`，或在客户端插件面板操作）。

## MCP 工具一览

默认（`governance_enabled`／`trace_enabled`／`continuation_enabled` 全为 `true`）共 **17** 个工具：基础 6＋治理 6＋过程真相 4＋持续指令 1。

| 工具 | 作用 |
|---|---|
| `get_context_status` | 上下文与目标状态；支持 session_id/goal_id/cwd；返回 goal、project_root、activation_status；歧义时顶层 session_id=null 且不测量候选 |
| `get_monitor_state` | 当前/活动窗口、目标注册表、每会话 goal_id/handoff_id/activation_status、子代理、交班历史与日志 |
| `get_relay_context` | 按 session_id 或 goal_id 读取当前目标档案的工作线/能力/用户指令/下一步/待拍板、体量与本机能力清单；cwd 多候选时拒绝猜读 |
| `adopt_handoff` | 人工新窗口凭正式 handoff_id 核验记录并继承目标；仅主会话，伪造ID、跨项目、结果不明或另一会话已接收时拒绝 |
| `defer_handoff` | 暂停本窗口提醒 N 分钟；session_id 必传；仅主会话 |
| `request_window_switch` | 目标化交班：handoff_prompt、session_id、goal_id/goal_title/goal_objective/goal_archive、work_line/handoff_intent、changed_scope/next_action/do_not、能力/用户指令、体量/缺失豁免与 dry_run；仅主会话 |
| `record_intent_review` | ICG 意图闸（6 缺口码含 `G-CONFIRM`，`mode_action` 双向切换与原话/主会话核验，按码预算与 `G-IRREV` 收窄） |
| `declare_write_scope` | 写集声明与经 `extend_of` 追加（`limits` 只收紧、`restore_enforcement`、`new_task_approved_by_user` 配 `user_quote` 原话核验） |
| `begin_write_batch` | 写前批预算硬闸（scope 路径、五上限、`purpose`/`autonomy` 联动、`delete_confirmation_quote`） |
| `record_scope_evidence` | 批次证据与实际回填 `budget_used`、`user_waived_test` 限 `task_product`＋原话核验、违规 `resolved` 如实回传 |
| `record_task_induction` | 归纳结构卡 N1–N6 校验（N1–N5 拒绝、N6 警告）与审计 |
| `get_governance_state` | 只读治理状态视图（意图/写集/归纳状态、`continuation` 块、审计索引） |
| `trace_archive` | 目标档案四节原文有界分段（`cursor`/`max_chars`；只读不做摘要） |
| `trace_relay` | 交接提示词、`.lighthouse/relay` 审计记录、历史日志有界分页检索（只读不重放） |
| `trace_wire` | 会话 `wire.jsonl` 有界检索与中断判定（无整文件读取入参；只读） |
| `trace_artifacts` | 落盘产物存在性/大小/mtime/`sha256` 核验（`paths` ≤200；只读） |
| `record_continuation_directive` | 登记/撤销目标级持续指令（仅主会话、goal 绑定、`source_quote` 原话机械核验、审计失败即拒） |

L14 兼容面：`request_window_switch` 另收可选 `user_message_authorizes_continue`／`user_continue_quote` 并返回 `resume_decision`；`get_context_status`／`get_relay_context`／`get_governance_state` 顶层含 `continuation` 块（无指令或关开关时为 `null`）。
- 原话核验与信任边界：`source_quote`／`user_quote`／`preserved_verbatim`／`mode_action` 的 `source_quote` 只读 `main/wire.jsonl` 中真实用户消息（`turn.prompt` 与 `origin.kind=user` 的 `turn.steer`、非 model-tool 的 `skill_activation` 之 `display_text` 或 `trigger=user-slash` 的 `args` 用户参数）并逐块剔除 hook、技能正文、系统 steer、接力与通知文本，做纯字符串子串匹配、不做自然语言语义分类；与本地 state/config 处于同一文件系统信任边界（防护工具入参层编造授权，不声称防直接改文件者篡改）。`user_continue_quote` 仅做非空 ≤500 字结构校验，避免较早原话误卡正常交班。
- 违规生命周期与预算：`budget_used` ＝已结清实际＋open 估计（settle 用实际替换估计）；`out_of_scope`/`unbatched_write`/`task_total_exceeded` 可经合法化或结清收敛 `resolved:true`；`deny_action:*` 已拦截未执行项与结算确认的 `loc_deviation` 记 `resolved:true` 不进 Stop/自降级；`estimate_exceeded` 仅状态记录不阻断；`downgraded_advisory` 自降级后 Pre/Stop 不再 strict 阻断，恢复需 `restore_enforcement`＋真 `user_quote` 且 `vcs_state=unavailable` 时安全降级优先。
- 体量分档预算：`.lighthouse/goals/` 目标档案 ok ≤12,000、warn 上限 16,000（>16,000 为 err）；非目标接手必读 ok ≤8,000、warn 上限 14,000；看板 6,000/10,000、接力包 8,000/16,000；目标档案 warn/err 按 `sizes.advice` 的最大章节与精确差值瘦身，仅进度日志 >6 条才建议移入历史日志。

## 斜杠命令

- `/lighthouse:init` — 按需补建或修复当前目标档案；不是启用步骤；
- `/lighthouse:status` — 汇报目标、会话、投递状态、上下文健康与接力缺失项；
- `/lighthouse:selftest` — 临时环境全量回归；`--real` 对真实环境做文件系统只读检查。

## 配置与数据

- 配置：`~/.kimi-code/lighthouse/config.json`
  - `threshold` 默认 0.5；`launch=api|cli|none`；`enforce=once|every-turn`；`reminder_step_pct=5`；
  - `excluded_paths=[]`：明确排除的绝对目录数组，目录及其子目录不生效；相对路径会报错，不会被静默忽略；
  - `relay_require_context=true`：缺能力/用户指令时拒绝；`relay_require_work_line=true`：工作线/意图也强制，且不被 allow_missing_context 绕过；
  - `model_limit=null` 自动；`log_max_bytes=2MB` / `log_keep=3`；`api_timeout_ms=6000` / `api_attempts=2`。
  - 扩展与治理开关（默认均 `true`）：`governance_enabled=false` 关闭 6 个治理工具与治理 hook 分支；`trace_enabled=false` 隐藏 4 个 `trace_*` 工具且 L15 压缩后核验 `/steer` 也不发（`context_switch` 换窗提醒不受影响）；`continuation_enabled=false` 隐藏 `record_continuation_directive` 并停用续行采纳。
  - `intent_gate=ask|self_fill|off`（默认 `ask`）：6 码中 `G-TARGET`/`G-SCOPE` 普通码按码预算 `intent_gate_ask_budget`（默认 3）计数，`G-CONFIRM` 不占该预算，`mode_action` 作用域省略时取 `intent_gate_scope_default`；`write_scope_enforce=advisory|strict`（默认 `advisory`）。
  - `deny_actions` 默认 6 类（含 `delete_non_temp`；`credential_write` 只拦写不拦只读且覆盖 `.env.*`；Bash 加依赖命令命中 `dependency_change`；常见 Bash 写目标纳入写集扫描，非图灵完备 shell 语法的 100% 静态证明）；`autonomy` 五项上限及 `autonomy.cleanup/refactor/bugfix` 三开关真实门控 `begin_write_batch.purpose`（为 `false` 时对应目的批次需用户确认）。
  - 配置 JSON 损坏会 fail-closed，不会悄悄恢复为默认 api 开窗。
- 状态：`~/.kimi-code/lighthouse/state.json`（含 sessions、goals、handoffs；带 `.bak` 与带所有权的 `state.lock`）；日志 `monitor.log`。状态损坏优先读备份，不拿空状态覆盖。
- 目标档案：新目标默认在项目内 `.lighthouse/goals/`；已有显式档案绑定与接力继承不变。
- 交接文件：cli/none 为项目根 `【灯塔协议】交接提示词.md`（消费后改名，建议带时间戳，如 `.已完成-YYYYMMDD-HHmm.md`）；api 为 `.lighthouse/relay/` 审计记录。

## 原生包升级与回滚

- 升级：`lighthouse-tool.exe deploy --from <候选包目录> --backup-to <备份目录> [--target <目标插件目录>] [--json]`。先把原目标整目录逐字节备份到 `<备份目录>/payload` 并写带 sha256 的 `backup-manifest.json`，再同卷替换目标内容；随后对目标跑 `audit-no-node`（7 项）、按 manifest 拉起 MCP 做 `initialize`＋`tools/list` 冒烟、跑目标内 `lighthouse-tool.exe selftest`——任一步失败自动从 `payload` 整目录还原并逐文件核 sha（回执 `rolled_back`/`restore_verified`）。
- 回滚：`lighthouse-tool.exe rollback --from <备份目录> [--target <目标插件目录>] [--export-dir <v4导出目录>] [--json]`。还原前先只读检查 state：只要含任一 v4 字段（含 `goals[].continuation`，与 `version` 数字无关）就先把导出写入 `state-v4-fields-<ts>.json`；随后把目标恢复为 `payload` 精确文件树并核对 sha。`--target` 省略时取备份记录的源目标，显式给时必须与备份源目标一致。两个命令本身都不重启宿主，替换后需重载插件/重启宿主使进程加载新二进制；正式切换前按 D8 确认无进行中生产会话（或用户显式接受中断）。

## 故障排查

- 插件未生效：确认 lighthouse 在面板启用并 `/reload`；普通项目不需要 enabled 或 init，最近一级 disabled 与 excluded_paths 会关闭。
- 首条消息没有【灯塔自动生效】：查会话磁盘 state.json 的 cwd、monitor.log 与 activation_status；api 接力还可读首条末尾的自身 session_id/交接ID。
- 提醒没出现：确认插件在面板启用且已重载进程、`bin/lighthouse-tool.exe` 存在；看 `heartbeat`/guard error 日志；`unknown_limit` 时设置 `model_limit`。
- 交班被拒：按错误补齐当前目标档案或参数；allow_missing_context 只豁免能力/用户指令，不豁免强制工作线闸。
- 多窗口/多目标：优先传 session_id 或 goal_id；ambiguous 不会返回顶层目标，不能任选候选继续。目标档案只能在项目目录内。
- 启动失败或结果不明：先看 `launch_outcome`、`partial_session_id`、会话列表与审计记录；`not_created` 表示明确未创建，`needs_recovery` 表示已有目标会话需恢复，`unknown` 不得重试。来源会话 goal_id/title/objective/archive 与状态一起回滚，其他窗口已接管 current 时不会被覆盖。
- 剪贴板：Windows 先尝试 clip.exe（UTF-16LE 无 BOM），再回退 PowerShell/.NET `System.Windows.Forms.Clipboard`（STA、重试与精确读回）；只有 `clipboard_set=true` 才可声称已复制。失败时使用交接文件/审计记录，不要让用户粘贴空内容。
- 人工接力：从正式交接记录取 handoff_id，调 `adopt_handoff` 后再读档案；不要仿造静态签名、使用 dry-run ID 或按时间猜 session/goal。
- 配置/状态损坏：配置会 fail-closed；状态先尝试 `.bak`，两者均不可读则停止写入，不用空状态覆盖。
- 性能：原生可执行直接拉起；API 请求不阻塞其他 MCP 请求的 `ping` 处理；会话目录有正向缓存，显式停用/排除目录跳过周期测量。若仍慢，重点看 API 超时/重试与 `PostToolUse` 钩子耗时，而非 `initialize` 冷启动。
- 子代理标记残留：2.7.1 会根据 wire/Agent 终止证据在生命周期钩子、状态查询和交班前校验中自动回收；证据不足继续阻断。不要手改 state.json 或用 TTL/重启代替修复。
- 自检：`"$HOME/.kimi-code/plugins/managed/lighthouse/bin/lighthouse-tool.exe" selftest`（临时环境原生全量回归：账 A 274 项对应 275 次执行口径＋R 账 28 项＝302 PASS；`--real` 对真实环境做独立少量只读体检，常规 4 项、范围 2–6 项，不跑账 A/R 全量回归）。

## 版本兼容

- 发布形态为 **Windows bundle**（`interface.platforms=["windows"]`）；`version` 与 `PLUGIN_VERSION`/`SERVER_VERSION` 单源一致（当前 `3.0`），原生实现与增量能力见本文件与 `SYSTEM.md`。
- **自包含口径边界**：本包“无外部脚本依赖”仅指本插件包自包含——包内不含脚本源码文件或 `package.json`/`node_modules`、清单与命令体不调用外部脚本解释器、自检由原生可执行完成。宿主主程序 `kimi.exe` 自身对脚本命令的内置解释器兜底行为、以及 `plugins/managed/` 下其他插件各自的运行时依赖，均不属于本包自包含承诺的范围，也不因本包切换而改变。
- 运行中的可执行文件不能用截断写覆盖升级（M00-D 实测报占用错误）；升级/回滚用上面的 `deploy`/`rollback` 走备份、重命名旁路、自检失败自动回滚；替换后需重载插件或重启宿主生效。

## 结构

```text
kimi.plugin.json          # 插件清单（MCP 指 ./bin/lighthouse-mcp.exe，11 个 hook 指 .\bin\lighthouse-tool.exe）
SYSTEM.md                 # 第一层：注入每个窗口的强制协议（含意图闸/写集/归纳/持续指令/过程真相增量）
README.md                 # 人类文档（自包含说明、17 工具、升级与回滚说明）
skills/lighthouse-protocol/   # 全量规程技能（SKILL.md）
commands/                 # /lighthouse:init、:status、:selftest（自检调 Rust CLI）
assets/接手必读模板.md     # 九段骨架模板（与 init 内嵌模板一致）
bin/lighthouse-mcp.exe     # MCP stdio 原生可执行（长驻，stdout 仅协议帧，默认 17 工具）
bin/lighthouse-tool.exe    # hook 与 CLI 统一入口（10 个基础通道＋pre-tool-use 通道、9 个子命令含 hook）
```
