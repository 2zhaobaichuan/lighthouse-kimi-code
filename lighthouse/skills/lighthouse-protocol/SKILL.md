---
name: lighthouse-protocol
description: 灯塔协议 3.0 全量规程与多目标档案手册。当需要补建项目灯塔档案、维护【灯塔协议】接手必读.md、执行复工判定/验签/交班/收工自检、识别同项目多会话目标、配置目标ID与独立档案、控制体量、处理子代理越权或排查换窗助手时使用。
---

# 灯塔协议 3.0 · 全局规程与多目标接力

> 一句话：插件开启即全局生效，把项目状态和目标身份搬进文件，用"灯塔已亮 + 验签"确认交接；交班必须带「目标身份 + 工作线与接管意图 + 所需能力 + 用户长期指令」。改技能/插件时 `work_line` 填 `toolchain`（只定允许域、不写小说正文；续行优先级：本轮用户消息授权 > 生效持续指令 > handoff_intent > 保守默认，看插件 `resume_decision` 的 `proceed` 决定直接开工还是先验签汇报确认）；
- **意图闸对话模式 A/B（3.0.3）**：`record_intent_review` 可选 `dialogue_mode`（省略走旧口径）。A＝纯问答只许 `complete+continue+gaps=[]`，解释后等用户下一步；B＝含执行意图默认补全（`continue` 必填 `refined_requirement`；`material_gap+continue` 须完整 `assumptions`、非三硬码且不得 `G-CONFIRM`）；`error`/`conflict`/`overreach`/`quality_risk` 只许 `stop`，B 下 `stop` 必填 `adjudication{issue,recommendation,options[]}` 供用户裁决；详见 `SYSTEM.md` 第六节与 README 工具表。
- **风险确认与老板需求账本**：连续执行工作流与 `requirement_updates` 处置规则见 `SYSTEM.md` 第六节（「一口气做完」照抄示例见 README 风险确认专节）。同一目标跨窗沿用 `goal_id`，无关目标不得混用档案。

## 何时用本技能

- 当前目标档案缺失或需要补齐结构（无需用 enabled/init 启用项目）；
- 收尾 / 交班前的收工自检、接力包核对与档案更新；
- 新窗口验签发现档案与现实不符时的修复流程；
- 换窗助手（MCP 工具 / 钩子提醒 / 压缩重置 / 状态锁 / 日志）的行为排查。

## 全局生效与显式排除（2.6）

插件面板开启即对所有项目生效，无需项目档案、`.lighthouse/enabled` 或 `/lighthouse:init`。最近一级 `.lighthouse/disabled` 或本机 `excluded_paths` 可显式关闭。首条用户消息的【灯塔自动生效】会明确给出会话ID、目标ID、目标档案和验签要求；档案不存在时按当前任务补建当前目标档案，不得改读项目根或其他目标档案。

## 多目标规则（2.6）

- 新会话默认目标是 `goal_<session_id>`，默认档案是项目内 `.lighthouse/goals/` 下带哈希的独立 `.md`；不同会话即使同目录也不共读一份进度。
- 接力时缺省继承当前目标与档案；显式传同一个 `goal_id` 可汇合到既有目标，但禁止跨项目，也不得把当前会话档案带给另一目标。
- `goal_title` / `goal_objective` 用来区别人类可读目标；`goal_archive` 可显式指定项目内 `.md`，已有绑定保持不变。
- `get_context_status` / `get_relay_context` 均可按 `goal_id` 精确查询；`ambiguous` 时顶层不选任何会话，仅凭 cwd 无法唯一确定目标时拒绝猜读。
- 接力包末尾的投递凭证包含新窗口自己的 `session_id`；API create 后立即注册目标，并记录 `pending/delivered/prompt_seen`，不得把 delivered 当成模型已验签。
- 2.8 允许当前已绑定目标向后来出现的子项目根迁移；自动迁移仅限有项目标记、未被其他活动会话共享的当前默认目标，显式迁移须给项目内 goal_archive；无关目标、兄弟项目和跨项目串接仍拒绝。目标注册异常只影响身份修复，不得再让上下文测量与 Stop 一起失效。
- 人工新窗口用 `adopt_handoff(session_id=本窗口ID, handoff_id=正式交接ID, goal_id=目标ID)` 对齐真实记录；静态签名、dry-run ID 和时间戳猜测均不是绑定凭据。

