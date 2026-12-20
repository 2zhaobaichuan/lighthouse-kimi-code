# 灯塔协议 · 换窗助手（Kimi Code 插件）2.8.0 / Lighthouse Protocol · Window Handoff Assistant (Kimi Code Plugin) 2.8.0

> **2.8.0（2026-11-22）修复「嵌套项目交班事故」**：支持当前已绑定目标向嵌套子项目根安全迁移，目标注册异常不再停用测量/Stop；API dry-run 与正式交班共享有效模型预检，宿主不暴露 `agent_config.model` 时可采用 wire 实际模型；失败恢复来源会话全部目标字段，明确区分 `not_created` / `needs_recovery` / `unknown`；新增 `adopt_handoff` 让人工窗口凭正式交接ID继承目标；剪贴板增加 PowerShell 回退且所有回执按真实结果生成。
>
> **2.8.0 (2026-11-22) fixes the "nested-project handoff incident"**: a currently bound goal can safely migrate to a nested sub-project root, and goal registration errors no longer disable measurement/Stop; API dry-run and formal handoffs share an effective-model precheck, using the actual model recorded in the wire when the host does not expose `agent_config.model`; failure recovery restores all goal fields of the source session and clearly distinguishes `not_created` / `needs_recovery` / `unknown`; `adopt_handoff` is added so a manual window can inherit a goal with a formal handoff ID; clipboard writes add a PowerShell fallback and all receipts are generated from actual results.
>
> **2.7.2（2026-11-13）修复「上下文测量冻结与过期假健康」**：按 measured/turn_recorded/usage 三类事件取最新测量；缓存绑定会话与 wire，过期返回 stale/healthy=null，活跃会话测量失效可提醒和拦截。
>
> **2.7.2 (2026-11-13) fixes "frozen context measurement and stale false health"**: takes the latest measurement across the measured / turn_recorded / usage event types; the cache is bound to the session and wire; stale measurements return stale / healthy=null; an active session whose measurement goes stale can be reminded and blocked.
>
> **2.7.1（2026-11-05）修复「子代理运行标记残留」**：子代理 completed/cancelled/异常退出或 SubagentStop 丢失时，按 agents/*/wire.jsonl 的结构化终止事件与 Agent 回执安全回收残留；Start/Stop、心跳、状态查询、监控及交班前校验共用同一判据。真实运行、后台未完成、同名并发未全部结束、损坏或无终止证据时继续 fail-closed，不用 TTL/重启规避。
>
> **2.7.1 (2026-11-05) fixes "residual subagent running markers"**: when a subagent completes, is cancelled, exits abnormally, or SubagentStop is lost, residual markers are safely reclaimed from structured termination events in agents/*/wire.jsonl and Agent receipts; Start/Stop, heartbeat, status queries, monitoring, and pre-handoff validation share the same criteria. Live runs, unfinished background work, concurrent same-name runs that have not all ended, corrupted evidence, and missing termination evidence remain fail-closed; no TTL/restart workaround.
>
> **2.7.0（2026-11-05）新增「分档提醒与简明指令」**：换窗通知改为短句编号步骤，明确保存、写进度、调用工具和 ok:true 完成标准，不使用情绪化威胁。超阈值后每上升 5 个百分点再次提醒；从首个新档位起，即使 enforce=once 也持续 Stop 拦截（20 秒防刷屏），直到交接成功或用户明确叫停并调用 defer_handoff。新增 soft_band/last_soft_pct/soft_count 状态与提醒日志。
>
> **2.7.0 (2026-11-05) adds "banded reminders and concise instructions"**: handoff notices become short numbered steps that state saving files, updating progress, calling the tool, and the ok:true completion criterion, without emotional threats. After crossing the threshold, it reminds again every 5 percentage points; starting from the first new band, it keeps blocking Stop even when enforce=once (with a 20-second anti-spam interval) until the handoff succeeds or the user explicitly stops it and calls defer_handoff. Adds soft_band / last_soft_pct / soft_count state and a reminder log.
>
> **2.6.0（2026-11-04）新增「全局默认与目标档案隔离」**：插件面板开启即对所有项目生效，无需档案、`.lighthouse/enabled` 或逐项目 init；仅 `.lighthouse/disabled` 与 `excluded_paths` 可显式关闭。每个新目标默认分配 `.lighthouse/goals/` 下的独立档案，已有绑定与接力继承不变；仅凭 cwd 不能确定目标时拒绝猜读。修复显式切换目标时误带当前会话档案的问题。
>
> **2.6.0 (2026-11-04) adds "global default and isolated goal archives"**: turning the plugin on in the panel makes it active for all projects, with no archive, `.lighthouse/enabled`, or per-project init required; only `.lighthouse/disabled` and `excluded_paths` can explicitly disable it. Each new goal gets its own archive under `.lighthouse/goals/` by default; existing bindings and handoff inheritance stay unchanged; when cwd alone cannot identify the goal, it refuses to guess. Fixes explicit goal switching accidentally carrying over the current session's archive.
>
> **2.5.0（2026-11-04）新增「多目标与可核实交接」**：同项目不同会话默认有独立 `goal_id`；接力继承目标ID/标题/说明/档案。首条消息增加自动生效指令，API 创建后立即注册目标会话并注入其自身 session_id；`get_context_status`/`get_relay_context` 支持 goal_id。歧义查询 fail-closed，原样模板不再被当成 production+continue，API 非 2xx/断连不再被假报成功或盲目重放，交接记录显示 preparing/created/delivered/failed 等真实状态。
>
> **2.5.0 (2026-11-04) adds "multi-goal and verifiable handoffs"**: different sessions in the same project get independent `goal_id`s by default; handoffs inherit goal ID/title/objective/archive. The first message adds an automatic activation instruction; after API creation the target session is registered immediately and injected with its own session_id; `get_context_status`/`get_relay_context` support goal_id. Ambiguous queries fail closed; an unmodified template is no longer treated as production+continue; non-2xx API responses/disconnects are no longer falsely reported as success or blindly replayed; handoff records show actual states such as preparing/created/delivered/failed.
>
> **2.4.0（2026-10-22）新增「子代理隔离」**：子代理与主会话共用 session_id，旧版会把子代理的 Stop 当成主窗口超阈值、并允许子代理用父会话 id 触发交班（2026-10-22 事故）。2.4 用 `SubagentStart`/`SubagentStop` 维护运行标记：子代理回合不提醒、Stop 不拦截；`request_window_switch` / `defer_handoff` 只接受主会话调用（有子代理运行、或会话 wire 里查不到主会话刚发起的同名 `tool.call` → 拒绝，fail-closed）。
>
> **2.4.0 (2026-10-22) adds "subagent isolation"**: subagents share session_id with the main session, so the old version treated a subagent's Stop as the main window crossing the threshold and allowed a subagent to trigger a handoff with the parent session id (the 2026-10-22 incident). 2.4 maintains running markers via `SubagentStart`/`SubagentStop`: subagent turns get no reminders and Stop is not blocked; `request_window_switch` / `defer_handoff` accept main-session calls only (if a subagent is running, or the session wire has no matching `tool.call` just made by the main session → reject, fail-closed).
>
> **2.2.0（2026-10-18）新增「工作线与复工闸」**：接力包最前面声明本轮 `work_line`（production / toolchain / maintenance / research / mixed）与 `handoff_intent`（continue / await_user / await_decision / closed）。改的是技能/插件/脚本时填 `toolchain` + `await_user`，新窗口只验签、汇报、问用户「还有没有其他需求」，**不得**按档案「下一步」顺推项目生产。缺这两个字段时按 `await_user` 保守处理。
>
> **2.2.0 (2026-10-18) adds "work line and resume gate"**: the top of the handoff package declares this round's `work_line` (production / toolchain / maintenance / research / mixed) and `handoff_intent` (continue / await_user / await_decision / closed). When skills/plugins/scripts were changed, use `toolchain` + `await_user`; the new window only verifies, reports, and asks the user "anything else?", and **must not** push project production forward based on the archive's "next step". Missing either field is handled conservatively as `await_user`.
>
> **2.1.1（2026-10-17）修复**：Windows 下 API 换窗的 `metadata.cwd` 先发原生反斜杠路径（与 workspace root 同格式），服务端拒绝时再回退正斜杠；修复 `40001 metadata.cwd must equal workspace root`。
>
> **2.1.1 (2026-10-17) fix**: on Windows, API window switching sends `metadata.cwd` as a native backslash path first (same format as the workspace root) and falls back to forward slashes if the server rejects it; fixes `40001 metadata.cwd must equal workspace root`.

