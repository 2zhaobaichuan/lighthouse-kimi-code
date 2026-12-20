# 灯塔协议 · 换窗助手（Kimi Code 插件）2.8.0

> **2.8.0（2026-11-22）修复「嵌套项目交班事故」**：支持当前已绑定目标向嵌套子项目根安全迁移，目标注册异常不再停用测量/Stop；API dry-run 与正式交班共享有效模型预检，宿主不暴露 `agent_config.model` 时可采用 wire 实际模型；失败恢复来源会话全部目标字段，明确区分 `not_created` / `needs_recovery` / `unknown`；新增 `adopt_handoff` 让人工窗口凭正式交接ID继承目标；剪贴板增加 PowerShell 回退且所有回执按真实结果生成。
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
> **2.2.0（2026-10-18）新增「工作线与复工闸」**：接力包最前面声明本轮 `work_line`（production / toolchain / maintenance / research / mixed）与 `handoff_intent`（continue / await_user / await_decision / closed）。改的是技能/插件/脚本时填 `toolchain` + `await_user`，新窗口只验签、汇报、问用户「还有没有其他需求」，**不得**按档案「下一步」顺推项目生产。缺这两个字段时按 `await_user` 保守处理。
>
> **2.1.1（2026-10-17）修复**：Windows 下 API 换窗的 `metadata.cwd` 先发原生反斜杠路径（与 workspace root 同格式），服务端拒绝时再回退正斜杠；修复 `40001 metadata.cwd must equal workspace root`。

三层功能，一个插件，助手代码**完全内置**（不需要用户额外安装任何程序，只需要本机有 Node.js ≥ 18）。

## 第一层：灯塔协议 2.8（全局默认，按目标读档）

`SYSTEM.md` 注入每个窗口；插件在面板开启后即全局生效，不再识别档案或 `.lighthouse/enabled` 作为启用前提。最近一级 `.lighthouse/disabled` 或本机 `excluded_paths` 可显式排除目录。首条用户消息会下发【灯塔自动生效】、本窗口 session_id、当前目标ID、目标档案和验签格式；档案不存在时按当前任务补建当前目标档案。

生效时强制：

- **复工判定**：工作线不是 production 或接管意图不是 continue → 只验签、汇报、问用户；缺字段同样等待用户，不得顺推项目生产；
- **目标识别**：接力先读目标ID与目标档案；否则按 session_id/goal_id 查当前目标。新目标默认使用 `.lighthouse/goals/` 下的独立档案；已有显式绑定保持不变，无关目标不得混用；
- **验签**：回复以「灯塔已亮：当前进度＝…，下一步＝…。验签：…」开头；
- 八条硬纪律保持不变；
- **消费交接**：cli/none 验签名、核对正式交接ID/目标ID并调用 `adopt_handoff` 绑定后才归档执行；api 执行首条接力包；`.lighthouse/relay/` 记录无论状态都只是审计证据，禁止执行。人工文件不得仿助手签名，也不得混用 dry-run ID；
- **接力确认**：目标身份、复工判定、所需能力与用户长期指令逐项确认，缺项先问用户。

`/lighthouse:init` 仅用于按需补建或修复当前目标档案，不负责启用项目，也不创建 `.lighthouse/enabled` 或改写 `AGENTS.md`。

## 第二层：目标化接力包（2.8）

`request_window_switch` 组装并携带：

1. **目标身份与交接ID**：`goal_id` 缺省继承当前会话；`goal_title` / `goal_objective` 区分工作；`goal_archive` 使用当前目标已绑定档案，新目标自动分配项目内独立 `.md`。显式切到另一目标时只继承那个目标，不带当前会话档案。既有目标禁止跨项目串接；2.8 仅允许当前已绑定目标向后来出现的子项目根迁移，档案必须留在新项目根内。
2. **工作线与接管意图**：`work_line` + `handoff_intent`，另带 `changed_scope` / `next_action` / `do_not`。缺省按 await_user；可用 `relay_require_work_line:true` 强制，且该闸不被 allow_missing_context 绕过。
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

- **子代理回合不提醒、不拦截（2.4）**：`SubagentStart`/`SubagentStop` 维护运行标记，有真实 agentId 时优先使用；子代理运行期间 Stop/压缩/PostToolUse 跳过。2.7.1 按终止证据自动回收 completed/cancelled/异常退出与缺失 Stop 的残留，真实运行仍阻断。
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

