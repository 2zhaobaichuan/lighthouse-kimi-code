# Lighthouse · 灯塔协议 for Kimi Code

**装上并在插件面板打开之后，你只管交代要做什么。剩下的接力和目标看守，交给灯塔。**

**Install it and turn it on in the plugin panel, then just say what needs to be done. Let Lighthouse handle the handoffs and watch over your goals.**

Lighthouse 是一个面向 **Kimi Code 桌面客户端** 的全自动接力插件：它持续看守当前目标、项目进度和上下文状态；需要换窗时，自动把同一目标、用户要求和上一窗口现场交给新会话继续处理。

Lighthouse is a fully automatic handoff plugin for the **Kimi Code desktop client**. It continuously watches the current goal, project progress, and context usage; when a new window is needed, it automatically carries the same goal, user requirements, and prior window state into a new session.

**不用逐项目初始化，不用反复复制粘贴，不用重新解释目标。** 窗口交接在后台完成。

**No per-project setup, no copy-pasting back and forth, no re-explaining the goal.** Window handoffs happen in the background.

当前版本：**2.8.0**。本版本修复嵌套项目根与目标注册异常引发的交接问题：当前已绑定目标可安全迁移到后来出现的子项目根；目标注册异常不再停用测量与 Stop；API dry-run 与正式交班共享有效模型只读预检，`agent_config.model` 缺失时可采用 wire 实际模型；失败时完整回滚来源目标身份，并区分 `not_created` / `needs_recovery` / `unknown`；新增 `adopt_handoff` 供人工窗口凭正式交接 ID 继承目标；剪贴板增加 PowerShell 回退并按真实结果生成回执。

Current version: **2.8.0**. This release fixes handoff issues caused by nested project roots and goal registration failures: a currently bound goal can safely migrate to a nested sub-project root that appears later; goal registration errors no longer disable measurement and Stop; API dry-run and formal handoffs share a read-only effective-model precheck, falling back to the actual model recorded in the wire when `agent_config.model` is missing; failures fully roll back the source goal identity and distinguish `not_created` / `needs_recovery` / `unknown`; `adopt_handoff` is added so a manual window can inherit a goal with a formal handoff ID; clipboard writes gain a PowerShell fallback and all receipts are generated from actual results.

## 核心特色：全局生效，目标不丢 / Core features: Global by default, goals that persist

### 1. 面板打开即对所有项目生效 / 1. Active for all projects as soon as the panel is on

插件开启后，不再要求项目里存在 `【灯塔协议】接手必读.md`、`.lighthouse/enabled`，也不要求先执行 `/lighthouse:init`。首条用户消息会下发当前会话 ID、目标 ID、目标档案和验签要求；档案不存在时，助手会按当前任务补建该目标的档案。

Once the plugin is enabled, a project no longer needs `【灯塔协议】接手必读.md` or `.lighthouse/enabled`, and you no longer need to run `/lighthouse:init` first. The first user message announces the current session ID, goal ID, goal archive, and verification requirement; if the archive does not exist, the assistant creates one for the goal based on the current task.

只有明确排除的目录不生效：项目或其祖先目录可放置 `.lighthouse/disabled`，也可在本机配置的 `excluded_paths` 中列出绝对目录。普通项目无需任何启用文件。

Only explicitly excluded directories are skipped: a project or any of its ancestors can contain `.lighthouse/disabled`, or absolute directories can be listed in the local configuration's `excluded_paths`. Ordinary projects need no enablement file.

### 2. 窗口接力的脏活自动做 / 2. The dirty work of window handoffs, automated

插件持续监测当前会话。需要接力时，自动完成目标登记、接力包生成、新会话创建、接力消息投递和目标继承，不需要你手动总结进度，也不需要把旧内容搬进新窗口。

The plugin continuously monitors the current session. When a handoff is needed, it automatically registers the goal, builds the handoff package, creates the new session, delivers the handoff message, and inherits the goal. You do not need to summarize progress or move old content into the new window by hand.

### 3. 换的是窗口，不是目标 / 3. The window changes; the goal does not

每个目标都有持续的 `goal_id`。同一目标跨窗口时沿用同一身份，项目进度、用户长期指令、禁止事项、工作线和接管意图一起交接。