## 三层机制速览

| 层 | 机制 | 作用 |
|---|---|---|
| 强制层 | 插件 SYSTEM.md 注入每个窗口 | 面板开启即生效；开局必须验签、消费交接、核对接力包 |
| 档案层 | 当前目标档案（默认 `.lighthouse/goals/` 独立档案，保留显式绑定） | 目标 / 决策 / 文件地图 / 进度 / 日志 / 所需能力 / 用户长期指令 |
| 助手层 | 内置 MCP 工具 + 生命周期钩子 | 实时测上下文、超阈值提醒、压缩后重置、一键开新窗口并把监视切过去 |

## 新窗口接手流程（复工判定 + 验签 + 接力包）

0. **复工判定**：优先看接力包「〇」里插件生成的 `resume_decision` 与「五、上一窗口交接」。
   - `proceed=false`（如 `basis=default_ask`：无生效持续指令、未授权本轮继续且不满足 `production+continue`）→ 先完成 ①验签 ②汇报上一窗口改动 ③向用户询问确认下一步，得到明确同意或本轮用户已明确授权后再执行；缺字段按保守默认处理。`proceed=true`（`basis` 为 `directive`／`user_message`／`handoff_intent_production_continue`）→ 完成验签与接力包确认后直接按「五」下一步开工，不问「还有没有其他需求」；`work_line` 只定允许域（`toolchain` 不写小说正文），待拍板/权限审批/硬禁止/不可逆确认始终照常停。
1. 先读接力包的目标ID与目标档案；否则按本窗口 session_id/goal_id 查目标。新目标默认读 `.lighthouse/goals/` 下的独立档案；已有显式绑定按绑定读取；档案不存在就补建当前目标档案，不得改读其他目标或共享根档案。2. 回复开头：
   > 灯塔已亮：当前进度＝〔…〕，下一步＝〔…〕。验签：通过／发现 N 处不符（〔列出〕），已按现实为准处理。
3. 验签三件事：①文件地图关键文件是否存在、时间戳是否合理；②【已完成】产物是否可用/测试真过；③【进行中】是否残留（上窗口死在半路的信号）。
4. 不符 → 先修档案、记一条日志、向用户报告差异，再开工；盲信档案＝把过期事实源当真相。
5. 消费交接：
   - cli/none 模式：项目根 `【灯塔协议】交接提示词.md`，先验助手签名注释并核对正式交接ID/目标ID，再调 `adopt_handoff` 完成真实记录核验与目标绑定；通过后才归档并执行。dry-run ID 不得使用。
   - api 模式：首条用户消息以 `【灯塔接力包 · 自动附加` 开头，直接执行；`.lighthouse/relay/` 下任何状态的记录都只是审计证据，禁止执行。
   - API 失败后手工建窗：人工文件必须标“由主会话/用户人工生成”，禁止仿助手签名；从正式失败记录取交接ID，先 `adopt_handoff` 再读目标档案。创建结果不明或已有部分会话时禁止绑定覆盖，先核实。
6. **接力包确认（强制）**：
   - **复工判定**：工作线／接管意图／上一窗口改动的对象／新窗口第一动作；判为不得开工时只汇报并问用户；
   - 逐项确认「本项目所需能力（插件 / Skill / MCP，灯塔除外）」已加载/可用；缺一项报告用户；
   - 逐项复述「用户长期指令与阶段目标」（阶段目标、完成到什么程度暂停、交付节奏、禁止事项）；缺一项问用户；
   - 接力包标有 ⚠ 时先向用户确认并补录档案，再开工。

## 子代理隔离（2.4：子代理不得交班）