三层功能，一个插件，助手代码**完全内置**（不需要用户额外安装任何程序，只需要本机有 Node.js ≥ 18）。

Three layers of functionality in one plugin, with the assistant code **fully built in** (users do not need to install any extra program, only Node.js ≥ 18 locally).

## 第一层：灯塔协议 2.8（全局默认，按目标读档） / Layer 1: Lighthouse Protocol 2.8 (global default, goal-scoped archives)

`SYSTEM.md` 注入每个窗口；插件在面板开启后即全局生效，不再识别档案或 `.lighthouse/enabled` 作为启用前提。最近一级 `.lighthouse/disabled` 或本机 `excluded_paths` 可显式排除目录。首条用户消息会下发【灯塔自动生效】、本窗口 session_id、当前目标ID、目标档案和验签格式；档案不存在时按当前任务补建当前目标档案。

`SYSTEM.md` is injected into every window; once the plugin is turned on in the panel it is globally active, and no longer uses an archive or `.lighthouse/enabled` as a precondition. The nearest `.lighthouse/disabled` or local `excluded_paths` can explicitly exclude a directory. The first user message delivers [Lighthouse auto-activation], this window's session_id, current goal ID, goal archive, and verification format; if the archive does not exist, the current goal's archive is created from the current task.

生效时强制：