| 工具 | 作用 |
|---|---|
| `get_context_status` | 上下文与目标状态；支持 session_id/goal_id/cwd；返回 goal、project_root、activation_status；歧义时顶层 session_id=null 且不测量候选 |
| `get_monitor_state` | 当前/活动窗口、目标注册表、每会话 goal_id/handoff_id/activation_status、子代理、交班历史与日志 |
| `get_relay_context` | 按 session_id 或 goal_id 读取当前目标档案的工作线/能力/用户指令/下一步/待拍板、体量与本机能力清单；cwd 多候选时拒绝猜读 |
| `adopt_handoff` | 人工新窗口凭正式 handoff_id 核验记录并继承目标；仅主会话，伪造ID、跨项目、结果不明或另一会话已接收时拒绝 |
| `defer_handoff` | 暂停本窗口提醒 N 分钟；session_id 必传；仅主会话 |
| `request_window_switch` | 目标化交班：handoff_prompt、session_id、goal_id/goal_title/goal_objective/goal_archive、work_line/handoff_intent、changed_scope/next_action/do_not、能力/用户指令、体量/缺失豁免与 dry_run；仅主会话 |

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
  - 配置 JSON 损坏会 fail-closed，不会悄悄恢复为默认 api 开窗。
- 状态：`~/.kimi-code/lighthouse/state.json`（含 sessions、goals、handoffs；带 `.bak` 与带所有权的 `state.lock`）；日志 `monitor.log`。状态损坏优先读备份，不拿空状态覆盖。
- 目标档案：新目标默认在项目内 `.lighthouse/goals/`；已有显式档案绑定与接力继承不变。
- 交接文件：cli/none 为项目根 `【灯塔协议】交接提示词.md`（消费后改名，建议带时间戳，如 `.已完成-YYYYMMDD-HHmm.md`）；api 为 `.lighthouse/relay/` 审计记录。

## 故障排查

- 插件未生效：确认 lighthouse 在面板启用并 `/reload`；普通项目不需要 enabled 或 init，最近一级 disabled 与 excluded_paths 会关闭。
- 首条消息没有【灯塔自动生效】：查会话磁盘 state.json 的 cwd、monitor.log 与 activation_status；api 接力还可读首条末尾的自身 session_id/交接ID。
- 提醒没出现：确认 Node ≥18 在 PATH；看 heartbeat/guard error；unknown_limit 时设置 model_limit。
- 交班被拒：按错误补齐当前目标档案或参数；allow_missing_context 只豁免能力/用户指令，不豁免强制工作线闸。
- 多窗口/多目标：优先传 session_id 或 goal_id；ambiguous 不会返回顶层目标，不能任选候选继续。目标档案只能在项目目录内。
- 启动失败或结果不明：先看 `launch_outcome`、`partial_session_id`、会话列表与审计记录；`not_created` 表示明确未创建，`needs_recovery` 表示已有目标会话需恢复，`unknown` 不得重试。来源会话 goal_id/title/objective/archive 与状态一起回滚，其他窗口已接管 current 时不会被覆盖。
- 剪贴板：Windows 先尝试 clip.exe（UTF-16LE 无 BOM），再回退 PowerShell/.NET `System.Windows.Forms.Clipboard`（STA、重试与精确读回）；只有 `clipboard_set=true` 才可声称已复制。失败时使用交接文件/审计记录，不要让用户粘贴空内容。
- 人工接力：从正式交接记录取 handoff_id，调 `adopt_handoff` 后再读档案；不要仿造静态签名、使用 dry-run ID 或按时间猜 session/goal。
- 配置/状态损坏：配置会 fail-closed；状态先尝试 `.bak`，两者均不可读则停止写入，不用空状态覆盖。
- 性能：2.5 实测 MCP 冷启动+initialize 约 76–81ms。API 重试等待为异步，不阻塞其他 MCP 请求；会话目录有正向缓存，显式停用/排除目录跳过周期测量。若仍慢，重点看 API 超时/重试与每次 PostToolUse 的 Node 钩子进程，而非 MCP initialize。
- 子代理标记残留：2.7.1 会根据 wire/Agent 终止证据在生命周期钩子、状态查询和交班前校验中自动回收；证据不足继续阻断。不要手改 state.json 或用 TTL/重启代替修复。
- 自检：`node ~/.kimi-code/plugins/managed/lighthouse/assistant/selftest.mjs`。2.8.0 源码发布基线为 275 项通过，覆盖嵌套项目事故的嵌套项目根、有效模型 dry-run、失败身份回滚、部分创建保留、人工目标绑定、主会话凭据落盘竞态与剪贴板真实回执；历史 2.7.1 基线为 208 项。

## 结构

```text
kimi.plugin.json          # 插件清单（hooks / MCP / skills / commands / systemPrompt）
SYSTEM.md                 # 第一层：注入每个窗口的强制协议（全局默认与显式排除）
skills/lighthouse-protocol/   # 全量规程技能
commands/                 # /lighthouse:init、:status、:selftest
hooks/context-guard.mjs   # 生命周期钩子（测量+提醒+压缩重置+会话注册）
assistant/lib.mjs         # 核心库（测量缓存/状态锁/目标档案/接力包/API/日志轮转）
assistant/mcp-server.mjs  # MCP 工具（6 个，含 adopt_handoff）
assistant/selftest.mjs    # 自检脚本
assets/接手必读模板.md     # 九段骨架模板
```