子代理（`Agent` / `AgentSwarm` 派出的 `agent-N`）与主会话**共用同一个 session_id**；`request_window_switch` 只带 session_id 无法证明调用者。2.4 起插件强制：

- **钩子层（2.4 与工具治理边界）**：`SubagentStart` / `SubagentStop` 维护运行标记，同时提供时优先记录真实 `agentId`；子代理运行期间不发换窗提醒、`Stop` 不做换窗拦截，`PreCompact`/`PostCompact` 保持隔离；**安全黑名单与写集治理对所有工具调用（含子代理）一律生效**，`pre-tool-use`/`post-tool-use` 不因运行中或残留子代理标记跳过 `deny_actions` 与写集审计（仅 L15 换窗 `/steer` 对真实活跃子代理按精确判据跳过）。
- **子代理等待保护（3.0 R9 行为规则）**：真机 `pre-tool-use` 载荷主子同形状且本条 `tool.call` 未落盘 wire，Pre 不做等待守卫拦截（`deny_actions`/strict 治理拦截仍对主子一致生效），子代理自身工具调用完全不受影响、结果不被改写；改在 `post-tool-use` 按 `tool_call_id` 反查 wire `event.toolCallId`（与 provenance 共用 `caller.rs` 归属解析并做 `tool_call_id` 行级子串预过滤）精确判定 `owner`，仅对 `owner` 为 `main` 的非白名单调用定向向主 loop 发节流 `/steer`（`agent_id` 为 `main`，sidecar 12s 节流且 `.lock` 超 30s 陈旧自清、新鲜锁不动）并在能无损还原完整原文时返回 `updatedToolOutput` 尾部指引（wire `tool.result` 纯文本或 main Bash `output.log` **仅最新非空 mtime 候选组**绑定还原：组内同字节、窗口 `[now-120s,now+10s]`、≤256,000 字节、合法 UTF-8 且 UTF-16 前缀一致、总长 ≤45,000；任一不过直接放弃且绝不回退旧日志，取不到完整原文绝不返回、绝不截断替换原输出）。`/steer` 仅 Desktop/`kimi web` 本地服务可达；纯 CLI 无本地服务且非 Bash 未取到 wire 原文时不改写也不投 `/steer`、原样返回且 Stop 放行（本次可完全无提醒）。载荷解析对孤立代理转义自动替换 U+FFFD 重试，避免宿主 2000 码元切口切断代理对导致整份 Post 丢 `session_id`。子代理或 `unknown` 归属完全不干预、不发 `/steer`、不改 `state.json` 业务字段。主会话 Stop 放行结束回合等子代理完成自动唤醒（或 `TaskOutput` 等待），真正交班仍拒，`defer_handoff` 主会话可调（子代理冒充拒）。白名单含内置 `TaskList`/`TaskOutput`/`TodoList`/`select_tools` 与灯塔自身 `get_context_status`/`get_monitor_state`/`defer_handoff`/`record_continuation_directive`/`record_scope_evidence`（`record_co_`/`record_sco_` 截断名限可选 `-` 加 8 位十六进制哈希形态），不含 `TaskStop`/`Agent`；独立于 `governance_enabled`。普通持续指令不豁免；老板批准并行一次调通传 `session_id`、`goal_id`、`action="grant"`、`allow_subagent_parallel=true`、`source_quote`（同消息连续子串含「子代理」/`subagent`）与可选 `minutes`（默认60），或设 `subagent_parallel_approved:true`；关守卫设 `subagent_wait_guard:false`。
- **工具层**：`request_window_switch`/`adopt_handoff`/`defer_handoff`/`record_continuation_directive` 与 `mode_action` 仅主会话可调：PreToolUse 按真实 7–8 键载荷（必含 `tool_call_id`，宿主不传 `transcript_path`/`agent_id`）在 `run_hook_inner` 统一放行出口为 5 受保护工具且 `tool_call_id` 非空写独立无锁小文件 `caller_proofs/<safe_sid>/<file>.json`（`<file>` 为合法字符集 `^[A-Za-z0-9_-]{1,128}$` 内原样 `tool_call_id` 或 `~`＋FNV-1a-64 哈希；单对象 `{id,tool_call_id,tool,input,at}`，唯一 tmp＋原子 rename，无 `.lock`、不碰 `state.json`/`state.lock`；Pre exit 2 拒绝零写、非 5 工具或缺 `tool_call_id` 零写；写失败 Pre 改 exit 2 阻止工具执行且 `state.json` 字节/mtime 不变，闭合 Pre 静默漏记偷主凭据窗口；含 `__` 的工具名 server 须精确匹配灯塔 server）。读取侧跳过损坏/文件名不符单文件不丢合法兄弟，按 `(at,id)` 取最新 64 并由候选层过滤 60s TTL（写入后 best-effort GC 删过期与超 64 文件，GC 失败不影响正确性）。核验按 `tool_call_id` 反查各 agent `wire.jsonl` 的 `event.toolCallId`（非 `uuid`，短重试等异步落盘）定归属；业务提交前预解析 `ProvenanceView`，业务 `state.json` 锁内重读 pending＋`view` 复核同一纯函数 `select_main_provenance`（`id==call_id`）并一次核销入 `consumed_caller_proofs`（10min/512 条为唯一核销账本，核销不删 pending 文件，业务失败 `state.json` 字节不变不耗、dry_run 不耗、switch 回滚对称释放可重试）；仅 `main` 可选中，无凭据/缺 `tool_call_id`/未落盘/非 `main`/混杂含 `unknown` 或子代理未记账在途同参（`unproven_non_main_calls`）/重放一律 fail-closed（本地文件系统信任边界同 `state.json`）。主会话在子代理运行时仍可 `defer_handoff`（子代理冒充仍拒）与授权持续指令。子代理等待白名单 server 精确匹配 `lighthouse-assistant` 或 `plugin-lighthouse_lighthouse-assistant`，`record_co_`/`record_sco_` 仅认可选 `-` 加 8 位十六进制后缀。原话核验：一般授权 `source_quote`/`user_quote` 先 `normalize_ws` ≥4 字整串匹配，未命中按 `;`/`；`/`。`/换行分段且各非空段 ≥6 字分见于真实消息（允许跨消息、不滤短段）；`preserved_verbatim` 与 `allow_subagent_parallel` 专项 `source_quote` 严格整串不分段。
- **规矩层**：派子代理的任务书必须写死「除指定产物外不得创建/修改/删除任何文件；不得调用灯塔/交班/换窗类工具」。子代理只返回结论，交班由主会话决定。
- **交班时机**：有子代理运行中时交班会被拒绝；先等子代理结束（或让它退出），再由主会话交班。
- **终止证据回收（2.7.1）**：completed/cancelled/异常退出及 SubagentStop 丢失的同名残留，由 Start/Stop、心跳、状态查询和交班前校验共同对账；只有 wire/Agent 回执证明终止才清除。真实运行、后台未完成、部分并发仍在跑、wire 损坏或无终止证据均保持阻断。
- **排查**：`get_context_status` 的 `subagents_running` 列出运行中的子代理；`get_monitor_state.sessions.<id>.subagents` 看标记。标记残留时先查 `turn.ended`/`agent.turn.ended` 与 Agent 回执，让插件按证据回收；不要手改 state.json、删标记或靠 TTL/重启规避。