When active, it enforces:

- **复工判定**：工作线不是 production 或接管意图不是 continue → 只验签、汇报、问用户；缺字段同样等待用户，不得顺推项目生产；

  **Resume decision**: if the work line is not production or the handoff intent is not continue → only verify, report, and ask the user; missing fields likewise wait for the user, and project production must not be pushed forward;

- **目标识别**：接力先读目标ID与目标档案；否则按 session_id/goal_id 查当前目标。新目标默认使用 `.lighthouse/goals/` 下的独立档案；已有显式绑定保持不变，无关目标不得混用；

  **Goal identification**: handoffs read the goal ID and goal archive first; otherwise look up the current goal by session_id/goal_id. New goals use their own archive under `.lighthouse/goals/` by default; existing explicit bindings stay unchanged, and unrelated goals must not be mixed;

- **验签**：回复以「灯塔已亮：当前进度＝…，下一步＝…。验签：…」开头；

  **Verification**: replies begin with “Lighthouse is lit: current progress = …, next step = …. Verification: …”;

- 八条硬纪律保持不变；

  The eight hard rules remain unchanged;

- **消费交接**：cli/none 验签名、核对正式交接ID/目标ID并调用 `adopt_handoff` 绑定后才归档执行；api 执行首条接力包；`.lighthouse/relay/` 记录无论状态都只是审计证据，禁止执行。人工文件不得仿助手签名，也不得混用 dry-run ID；

  **Consuming handoffs**: for cli/none, verify the signature, check the formal handoff ID/goal ID and call `adopt_handoff` to bind before archiving and executing; for api, execute the first handoff package; `.lighthouse/relay/` records are audit evidence regardless of status and must not be executed. Manual files must not imitate the assistant signature or mix in dry-run IDs;

- **接力确认**：目标身份、复工判定、所需能力与用户长期指令逐项确认，缺项先问用户。

  **Handoff confirmation**: confirm goal identity, resume decision, required capabilities, and long-term user instructions item by item; ask the user when anything is missing.

`/lighthouse:init` 仅用于按需补建或修复当前目标档案，不负责启用项目，也不创建 `.lighthouse/enabled` 或改写 `AGENTS.md`。

`/lighthouse:init` is only for creating or repairing the current goal archive on demand; it does not enable the project, create `.lighthouse/enabled`, or rewrite `AGENTS.md`.

## 第二层：目标化接力包（2.8） / Layer 2: Goal-scoped handoff package (2.8)

`request_window_switch` 组装并携带：

`request_window_switch` assembles and carries:

1. **目标身份与交接ID**：`goal_id` 缺省继承当前会话；`goal_title` / `goal_objective` 区分工作；`goal_archive` 使用当前目标已绑定档案，新目标自动分配项目内独立 `.md`。显式切到另一目标时只继承那个目标，不带当前会话档案。既有目标禁止跨项目串接；2.8 仅允许当前已绑定目标向后来出现的子项目根迁移，档案必须留在新项目根内。

   **Goal identity and handoff ID**: `goal_id` inherits the current session by default; `goal_title` / `goal_objective` distinguish the work; `goal_archive` uses the archive bound to the current goal, and new goals automatically get an independent `.md` inside the project. Explicitly switching to another goal inherits only that goal, not the current session's archive. Existing goals must not be stitched across projects; 2.8 only allows a currently bound goal to migrate to a nested sub-project root that appears later, and the archive must remain inside the new project root.