Every goal has a persistent `goal_id`. When the same goal moves to another window, it keeps the same identity, and project progress, long-term user instructions, prohibitions, work line, and handoff intent travel with it.

同一个项目里的无关对话不会默认共读一份进度：每个新目标自动获得 `.lighthouse/goals/` 下的独立 Markdown 档案，文件名带哈希以避免同名碰撞。相关接力窗口继承同一目标与档案；已有显式档案绑定保持不变。仅凭 cwd 不能确定唯一目标时，工具会拒绝猜读。

Unrelated conversations in the same project do not share a progress file by default: each new goal automatically gets its own Markdown archive under `.lighthouse/goals/`, with a hashed filename to avoid collisions. Related handoff windows inherit the same goal and archive, while existing explicit archive bindings stay unchanged. When cwd alone cannot identify a unique goal, tools refuse to guess.

### 4. 自动化不等于乱来 / 4. Automation does not mean recklessness

需要用户拍板的决策仍会暂停；API 明确失败或交接结果不明时会停止，而不是假装成功、重复执行生产任务。多窗口歧义时不擅自选择会话，子代理也不能擅自交班。交接失败会完整回滚来源目标身份；人工窗口可用 `adopt_handoff` 凭正式交接 ID 核验并继承目标。

Decisions that require the user still pause; when an API call fails explicitly or a handoff outcome is unclear, the plugin stops instead of pretending success or repeating production work. Ambiguous multi-window situations never lead to picking a session arbitrarily, and subagents cannot initiate handoffs. A failed handoff fully rolls back the source goal identity; a manual window can verify and inherit a goal with a formal handoff ID via `adopt_handoff`.

换窗通知使用短句和编号步骤，明确告诉模型保存文件、更新进度并调用交接工具。首次超过阈值后，每上升 5 个百分点再次提醒；进入首个新档位后持续拦截直接收工，直到交接成功或用户明确叫停并调用 `defer_handoff`。同档位不重复提醒，持续拦截有 20 秒防刷屏间隔。

Handoff notices use short sentences and numbered steps, telling the model exactly to save files, update progress, and call the handoff tool. After first crossing the threshold, it reminds again every 5 percentage points; once in the first new band, it keeps blocking turn completion until the handoff succeeds or the user explicitly stops it and calls `defer_handoff`. It does not repeat reminders within the same band, and continuous blocking has a 20-second anti-spam interval.

## 桌面用户怎么用 / How desktop users get started

### 第一次：安装并打开插件 / First time: install and enable the plugin

下载或克隆本仓库，在 Kimi Code 桌面客户端的插件管理界面安装其中的 `lighthouse` 子目录。

Download or clone this repository, then install its `lighthouse` subdirectory from the plugin management screen in the Kimi Code desktop client.

也可以使用命令方式（仅安装时需要）：

You can also install from the command line (only needed once):

```text
/plugins install <本仓库中的 lighthouse 目录绝对路径>
```

安装后重载客户端或执行 `/reload`。如果 MCP 仍复用旧进程，将 Lighthouse 禁用后再启用一次。

After installing, reload the client or run `/reload`. If MCP is still reusing the old process, disable and re-enable Lighthouse once.

### 以后：直接交代任务，自动接力 / Afterwards: just give the task, handoffs are automatic

无需逐项目启用或初始化。像平常一样提出任务、审阅结果、做需要由人拍板的决策即可；上下文监测、目标看守和窗口接力由插件持续处理。

No per-project enabling or initialization is needed. State tasks, review results, and make decisions that need a human as usual; the plugin keeps handling context monitoring, goal guarding, and window handoffs.

`/lighthouse:init` 现在只是**按需补建或修复当前目标档案**的备用命令，不是启用门槛，也不会创建 `.lighthouse/enabled` 或改写 `AGENTS.md`。

`/lighthouse:init` is now only a fallback command to **create or repair the current goal archive on demand**. It is not an enablement step and does not create `.lighthouse/enabled` or rewrite `AGENTS.md`.

## 适用环境 / Requirements

- **仅适配 Kimi Code 桌面客户端**，不是通用 IDE 插件，也不是网页版浏览器扩展。

  **Supports the Kimi Code desktop client only**; it is not a generic IDE plugin or a web browser extension.