2026-10-22 事故：回读子代理 #11 在只读任务中越权改接手必读并调用 `request_window_switch` 生成新会话；根因是钩子把子代理的 Stop 当主窗口、工具只认 session_id。2.4 的两层拦截即为此而设。

## 主动交班流程（上下文 ≥ 阈值）

1. 收拢当前原子步骤，产物落盘；
2. 更新主档案：快照勾掉、下一步写清、检查点清空、日志追加；补齐第七、八节；**顺手做体量轮转**（日志只留最近 6 条，老的移入 `【灯塔协议】历史日志.md`）；
3. 调用 `get_relay_context(session_id=本窗口ID)`，核对档案章节与本机可用 MCP/插件/Skill 清单，并看 `sizes`：**err 项先瘦身，否则第 4 步会被拒绝**；
4. 调用 `request_window_switch`，参数：
   - `handoff_prompt`：当前进度＋下一步＋关键文件绝对路径＋坑警告；
   - **`work_line`**（2.2）：`production` / `toolchain` / `maintenance` / `research` / `mixed`——**本轮改的是技能/插件/脚本就填 `toolchain`，不要填 production**；
   - **`handoff_intent`**（2.2）：`continue` / `await_user` / `await_decision` / `closed`——无生效持续指令且未传本轮继续授权时，非 production 线按 `default_ask` 保守停问；有生效持续指令或本轮授权时按插件 `resume_decision` 可直接 `continue`；
   - **`changed_scope`**：上一窗口改动的对象（例：技能本体 `condense-novel-engine`，项目文件零改动）；
   - **`next_action`**：新窗口第一动作一句话；
   - **`do_not`**：本轮专用禁止事项（Markdown 列表，例：不得执行小说项目生产）；
   - `required_capabilities`：所需插件/Skill/MCP 的 Markdown 列表（缺省时自动读档案第七节）；
   - `user_directives`：阶段目标、暂停/交付条件、禁止事项（缺省时自动读档案第八节）；
   - **目标参数**：`goal_id` 缺省继承；`goal_title` / `goal_objective` 区分目标；`goal_archive` 缺省用当前目标绑定档案，新目标自动分配 `.lighthouse/goals/` 独立 `.md`，也可显式指定项目内路径；
   - `session_id=本窗口会话ID`（**必传**；显式 id 不存在会报错，不会回退 current）；
   - 确实没有内容时传 `allow_missing_context=true`，接力包会带 ⚠，新窗口先问用户。
   - 工作线/接管意图缺省不硬拦交班（续行由 `resume_decision` 判定，无授权时保守 `default_ask` 并写警告）；要强制需在 `~/.kimi-code/lighthouse/config.json` 设 `relay_require_work_line: true`。
   - **体量闸（分档预算）**：目标档案 ≤12,000／非目标接手必读 ≤8,000／看板 ≤6,000／接力包 ≤8,000 字符为 ok；err 上限分别为 16,000／14,000／10,000／16,000，超 err 默认**拒绝交班**（确须超长才传 `allow_oversize=true` 并写明原因）；目标档案 warn/err 按 `sizes.advice` 最大章节与精确差值瘦身，进度日志 >6 条才建议轮转历史日志。