2. **工作线与接管意图**：`work_line` + `handoff_intent`，另带 `changed_scope` / `next_action` / `do_not`。缺省按 await_user；可用 `relay_require_work_line:true` 强制，且该闸不被 allow_missing_context 绕过。

   **Work line and takeover intent**: `work_line` + `handoff_intent`, plus `changed_scope` / `next_action` / `do_not`. Defaults to await_user; `relay_require_work_line:true` can enforce it, and this gate cannot be bypassed by allow_missing_context.

3. **所需能力与用户长期指令**：参数优先，当前目标档案兜底；缺失默认拒绝，显式 allow_missing_context 才会带警告放行。

   **Required capabilities and long-term user instructions**: parameters take precedence, with the current goal archive as fallback; missing items are rejected by default, and only an explicit allow_missing_context lets them pass with a warning.

4. 上一窗口交接正文与新窗口确认模板。

   The previous window's handoff body and the new window's confirmation template.

`get_relay_context` 可按 session_id 或 goal_id 读取当前目标档案；`get_monitor_state` 列出目标注册表与每个会话的 activation_status。`available` 只是本机能力清单，不代表会话已加载。只传 cwd 且存在多个候选时会拒绝，不会猜读项目根或其他目标档案。

`get_relay_context` can read the current goal archive by session_id or goal_id; `get_monitor_state` lists the goal registry and each session's activation_status. `available` is only a local capability list and does not mean the session has loaded them. When only cwd is passed and multiple candidates exist, it refuses rather than guessing the project root or another goal's archive.

- **api**：dry-run 与正式交班共享服务、来源会话和有效模型只读预检；`agent_config.model` 缺失时使用 wire 实际模型，仍无法确定才拒绝。兼容宿主顶层 `cwd` 与 `metadata.cwd`。创建后立即注册目标会话，首条消息携带自身 session_id + 交接ID；审计记录按 preparing/created/delivered/failed 更新，禁止执行。失败完整恢复来源目标身份；`not_created` 可修复后重试，`needs_recovery`/`unknown` 先核实，不盲目重放。

  **api**: dry-run and formal handoffs share the same read-only preflight for service, source session, and effective model; when `agent_config.model` is missing, use the actual model from the wire, and reject only if it still cannot be determined. Compatible with host top-level `cwd` and `metadata.cwd`. The target session is registered immediately after creation, and the first message carries its own session_id + handoff ID; audit records update through preparing/created/delivered/failed and must not be executed. Failures fully restore the source goal identity; `not_created` can be retried after fixing, `needs_recovery`/`unknown` must be verified first and never blindly replayed.

- **cli/none**：写项目根消费文件 + 剪贴板，文件绑定交接ID/目标ID；未消费文件和同项目并发交接会阻止覆盖。

  **cli/none**: writes a consumption file in the project root + clipboard, with the file bound to the handoff ID/goal ID; an unconsumed file or a concurrent handoff in the same project blocks overwriting.

## 第三层：通用换窗助手（内置，非独立程序） / Layer 3: General window handoff assistant (built in, not a standalone program)

**监视**：钩子读取 `~/.kimi-code/sessions/*/…/agents/main/wire.jsonl`，按位置最新取 `token_counting.measured` / `token_counting.turn_recorded` / `usage.record`，阈值默认 50%。目标注册异常会单独报告，不再中断测量与 Stop。

**Monitoring**: hooks read `~/.kimi-code/sessions/*/…/agents/main/wire.jsonl`, taking the latest by position among `token_counting.measured` / `token_counting.turn_recorded` / `usage.record`; the default threshold is 50%. Goal registration errors are reported separately and no longer interrupt measurement or Stop.

- 测量带**增量缓存**：只读上次之后的新尾部；读不到新测量时返回上次已知值 + `stale`，避免长会话动辄 `unknown`。

  Measurement uses an **incremental cache**: only the new tail after the previous read is read; when no new measurement is found, it returns the last known value + `stale`, avoiding frequent `unknown` in long sessions.

- 模型上限按会话 `modelAlias` 从 `config.toml` 解析并钉住；解析不到时标记 `limit unknown`，**不猜、不按百分比误报**，只提示设置 `model_limit`。

  The model limit is resolved from `config.toml` by the session's `modelAlias` and pinned; when it cannot be resolved, it is marked `limit unknown` and **does not guess or misreport a percentage**, only suggesting setting `model_limit`.

**提醒**（超阈值时）：

**Reminders** (when above threshold):