- 本发布版以 **Windows 桌面环境**为实际验收环境。

  This release is validated against the **Windows desktop environment**.

- 需要本机安装 **Node.js 18 或更高版本**，并确保 `node` 在 PATH 中。

  Requires **Node.js 18 or later** installed locally, with `node` on PATH.

- 其他客户端、系统或 Kimi 产品形态不在本版本的支持范围内。

  Other clients, operating systems, or Kimi product forms are outside this release's support scope.

## 它会替你记住什么 / What it remembers for you

当前目标档案记录项目目的、已拍板决策、文件地图、进度快照、所需能力、用户长期指令和当前工作线。新窗口开局会读取当前目标档案，并用“灯塔已亮 + 验签”核对档案与现实。

The current goal archive records the project purpose, settled decisions, file map, progress snapshot, required capabilities, long-term user instructions, and the current work line. A new window reads the current goal archive at startup and checks the archive against reality with the “Lighthouse is lit + verification” message.

接力包还会携带目标 ID、交接 ID、接管意图和上一窗口现场。API 模式下，新会话创建后立即登记，首条接力消息携带新会话自己的 `session_id`。需要人工接力时，新窗口先调用 `adopt_handoff` 核验正式交接 ID，再继承目标。

The handoff package also carries the goal ID, handoff ID, takeover intent, and prior window state. In API mode, the new session is registered as soon as it is created, and the first handoff message carries the new session's own `session_id`. For a manual handoff, the new window first calls `adopt_handoff` to verify the formal handoff ID, then inherits the goal.

## 多目标需要手动管理吗 / Do multiple goals need manual management?

**通常不需要。** 会话首次注册时自动获得默认目标和独立档案，接力时自动继承。

**Usually not.** A session gets a default goal and its own archive on first registration, and handoffs inherit them automatically.

只有在主动汇合既有目标或自定义档案位置时，才需要关注这些参数：

You only need to care about these parameters when deliberately merging into an existing goal or customizing the archive location:

| 参数 | 用途 |
|---|---|
| `goal_id` | 目标唯一标识；同一目标的后续窗口保持一致 |
| `goal_title` | 便于识别的目标名称，也用于接力会话标题 |
| `goal_objective` | 本目标的完成内容与边界 |
| `goal_archive` | 项目目录内的目标 Markdown 档案；缺省使用当前目标已绑定的档案，新目标自动分配独立路径 |

| Parameter | Purpose |
|---|---|
| `goal_id` | Unique goal identifier; later windows for the same goal keep it |
| `goal_title` | Human-readable goal name, also used as the handoff session title |
| `goal_objective` | What this goal covers and its boundaries |
| `goal_archive` | Goal Markdown archive inside the project directory; defaults to the goal's bound archive, and new goals get their own path automatically |

需要查看时，`get_context_status` 和 `get_relay_context` 支持按 `goal_id` 查询，`get_monitor_state` 可查看目标注册表、交接记录和投递状态。

To inspect state, `get_context_status` and `get_relay_context` accept `goal_id`, and `get_monitor_state` shows the goal registry, handoff records, and delivery status.

## 命令只是备用工具 / Commands are just fallback tools

| 命令 | 什么时候用 |
|---|---|
| `/lighthouse:init` | 当前目标档案缺失或需要补齐结构时；不是启用步骤 |
| `/lighthouse:status` | 主动检查目标、会话、投递状态或接力缺失项时 |
| `/lighthouse:selftest` | 排障或验证安装时；在临时环境运行，不碰真实项目状态 |

| Command | When to use |
|---|---|
| `/lighthouse:init` | When the current goal archive is missing or needs structure; not an enablement step |
| `/lighthouse:status` | To check goals, sessions, delivery status, or missing handoff items proactively |
| `/lighthouse:selftest` | For troubleshooting or verifying an install; runs in a temporary environment without touching real project state |

也可以从终端运行完整自测：

You can also run the full self-test from a terminal:

```bash
node lighthouse/assistant/selftest.mjs
```

## 数据与隐私 / Data and privacy

- 插件自身没有云端遥测或第三方上传逻辑；交接通过本机 Kimi Code 服务完成。

  The plugin has no cloud telemetry or third-party upload logic; handoffs are completed through the local Kimi Code service.