5. 助手按 `launch` 配置执行：
   - `api`（默认）：本地服务静默建会话，首条接力包自动注入；审计记录写 `.lighthouse/relay/`；**不写**消费文件，避免同一指令执行两次/阻塞下一次交班；
   - `cli`：写项目根交接文件 + 剪贴板，启动新窗口（需用户 Ctrl+V）；
   - `none`：只写交接文件 + 剪贴板 + 审计记录，不自动建会话/窗口。
6. 旧窗口收工。需要时用 `get_context_status` 自查、`get_monitor_state` 查助手状态。
7. api dry-run 会共享正式建窗的服务、来源会话与有效模型预检，但不代表创建必然成功；用户改选模型后必须重新 dry-run。剪贴板只看 `clipboard_set`，失败就改走文件。正式交班失败后继续使用旧窗必须重启保活；`needs_recovery`/结果不明不得盲目重试。

## 提醒与压缩（2.7）

- 阈值默认 0.5；通知使用短句编号步骤。超阈值后每上升 5 个百分点再次提醒，同档不重复；`reminder_step_pct` 可调整步长。
- `enforce`：`once`（首档 Stop 只拦一次）｜`every-turn`（持续拦截）。从首个 +5% 新档起，即使 once 也持续拦截，直到交班或 `defer_handoff`；20 秒内不重复拦。
- 用户明确叫停：调用 `defer_handoff(session_id=…, reason=…, minutes=…)`，不要只写一句话；到期自动恢复。
- `PreCompact` 重置提醒；`PostCompact` 清空测量缓存并重置提醒；上下文回落后（跌破 `threshold*0.8` 或单次下降 >15 个百分点）也会自动重置。压缩后可以再次被提醒。
- 模型上限按会话 wire 的 `modelAlias` 从 `config.toml` 解析并钉住；解析不到时返回 `limit unknown`，**不按百分比误报**，只提示设置 `model_limit`。
- 测量用增量缓存：只读新增尾部；读不到新测量时返回上次已知值 + `stale`，不再动辄 `unknown`。