- **子代理回合不提醒、不拦截（2.4）**：`SubagentStart`/`SubagentStop` 维护运行标记，有真实 agentId 时优先使用；子代理运行期间 Stop/压缩/PostToolUse 跳过。2.7.1 按终止证据自动回收 completed/cancelled/异常退出与缺失 Stop 的残留，真实运行仍阻断。

  **No reminders or blocking during subagent turns (2.4)**: `SubagentStart`/`SubagentStop` maintain running markers, preferring the real agentId when available; Stop/compaction/PostToolUse are skipped while a subagent is running. 2.7.1 automatically reclaims residual markers after completed/cancelled/abnormal exits or a missing Stop based on termination evidence, while live runs still block.

- 首条用户消息包含 session_id、自动生效指令、目标ID和目标档案。显式 disabled/排除目录的心跳、Stop、压缩不测量 wire、不写周期状态。

  The first user message includes session_id, the auto-activation instruction, goal ID, and goal archive. Heartbeat, Stop, and compaction do not measure the wire or write periodic state for explicitly disabled/excluded directories.

- **2.7 分档提醒**：通知使用短句编号步骤；超阈值后每上升 5 个百分点再次提醒，同档不重复。可用 `reminder_step_pct` 调整步长。

  **2.7 banded reminders**: notices use short numbered steps; after crossing the threshold, it reminds again every 5 percentage points, without repeating in the same band. The step size can be adjusted with `reminder_step_pct`.

- Stop 支持 once/every-turn；once 在首档只拦一次，进入首个 +5% 新档后持续拦截（20 秒防刷屏）。用户叫停调用 `defer_handoff`；PreCompact/PostCompact 与上下文回落会重置提醒。

  Stop supports once/every-turn; once blocks only once at the first band, and after entering the first +5% new band it keeps blocking (20-second anti-spam). When the user stops it, call `defer_handoff`; PreCompact/PostCompact and falling context reset reminders.

- 测量不到返回 `unknown`，不会谎报健康；已交班窗口提示勿重复交班。

  When no measurement is available it returns `unknown` and does not falsely report health; windows that have already handed off are reminded not to hand off again.

**换窗**（模型收到提醒后）：

**Window switch** (after the model receives a reminder):

1. 仅主会话可交班/暂停；子代理运行中或调用来源不明一律拒绝。

   Only the main session can hand off/pause; calls while a subagent is running or from an unknown source are rejected.

2. 更新当前目标档案，`get_relay_context(session_id 或 goal_id)` 核对清单。

   Update the current goal archive, and check the checklist with `get_relay_context(session_id or goal_id)`.

3. 调 `request_window_switch`，携带 session_id、目标参数、工作线/意图、能力与用户指令。

   Call `request_window_switch` carrying session_id, goal parameters, work line/intent, capabilities, and user instructions.

4. `api` 创建并注册新会话后注入接力包；只在明确 2xx/API 接受或断连后核实到同一交接ID时算成功，否则停止并给恢复提示。`cli` 需用户粘贴；`none` 只写文件与剪贴板。

   `api` creates and registers the new session, then injects the handoff package; success is counted only on an explicit 2xx/API acceptance, or after a disconnect when the same handoff ID is verified; otherwise it stops and gives recovery guidance. `cli` requires the user to paste; `none` only writes the file and clipboard.

5. 旧窗口收工；新窗口按目标继续或等待用户。

   The old window wraps up; the new window continues the goal or waits for the user.

**状态安全**：写入使用带随机所有者的文件锁，旧持有者不能删新锁；活进程持锁不会仅因超过 15 秒被抢。锁内重读合并，关键交班落盘强制成功。状态损坏优先读 `.bak`，状态与备份均不可读或配置损坏时 fail-closed。日志 2MB × 3 份轮转。

**State safety**: writes use a file lock with a random owner, so an old holder cannot delete a new lock; a live process holding the lock is not preempted merely after 15 seconds. State is re-read and merged inside the lock, and critical handoffs are forced to persist. Corrupted state prefers `.bak`; if both state and backup are unreadable, or the config is corrupted, it fails closed. Logs rotate at 2MB × 3 files.

## 安装 / 生效 / Installation / activation

```text
/plugins install <插件目录>
/reload
```

安装并在面板打开后，对所有未明确排除的项目生效，无需逐项目初始化。也可把目录复制/压缩到别处安装；本地安装会被拷贝到 `~/.kimi-code/plugins/managed/lighthouse/`，改源目录后需重装。