- 目标档案默认保存在项目的 `.lighthouse/goals/`，交接记录保存在 `.lighthouse/relay/`；监视配置、状态和日志保存在 `~/.kimi-code/lighthouse/`。

  Goal archives are stored by default in the project's `.lighthouse/goals/`, handoff records in `.lighthouse/relay/`, and monitoring config, state, and logs in `~/.kimi-code/lighthouse/`.

- 为测量上下文和识别交接来源，插件会读取本机 Kimi Code 会话状态与 wire 记录的相关字段。

  To measure context and identify handoff sources, the plugin reads the relevant fields of local Kimi Code session state and wire records.

- 本公开仓库不包含真实会话、用户配置、访问令牌、日志、个人目录备份或任何账号凭据。

  This public repository contains no real sessions, user configuration, access tokens, logs, personal directory backups, or account credentials.

- 如果你的项目档案含私人信息，请勿把项目档案、`.lighthouse/` 数据目录或 `~/.kimi-code/` 上传到公开仓库。

  If your project archives contain private information, do not upload them, `.lighthouse/` data directories, or `~/.kimi-code/` to a public repository.

## 已知边界 / Known boundaries

- 插件通过提示词约束、钩子和工具共同工作；模型行为仍受宿主与模型影响。请检查首段验签及 `activation_status`，不要把 `delivered` 当作模型已确认。

  The plugin works through a combination of prompt constraints, hooks, and tools; model behavior still depends on the host and model. Check the opening verification line and `activation_status`, and do not treat `delivered` as confirmation from the model.

- 需要用户拍板时，接管意图可以明确设为等待用户；自动化不应替用户做决定。

  When a user decision is required, the handoff intent can explicitly wait for the user; automation should not decide for the user.

- API 断连后如果无法核实交接结果，插件会停止并要求人工检查会话列表，避免重复创建或重复执行生产任务。

  If a handoff outcome cannot be verified after an API disconnect, the plugin stops and asks for a manual check of the session list, avoiding duplicate sessions or duplicated production work.

- 这是项目连续性与自动接力工具，不是版本控制系统，也不能替代 Git 提交、异地备份或人工验收。

  This is a project continuity and automatic handoff tool, not a version control system, and it cannot replace Git commits, off-site backups, or human acceptance checks.

## 开发与验证 / Development and verification

插件使用 Node.js 内置模块，无第三方运行时依赖。自测覆盖全局默认生效、显式停用与排除目录、配置、测量、短句通知、5% 分档与去重、Stop 升级、用户叫停、接力包、工作线门禁、多窗口/多目标、默认与自定义档案隔离、API 异常与断连、钩子、锁并发、审计记录和只读检查；2.7.1 新增 completed、cancelled、异常退出、标记残留、后台/并发真实运行及损坏证据回收回归；2.8.0 新增嵌套项目根迁移、有效模型 dry-run 预检、失败身份回滚、部分创建保留、人工目标绑定、主会话凭据落盘竞态与剪贴板真实回执回归。

The plugin uses only Node.js built-in modules and has no third-party runtime dependencies. The self-test covers global default activation, explicit disabling and excluded directories, configuration, measurement, short notices, 5% banding and deduplication, Stop escalation, user deferral, handoff packages, work-line gating, multi-window/multi-goal handling, default and custom archive isolation, API errors and disconnects, hooks, lock concurrency, audit records, and read-only checks; 2.7.1 adds regression coverage for completed, cancelled, abnormal exits, residual markers, background/concurrent live runs, and corrupted-evidence recovery; 2.8.0 adds regression coverage for nested project-root migration, effective-model dry-run precheck, failed-identity rollback, partial-creation retention, manual goal binding, main-session credential persistence races, and real clipboard receipts.

本发布基线：**275 项自测通过**，并配置了 GitHub Actions 的 Windows 自动测试。

Release baseline: **275 self-tests passing**, with GitHub Actions automated testing on Windows.

## 许可证 / License

[MIT](LICENSE)。欢迎使用、修改和分享，但请保留许可证，并在发布修改版时再次进行隐私与凭据检查。

[MIT](LICENSE). Use, modify, and share freely, but keep the license and run a privacy and credential check again before publishing modified versions.