## 收工自检清单

- [ ] 产物已落盘（路径写进文件地图）
- [ ] 进度快照已更新
- [ ] 进行中检查点已清空
- [ ] 进度日志已追加（注明模型与日期）
- [ ] 遗留风险已写清
- [ ] 待拍板事项无遗漏
- [ ] 第七节「所需能力」已更新，且已确认本机可用
- [ ] 第八节「用户长期指令与阶段目标」已更新（含暂停/交付条件）
- [ ] 体量在预算内：目标档案 ≤12,000（非目标接手必读 ≤8,000）／看板 ≤6,000／接力包 ≤8,000 字符为 ok；进度日志 >6 条时再轮转最老条目
- [ ] 同一事实没有写在多处（版本号/工作线/进度各自只有一个出处）

## 换窗助手排查

- 配置文件：`~/.kimi-code/lighthouse/config.json`
  - `threshold` 默认 0.5（写 50 会自动归一）；
  - `launch`：`api`（默认）｜`cli`（TUI，Windows）｜`none`（只写文件+剪贴板）；
  - `enforce`：`once`｜`every-turn`；
  - `reminder_step_pct`：默认 5；超阈值后每上升 5 个百分点再次提醒并加强 Stop；
  - `excluded_paths`：默认 `[]`；明确排除的绝对目录数组，子目录也关闭；相对路径会报错；
  - `model_limit`：默认 `null` 自动；显式数字优先级最高；
  - `relay_require_context`：默认 true（缺所需能力/用户指令时拒绝交班）；
  - `log_max_bytes` / `log_keep`：默认 2MB × 3 份自动轮转；
  - `api_timeout_ms` / `api_attempts`：默认 6000ms × 2 次。
- 状态文件：`~/.kimi-code/lighthouse/state.json`（带 `.bak`；写入走 `state.lock` 锁）；日志：`monitor.log`（2MB 轮转，心跳只在百分比变化/10 分钟时写一行）。
- 提醒通道：首条消息含 session_id + 自动生效指令 + 目标档案；超阈后按 5% 档位提醒；回合结束 Stop 按档位与 `enforce` 拦截；PreCompact/PostCompact 重置。
- 交接文件：cli/none 消费前核对交接ID/目标ID再改名；api 模式记录在 `.lighthouse/relay/`，任何状态都禁止执行；未消费文件与并发交接会阻止覆盖。
- 多窗口：优先传 session_id 或 goal_id；`ambiguous` 时顶层 `session_id=null` 且不测量任何候选，不得选中后继续。cwd 仅在唯一匹配时使用；交班/暂停仍强制显式 session_id。
- 配置/状态：配置损坏会 fail-closed，不恢复默认 api；状态损坏优先读 `.bak`，两者都不可读则拒绝覆盖。
- 自检：`"$HOME/.kimi-code/plugins/managed/lighthouse/bin/lighthouse-tool.exe" selftest`（临时环境全量回归：274 A＋28 R＝302 PASS；`--real` 对真实环境做独立少量只读体检，常规 4 项、范围 2–6 项，不跑账 A/R 全量回归）；`/lighthouse:selftest` 命令会调用它。覆盖 2.4 子代理隔离、2.8 嵌套项目根/有效模型/完整回滚/人工接力，以及 state v4、治理与 trace/持续指令开关回归。
- 改代码后生效：`/reload` 或禁用→启用插件；旧 MCP 进程是长寿命的，不会热更新。
- 本包为 Windows 原生可执行自包含包，无需外部脚本运行时；`cli` 模式目前仅 Windows（其他平台会明确报错，请用 `api`/`none`）。