After installing and turning it on in the panel, it is active for all projects that are not explicitly excluded, with no per-project initialization. You can also copy/archive the directory elsewhere to install; local installs are copied to `~/.kimi-code/plugins/managed/lighthouse/`, so changes to the source directory require reinstalling.

> **让改动生效（2026-10-15 实测）**：客户端的 MCP 服务进程是长寿命的——重装/改文件后，**旧进程仍会被新会话复用**（不会热更新）。生效办法：`/reload`（当前会话）或 `/new`（新会话）；想立即重建 MCP 进程，对插件做一次「禁用 → 启用」即可（`POST /api/v1/plugins/lighthouse:disable` + `:enable`，或在客户端插件面板操作）。
>
> **Making changes take effect (measured on 2026-10-15)**: the client's MCP service process is long-lived — after reinstalling or editing files, **the old process is still reused by new sessions** (no hot reload). To make changes take effect: `/reload` (current session) or `/new` (new session); to rebuild the MCP process immediately, toggle the plugin once with "disable → enable" (`POST /api/v1/plugins/lighthouse:disable` + `:enable`, or use the client's plugin panel).

## MCP 工具一览 / MCP tools

| 工具 | 作用 |
|---|---|
| `get_context_status` | 上下文与目标状态；支持 session_id/goal_id/cwd；返回 goal、project_root、activation_status；歧义时顶层 session_id=null 且不测量候选 |
| `get_monitor_state` | 当前/活动窗口、目标注册表、每会话 goal_id/handoff_id/activation_status、子代理、交班历史与日志 |
| `get_relay_context` | 按 session_id 或 goal_id 读取当前目标档案的工作线/能力/用户指令/下一步/待拍板、体量与本机能力清单；cwd 多候选时拒绝猜读 |
| `adopt_handoff` | 人工新窗口凭正式 handoff_id 核验记录并继承目标；仅主会话，伪造ID、跨项目、结果不明或另一会话已接收时拒绝 |
| `defer_handoff` | 暂停本窗口提醒 N 分钟；session_id 必传；仅主会话 |
| `request_window_switch` | 目标化交班：handoff_prompt、session_id、goal_id/goal_title/goal_objective/goal_archive、work_line/handoff_intent、changed_scope/next_action/do_not、能力/用户指令、体量/缺失豁免与 dry_run；仅主会话 |

| Tool | Purpose |
|---|---|
| `get_context_status` | Context and goal status; supports session_id/goal_id/cwd; returns goal, project_root, activation_status; on ambiguity, top-level session_id=null and candidates are not measured |
| `get_monitor_state` | Current/active windows, goal registry, per-session goal_id/handoff_id/activation_status, subagents, handoff history, and logs |
| `get_relay_context` | Reads the current goal archive by session_id or goal_id: work line/capabilities/user instructions/next step/pending decisions, size, and local capability list; refuses to guess when cwd has multiple candidates |
| `adopt_handoff` | A new manual window verifies the record with a formal handoff_id and inherits the goal; main session only; rejects forged IDs, cross-project use, unclear outcomes, or a handoff already received by another session |
| `defer_handoff` | Pause reminders in this window for N minutes; session_id required; main session only |
| `request_window_switch` | Goal-scoped handoff: handoff_prompt, session_id, goal_id/goal_title/goal_objective/goal_archive, work_line/handoff_intent, changed_scope/next_action/do_not, capabilities/user instructions, size/missing exemptions, and dry_run; main session only |

## 斜杠命令 / Slash commands

- `/lighthouse:init` — 按需补建或修复当前目标档案；不是启用步骤；

  `/lighthouse:init` — create or repair the current goal archive on demand; not an enablement step;

- `/lighthouse:status` — 汇报目标、会话、投递状态、上下文健康与接力缺失项；

  `/lighthouse:status` — report goals, sessions, delivery status, context health, and missing handoff items;

- `/lighthouse:selftest` — 临时环境全量回归；`--real` 对真实环境做文件系统只读检查。

  `/lighthouse:selftest` — full regression in a temporary environment; `--real` performs a read-only filesystem check of the real environment.

## 配置与数据 / Configuration and data

- 配置：`~/.kimi-code/lighthouse/config.json`

  Configuration: `~/.kimi-code/lighthouse/config.json`

  - `threshold` 默认 0.5；`launch=api|cli|none`；`enforce=once|every-turn`；`reminder_step_pct=5`；

    `threshold` defaults to 0.5; `launch=api|cli|none`; `enforce=once|every-turn`; `reminder_step_pct=5`;

  - `excluded_paths=[]`：明确排除的绝对目录数组，目录及其子目录不生效；相对路径会报错，不会被静默忽略；

    `excluded_paths=[]`: array of absolutely excluded directories; the directory and its subdirectories are inactive; relative paths raise an error and are never silently ignored;

  - `relay_require_context=true`：缺能力/用户指令时拒绝；`relay_require_work_line=true`：工作线/意图也强制，且不被 allow_missing_context 绕过；

    `relay_require_context=true`: reject when capabilities/user instructions are missing; `relay_require_work_line=true`: enforce work line/intent too, and this is not bypassed by allow_missing_context;

  - `model_limit=null` 自动；`log_max_bytes=2MB` / `log_keep=3`；`api_timeout_ms=6000` / `api_attempts=2`。

    `model_limit=null` auto; `log_max_bytes=2MB` / `log_keep=3`; `api_timeout_ms=6000` / `api_attempts=2`.

  - 配置 JSON 损坏会 fail-closed，不会悄悄恢复为默认 api 开窗。

    A corrupted config JSON fails closed and will not silently fall back to the default api window launch.

- 状态：`~/.kimi-code/lighthouse/state.json`（含 sessions、goals、handoffs；带 `.bak` 与带所有权的 `state.lock`）；日志 `monitor.log`。状态损坏优先读备份，不拿空状态覆盖。

  State: `~/.kimi-code/lighthouse/state.json` (contains sessions, goals, handoffs; with `.bak` and an owned `state.lock`); log `monitor.log`. Corrupted state prefers the backup and never overwrites it with an empty state.

- 目标档案：新目标默认在项目内 `.lighthouse/goals/`；已有显式档案绑定与接力继承不变。

  Goal archives: new goals default to `.lighthouse/goals/` inside the project; existing explicit archive bindings and handoff inheritance stay unchanged.

- 交接文件：cli/none 为项目根 `【灯塔协议】交接提示词.md`（消费后改名，建议带时间戳，如 `.已完成-YYYYMMDD-HHmm.md`）；api 为 `.lighthouse/relay/` 审计记录。

  Handoff files: for cli/none, the project-root `【灯塔协议】交接提示词.md` (renamed after consumption, preferably with a timestamp such as `.已完成-YYYYMMDD-HHmm.md`); for api, audit records in `.lighthouse/relay/`.

## 故障排查 / Troubleshooting

- 插件未生效：确认 lighthouse 在面板启用并 `/reload`；普通项目不需要 enabled 或 init，最近一级 disabled 与 excluded_paths 会关闭。

  Plugin not active: confirm lighthouse is enabled in the panel and `/reload`; ordinary projects need no enabled file or init, and the nearest disabled or excluded_paths disables it.

- 首条消息没有【灯塔自动生效】：查会话磁盘 state.json 的 cwd、monitor.log 与 activation_status；api 接力还可读首条末尾的自身 session_id/交接ID。

  First message has no [Lighthouse auto-activation]: check the session's on-disk state.json cwd, monitor.log, and activation_status; for api handoffs you can also read the session's own session_id/handoff ID at the end of the first message.

- 提醒没出现：确认 Node ≥18 在 PATH；看 heartbeat/guard error；unknown_limit 时设置 model_limit。

  No reminders: make sure Node ≥18 is on PATH; check heartbeat/guard error; when unknown_limit is reported, set model_limit.

- 交班被拒：按错误补齐当前目标档案或参数；allow_missing_context 只豁免能力/用户指令，不豁免强制工作线闸。

  Handoff rejected: fill in the current goal archive or parameters as indicated by the error; allow_missing_context only exempts capabilities/user instructions, not the mandatory work-line gate.

- 多窗口/多目标：优先传 session_id 或 goal_id；ambiguous 不会返回顶层目标，不能任选候选继续。目标档案只能在项目目录内。

  Multiple windows/goals: pass session_id or goal_id when possible; ambiguous never returns a top-level goal, and you must not pick a candidate and continue. Goal archives must stay inside the project directory.

- 启动失败或结果不明：先看 `launch_outcome`、`partial_session_id`、会话列表与审计记录；`not_created` 表示明确未创建，`needs_recovery` 表示已有目标会话需恢复，`unknown` 不得重试。来源会话 goal_id/title/objective/archive 与状态一起回滚，其他窗口已接管 current 时不会被覆盖。

  Launch failed or outcome unclear: first check `launch_outcome`, `partial_session_id`, session list, and audit records; `not_created` means definitely not created, `needs_recovery` means an existing target session needs recovery, and `unknown` must not be retried. The source session's goal_id/title/objective/archive are rolled back together with state; if another window already took over current, it will not be overwritten.

- 剪贴板：Windows 先尝试 clip.exe（UTF-16LE 无 BOM），再回退 PowerShell/.NET `System.Windows.Forms.Clipboard`（STA、重试与精确读回）；只有 `clipboard_set=true` 才可声称已复制。失败时使用交接文件/审计记录，不要让用户粘贴空内容。

  Clipboard: on Windows it first tries clip.exe (UTF-16LE without BOM), then falls back to PowerShell/.NET `System.Windows.Forms.Clipboard` (STA, retries, and exact read-back); only `clipboard_set=true` allows claiming it was copied. On failure, use the handoff file/audit record and do not ask the user to paste empty content.

- 人工接力：从正式交接记录取 handoff_id，调 `adopt_handoff` 后再读档案；不要仿造静态签名、使用 dry-run ID 或按时间猜 session/goal。

  Manual handoff: take the handoff_id from the formal handoff record, call `adopt_handoff`, then read the archive; do not imitate static signatures, use dry-run IDs, or guess session/goal by time.

- 配置/状态损坏：配置会 fail-closed；状态先尝试 `.bak`，两者均不可读则停止写入，不用空状态覆盖。

  Corrupted config/state: config fails closed; state tries `.bak` first, and if neither is readable it stops writing and never overwrites with empty state.

- 性能：2.5 实测 MCP 冷启动+initialize 约 76–81ms。API 重试等待为异步，不阻塞其他 MCP 请求；会话目录有正向缓存，显式停用/排除目录跳过周期测量。若仍慢，重点看 API 超时/重试与每次 PostToolUse 的 Node 钩子进程，而非 MCP initialize。

  Performance: measured in 2.5, MCP cold start + initialize is about 76–81ms. API retry waits are asynchronous and do not block other MCP requests; session directory lookup has a positive cache, and explicitly disabled/excluded directories skip periodic measurement. If it is still slow, focus on API timeouts/retries and the Node hook process per PostToolUse, rather than MCP initialize.

- 子代理标记残留：2.7.1 会根据 wire/Agent 终止证据在生命周期钩子、状态查询和交班前校验中自动回收；证据不足继续阻断。不要手改 state.json 或用 TTL/重启代替修复。

  Residual subagent markers: 2.7.1 automatically reclaims them in lifecycle hooks, status queries, and pre-handoff validation based on wire/Agent termination evidence; insufficient evidence keeps blocking. Do not hand-edit state.json or substitute TTL/restart for the fix.

- 自检：`node ~/.kimi-code/plugins/managed/lighthouse/assistant/selftest.mjs`。2.8.0 源码发布基线为 275 项通过，覆盖嵌套项目事故的嵌套项目根、有效模型 dry-run、失败身份回滚、部分创建保留、人工目标绑定、主会话凭据落盘竞态与剪贴板真实回执；历史 2.7.1 基线为 208 项。

  Self-test: `node ~/.kimi-code/plugins/managed/lighthouse/assistant/selftest.mjs`. The 2.8.0 source release baseline is 275 passing tests, covering the nested project root from the nested-project incident, effective-model dry-run, failed-identity rollback, partial-creation retention, manual goal binding, main-session credential persistence races, and real clipboard receipts; the historical 2.7.1 baseline is 208.

## 结构 / Structure

```text
kimi.plugin.json          # 插件清单 / Plugin manifest (hooks / MCP / skills / commands / systemPrompt)
SYSTEM.md                 # 第一层：注入每个窗口的强制协议（全局默认与显式排除） / Layer 1: mandatory protocol injected into every window (global default and explicit exclusion)
skills/lighthouse-protocol/   # 全量规程技能 / Full protocol skill
commands/                 # /lighthouse:init、:status、:selftest
hooks/context-guard.mjs   # 生命周期钩子（测量+提醒+压缩重置+会话注册） / Lifecycle hooks (measurement + reminders + compaction reset + session registration)
assistant/lib.mjs         # 核心库（测量缓存/状态锁/目标档案/接力包/API/日志轮转） / Core library (measurement cache / state lock / goal archives / handoff package / API / log rotation)
assistant/mcp-server.mjs  # MCP 工具（6 个，含 adopt_handoff） / MCP tools (6, including adopt_handoff)
assistant/selftest.mjs    # 自检脚本 / Self-test script
assets/接手必读模板.md     # 九段骨架模板 / Nine-section skeleton template
```
