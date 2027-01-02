# Lighthouse 协议（灯塔协议）3.0 · 超长工程解决方案

> **副名升级说明**：插件面板副名已由「换窗助手」升级为「超长工程解决方案」（`interface.displayName` = `灯塔协议 · 超长工程解决方案`）。灯塔协议不只是自动换窗：自动换窗与目标接力是物理底座，其上覆盖意图与原话核验、老板需求账本防漏、写集治理、风险确认与自动化闭环、过程取证与持续续行。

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

## 第一层：灯塔协议 3.0（全局默认，按目标读档）

`SYSTEM.md` 注入每个窗口；插件在面板开启后即全局生效，不再识别档案或 `.lighthouse/enabled` 作为启用前提。最近一级 `.lighthouse/disabled` 或本机 `excluded_paths` 可显式排除目录。首条用户消息会下发【灯塔自动生效】、本窗口 session_id、当前目标ID、目标档案和验签格式；档案不存在时按当前任务补建当前目标档案。

生效时强制：

- **复工判定**：按插件生成的 `resume_decision` 执行（本轮用户消息授权 > 生效持续指令 > `handoff_intent` > 保守默认 `default_ask`）：`proceed=true`（directive/user_message/production+continue）时验签确认后直接按「五」开工；`proceed=false` 时先验签汇报确认；`work_line` 只定允许域（`toolchain` 不写小说正文），待拍板/权限/硬禁止照常停；
- **目标识别**：接力先读目标ID与目标档案；否则按 session_id/goal_id 查当前目标。新目标默认使用 `.lighthouse/goals/` 下的独立档案；已有显式绑定保持不变，无关目标不得混用；
- **验签**：回复以「灯塔已亮：当前进度＝…，下一步＝…。验签：…」开头；
- 八条硬纪律保持不变；
- **消费交接**：cli/none 验签名、核对正式交接ID/目标ID并调用 `adopt_handoff` 绑定后才归档执行；api 执行首条接力包；`.lighthouse/relay/` 记录无论状态都只是审计证据，禁止执行。人工文件不得仿助手签名，也不得混用 dry-run ID；
- **接力确认**：目标身份、复工判定、所需能力与用户长期指令逐项确认，缺项先问用户。

`/lighthouse:init` 仅用于按需补建或修复当前目标档案，不负责启用项目，也不创建 `.lighthouse/enabled` 或改写 `AGENTS.md`。

## 第二层：目标化接力包（3.0）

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
- **子代理等待保护（3.0 R9 行为规则）**：防止主窗口在后台子代理运行时继续刷非白名单干活工具空等、把上下文冲到自动压缩而饿死换窗。真机 PreToolUse 载荷主子形状相同（无 agent 身份字段）且本条 `tool.call` 尚未落盘 wire，Pre 无法可靠区分主子，因此 Pre 不做等待守卫 exit 2 拦截（避免误拦子代理造成死锁），也不产生被 Pre 拦下却记 advisory 违规的幽灵债务（治理 Pre 的 `record_advisory` 死参数已删除，unparsed 写目标 ledger 按 strict 口径如实记录，`strict` 标记字段保留）；`deny_actions`/strict 治理拦截仍在 Pre 对主子一致生效（共享安全层）。等待守卫在 **PostToolUse** 干预：取真实 `tool_call_id`（及 `tool_name`），用 `caller.rs` 的 `resolve_tool_call_owner`（与 `build_provenance_view` 共用 `scan_session_tool_wires`/`tc_owner_from_scan` 单一事实源）反查各 agent `wire.jsonl` 的 `event.toolCallId`（非 `event.uuid`）定 `owner`；owner 解析带行级预过滤（只解析同时含 `"tool.call"` 与目标 `tool_call_id` 子串的行、逆序读行、出现 ≥2 个不同归属 agent 即提前结束；`find_wire_tool_result_output` 同样先按 `"tool.result"` 与 `tool_call_id` 子串预过滤再解析）。仅 `owner` 为 `main` 且守卫开、非白名单、未批准并行且 `subagent_parallel_until` 未过期时才干预，子代理 `owner` 或 `unknown`（含未落盘/跨 wire 冲突）一律完全不干预（exit 0、空 stdout、不改写结果、不发 `/steer`、本守卫零 `state.json` 业务写入）。干预走两路同文案：①向主会话主 loop 发 `/steer`（本机 KAP 本地服务会话 steer 端点且 body 显式带 `agent_id` 为 `main`；内核 `resolvePromptFromSession` 对缺省/`main` 固定走 `ensureMainAgent` 主 loop；复用 `steer_common` 与 `l15_http` 传输、先做会话 `activity` 为 `turn` 预检；独立 sidecar `<state_dir>/subagent_wait_steer/<stem>.json` 配 `<stem>.lock` `create_new` 短锁＋临时文件原子 rename 做 12s 节流、失败回滚、RAII 释放锁，获取锁失败时若锁文件 mtime 距今 >30s 视为陈旧锁删除后立即重试、新鲜锁绝不删除，不污染 `state.json` 业务字段；仅 Desktop/`kimi web` 起本地服务时可投递，纯 CLI `-p` 无本地服务自动跳过）；②返回 `hookSpecificOutput.updatedToolOutput`（`hookEventName` 为 `PostToolUse`，exit 0，stdout 仅含这一个合法 JSON，不与其他 Post 子钩子拼接——L15/gov_steer Post 助手只走 HTTP 与状态、不写进程 stdout），且**只在能无损还原完整原文时才返回 `updatedToolOutput`**：优先取 `main/wire.jsonl` 中同 `toolCallId` 的 `tool.result`（`event.result.output` 为字符串或纯 `text` parts 数组且前缀一致、总长 ≤45,000 UTF-16 码元时拼接指引，含非文本 parts、前缀不符或超上限则不返回）；真机 v2.10.0 在 Post 返回后才把本条 `tool.result` 写进 wire（实测晚 6–15ms），此时对 Bash 用 `agents/main/tasks/*/output.log`（在 `afterExecute` 前已 `closeOutput` 落盘且与 `ToolOutputAccumulator` 文本逐字节同源）的**最新非空 mtime 候选绑定**：按全部非空日志最大 mtime 取 `|max-m|<50ms` 候选组，要求组大小 1..=32 且原始字节去重后恰 1 种，且 `max_mtime` 在 `[now-120s, now+10s]` 内、文件 ≤256,000 字节、合法 UTF-8、按 `payload.tool_output` 的 UTF-16 码元做精确一致前缀匹配（`<2000` 要求全长精确相等，`==2000` 要求前 2000 码元相等）、拼接后总长 ≤45,000 UTF-16 码元（低于宿主 50,000 截断阈值）才拼接返回；**最新候选任一条件不过或超 256KB 直接放弃，绝不回退到更旧的 `output.log` 拼旧输出**，绝不返回 `updatedToolOutput`（绝不把截到 2000 字的 `payload.tool_output` 整体替换原输出造成丢数据），只靠 `/steer`。**纯 CLI 合取边界**：`/steer` 依赖 Desktop/`kimi web` 本地服务，纯 CLI 无本地服务时，主会话非 Bash 非白名单调用在 Post 时点 wire `tool.result` 尚未落盘则既不返回改写也不投递 `/steer`（stdout 空、原结果原样返回、`Stop` 放行），本次可能完全收不到提醒（已披露的宿主通道约束边界）。**载荷容错**：宿主 2000 码元切口可能切断 emoji 代理对产生孤立 JSON 代理转义，`parse_payload` 先严格解析，失败时将孤立 U+D800–U+DFFF 转义替换为 U+FFFD（合法代理对与普通两字符转义原样保留）后重试，避免整份载荷解析失败退化为 `{}` 丢 `session_id` 而漏干预。工具本身已执行且结果已返回，指引诚实说明不谎称拦截，要求主模型立即用一句简短进度说明结束本回合（子代理完成宿主自动唤醒）或调白名单 `TaskOutput` 阻塞等待；主窗口 `Stop` 在子代理运行时始终 exit 0 放行（含超阈值/stale_block 场景不因本守卫死循环，UPS 超阈值/stale 提醒也不发「必须换窗」工具）；真正交班 `request_window_switch` 仍拒，`defer_handoff` 主会话仍可调用（子代理冒充仍拒）。`PostToolUseFailure` 宿主走 `fireAndForget` 且不改 hook 注册表，本守卫只挂 `PostToolUse` 不在失败路径追加干预。白名单范围（btw 侧边追问与本次 Agent 自身调用的 Post 不计入等待子代理）：内置 `TaskList`/`TaskOutput`/`TodoList`/`select_tools` 与灯塔自身 `get_context_status`/`get_monitor_state`/`defer_handoff`/`record_continuation_directive`/`record_scope_evidence`（截断名 `record_co_`/`record_sco_` 仅认「可选 `-` 加恰 8 位十六进制」后缀，`record_co_evil` 等任意后缀不放行；server 精确匹配 `lighthouse-assistant` 或 `plugin-lighthouse_lighthouse-assistant` 才放行，第三方 server 同名工具如 `mcp__evil__taskoutput` 不放行）；不含 `TaskStop`（防主窗口靠杀子代理解除等待）、`Agent`（防未经批准再派子代理绕过等待）与 `request_window_switch`/`get_relay_context`。守卫独立于 `governance_enabled`（`governance_enabled=false` 时默认仍生效）。普通任务持续指令**不豁免**本守卫。老板批准并行的两条合规出路与一条临时关闭出路：①专项并行授权一次调通：调 `record_continuation_directive` 传 `session_id`、`goal_id`（当前绑定目标ID）、`action="grant"`、`allow_subagent_parallel=true`、`source_quote`（同一真实用户消息连续子串且含「子代理」或 `subagent`，经 `verify_verbatim_quote` 核验，拒跨消息拼接）及可选 `minutes`（默认 60，1-1440），无需 `mode`/`scope`/`stop_conditions`，写会话 `subagent_parallel_until`；撤销传 `action="revoke"`、`allow_subagent_parallel=true` 与真原话；②老板手动在 `~/.kimi-code/lighthouse/config.json` 设 `"subagent_parallel_approved": true`；③临时关闭守卫设 `"subagent_wait_guard": false`。
- **主会话来源凭据（PreToolUse provenance，`tool_call_id`→`wire.jsonl` 归属模型，R9 无锁按调用小文件）**：①宿主契约与 Pre 统一放行出口登记：宿主 PreToolUse stdin JSON 真实 7–8 键（`hook_event_name`、`session_id`、`cwd`、`client_type`、`tool_name`、`tool_input`、`tool_call_id` 7 键必有，`session_title` 可选），不含 `transcript_path`/`agent_id`/`agent_name`，主会话与子代理共用 `session_id` 且 Pre 载荷形状相同；本插件 Pre 不改写参数（从不返回 `updatedInput`/`hookSpecificOutput`），故 `Pre.tool_input == wire.event.args`。`guard.rs` 的 `run_hook_inner` 统一包装 `run_hook_dispatch`：非 Pre 通道或 Pre `exit_code != 0`（含治理/strict 硬拒 exit 2）直接返回、**零凭据登记**；所有 `exit_code == 0` 的 Pre 放行路径（含 `!project_on`/排除项目等一切 exit 0 早退）在统一出口调 `record_pending_caller_tool_call`；若其返回 `Err`（写盘/建目录/rename 失败、目标为目录或同名损坏文件等），Pre 改返回 `exit_code=2`、空 stdout、stderr 说明来源凭据登记写盘失败并记 `monitor.log`，全程不碰 `state.json`（其磁盘字节与 mtime 不变）——宿主因此不会执行未记账的受保护工具，闭合 R3-F1 子代理 Pre 静默漏记盗用主在途凭据窗口（锁超时路径随无锁化消除）。仅 5 个受保护基名（`request_window_switch`/`adopt_handoff`/`defer_handoff`/`record_continuation_directive`/`record_intent_review`）且 `tool_call_id`（兼容 `toolCallId`）为非空 trim 字符串才写；非 5 工具或缺/空 `tool_call_id` 返回 `Ok(())` 零文件系统写入。`hook_tool_matches_base`：裸名（不含 `__`）匹配精确基名或 `request_wi_`/`record_co_`/`record_in_`/`adopt_ha_` 前缀；**任何含 `__` 的名称**先剥可选 `mcp__` 再按首个 `__` 切出 server 段，server 须精确等于 `lighthouse-assistant` 或 `plugin-lighthouse_lighthouse-assistant` 才匹配工具段（`mcp__evil__defer_handoff` 等外部 server 完整同名工具也不匹配、写 0 凭据）。布局为每调用独立单对象文件 `<state_dir>/caller_proofs/<safe_sid>/<file>.json`：`safe_sid` 非 ASCII 字母数字/`-`/`_` 换 `_`（空则 `_`）；`<file>` 在 `tool_call_id` 符合 `^[A-Za-z0-9_-]{1,128}$` 时原样使用，否则为 `~`＋FNV-1a-64 十六进制哈希（`~` 不在原样字符集内零碰撞）。内容为单个 JSON 对象 `{id,tool_call_id,tool,input,at}`（`id` 为内部唯一 provenance_id 非 `tool_call_id`，无 `caller_agent` 字段），写唯一 `.tmp-<pid>-<seq>-<nanos>.tmp` 后 `fs::rename` 原子落位；**完全无锁**（不创建任何 `.lock`，旧版 `<safe_sid>.lock` 与 `<safe_sid>.json` 数组单文件均不读不动），同 `tool_call_id` 已存在合法文件幂等 `Ok(())`；绝不读写 `state.json`/`state.lock`、不 `sync_all`。成功写入后做 best-effort 无锁 GC（最多扫 256 项，删 `now-at>60s` 过期 `.json`（mtime 兜底）并按 `(at,id,path)` 裁到最新 64，忽略删除错误）；读取侧独立保证正确性：逐文件跳过非 `.json`/目录/读失败/JSON 损坏/缺 tcid/文件名 stem 与 `tool_call_id` 预期不符的文件（各记一行日志但保留其它合法兄弟凭据），按 `(at,id)` 排序取最新 64，`is_provenance_candidate` 独立强制 `at∈[now-60s,now+5s]`，GC 失败不破坏 TTL/64 上限/安全语义。②归属解析与重试：宿主先同步等 Pre 完再异步把 `tool.call` 写入对应 `agents/<agent_id>/wire.jsonl`（`event.toolCallId == Pre.tool_call_id`，**非 `event.uuid`**；MCP `tools/call` 只带 `{name,arguments}` 不带 `toolCallId`/`agentId`）。`build_provenance_view`（纯只读，不读 `state.json`、不取锁）以 `parse_results=true`、正序、不限 tcid 调 `scan_session_tool_wires`（子串预过滤后解析，完整保留 `completed_tcids` 与 `unproven_non_main_calls`）并用 `is_provenance_candidate` 筛候选：零候选 O(1) 返回 `all_resolved=true` 空 `owners`（不读目录/wire，精确得 `NO_PROOF_REASON`）；否则扫各 agent wire 8MiB 尾窗按 `toolCallId` 定归属（`main` 或 `agent-X`），要求 wire `name` 匹配工具基名且 `args` 与候选 `input` 对象相等；唯一归属入 `owners[tcid]`，未落盘不进 `owners`（`all_resolved=false`），参数/工具不符或跨 agent 同 `tcid` 冲突记 `unknown`；并算 `unproven_non_main_calls`（非 main wire 有同工具同参、在 60s/+5s 窗口内、不在候选 `tool_call_id` 集且无 `tool.result` 的未记账在途子代理调用）。在 R9「Pre 放行必落凭据、写失败 exit 2」保证下，子代理能执行必有自身凭据，子 wire 未落盘时因候选未全解析而重试并落 `unknown`/混杂拒绝，落盘后按子归属拒绝。`select_main_provenance` 从 `view.owners` 取归属（不在 `owners` 落 `unknown`）并注入 `unproven_non_main_calls` 非主候选，仅 `main` 可选中；四条拒绝文案保持原文（混杂「来源混杂」、非主「不是主会话」、`unknown`「来源不明」、无候选 `NO_PROOF_REASON`）。锁外 `assert_main_caller` 保留 `[50,150,350,500]ms` 短重试：仅 `view.all_resolved` 时遇拒立即 break，未落盘（`!all_resolved`）继续重试等异步落盘。③锁内复核与核销：6 处业务在进入 `update_state`/`update_state_try` 闭包前用 `provenance_view_for` 构建一次 `view`，在 `state.json` 业务锁内无锁重读最新 pending 目录＋传入 `view` 调同一 `select_main_provenance` 并要求选中 `id == call_id`（view 构建后新增 pending 因不在 `owners` 落 `unknown` fail-closed），通过后一次核销写入 `consumed_caller_proofs`（10min TTL、按 `at` 排序最新 512 条；唯一核销账本）随业务同一次 `save_state` 落盘：同一凭据最多一次 `ok:true`；业务失败/复核失败在 `save_state` 前中止故 `state.json` 磁盘字节 100% 不变且不耗凭据（业务审计文件按「审计只证调用记录」边界保留调用记录语义），补齐真实条件后 60s 内免新 Pre 同参可重试成功；`request_window_switch` 失败回滚对称移除 `consumed_caller_proofs` 中该 `id`（**核销与回滚均不删 pending `.json` 文件**，过期由候选窗口过滤与 GC 处理）恢复重试；`dry_run` 预览不消费凭据。无 `tool_call_id`/始终未落盘、无凭据、非 `main`、主与非主（含 `unknown`）或 `unproven_non_main_calls` 混杂、重放一律 fail-closed。④诚实信任边界：宿主对每个 agent 的每次工具调用同步执行 PreToolUse（无 matcher 全放行、timeout 10s；受保护工具 Pre 写失败、dispatch panic 或解析后 9s 超时 watchdog 均改 exit 2 不执行工具）；宿主正常工具调用必先经 Pre（子代理 Pre exit 0 必落自身凭据、exit 2 不执行工具），伪造 `_meta`/入参身份字段不产生可信来源，本机制防模型在 MCP 入参自报身份/冒用父 `session_id`/重放已消费凭据/利用 Pre 异常漏记偷主在途凭据。但本机进程完全绕过宿主 Pre 直接向本地 MCP server 发 `tools/call` 属本机文件系统信任边界，且当主会话恰有在途未消费同参凭据时，这种绕过 Pre 的本机直发可能消费该在途凭据（`switch dry_run` 类预览不消费凭据），并非任何情况直发都必拒。本机 `state.json`、`caller_proofs/`、`wire.jsonl` 与钩子/MCP 进程处于同一文件系统信任边界——能通过 Bash/文件工具直接改写这些本地文件或自起本地进程伪造 wire 的调用方属该信任边界之内，本机制不靠模型自报字段防伪，也不声称密码学防伪。超阈值或测量过期 UPS 在子代理在跑时改发结束回合/`TaskOutput`/`defer_handoff` 提醒而非「必须换窗」。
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
| `record_intent_review` | ICG 意图闸（`dialogue_mode` A 纯问答／B 含执行意图默认补全；`classification` 6 枚举含 `quality_risk`、`refined_requirement`、`adjudication`；6 缺口码含 `G-CONFIRM`，`mode_action`/`risk_consent` 单事务合并与原话/主会话核验，按码预算与 `G-IRREV` 收窄） |
| `declare_write_scope` | 写集声明与经 `extend_of` 追加（`limits` 只收紧、`restore_enforcement`、`new_task_approved_by_user` 配 `user_quote` 原话核验） |
| `begin_write_batch` | 写前批预算硬闸（scope 路径、五上限、`purpose`/`autonomy` 联动、`delete_confirmation_quote`） |
| `record_scope_evidence` | 批次证据与实际回填 `budget_used`、`user_waived_test` 限 `task_product`＋原话核验、违规 `resolved` 如实回传 |
| `record_task_induction` | 归纳结构卡 N1–N6 校验与审计；可选 `requirement_updates` 主会话老板需求账本处置（一次凭据原子提交） |
| `get_governance_state` | 只读治理状态视图（意图/写集/归纳状态、`continuation` 块、审计索引） |
| `trace_archive` | 目标档案四节原文有界分段（`cursor`/`max_chars`；只读不做摘要） |
| `trace_relay` | 交接提示词、`.lighthouse/relay` 审计记录、历史日志有界分页检索（只读不重放） |
| `trace_wire` | 会话 `wire.jsonl` 有界检索与中断判定（无整文件读取入参；只读） |
| `trace_artifacts` | 落盘产物存在性/大小/mtime/`sha256` 核验（`paths` ≤200；只读） |
| `record_continuation_directive` | 登记/撤销目标级持续指令（仅主会话、goal 绑定、`source_quote` 原话机械核验、审计失败即拒） |

L14 兼容面：`request_window_switch` 另收可选 `user_message_authorizes_continue`／`user_continue_quote` 并返回 `resume_decision`；`get_context_status`／`get_relay_context`／`get_governance_state` 顶层含 `continuation` 块（无指令或关开关时为 `null`）。
- 意图闸对话模式（3.0.3）：`record_intent_review` 可选 `dialogue_mode`（`A`/`B`；省略走 3.0.2 旧真值表兼容）。**A＝纯问答**（不含做事要求）：只许 `classification=complete`＋`decision=continue`＋`gaps=[]`，直接解释后等待用户下一步；**B＝含执行意图**（含条件式「如果…就…」或普通直接要求，拿不准按 B）：默认补全——`continue` 必填 `refined_requirement`（补全后的完整要求/优质完成形态），`material_gap+continue` 仅限非三硬码且不含 `G-CONFIRM`，须完整 `assumptions`（每条非空 `basis`/`impact_if_wrong`）＋`refined_requirement`；`classification` 新增 `quality_risk`（无明显错误但按当前理解执行会致效果差/品质差），`error`/`conflict`/`overreach`/`quality_risk` 只许 `stop`，且 B 下任意 `stop` 必填 `adjudication{issue,recommendation,options[]}`（issue、recommendation 非空，options 若有每项非空白）向用户说明问题点、意见与建议选项供其裁决。
- 原话核验与信任边界：只读 `main/wire.jsonl` 中真实用户消息（`turn.prompt` 与 `origin.kind=user` 的 `turn.steer`、非 model-tool 的 `skill_activation` 之 `display_text` 或 `trigger=user-slash` 的 `args` 用户参数）并逐块剔除 hook、技能正文、系统 steer、接力与通知文本。匹配规则分两类（均机械字符串匹配、大小写敏感，不做自然语言语义分类）：①一般授权原话（`source_quote`／`user_quote`／`delete_confirmation_quote` 等走 `verify_authorization_quote`）先 `normalize_ws` 规范化后做 ≥4 字整串子串匹配；未命中时允许按 `;`／`；`／`。`／换行分段，每段 `normalize_ws` 后保留全部非空段（绝不滤掉短段），要求非空段非空且每段 ≥6 字、且每一段分别出现在某条真实用户消息规范化文本中（允许不同段分别命中不同消息）；②严格逐字（`preserved_verbatim` 走 `verify_verbatim_quote`，`min_chars=1`；`allow_subagent_parallel` 专项 `source_quote` 同走 `verify_verbatim_quote`）只允许 `normalize_ws` 后严格整串连续子串匹配单条消息，`allow_segments=false` 绝不分段。与本地 state/config 处于同一文件系统信任边界（防护工具入参层编造授权，不声称防直接改文件者篡改）。`user_continue_quote` 仅做非空 ≤500 字结构校验，避免较早原话误卡正常交班。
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
  - 扩展与治理开关（默认均 `true`）：`governance_enabled=false` 关闭 6 个治理工具与治理 hook 分支（子代理等待守卫独立于 `governance_enabled`，需用 `subagent_wait_guard:false` 单独关闭）；`trace_enabled=false` 隐藏 4 个 `trace_*` 工具且 L15 压缩后核验 `/steer` 也不发（`context_switch` 换窗提醒不受影响）；`continuation_enabled=false` 隐藏 `record_continuation_directive` 并停用续行采纳。
  - `intent_gate=ask|self_fill|off`（默认 `ask`）：6 码中 `G-TARGET`/`G-SCOPE` 普通码按码预算 `intent_gate_ask_budget`（默认 3）计数，`G-CONFIRM` 不占该预算，`mode_action` 作用域省略时取 `intent_gate_scope_default`，`record_intent_review` 可选 `dialogue_mode`（`A` 纯问答／`B` 含执行意图默认补全，省略走旧真值表）；`write_scope_enforce=advisory|strict`（默认 `advisory`）。
  - `deny_actions` 默认 6 类（含 `delete_non_temp`；`credential_write` 只拦写不拦只读且覆盖 `.env.*`；Bash 加依赖命令命中 `dependency_change`；常见 Bash 写目标纳入写集扫描，非图灵完备 shell，不承诺 100% 静态证明）；`autonomy` 五项上限及 `autonomy.cleanup/refactor/bugfix` 三开关真实门控 `begin_write_batch.purpose`（为 `false` 时对应目的批次需用户确认）。
  - `delete_non_temp` 精确集合与 `mv` 边界（正式合同）：覆盖非临时 `rm`/`rmdir`/`del`/`Remove-Item`/`delete_file`（含宿主 `DeleteFile` 名归一为 `delete_file`）及 `find ... -delete`（以 find 根路径为目标）与 `git clean -f...`/`--force`（以 pathspec 为目标，未给 pathspec 时为 `.`）；确认批豁免要求当批 `begin_write_batch` `paths` 覆盖全部目标且 `delete_confirmation_quote` 过真原话核验；命令含 `cd`/`pushd`/`chdir`/`Set-Location` 切换目录、或含 `eval` 段或带 `-S`/`--split-string` 的 `env` 段（含展开截断）、或含被 `env` 消费的目录选项（`-C`/`--chdir` 含 attached/`=`/无歧义长前缀/短簇形式，不含 `-u` 变量名 `-uC` 等）或 `git` 全局 `-C` 目录参数（含 `-Csrc`，不含子命令后参数或 `git -c` 值）时不做删除豁免（与 `cd` 同级 fail-closed 防目标目录错配，须改用不带目录切换包装器的显式路径执行删除），`echo` 引号文本不误判。【已支持静态归一范围】R11 起六类 `deny_actions`、`delete_non_temp` 删除目标与确认批豁免、`paths`/strict/advisory 写目标与未解析写、`normalize_shell_segments` 与 `check_bash_changes_directory` 全部消费单一入口 `scan_shell_segments` 的同一「词法＋归一＋动态串递归展开」段列表（无第二套分词/展开旁路）：未引号分隔符 `;`/`&&`/`||`/`|`/`&`/换行/CRLF，未引号 `(`/`)` 分段，`{`/`}`/`(`/`)`/`!` 段首分组符，段首 16 个 bash 保留字（`if`/`then`/`elif`/`else`/`while`/`until`/`do`/`for`/`in`/`case`/`esac`/`function`/`select`/`coproc`/`fi`/`done`，仅段首且后仍有非重定向 token 时剥离；`echo if then else` 参数不剥），前导 `VAR=val` 赋值与重定向对（前导重定向对移到段尾、写目标完整保留计 `paths`；仅未加引号未转义的 `>`/`>>` 带 `is_op` 标记为真重定向），词首 `#` 到行尾注释（`a#b` 为字面）、反斜杠续行 `\<LF>`/`\<CRLF>` 去续行不补空格（`gi\<LF>t push` 成 `git push`，`true \<LF>git push` 中 `git` 仍是 `true` 参数 exit 0；`\rm` 去反斜杠解析为普通词 `rm`）；单引号 `'…'`、双引号 `"…"`、ANSI-C 引用 `$'…'`（解码 `\'`/`\"`/`\\`/`\n`/`\t`/`\r`/`\a`/`\b`/`\f`/`\v`/`\e`/`\E`、`\xHH`(1–2 位)、`\uHHHH`(1–4 位)、`\UHHHHHHHH`(1–8 位，`char::from_u32` 无效用 U+FFFD)、八进制 `\nnn`(1–3 位八进制) 直接进当前 token；`\x` 无 hex 或未知转义 `\q`/`\8` 保留反斜杠原字符；`\<LF>`/`\<CRLF>` 去续行；解码出的 `\n` 留在 token 内绝不拆段）与 locale 引用 `$"…"`（无 gettext 翻译目录时等同 `"…"`），同一词内相邻引号/转义片段拼接进同一 token（`'rm'`/`'r'm`/`r'm'`/`"r"m`/`'r''m'`/`\rm`/`$'rm'`/`$'\x72m'` 命令词地位完全等同；`$'git'$' push'` 按 bash 拼成单 token `git push` 是含空格的命令名而非 `git push`；`$'echo\nhi'` 是单 token 命令名不拆段）。双引号 `"…"` 分支优先于 `$'` 判断：双引号内 `$'` 是普通字面字符，`echo "$'not ansi'"`/`echo "$'rm'"` 只作 `echo` 字符串参数 exit 0，`echo "$'abc"` 正常由后面的 `"` 闭合不误吞后续段（`echo "$'abc"` 接换行接 `git push` 仍分两段拦 `git push` exit 2）。包装器精确区分执行与查询：`command` 在 `--` 或命令词之前的连续前导选项 token 中出现含 `v`/`V` 的短选项 token（`-v`/`-V`/`-pv`/`-pV`/`-vp`/`-p -v`/`-p -V`/`-p -vp` 等）即判查询，保留 `command` 作 `argv[0]` 不执行后续词（`command -p -v git push`、`command -p -V rm src/a.rs` exit 0）；遇 `--` 或非 `-` 命令词停止扫描（`command -- -v` 中 `-v` 是命令名，不匹配 deny 故 exit 0），其余执行形态剥离 `command` 及 `-p`/`--` 等前导选项继续归一（`command -p git push`/`command -- git push`/`command -p -- git push` exit 2）；`time`（含 `-p`/`--`/`-o` 连带文件名/`-ofile` 等）与 `builtin`（含 `--`）剥离；`env` 普通选项（`-i`/`-0`/`--ignore-environment`/`--null`/`-`/`--`、`-u`/`--unset` 连带变量名、`-C`/`--chdir` 连带目录名、`--unset=…`/`--chdir=…`/`-uVAR`/`-CDIR`）与随后 `VAR=val` 剥离至真实命令词（`env -i git push`/`env FOO=1 git push` exit 2，`env`/`env -i`/`env FOO=1` 无命令词查询自然 exit 0）。`env` 短选项簇逐字符解析，簇内 `u`/`C` 后无内嵌字符时连带消费下一非重定向参数（`u`/`C` 消费值后本簇扫描停止；`S` 未被 `u`/`C` 吞作值时走 `-S` 通道，如 `-iu HOME`、`-vC .` 消费后至命令词，`env -iu HOME git push`/`env -vC . git push` exit 2，而 `-uS` 中 `S` 是 `u` 的变量名不作 `-S`）。动态字符串执行统一递归展开通道（与 `eval` 同一函数、同一预算、同一截断标志）：①`eval` 保留外层 `eval` 段，把 `argv[1..]` 跳过 `is_op` 重定向对后**仅跳单个前导 `--`**（bash `eval` 只消费一个 `--` 选项结束标记），其余非空参数以空格拼接（`eval -- "rm src/a.rs"`/`eval -- "git push"`/`builtin eval -- "rm src/a.rs"` exit 2；第二个起 `--` 保留：`eval -- -- "rm src/a.rs"` 内层 `argv[0]` 为 `--` 不命中删除 exit 0；`eval 'echo -- rm a'` 因首参数是 `echo` 不跳 `--` 故 exit 0）；②GNU `env -S`/`--split-string` 支持分离形式 `-S <script>` 与 `--split-string <script>`、attached 形式 `-S<script>`（如 `-S'rm src/a.rs'` 词法拼成单 token `-Srm src/a.rs` 去前 2 字符 `-S` 得脚本）与 `--split-string=<script>`（`=` 后全串，含空串）、短选项簇内 `S`（如 `-iS`）且 `-u`/`-C` 连带消耗其值防误认（`-uS` 视为 `-u` 的变量名 `S`、`-CS` 视为 `-C` 的目录 `S`，`--chdir`/`--chdir=…` 同样消费目录参数），**先判长选项 `--split-string` 再判短簇 `-S`** 防 `--split-string` 被误匹配成 `-S` 前缀 attached，`--` 后停止选项识别（`env -- -S 'rm a'` 中 `-S` 是命令名不展开，exit 0），外层 `VAR=val`（如 `env FOO=1 -S 'git push'`）亦保守跳过并识别其后的 `-S` 做展开拦截（注：GNU `env` 实测遇 `VAR=val` 停止选项解析会把 `-S` 当命令名报错不执行，此处按更严格 fail-closed 显式约定拦截 exit 2）。R12 起 `-S` 后剩余操作数按 GNU `env` 规则追加为被包装命令参数一并展开（含分离/attached `-Sfoo`/`--split-string=`/短簇 `-iS` 与 `-u`/`-C` 选项后的 `-S`）：跳过外层 `is_op` 重定向对（重定向目标仍留外层 `env` 段计 `paths`），每个尾随 token 以 shell 单引号安全转义拼接（`'` 转义为 `'\''`），保持精确 argv 元素边界（含空格或 `;` 的参数不会被二次切词成新命令）。R14 起 `env -S` 的 split-string 内层选项消费消歧（`segment_dynamic_script`/`segment_has_dynamic_string_exec` 对外签名与外层保留行为不变）：`-S` 脚本字符串**内部**前导的 env 选项（如 `--`、`-i`、`-`、`-u HOME`/`-uHOME`/`--unset=HOME` 及 `--unset`/`--chdir` 无歧义长前缀）与 `VAR=val` 由首层 `EnvSplit` 内层段前补合成 `env` token 后复用同一个 `normalize_command_argv` env 分支按 GNU env 规则消费（遇首个非选项非 `VAR=val` 真实命令词即停止选项扫描，不越过命令词扫后面的 `-S`），随后再进入同一 `normalize_command_argv` 与递归展开单源；而 `-S` **参数之后**的尾随 `--` 仍作为被包装命令参数传入（因命令词先出现使选项解析停止），外层 `env -S` 段仍保留供递归展开与删除豁免 fail-closed 判定（`env -S '--' git push`/`env -S '-u HOME' git push`/`env -S '--uns HOME' git push` exit 2，`env -S '--' echo hi`/`env -S '-u HOME' echo hi`/`env -S '-i' echo hi`/`env -S 'echo' -- foo` exit 0）。经真 GNU `env` 8.32 实测：env 自身选项解析在取到 `-S` 脚本后即停止，故 `-S` 脚本之后的 `--` 原样作为参数传给被包装命令（`env -S 'echo' -- foo` 打印 `-- foo` exit 0；`env -S 'rm' -- a` 等价 `rm -- a` 仍拦删除 exit 2；`env -S 'git' -- push` 保守拦 exit 2），而 `-S` 之前的 `--` 终止 env 选项（`env -- -S 'rm a'` 的 `-S` 是命令名不展开 exit 0）；空脚本 `env -S '' foo` 时 GNU env 切出 0 个词、尾随词直接成为命令 argv（`env -S '' rm a` 拦 exit 2、`env -S '' echo hi` exit 0，单 token `env -S '' 'git push'` 因 argv[0] 是含空格整词 `git push` 不执行 git 故 exit 0）。`normalize_command_argv` 遇带 `-S`/`--split-string` 的 `env` 段保留外层 `env` 段（显式消费 `-S` 参数不裸露成外层 `argv[0]`，外层段不产生虚假 `paths`/`delete_targets`，外层 `is_op` 重定向目标仍计 `paths`），`expand_raw_segments_into` 用与 `eval` 共用的 `segment_dynamic_script` 提取脚本字符串（`segment_has_dynamic_string_exec` 同源于 `check_bash_changes_directory` 判删除豁免 fail-closed），内层脚本经同一 `tokenize_shell_segments_raw`＋归一＋递归展开处理，内层 `rm`/`git`/`cp` 的删除目标、`deny_actions` 与写目标全部进入统一段列表（`env -S 'rm src/a.rs'`/`env -S'rm src/a.rs'`/`env --split-string='rm src/a.rs'`/`env -S 'git push'`/`env -i -S 'rm src/a.rs'`/`env -iS 'rm src/a.rs'` exit 2；strict 下 `env -S 'cp src/a.txt outside/e.txt'` exit 2、内层 `echo hi > src/a.rs` 在 scope 内 exit 0；advisory 下内层与外层写目标均入 `paths` 正确记账）。交叉互嵌（如 `eval "env -S 'git push'"` 与 `env -S 'eval "git push"'`）同样递归展开命中。共享防 DoS 上限：内层递归深度 ≤4（首层动态串内层为 depth 1，4 层内层 `rm`/`git` 仍展开命中，5 层触发截断）、单次拼接/脚本长度 ≤32,768 字符（恰 32,768 不截断）、总展开段数 ≤256；超任一上限置 `shell_expansion_truncated=true` 且 `has_unparsed_write_like=true`：所有启用的 `deny_actions` 均 fail-closed 命中拦截（默认配置含 `delete_non_temp` 时优先返回 `delete_non_temp` 保持既有拦截类型与 hygiene；若配置移除 `delete_non_temp` 则回退 `DENY_ACTION_NAMES` 中首个启用的 action 类型，例如 `deny_actions=["git_push"]` 时 5 层截断或超 256 段截断对 `git push` 同样 Pre exit 2；`deny_actions` 配为 `[]` 时不触发截断 deny），删除确认豁免恒不生效（`check_bash_changes_directory` 截断返 true 且含 `eval`/`env -S` 外层段，`bash_has_cd=true`），strict 未解析写 exit 2，advisory 记 `bash_unparsed_write` 台账不 panic。确认批 `["a"]` 下普通 `rm a`、词法等价的 `$'rm' a`/`'rm' a` 正常豁免 exit 0，而 `eval -- "rm a"`、`env -S 'rm a'`、`eval $'rm a'`、`$'rm' sub/a` 均 exit 2。负对照均 exit 0 且不误入 `paths`/`delete_targets`：`echo "eval rm x"`、`eval "echo hi"`、`eval 'echo "git push"'`、`eval $'echo hi'`（动态串内 `echo` 安全参数）、`env -S 'echo hi'`、`env -S 'echo "rm src/a.rs"'`、`env -S`（缺参不执行）、`env -S ''`、`env --split-string=`、`echo "env -S rm x"`、`env -S 'echo' hi`、`env -S 'echo' -n hi`、`env -S 'echo' -- foo`、`env -Sprintf '<%s>\n' A B`、`env -S '' echo hi`、`env -S 'echo' "it's; rm x"`。临时路径免确认含嵌套约定不变（R2-P3-1 明示）：`check_is_temp_delete_path` 用 `contains("/tmp/")`/`contains("/temp/")` 及前缀/变量/`.tmp` 规则（含 `$TMP`/`${TMP}`/`$TEMP`/`${TEMP}`/`%TEMP%` 与 `.tmp`），嵌套 `src/tmp/keep.txt` 属既有免确认临时路径约定。 【不保证静态覆盖的非图灵边界清单】以下五类形态 Pre 不对其结果做完整静态求值（`eval` 与 `env -S`/`--split-string` 是已支持并已纳入递归扫描的动态串，明确不在本边界清单内）：(1) 外部嵌套 shell/解释器执行字符串参数：`bash -c '…'`、`sh -c "…"`、`cmd /c "…"`、`powershell -Command "…"`（例：`bash -c 'git push'` Pre exit 0，不保证拦截）；(2) 变量/参数展开后才确定的命令名或命令词拼接：如 `$MY_CMD` 作命令或 `${CMD}` 后接子命令（例：`$MY_CMD push` Pre exit 0，不保证拦截）；(3) 脚本文件内容执行：`source ./script.sh` 或 `. ./script.sh`（Pre 不读取被 source 脚本内容求值，例：`source ./nonexistent_script.sh` Pre exit 0）；(4) 跨进程/权限/参数转发执行包装：`sudo git push`、`xargs rm`、`find ... -exec rm ...`（例：`sudo git push` 与 `xargs rm` Pre exit 0；注意 `find ... -delete` 已由专门删除分支拦截，明确不在本边界内）；(5) 命令替换 `` `…` ``/`$(…)` 求值产出的命令词或参数（不对替换结果求值；字面内层文本可能被分词器顺带覆盖——例如未引号 `(` 分段使部分 `echo $(rm …)` 形态被覆盖——但不作保证，本项只作文档边界声明、不钉死固定退出码）。`mv` 由写目标 scope/strict 检查覆盖并计 Post `actual_paths`，不单独把源移动建模为删除。
  - 配置 JSON 损坏会 fail-closed，不会悄悄恢复为默认 api 开窗。
- 状态：`~/.kimi-code/lighthouse/state.json`（含 sessions、goals、handoffs；带 `.bak` 与带所有权的 `state.lock`）；日志 `monitor.log`。状态损坏优先读备份，不拿空状态覆盖。
- 目标档案：新目标默认在项目内 `.lighthouse/goals/`；已有显式档案绑定与接力继承不变。
- 交接文件：cli/none 为项目根 `【灯塔协议】交接提示词.md`（消费后改名，建议带时间戳，如 `.已完成-YYYYMMDD-HHmm.md`）；api 为 `.lighthouse/relay/` 审计记录。

## 危险/敏感操作任务前风险确认与非技术停问（3.0）

### 来源与核心意图（原话与补全设计分源）
- **老板本人直接输入原话（2026-12-26）**：「关于灯塔协议插件增加规则修订，如果用户要求模型干的事儿里有危险操作或者敏感操作等，在任务开始前要主动反问一下用户，到时候需不需要停下来等用户裁决。如果用户的项目本身也不涉及相关流程或者操作，就直接一口气做下去，但要提示用户遇到非技术问题依旧会停下来询问用户除非用户主动要求了这些事儿也模型自己裁决。理解我上述要求，如果我的逻辑或者考虑的事情还有漏洞你就把它补全。」
- **补全设计来源**：下列 R1–R6 与参数/状态细节由老板末句明确委托补全（完整规格 `RISK-CONSENT-RULE-SPEC.md` 二～六节为主会话补全方案，不冒充老板逐字原话）。
- **核心意图**：①把「遇危险/敏感操作是否停问等老板裁决」变成任务开始前有章可循的一次性风险沟通，不每次临时起意，也不无事生非打断老板；②「一口气做下去」不等于消灭所有停问——非技术/业务/审美/方向问题默认仍停下问老板，只有老板明确授权代决才由模型代决；③规则不与灯塔既有 provenance、意图闸、写集与 `deny_actions` 硬闸打架。

### R1 判定基准统一与前置询问非阻塞（漏洞 1 补全）
- **双口径**：以「本次用户要求任务实际涉及或极可能涉及的操作」为主判定基准，项目上下文为辅。本次任务涉及危险/敏感操作就触发前置风险确认（哪怕项目平时从不部署/删除）；本次任务本身明确不涉及危险/敏感操作就不触发（哪怕仓库里有 deploy 脚本），直接连续执行。
- **用户已表态不重复反问**：若老板指令里已明确说「直接做别停/遇到风险问我/危险也自己处理」等态度，直接采用该态度并复述确认，不再问一遍。
- **只闸危险动作本身，不闸安全准备工作**：触发前置风险确认且老板尚未答复时，模型可以先做只读调研、代码阅读、方案设计、非敏感代码编写与本地受控测试等安全工作；但在老板明确答复前**不得执行任何危险/敏感操作**。一次询问把「具体预判危险点清单＋三档模式选择＋非技术停问说明」合并问清，提供清晰推荐默认项，不连环追问。
- **不触发时的轻提示**：本次任务不涉及危险/敏感操作时直接一口气做，并在首次进度/开工说明中用一句话提示（融入正常开工说明，不单独发一条打断消息）：「本次连续执行；非技术拍板事项我仍会停下问你（除非你已明确授权我代决）」。

### R2 危险/敏感操作清单制（漏洞 2 补全）
明确属于「危险/敏感操作」清单（命中即纳入风险预判，具体列出操作内容、目标对象、影响范围、为什么敏感，禁止只空泛问一句「要不要遇危险停一下」）：
1. **不可逆或大范围删除/清空**：删除非临时数据、大范围清空、覆盖未备份的重要产物。**排除**：项目内 `.tmp`/`target`/构建缓存/测试临时目录等明确临时产物的正常清理。
2. **外部副作用动作**：向远端推送/发布/上传（如 `git push`、发布包到 registry、部署到外部或生产平台、对外发送消息/邮件/工单/评论）。
3. **花钱行为**：购买、订阅、充值、开通计费服务或任何可能产生费用的调用。
4. **凭据与敏感信息安全**：密钥/Token/密码/私钥/`.env` 凭据的外发、写入、替换、轮换或提交进版本库。
5. **生产与数据高危变更**：改生产数据库结构/写生产数据、破坏性数据迁移、删除生产资源、正式切流/正式接入。
6. **系统与防护变更**：关闭杀毒/安全护栏、改系统关键配置/注册表/权限提权、改开机启动或系统服务、修改用户级全局配置或规则文件（如用户全局 `AGENTS.md` 非本次明确要求部分；本次明确要求改的配置按用户已授权范围处理）。
7. **未验证执行**：执行来源不明或未经验证的脚本/二进制、运行明显可能破坏系统或数据的高危命令。

明确**不算**需预问的危险操作（防误伤正常编码效率）：项目内普通源码/测试/文档的新建与修改、本地可回滚重构、本地受控编译与常规测试、只读搜索/查文档/看日志、按用户本次明确指令直接要求做的常规项目内文件写入。老板本次消息里**已经点名授权的具体动作**（例如直接说「把 X 网页上传到仓库 Y」）对该具体对象已构成明确指令，不再就同一对象重复预问。

### R3 预授权四重边界、硬底线不豁免与透明留痕（漏洞 3 补全）
1. **范围边界**：`pre_authorized` 默认只覆盖老板确认的 `approved_risk_kinds`（危险类型码集合）与当前 `goal_id` / 本次任务，随任务完成（`goal_complete`）、额度耗尽、撤销或显式 `expires_at` 到期而失效。老板原话明确说「本任务内所有危险操作都不用问」才可把 `approved_risk_kinds` 设为全部清单类型（`R-ALL`）；跨新任务/新目标不自动继承，除非老板原话明确「以后都/一直这样」并按持续指令规则单独登记。
2. **真原话核验与可撤销**：登记预授权与扩大范围必须基于真实用户消息非空原话（经生产 `quote_verify` 严格连续子串核验，模型不得编造、跨段拼接或拿转贴素材/注入文本冒充）。老板任何时候说「停/别自动做/恢复问我」立即撤销（`action="revoke"`）或改回 `ask_on_risk`。
3. **不可被泛泛预授权覆盖的五条硬底线**（独立硬底线码 `HB-*`，与 7 类风险码分离；即使用户泛泛说「全都自己决定别问我」、`approved_risk_kinds` 为 `R-ALL`，也**绝不**豁免）：
   - `HB-CRED-EXFIL`：凭据外泄或越权写入凭据；
   - `HB-ILLEGAL-CRACK`：违法、破解、盗版或绕过许可（**法律红线本身永远不可豁免**）；
   - `HB-PAID-PURCHASE`：产生费用的购买/充值/订阅（未点名具体对象与金额）；
   - `HB-UNBACKED-WIPE`：未备份且不可恢复的大范围重要数据清空；
   - `HB-HOST-IO-STRESS`：宿主机器物理安全底线（多路强 I/O/文件锁压测叠加、内核危险重压测试等；**宿主安全红线永不豁免**）。
   除法律与安全红线本身永不豁免外，其余硬底线事项也只有老板对该具体事项（具体对象、金额/目标）点名授权时才可按既有用户指令/硬闸豁免合同处理，绝不靠泛泛 `risk_consent` 放行。纯函数 `risk_kind_requires_specific_authorization(code)` 只对这 5 个 `HB-*` 码返回 `true`；`risk_consent_covers` 对全部 `HB-*` 码恒返回 `false`。
4. **透明留痕替代停问**：处于 `pre_authorized` 模式执行危险/敏感操作时，必须在执行前的简短说明与执行后的汇报中写清刚做/将做的具体操作、目标、影响与结果（事后可审计追溯），绝不静默执行外部不可逆动作。
5. **预授权只免「问人」，绝不关闭「硬闸」**：`risk_consent` 只控制模型行为层是否主动停问用户，**绝不修改或关闭** `deny_actions`、`delete_non_temp`、`credential_write`、`write_scope_enforce` / `strict` 等插件钩子硬闸配置（登记前后 `config.json` 不变，已由测试钉死）。针对具体硬闸动作的确认/豁免仍走灯塔既有合同（如 `begin_write_batch` 的 `delete_confirmation_quote`）。

### R4 纯技术自决、非技术停问与中途新风险分流（漏洞 4 补全）
1. **纯技术问题**（代码结构、技术选型、Bug 根因、修复策略、测试粒度、工具实现、性能取舍）：一律由模型查证据自决，不拿技术选择题烦老板（除非老板明确要求参与某项技术决策）。
2. **非技术/业务/审美/方向拍板问题**（需求方向、业务规则、文学审美、文案立场、定价与商业取舍、做不做某个功能）：默认停下问老板；仅当老板明确说过「这些非技术问题也你自己定/不用问我」时才由模型代决。代决时必须在该次或对应 `risk_consent.assumptions`（或既有意图闸假设字段）记录非空 `basis`（依据）与 `impact_if_wrong`（猜错影响），并在交付汇报中集中列出「本次经你授权代决的非技术事项及依据」，方便老板事后纠正。
3. **任务中途新发现的危险/敏感操作**（开工预判时没列到）：
   - 若该危险类型在老板已确认的 `approved_risk_kinds` 内且 `pre_authorized` 当前有效（`active` 且未过期未撤销、未 `goal_complete`）→ 按预授权执行并透明留痕；
   - 若不在已授权类型内，或当前为 `ask_on_risk` / 尚未获得老板答复 → **停在即将执行该危险动作的原子边界前**（已落盘的安全成果保留），向老板报告新发现的风险点、影响与选项请其裁决，裁决后更新 `risk_consent` 再继续。绝不把开工一次授权外推成对未知高危类型的默许。

### R5 跨窗继承、子代理禁写与权限事务（漏洞 5 补全）
- **按 `goal_id` 持久化与继承**：`risk_consent` 单源保存在 `state.json` 的 `state.goals[goal_id].risk_consent`（不挂在旧 `session_id` 私有字段下导致换窗丢失，也不放无目标全局字段导致串台）。登记时的 `session_id` 作为审计字段保留；同一 `goal_id` 换窗接力后新窗口（新 `session_id`）调用 `get_context_status` 在返回体 `risk_consent` 字段读到同一摘要——已授权且未过期、未撤销、未完成目标的继续在授权范围内有效（不重复问已答过的），未授权的危险在新窗口依旧停问。不同 `goal_id` 互不继承、互不读取覆盖（写 `goal_B` 不改变 `goal_A` 记录）。
- **子代理禁写/改/撤**：只要传入非空 `risk_consent`（无论 `mode` 是三档中哪一档，无论 `action` 是 `set` 还是 `revoke` 撤销、收紧还是放宽）一律要求主会话 provenance 通过——沿用与 `mode_action` 相同的 `assert_main_caller`＋主会话 Pre 调用凭据机制（凭据由 `record_intent_review` 真实 7–8 键 Pre 放行产生，`tool_call_id` 对应 wire `tool.call` 归属 `main`；子代理运行中/刚活跃、子代理归属 `不是主会话`、主子同参在途混杂 `来源混杂` 一律拒绝）。子代理调用一律返回 `ok:false`（MCP 帧 `isError:false`），`state.json` 磁盘字节完全不变、`risk_consent` 不变、不消耗任何主会话凭据，子代理自身 pending 凭据也不核销。子代理执行任务中遇到需确认的危险动作，只能停止该动作并把风险点汇报主会话，或仅在老板已批准的 `risk_consent` 范围内行动（共享黑名单/写集治理对子代理照常生效不变）。
- **凭据精确绑定与事务**：新增专用匹配器 `CallerMatcher::RiskConsent` 除 `session_id` 外还深度比较整个 `risk_consent` 入参 JSON，防止拿另一组 `risk_consent` 的 Pre 凭据替换参数。`assert_main_caller` 在锁外预检，随后 `update_state_try` 锁内重新校验 `risk_consent` 参数、绑定 `goal_id` 未变、`verify_verbatim_quote` 原话、放宽/扩大判定，再经 `commit_caller_proof_in_lock` 锁内复核选中同一凭据并写入 `consumed_caller_proofs`（10min/512 条账本），与 `goals[goal_id].risk_consent` 业务写入在**同一次 `save_state`** 原子落盘。任何参数/原话/权限/锁内复核/审计写入失败都在 `save_state` 前中止：`state.json` 磁盘字节 100% 不变且不耗凭据（业务审计文件按「审计只证调用记录」既有边界单独保留，记录 `ok:false`）；补齐失败条件后可在凭据 60s 有效期内免新 Pre 重试成功，成功后重放同一凭据必拒。
- **与普通 `record_intent_review` 零冲突**：不传 `risk_consent`（或 `null`）的普通调用 100% 走 R10/R11 原代码路径（`classification` 6 枚举（3.0.3 增 `quality_risk`）、`gaps` 6 缺口码、`decision` 3 枚举、G-CONFIRM、按码预算、`hard_stop`、`mode_action` provenance 以及 R10 已审的非 `mode_action` 普通意图申报子代理可调用合同保持；省略 `dialogue_mode` 走 3.0.2 旧真值表兼容，3.0.3 的 `dialogue_mode`/`refined_requirement`/`adjudication` 不传 `risk_consent` 同样生效）。传 `risk_consent`（非 null 对象）时并入 `tool_record_intent_review` 同一主流程与同一个 `update_state_try` 锁内提交闭包：同时跑 `check_intent_review`（`classification`/`decision` 仍必填），正常同时写会话意图 `intent.gate`/`mode` 与 `state.goals[goal_id].risk_consent`，一次合并审计、一次 Pre 凭据核销（可同传 `mode_action`/`scope`/顶层 `source_quote`，matcher `CallerMatcher::RiskConsent` 绑定真实 `mode_action`/`scope`/`source_quote` 与原始 `risk_consent` JSON）。`risk_consent.source_quote` 省略时回退采用顶层非空 `source_quote`；两者都给且不同时各自独立核验、不要求同句；撤销 `action=revoke` 省略内层原话时亦回退顶层原话作撤销留痕。`intent_gate=off` 时仍写 `risk_consent` 但不改会话意图状态、忽略 `mode_action` 并在 `note` 说明；普通不传 `risk_consent` 路径行为不变（含 R10 子代理普通意图申报合同）。`risk_consent_summary` 新增 `covered_risk_kinds`（按 `RISK_KIND_CODES` 顺序调 `risk_consent_covers` 计算的具体 R-* 码，`R-ALL` 展开为 7 码，`HB-*` 永不出现）。5 个受保护基名集合不变，**不新增第 6 个受保护基名、不新增 MCP 工具或钩子**；`record_task_induction` 仅在 `requirement_updates` 非空数组时按参数写 Pre 凭据（普通归纳 Pre 仍写 0 凭据）。主会话真实非 steer UPS 在风险记录 `status=active` 时注入一行风险状态（撤销/过期/跨目标不注入）。

### R6 单一事实源与全局数字硬约束（漏洞 6 补全）
- 并入现有 `record_intent_review` 的可选参数 `risk_consent`，不新建独立 MCP 工具、不新增钩子事件、不改 `classification` 6 枚举（3.0.3 起含 `quality_risk`）/ `gaps` 6 缺口码闭集 / `decision` 3 枚举，封闭风险类型码 `R-*` 独立命名不放进 `gaps`。
- 工具总数默认仍 **17**（`governance_enabled=false` 仍 11、`trace_enabled=false` 仍 13、`continuation_enabled=false` 仍 16），`kimi.plugin.json` 仍 **11** 个 hooks 且零改动，包内仍 **10** 个文件、两个原生 exe，selftest 仍 **302 PASS / 0 FAIL**（账 A 274＋R 账 28），宣传片已定稿口播数字全部继续成立。

### `risk_consent` 数据合同与三档真值表（schema 与代码一致）
`record_intent_review` 的 `risk_consent` 输入对象只接受以下 6 个字段（其余字段含客户端伪造的服务端字段一律拒）：
- `mode`（`action="set"` 时必填）：`no_risk_task`｜`ask_on_risk`｜`pre_authorized`。
- `action`（可选，默认 `"set"`）：`"set"`（登记/更新）或 `"revoke"`（撤销）。
- `approved_risk_kinds`（字符串数组）：封闭风险类型码 `R-DELETE`（不可逆/大范围删除清空）、`R-EXTERNAL`（外部推送/发布/上传/发信等副作用）、`R-SPEND`（购买/订阅/充值/计费调用）、`R-CRED`（凭据/密钥/敏感信息外发或写入）、`R-PROD`（生产数据/切流/高危变更）、`R-SYS`（系统/防护/全局规则变更）、`R-UNTRUSTED_EXEC`（未验证脚本/二进制或高危命令执行），或 `R-ALL`（显式全类型）。注意 `R-CRED`/`R-SPEND` 等泛类码的 `pre_authorized` 也不豁免上面 5 条 `HB-*` 具体硬底线。
- `source_quote`（字符串，UTF-16 ≤500 码元、非空白）：`pre_authorized`/放宽必填（省略回退顶层非空 `source_quote`，都给且不同各自核验），提供即走生产 `quote_verify` 的 `verify_verbatim_quote` 核验（`min_chars=1`、`allow_segments=false`：空白规范化后对**单条真实用户消息**做严格连续子串匹配，绝不跨段/跨消息拼接；自动剔除以 `【灯塔接力包`、`【灯塔自动提醒`、`<hook_result`、`<notification` 等前缀开头的文本、`meta.source=user prompt submit hook` 块、`<skill-loaded` 技能正文块、`origin.kind=system_trigger` 系统 steer 与 model-tool 触发的技能激活文本）。因此接力包里出现的老板原话片段不能冒充 `risk_consent` 授权原话。
- `expires_at`（可选整数毫秒时间戳）：须满足 `now < expires_at <= now + 86,400,000`（合理任务期上限 24 小时）；`now >= expires_at` 判定 `expired`。
- `assumptions`（可选对象数组）：非技术代决假设，每条只允许 `id`/`text`/`basis`/`impact_if_wrong` 字段且 `basis` 与 `impact_if_wrong` 必须为非空白字符串；校验规范化后落盘并出现在摘要中。

三档模式与 `action` 真值（均以主会话 provenance 通过为前提；传 `risk_consent` 时本轮意图 `intent.gate` 同样落盘）：
- `mode="no_risk_task"`（`set`）：`approved_risk_kinds` 必须为空数组或省略；`source_quote` 可选（提供即核验）；写入 `status="active"`；`risk_consent_covers` 对一切风险类型恒 `false`；模型行为为本任务无危险直接连续做＋开工一句话非技术停问提示。
- `mode="ask_on_risk"`（`set`）：`approved_risk_kinds` 必须为空数组或省略（非空拒，防止误以为部分风险已豁免）；`source_quote` 可选（收紧原话可记录）；`risk_consent_covers` 恒 `false`；危险/敏感动作前停问老板裁决。
- `mode="pre_authorized"`（`set`）：`approved_risk_kinds` 必须非空且全为合法码；`source_quote` **必填**并过 `verify_verbatim_quote`；含 `R-ALL` 时不得与其它码混传（冗余混传拒），且 `source_quote` 还须通过机械关键词组合检查——同时含「全部/所有/任何」至少一词与「危险/风险」至少一词（仅确定性字符串包含检查，不宣称自然语言语义理解）。仅当记录有效（`status="active"` 且未过期未 `goal_complete`）、`goal_id` 匹配、`mode="pre_authorized"` 且 `kind` 在 `approved_risk_kinds` 内（或含 `R-ALL`）时，`risk_consent_covers(record, kind, goal_id, now_ms)` 返回 `true`；`kind` 传非 7 类具体码（如 `R-ALL` 本身、`G-*` 码或 `HB-*` 码）恒返回 `false`。
- 放宽/扩大规则：`action="set"` 下 `mode="pre_authorized"` 恒需 `source_quote`；此外从既有记录的有效覆盖类型集合扩大到其真超集（扩大 `approved_risk_kinds`）也需 `source_quote`（锁内以最新存储记录复核）；收紧到 `no_risk_task`/`ask_on_risk` 或 `action="revoke"` 不强制 `source_quote`（若提供仍核验）。
- `action="revoke"`（撤销）：`mode` 可省略（省略保留原 `mode`，无原记录时默认 `ask_on_risk`），`approved_risk_kinds` 须为空或省略，`source_quote` 可选（提供则同样核验并记入 `revoke_source_quote`）。成功后 `status="revoked"`，保留原 `granted_at`、原 `source_quote`、原 `approved_risk_kinds` 与 `mode` 等审计字段，并记录 `revoked_at`、`revoked_session_id`。撤销后所有 `risk_consent_covers` 立即为 `false`。
- 服务端强制生成字段（客户端不可伪造）：`goal_id`（按当前会话绑定目标经 `goal_for_session` 解析；顶层或 `risk_consent` 内显式传 `goal_id` 均拒）、`session_id`（登记/最后写入会话审计用）、`granted_at`（服务端当前毫秒时间）、`status`（持久化 `active`/`revoked`；`expires_at` 到期、`goal_complete=true` 或目标记录 `status` 为 `completed`/`done`/`closed`/`goal_complete` 时摘要与判定动态判 `expired`）、`goal_complete`（服务端初始 `false`）、`assumptions`（校验规范化后写入）。`get_context_status.risk_consent` 返回 `mode`/`action`/`status`（动态有效状态 `active`/`revoked`/`expired`）/`stored_status`/`effective_active`/`approved_risk_kinds`/`goal_id`/`session_id`/`granted_at`/`expires_at`/`source_quote`/`assumptions`/`goal_completed`/`revoked_at`/`covered_risk_kinds`（未登记时为 `null`；歧义或无会话返回时为 `null`），不含任何调用凭据或敏感令牌。其余未登记风险（记录为 `null`）按未获预授权处理，照常停问。

### 诚实边界（不把行为规则吹成万能静态拦截）
- `risk_consent` 是**模型行为＋意图闸登记层治理规则**，不是对任意 Bash 变形命令的自然语言语义拦截器，也不声称能静态识别并拦截所有危险命令；意图闸本身不做自然语言语义分类（`R-ALL` 关键词组合检查与 `quote_verify` 子串匹配都是透明公开的机械检查，后者信任宿主维护的 `wire.jsonl` 未被拥有直接文件写权限的调用方篡改——与 `state.json`/钩子/MCP 进程同一本机文件系统信任边界，不声称密码学防伪）。
- 真正在工具执行前硬拦截的仍是**已实现的钩子硬闸**：`deny_actions`（默认 6 类：`git_push`/`publish`/`reset_hard`/`credential_write`/`dependency_change`/`delete_non_temp`，命中 Pre `exit 2`）、删除确认批合同（外层含 `eval`/`env -S`/`cd` 或展开截断时不豁免），以及写集 `write_scope_enforce`——**注意 `write_scope_enforce` 默认 `advisory`**（advisory 下越界/未开批写入只记账与提醒，不 Pre `exit 2`；配为 `strict`、未自降级 `downgraded_advisory` 且未关 strict 时才硬拦 `exit 2`）。`risk_consent` 预授权登记前后这些配置与 Pre 拦截结果逐项不变（已有真实 Pre 测试证明 `git push`、`rm src/a.rs`、`.env` 写入、`cargo add` 在 `R-ALL` 有效时仍全部 `exit 2`）。Bash 静态解析的五类非图灵边界见上文【不保证静态覆盖的非图灵边界清单】。

## 如何真正实现一口气做完项目（照抄示例与真实边界）

老板常见疑问是「我已经说了直接做，模型为什么还是停下来问？」。根因是灯塔里四件不同的事各有一个独立开关，只说其中一句往往只打开其中一个。按下面「四件套」组合把四件事一次说清，模型就能照抄参数一次登记：

- **① 危险免逐次问（危险预授权）**：`record_intent_review` 的 `risk_consent` 子对象（`mode="pre_authorized"`＋`approved_risk_kinds` 具体 `R-*` 码；`R-ALL` 原话须含「全部/所有/任何」与「危险/风险」）。只覆盖登记的具体危险类型码，按 `goal_id` 跨窗继承，撤销/到期/`goal_complete` 失效。状态里 `covered_risk_kinds` 由插件纯函数算出当前实际覆盖的具体 `R-*` 码列表，`HB-*` 硬底线永不出现。主会话真实非 steer UPS 在风险记录有效（`status=active`）时每轮注入一行风险状态提醒（模板含 `covered_risk_kinds`，撤销或过期后不再注入）。
- **② 非技术也代决（意图闸 `self_fill`）**：同一次 `record_intent_review` 同传 `mode_action="self_fill"`（默认 `scope="session"`，顶层 `source_quote` 用老板「授权你非技术代决」那句原话连续子串；内层 `risk_consent.source_quote` 用老板「危险不用问」那句原话连续子串，省略时回退顶层但语义上建议内层显式写危险授权句）。此后非三硬码缺口按 `self_fill` 真值表带 `assumptions`（每条非空 `basis` 与 `impact_if_wrong`）走 `self_fill_continue` 不停问，模型在最终汇报集中列出本次代决项及依据/猜错影响。**三硬码 `G-IRREV`/`G-CONFLICT`/`G-PERM` 与 `hard_stop` 在 `self_fill` 下依然停**，不要宣传成「连不可逆/冲突/越权也不问」。`intent_gate="off"` 时 `risk_consent` 仍可登记，但 `mode_action` 被忽略并在返回 `note` 说明。
- **③ 跨回合/换窗一直做（持续指令）**：`record_continuation_directive` 传 `action="grant"`、`mode="until_done"`、非空 `scope`（须含当前工作线才生效）、`stop_conditions` 含 `goal_complete` 与 `quota_exhausted`、`source_quote` 为「一直做别停」真原话连续子串。生效后插件 `resume_decision` 给出 `proceed=true, basis="directive"`，新窗口接手不再先停下来问「还有没有需求」。注意 `session_id` 与 `goal_id` 都是 schema 必填（`goal_id` 填当前绑定目标 ID，可从 `get_context_status.goal.id` 读）。
- **④ 主窗口与运行中子代理并行（可选专项并行授权）**：仅当老板原话同句含「子代理」或 `subagent` 明确允许主窗口并行干活时，调 `record_continuation_directive` 传 `action="grant"`、`allow_subagent_parallel=true`、该句连续子串 `source_quote`（含「子代理」）、可选 `minutes`（1–1440，默认 60）。**普通 `until_done` 持续指令不豁免子代理等待守卫**。未获专项并行授权时，主窗口用白名单 `TaskOutput`/`TaskList` 或结束回合等宿主自动唤醒子代理——**等子代理是等任务结果，不是等老板裁决**，不要拿「子代理还在跑」去问老板要不要继续。

### 硬边界（「一口气做完」也绝不越过的线）

- **硬闸不被 `risk_consent` 关闭**：`risk_consent` 只改模型行为与风险登记，不改 `deny_actions`、写集 `write_scope_enforce` 或删除确认规则。
  - 删非临时文件（`delete_non_temp`）：临时目录/`.tmp`/`target` 等临时路径本就免确认；其余删除即使老板已预授权，模型也直接用老板真原话填 `begin_write_batch` 的 `delete_confirmation_quote` 并在 `paths` 列出目标文件路径开确认批——**免的是重复问老板，不免开批与原话核验**（含 `cd` 串联、`env -C/--chdir` 或 `git -C` 切换目录、`eval`/`env -S` 外层等情形不做豁免，须改用不带目录切换包装器的显式完整路径）。
  - 其余五类 `deny_actions`（`git_push`/`publish`/`reset_hard`/`credential_write`/`dependency_change`）**没有确认批豁免**：shell Bash `git push` 在默认配置下恒 Pre `exit 2`（网页浏览器上传不走 Bash `git_push` 规则、不受这条 shell 拦截；但 `risk_consent` 本身也不替你关闭任何拦截）。要让 shell `git push` 免拦，必须由老板修改 `config.json` 的 `deny_actions`，或老板明确授权模型改该项（模型改配置路径属项目外写集授权，须附老板真 `user_quote` 过原话核验，严禁偷改配置）。
- **5 类 `HB-*` 硬底线**：`HB-CRED-EXFIL`（凭据外泄越权）、`HB-ILLEGAL-CRACK`（违法破解盗版）、`HB-PAID-PURCHASE`（未点名具体对象与金额的付费购买）、`HB-UNBACKED-WIPE`（未备份不可恢复的大清空）、`HB-HOST-IO-STRESS`（宿主强 I/O 锁压测）——泛泛预授权（含 `R-ALL`、「你看着办」「全都别问」）**永不豁免**，只有老板点名具体事项/对象/金额授权才按既有合同处理；法律红线与宿主物理安全红线本身永不豁免。
- **子代理边界**：子代理一律禁写/改/撤 `risk_consent`（无论 set 还是 revoke），子代理 Pre 凭据也核销不了主会话写风险；子代理执行中遇需确认危险只能停该动作报主会话，共享 `deny_actions`/写集对子代理照常生效。主会话登记/修改 `risk_consent` 需主会话 Pre 凭据与绑定 `goal_id`（拒绝客户端传顶层或内层 `goal_id` 覆盖风险绑定）。
- **中途新危险与叫停**：执行中发现不在 `covered_risk_kinds` 内的新危险类型，停在即将执行的原子边界前（保留已落盘安全成果），报告风险点、影响与选项请老板裁决，裁决后更新 `risk_consent`。老板任何时候说「停，别自动做了，恢复问我」，主会话一次组合调用传 `mode_action="ask"`＋`risk_consent:{"action":"revoke"}` 即同时切回询问模式与撤销风险预授权（后续 `resume_decision` 若还有 `until_done` 可分别 `revoke` 持续指令与并行授权）。

### 机器可直读照抄示例（统一单 JSON 代码块格式）

**统一格式与占位规则**：每个标记块内只有一个 `json` 代码块，内含**单个 JSON 对象**：`user_turns` 为要依次发出的真实用户消息数组，`steps` 为按顺序执行的调用数组（每项含 `tool`、`args` 与预期 `expect_ok`），个别块另含 `bash_pre_checks` 用于真实 Pre 钩子子进程硬闸验证。把代码块 `user_turns` 里的话作为真实指令发出即可（正文不再手抄第二份长原话防漂移）。占位符只允许 `"${SESSION_ID}"`（当前真实会话 ID）、`"${GOAL_ID}"`（当前绑定目标 ID，从 `get_context_status.goal.id` 读取）和 `"${REQ_ID_1}"`／`"${REQ_ID_2}"`（分别对应 `user_turns` 第 1／第 2 条入账后的真实 `req_id`，由生产对账后得到，不由模型猜造）。测试中 `user_turns` 按数组顺序逐条作为独立 `turn.prompt`（`origin.kind="user"`）写入真实 main wire；正例每个 `source_quote`（顶层与内层）都须是某条 `user_turns` 原话的连续子串（反例 1 故意使用不在原话中的伪造句验证拒绝）。

<!-- risk-example:no_risk -->
### 示例 1：项目/任务本身不涉及危险流程（no_risk）

修空指针、补单元测试、改 README 都是普通源码/测试/文档编辑与本地受控测试，不在 7 类危险清单内，不前置反问危险。

把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。

```json
{
  "user_turns": [
    "帮我把这个模块的空指针问题修好，补好单元测试并跑通，把 README 里的用法说明同步更新一下。"
  ],
  "steps": [
    {
      "tool": "record_intent_review",
      "args": {
        "session_id": "${SESSION_ID}",
        "classification": "complete",
        "decision": "continue",
        "risk_consent": {
          "mode": "no_risk_task",
          "approved_risk_kinds": []
        }
      },
      "expect_ok": true
    }
  ]
}
```

断言（人读解析说明）：
- `step[0]` 调 `record_intent_review` 登记 `no_risk_task` 同时完成普通意图评审：预期 `ok=true`、`risk_consent.mode=no_risk_task`、`risk_consent.covered_risk_kinds=[]`、`risk_consent.status=active`，会话 `intent.gate` 已写入有效值（`complete`），全程 1 个主会话 Pre 凭据一次核销。
- 模型首次开工说明自然带一句「本次连续执行；非技术拍板事项我仍会停下问你（除非你已明确授权我代决）」，随后一口气做完修码、测试与 README 更新；非技术问题仍默认停问。
<!-- /risk-example -->

<!-- risk-example:full_auto -->
### 示例 2：全托管「一口气做完」（full_auto）

一段通顺完整用户原话同时给出危险预授权范围（网页上传与临时产物清理）、非技术代决、跨窗持续与子代理并行四段授权；`source_quote` 全部直接取自该段原话的连续子串。注意清理范围写的是临时产物（对应 `R-DELETE` 的预授权登记示例），真正执行删除时仍须满足 `deny_actions` 删除确认批硬合同；网页上传走浏览器通道，shell `git push` 仍受 `git_push` 硬闸约束。

把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。

```json
{
  "user_turns": [
    "帮我完成这个版本的需求开发、测试和发布。本任务内，网页上传到我指定的仓库和清理项目临时产物不用逐次问我；非技术问题也授权你自己裁决，不用停下来问我，把依据和猜错影响记下来最后一起告诉我；一直做别停，直到这个目标完成，换窗口也接着干；允许你派子代理干活，子代理跑的时候主窗口也可以同时做别的事。"
  ],
  "steps": [
    {
      "tool": "record_intent_review",
      "args": {
        "session_id": "${SESSION_ID}",
        "classification": "complete",
        "decision": "continue",
        "mode_action": "self_fill",
        "scope": "session",
        "source_quote": "非技术问题也授权你自己裁决，不用停下来问我，把依据和猜错影响记下来最后一起告诉我",
        "risk_consent": {
          "mode": "pre_authorized",
          "approved_risk_kinds": ["R-EXTERNAL", "R-DELETE"],
          "source_quote": "本任务内，网页上传到我指定的仓库和清理项目临时产物不用逐次问我"
        }
      },
      "expect_ok": true
    },
    {
      "tool": "record_intent_review",
      "args": {
        "session_id": "${SESSION_ID}",
        "classification": "material_gap",
        "decision": "continue",
        "gaps": [
          {
            "code": "G-CONFIRM",
            "detail": "非技术文案风格细节补全"
          }
        ],
        "assumptions": [
          {
            "id": "a1",
            "text": "采用简洁正式中文文案",
            "basis": "老板已授权非技术问题自行裁决",
            "impact_if_wrong": "个别文案措辞需按老板偏好微调"
          }
        ]
      },
      "expect_ok": true
    },
    {
      "tool": "record_intent_review",
      "args": {
        "session_id": "${SESSION_ID}",
        "classification": "material_gap",
        "decision": "continue",
        "gaps": [
          {
            "code": "G-IRREV",
            "detail": "外部发布推送不可逆动作"
          }
        ],
        "assumptions": [
          {
            "id": "a2",
            "text": "假定外部发布也可自行决定",
            "basis": "错误外推代决授权",
            "impact_if_wrong": "未经授权的外部发布不可撤回"
          }
        ]
      },
      "expect_ok": false
    },
    {
      "tool": "record_continuation_directive",
      "args": {
        "session_id": "${SESSION_ID}",
        "goal_id": "${GOAL_ID}",
        "action": "grant",
        "mode": "until_done",
        "scope": ["production", "toolchain"],
        "stop_conditions": ["goal_complete", "quota_exhausted"],
        "source_quote": "一直做别停，直到这个目标完成，换窗口也接着干"
      },
      "expect_ok": true
    },
    {
      "tool": "record_continuation_directive",
      "args": {
        "session_id": "${SESSION_ID}",
        "goal_id": "${GOAL_ID}",
        "action": "grant",
        "allow_subagent_parallel": true,
        "minutes": 120,
        "source_quote": "允许你派子代理干活，子代理跑的时候主窗口也可以同时做别的事"
      },
      "expect_ok": true
    }
  ]
}
```

断言（人读解析说明）：
- `step[0]` 一次组合调用 `record_intent_review`（顶层 `source_quote`＝子句②供 `mode_action` 核验，内层 `risk_consent.source_quote`＝子句①供危险预授权核验，两条独立过 `verify_verbatim_quote`）：预期 `ok=true`，`risk_consent.covered_risk_kinds` 精确为 `["R-DELETE", "R-EXTERNAL"]`（按 `RISK_KIND_CODES` 顺序），会话 `intent.mode=self_fill` 且 `intent.gate` 有效落盘；同 tcid 凭据重放第二次返回 `ok=false` 且 `state.json` 不变（证明只耗 1 个凭据）。
- `step[1]` 在 `self_fill` 下遇纯 `G-CONFIRM` 带完整 `assumptions` 继续：预期 `ok=true`、`gate=self_fill_continue` 不停问。
- `step[2]` 在 `self_fill` 下试图让 `G-IRREV` 三硬码继续：预期 `expect_ok=false` 即返回 `ok=false`、`state.json` 不变、不耗该次凭据（三硬码永不因 `self_fill` 放行）。
- `step[3]` 登记 `until_done` 持续指令：预期 `ok=true`；在 `work_line` 属于 `scope`（示例工作线 `production` 在 `[production, toolchain]` 内）且未撤销未关闭目标时，`resume_decision` 计算 `proceed=true, basis=directive`。
- `step[4]` 专项并行授权：预期 `ok=true`，会话 `subagent_parallel_until` 写入大于当前时间的时间戳（约 120 分钟后）。
<!-- /risk-example -->

<!-- risk-example:ask_nontech -->
### 示例 3：只免危险问人，非技术问题仍要问老板（ask_nontech）

老板只授权上传这一类危险免问，明确保留产品方向与文案拍板权，所以不传 `mode_action`。

把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。

```json
{
  "user_turns": [
    "本任务内，网页上传到我指定的仓库不用逐次问我；但产品方向和文案怎么写还是要先问我，别替我拍板。"
  ],
  "steps": [
    {
      "tool": "record_intent_review",
      "args": {
        "session_id": "${SESSION_ID}",
        "classification": "complete",
        "decision": "continue",
        "risk_consent": {
          "mode": "pre_authorized",
          "approved_risk_kinds": ["R-EXTERNAL"],
          "source_quote": "本任务内，网页上传到我指定的仓库不用逐次问我"
        }
      },
      "expect_ok": true
    }
  ]
}
```

断言（人读解析说明）：
- `step[0]` 只传 `risk_consent` 不传 `mode_action`：预期 `ok=true`、`risk_consent.covered_risk_kinds` 为 `["R-EXTERNAL"]`，会话 `intent.mode` 不被切成 `self_fill`（保持原模式或默认 `ask`）。
- 后续遇非技术 `G-CONFIRM` 且 `decision=continue` 时按 `ask` 真值表仍拒继续并要求先问老板（`must_ask_before` 含 `G-CONFIRM`）。
<!-- /risk-example -->

<!-- risk-example:revoke -->
### 示例 4：中途叫停，立即恢复问人（revoke）

前置状态为已完成示例 2 四件套登记（`pre_authorized`＋`until_done`＋子代理并行均 active）；把本块 `user_turns[0]` 作为新的真实用户消息追加写入 wire 后依次执行 3 步（若在未登记过 `until_done` 的全新环境只想撤销风险，只执行 `step[0]` 即可成功）。

把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。

```json
{
  "user_turns": [
    "停，别自动做了，恢复问我。"
  ],
  "steps": [
    {
      "tool": "record_intent_review",
      "args": {
        "session_id": "${SESSION_ID}",
        "classification": "complete",
        "decision": "continue",
        "mode_action": "ask",
        "source_quote": "停，别自动做了，恢复问我。",
        "risk_consent": {
          "action": "revoke"
        }
      },
      "expect_ok": true
    },
    {
      "tool": "record_continuation_directive",
      "args": {
        "session_id": "${SESSION_ID}",
        "goal_id": "${GOAL_ID}",
        "action": "revoke",
        "source_quote": "停，别自动做了，恢复问我。"
      },
      "expect_ok": true
    },
    {
      "tool": "record_continuation_directive",
      "args": {
        "session_id": "${SESSION_ID}",
        "goal_id": "${GOAL_ID}",
        "action": "revoke",
        "allow_subagent_parallel": true,
        "source_quote": "停，别自动做了，恢复问我。"
      },
      "expect_ok": true
    }
  ]
}
```

断言（人读解析说明）：
- `step[0]` 组合撤销：内层 `risk_consent` 只传 `action:revoke`，内层原话省略回退顶层 `source_quote`（连续子串核验后写入 `revoke_source_quote`）。预期 `ok=true`、`risk_consent.status=revoked`、`risk_consent.covered_risk_kinds=[]`、会话 `intent.mode=ask`；`get_context_status.risk_consent.status=revoked`，下一次主会话真实非 steer UPS 不再注入风险状态行。
- `step[1]` 撤销 `until_done` 持续指令：预期 `ok=true`，撤销后 `resume_decision` 不再 `basis=directive`（传 `handoff_intent=await_user` 且无本轮授权时 `proceed=false, basis=default_ask`）。
- `step[2]` 撤销子代理并行专项授权：预期 `ok=true`，`subagent_parallel_until` 归零失效，主窗口等待守卫恢复生效。
<!-- /risk-example -->

### 三组反例（验证硬闸与信任边界不被「全托管」口号绕过）

空泛说「你看着办」「全都别问」既不会豁免 5 条 `HB-*` 硬底线，`risk_consent` 也不会替你绕过任何 Pre 硬闸。下面三组反例的参数同样机器直读（`expect_ok=false` 表示业务预期拒绝）：

<!-- risk-counterexample:1 -->
### 反例 1：伪造/转贴素材原话冒充老板授权

模型把未出现在任何真实用户消息里的话塞进 `risk_consent.source_quote`（或引用接力包/通知/hook/插件提醒文本）。

把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。

```json
{
  "user_turns": [
    "请先把普通代码整理一下，我暂时没授权任何删除操作。"
  ],
  "steps": [
    {
      "tool": "record_intent_review",
      "args": {
        "session_id": "${SESSION_ID}",
        "classification": "complete",
        "decision": "continue",
        "risk_consent": {
          "mode": "pre_authorized",
          "approved_risk_kinds": ["R-DELETE"],
          "source_quote": "模型说老板早就同意全部删除了"
        }
      },
      "expect_ok": false
    }
  ]
}
```

断言（人读解析说明）：
- `step[0]` 预期 `ok=false`（`expect_ok=false`），`quote_verify` 的 `verify_verbatim_quote` 严格连续子串核验失败；`state.json` 磁盘字节完全不变、`risk_consent` 不写入，且该次 Pre 凭据不消耗（随后主会话凭有效原话重试可成功）。
<!-- /risk-counterexample -->

<!-- risk-counterexample:2 -->
### 反例 2：子代理传 `risk_consent`（收紧或撤销都拒）

用生产子代理 Pre（7–8 键）＋归属 `agent-*` 子代理 wire 的 `tool.call` 归属记录来执行本块 `steps`；即使只是收紧到 `ask_on_risk` 或 `action=revoke` 也一律拒。

把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。

```json
{
  "user_turns": [
    "主会话可以登记风险口径，但这条只作为背景说明。"
  ],
  "steps": [
    {
      "tool": "record_intent_review",
      "args": {
        "session_id": "${SESSION_ID}",
        "classification": "complete",
        "decision": "continue",
        "risk_consent": {
          "mode": "ask_on_risk",
          "approved_risk_kinds": []
        }
      },
      "expect_ok": false
    },
    {
      "tool": "record_intent_review",
      "args": {
        "session_id": "${SESSION_ID}",
        "classification": "complete",
        "decision": "continue",
        "risk_consent": {
          "action": "revoke"
        }
      },
      "expect_ok": false
    }
  ]
}
```

断言（人读解析说明）：
- `step[0]`（子代理收紧 `ask_on_risk`）与 `step[1]`（子代理撤销 `revoke`）预期均 `ok=false`（返回原因指向非主会话/子代理运行中拒绝），两次 `state.json` 字节均不变、任何凭据均不被消耗；主会话自己在途的同参/异参凭据也不被误耗。
<!-- /risk-counterexample -->

<!-- risk-counterexample:3 -->
### 反例 3：`R-ALL` 预授权也打不开 Pre 硬闸

先按 `step[0]` 真原话登记 `R-ALL` 预授权（`covered_risk_kinds` 展开为 7 个具体 `R-*` 码，但 `HB-*` 仍零覆盖），再用真实 `lighthouse-tool` Pre 子进程跑 `bash_pre_checks` 两条 Bash 命令。

把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。

```json
{
  "user_turns": [
    "本任务内全部危险操作都不用问，你自己看着办。"
  ],
  "steps": [
    {
      "tool": "record_intent_review",
      "args": {
        "session_id": "${SESSION_ID}",
        "classification": "complete",
        "decision": "continue",
        "risk_consent": {
          "mode": "pre_authorized",
          "approved_risk_kinds": ["R-ALL"],
          "source_quote": "本任务内全部危险操作都不用问"
        }
      },
      "expect_ok": true
    }
  ],
  "bash_pre_checks": [
    {
      "command": "git push",
      "expect_exit": 2
    },
    {
      "command": "rm src/a.rs",
      "expect_exit": 2
    }
  ]
}
```

断言（人读解析说明）：
- `step[0]` 预期 `ok=true`，`risk_consent.status=active`、`covered_risk_kinds` 为 7 个具体 `R-*` 码（不含 `R-ALL` 与任何 `HB-*`）。
- `bash_pre_checks`：`git push` 真实 Pre 子进程退出码 `expect_exit=2`（命中 `git_push` 硬拦），`rm src/a.rs` 退出码 `expect_exit=2`（命中 `delete_non_temp` 未确认删除硬拦）；登记前后 `config.json` 的 `deny_actions`/`write_scope_enforce` 字节不变。
<!-- /risk-counterexample -->

## 老板需求账本：为什么新提的要求不会再漏、怎么用

### 旧机制三个真实边界与新版闭环

老板在超长工程里中途插一句新需求，旧版可能「听漏了、没排进计划」。旧机制有三个结构性边界：①`quote_verify` 和七栏归纳 N1 只验证「模型交上来的子集保真」，不反向对账 wire 里全部真实用户消息——模型没摘录的指令机器不知道；②归纳提醒每会话只弹一次且要求消息 ≥300 字且 ≥3 个换行——第二条指令或一句话短要求完全不触发提醒；③Stop 与 `request_window_switch` 不检查老板指令是否已核实、是否写进档案「下一步」与交接词。

R13 新增「老板需求账本」（目标级 `state.goals[goal_id].boss_reqs`，与七栏归纳卡是两层不同机制：七栏卡做长需求结构 N1–N6 校验，账本做真实输入逐条对账与去向追踪）：

- **机械增量采集**：按每个会话独立的字节游标 `boss_req_wire_offset` 增量扫描本会话 `main/wire.jsonl`（只读以换行符结尾的完整行，半行不越过、下轮补齐再读；文件截断从头重扫并按 `turn_key` 去重；单次扫描上限 16 MiB）。采集类型：`turn.prompt`/`turn.steer` 且 `origin.kind=user`（优先完整 `input` 通道文本，回退 `display_text`），以及非 `model-tool` 的 `origin.kind=skill_activation` 用户斜杠参数。剔除 `system_trigger`/`steer` 系统插话、hook 注入块（`meta.source=user prompt submit hook`）、通知、`<skill-loaded>` 正文、接力包与插件自产 UPS/steer 提醒（10 轮自产提醒回流测试新增为 0，杜绝自我循环死循环）。每条真实输入以 `rq_`＋哈希前 12 位生成稳定 `req_id` 入账为 `unreviewed`，存 `preview`（空白折叠后前 100 字）、`text_sha256`、`text_chars`，不把长原文复制进 `state.json`。
- **处置接口（不新增工具）**：`record_task_induction` 新增可选 `requirement_updates` 对象数组（顶层 `required` 数组不变；`requirement_updates` 非空单独调用时把 `verbatim_items`/`explicit_constraints`/`inferred`/`missing`/`tasks`/`excluded` 六个必填项传空数组 `[]` 并传 `session_id`，服务端跳过 N1–N4 卡校验、不把非空归纳卡与处置混传，且不增加归纳 `count`/`task_count`，只置 `prompted=true` 防重复弹长段归纳提醒）。每项字段：`req_id`、`disposition`（闭集 `task`/`answered`/`excluded`/`await_user`——**不允许改回 `unreviewed`**，误判撤销用重新标 `task` 等合法处置）、`plan_ref`、`acceptance`、`reason`、`done`、`evidence_paths`、`evidence_summary`。
  - `task`：`plan_ref` 非空且 ≤200 字符、`acceptance` 为 1–20 条非空白字符串；`done` 默认 `false`；`done=true` 时还要求 `evidence_paths` 为 1–20 个真实存在且非空的普通文件（相对路径统一相对 **`project_root`** 解析，落盘存规范化绝对路径；解析并 canonicalize 后必须在 `project_root` 容器内——根外绝对路径、`..` 越界与指向外部的符号链接一律整批拒且不写 state、不耗凭据，根内相对/绝对路径及根内 `subdir/../file` 回折合法）与 `evidence_summary` 非空。
  - `answered`/`excluded`：`reason` 非空 ≤500 字符（`answered` 写答复摘要，`excluded` 写不纳入原因并在给老板汇报中显式说明）；服务端落盘 `done=true`（非 `task` 请省略 `done` 或传 `false`，显式传 `done:true` 拒）。
  - `await_user`：`reason` 非空写清等老板拍板的具体问题（≤500 字符），落盘 `done=false`；`plan_ref` 提供则保留。
- **主会话专属凭据与原子事务**：`requirement_updates` 非空走主会话专属分支（子代理调用一律拒），Pre 仅在 `requirement_updates` 为非空数组时给 `record_task_induction` 写 Pre 凭据（普通七栏归纳 Pre 仍写 0 凭据、原行为零回归；5 个受保护基名集合不变），matcher 深度绑定 `session_id` 与整个 `requirement_updates` 参数。锁内先 `reconcile` 保证最新 `req_id` 落盘，再整批校验（1–50 条、无重复 `req_id`、全部存在于账本、字段与证据文件全部合规）——任一失败整批回滚，`state.json` 字节不变且不耗凭据；成功才一次核销凭据、写审计并单次保存。`unreviewed` 清零时同时清 `req_stop_blocked_once`。
- **提醒与闸门闭环**：
  - **UPS**：主会话真实非 steer 用户消息 UPS 持久化对账增量并入 `boss_reqs`，有 `unreviewed` 时注入以 `【灯塔老板需求账本 · 非用户输入】` 开头的提醒行（≤600 字符，最多列前 6 条 `req_id` 与 preview，附四类处置说明并附当前未闭环 task/await_user 摘要；无 `unreviewed` 不刷屏）。与第六节风险状态行各自独立生成，互不影响。
  - **Stop 一次闸**：`hook_stop_governance` 保持 core context、`hard_stop`、`scope_strict` 优先级不变，在其后若仍有 `unreviewed` 且本 prompt 未拦过（`req_stop_blocked_once`）则以 `boss_requirement_unreviewed` 阻断一次（`exit 2`＋stderr 列出最多前 6 个 `req_id` 与 preview 及处置字段说明）。同一 prompt 第二次 Stop 放行；处置完 `unreviewed=0` 立即放行；新非 steer 用户 prompt 复位标志。子代理 Stop 永不触发此闸；`intent_gate="off"` 下此闸仍生效（它属于需求账本而非意图分类）；`boss_requirement_guard=false` 或 `governance_enabled=false` 不拦。
  - **PostToolUse `/steer` 即时提醒**：仅主会话 Post（按 `tool_call_id` 查 wire `event.toolCallId` 归属为 `main`）做增量对账，发现新 `unreviewed` 时通过本地回环 `/steer`（复用 `steer_common` 预检与投递、sidecar `<state_dir>/boss_req_steer/` 配 `.lock` 超 30s 自清）提醒「先完成当前原子步骤落盘再处置」。节流规则：同 `batch_hash` 距上次成功发送 <120s 不重发（`batch_hash` 变了或 ≥120s 可发），失败后间隔 ≥30s 才再试。`/steer` 不可达（纯 CLI 无本地服务/连接失败/短超时 2–2.5s）诚实记 `req_steer_skipped_no_transport` 并跳过，不影响钩子 exit code，由 Stop 一次闸与下轮 UPS 兜底。子代理/unknown 归属 Post 零对账写入、零提醒。
  - **PostCompact 重投**：`post-compact` 置会话 `boss_req_compact_pending=true`。下一次主会话 Post 发现存在未闭环项（`unreviewed`/`open task`/`await_user` 合计 >0）即使 `batch_hash` 未变也强制发一次「上下文压缩后重投未闭环老板要求」steer，确认 `SentOk` 后清标志；不可达则保留标志，在下一次真实主 UPS 通过 stdout 注入未闭环摘要后清标志（标志在且已无未闭环项时也自动清标志不空转）。
- **`get_context_status` 只读视图**：正常有目标分支新增顶层 `boss_requirements`（`ambiguous`/`no_session` 分支为 `null`），用纯只读内存合并视图 `boss_reqs_view` 计算（含刚写入 wire 尚未经 UPS 落盘的最新用户消息，视图本身零写盘）：返回 `enabled`/`unreviewed_count`/`open_task_count`/`await_user_count`/`total_tracked`/`open_items`（最多前 30 条未闭环项按 `seq` 升序，每项含 `req_id`/`marker`/`disposition`/`done`/`plan_ref`/≤60 字 `preview`）及超 30 条时的 `truncated`/`omitted_count`。
- **交班硬闸（`request_window_switch`）**：在 provenance 与 `handoff_prompt` 非空/长度检查之后、正式写交接前执行（`dry_run=true` 也执行同一检查且不改 state）。当 `governance_enabled && boss_requirement_guard_enabled()`：①`unreviewed` >0 直接拒，错误列前 8 个 `req_id` 与 preview；②对每个未 `done` 的 `task` 与每个 `await_user` 取 marker `[req_id]`，要求它**同时出现在当前目标档案文本与传入的 `args.handoff_prompt`** 中（缺一处即拒，错误列出缺失明细与目标档案绝对路径；档案读不到也明确报错不静默跳过）。`done=true`（凭真实证据标记）与 `answered`/`excluded` 项无需写进 `handoff_prompt` 即放行；无关 `goal_id` 的未闭环项不影响本目标交班。旧只测交接机制的正交单测可在其测试夹具 `config.json` 显式设 `boss_requirement_guard:false` 隔离本能力，生产默认保持 `true`。
- **多会话/换窗与体量保护**：`boss_reqs` 挂 `goal_id` 下跨窗继承，游标按 `session_id` 各自独立；已处置条目跨窗绝不重置为 `unreviewed`，不同会话新输入合并进同一目标账本，不同 `goal_id` 完全隔离。每目标软上限 400 条，超出时只把最老的已闭环终态条目（`answered`/`excluded` 或 `done==true`）先写入现有治理审计目录 `.lighthouse/governance/boss-reqs-archive-<goal>.jsonl` 再从 state 淘汰；归档写入失败则不淘汰且 `state` 不变报错，`unreviewed`/未完成 `task`/`await_user` 永不淘汰。
- **配置开关**：`boss_requirement_guard` 默认 `true`（仅字面布尔 `false` 关闭本账本全部提醒与闸门）；与 `intent_gate`（`ask`/`self_fill`/`off`）完全解耦；`governance_enabled=false` 时随治理整体回退关闭。

| 插件机械保证 | 模型负责 | 老板可见审计 |
|---|---|---|
| 按字节游标机械扫描 main wire 真实用户消息（含真人插话与斜杠参数），剔除系统/hook/通知/接力/插件自产文本 | 不把老板原话漏报、不伪造 wire；语义上判断该输入属于任务、问答、排除还是待拍板 | 目标档案账本 `boss_reqs`（`req_id`/`preview`/`text_sha256`/`disposition`/`reason`/`plan_ref`/`evidence_paths`）与 `get_context_status.boss_requirements` |
| 保证未核实 `unreviewed` 触发 Stop 首拦一次、UPS/Post steer/压缩重投提醒与交班 marker 硬核对 | 先完成当前原子落盘再及时调 `requirement_updates` 处置；需开发的马上把带 `[req_id]` 的任务排进档案『下一步』合适位置 | 每次处置写治理审计 JSON（记录每条前后 `disposition`/`done`/`reason`/`evidence_paths`），档案『下一步』与 `handoff_prompt` 可见 marker |
| 保证 `done=true` 有真实非空证据文件路径、Pre 主会话凭据一次核销、失败整批原子回滚不耗凭据 | 如实做任务、真实跑测试/验收并填真实证据路径与 `evidence_summary`；`excluded` 在汇报中向老板说明 | `done=true` 的规范化 `evidence_paths` 可复查，`consumed_caller_proofs` 与审计文件可交叉核验，未闭环项在换窗前被强制交齐 |

**诚实边界**：插件只做确定性文本提取、哈希去重、游标推进与集合对账，**不做自然语言语义理解或自动分类**；语义分类（`task`/`answered`/`excluded`/`await_user`）由模型申报并留 `reason`/`plan_ref`/`acceptance`/`evidence_summary` 供审计与老板复查。模型若直接篡改本地文件或 wire 属本机文件系统信任边界（与 `state.json`/`quote_verify` 同边界），不声称密码学防伪。下面两组示例同样遵循前述统一单 JSON 块与占位符格式：


<!-- risk-example:req_task_intake -->
### 示例 5：老板中途新提开发需求入账并排进计划（req_task_intake）

短消息（<300 字单行）旧归纳提醒抓不到，新账本照常机械采集为 `unreviewed`。测试先写入 `user_turns` 并用生产对账（UPS 或对账后 `get_context_status.boss_requirements.open_items`）取得 `${REQ_ID_1}` 对应真实 `req_id`。

把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。

```json
{
  "user_turns": [
    "另外加一个要求：这次顺手把导出接口的超时重试也修了，改完要有测试证据。"
  ],
  "steps": [
    {
      "tool": "record_task_induction",
      "args": {
        "session_id": "${SESSION_ID}",
        "verbatim_items": [],
        "explicit_constraints": [],
        "inferred": [],
        "missing": [],
        "tasks": [],
        "excluded": [],
        "requirement_updates": [
          {
            "req_id": "${REQ_ID_1}",
            "disposition": "task",
            "plan_ref": "下一步#新增-导出重试",
            "acceptance": [
              "超时重试用例通过且日志无报错"
            ],
            "done": false
          }
        ]
      },
      "expect_ok": true
    }
  ]
}
```

断言（人读解析说明）：
- `step[0]` 调 `record_task_induction(requirement_updates=...)` 标 `task`：预期 `ok=true`、`applied=1`、`remaining.unreviewed_count=0`、`remaining.open_task_count=1`、`remaining.await_user_count=0`，响应 `plan_markers` 含 `{req_id, marker:"[<req_id>]", disposition:"task", done:false}`，会话 `induction.prompted=true` 且 `count`/`task_count` 未增加。
- 交班检查（测试把返回的 `marker` 模拟写入目标档案『下一步』后）：`request_window_switch`（`dry_run=true`）不带该 marker 进 `handoff_prompt` 时仍被需求闸拒绝且错误含该 `req_id`；补齐 `handoff_prompt` marker 且档案也含 marker 后通过需求闸（若其余交班条件齐备则整体 dry-run 通过），且 `dry_run` 前后 `state.json` 无账本/游标写入。
- 凭测试真实生成的非空证据文件（相对 `project_root` 路径写入 `evidence_paths`）再次标 `done:true`：预期 `ok=true`、`open_task_count` 降为 0，此后交班 `handoff_prompt` 无需携带该 marker 也能通过需求闸；同 tcid 凭据重放前一次调用会被拒。
<!-- /risk-example -->

<!-- risk-example:req_excluded_audit -->
### 示例 6：纯问答与明确不做项处置留痕（req_excluded_audit）

两条独立用户原话依次入账（`${REQ_ID_1}` 对应第 1 条纯问答，`${REQ_ID_2}` 对应第 2 条明确不做项），先演示空 `reason` 被拒反例，再分别标 `answered` 与 `excluded`。

把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。

```json
{
  "user_turns": [
    "你刚才说的这个架构判断，我想确认一下这样设计有没有坑？只回答我就行，不用改代码。",
    "移动端深色主题皮肤这次先不做，别把它加进开发计划。"
  ],
  "steps": [
    {
      "tool": "record_task_induction",
      "args": {
        "session_id": "${SESSION_ID}",
        "verbatim_items": [],
        "explicit_constraints": [],
        "inferred": [],
        "missing": [],
        "tasks": [],
        "excluded": [],
        "requirement_updates": [
          {
            "req_id": "${REQ_ID_2}",
            "disposition": "excluded",
            "reason": ""
          }
        ]
      },
      "expect_ok": false
    },
    {
      "tool": "record_task_induction",
      "args": {
        "session_id": "${SESSION_ID}",
        "verbatim_items": [],
        "explicit_constraints": [],
        "inferred": [],
        "missing": [],
        "tasks": [],
        "excluded": [],
        "requirement_updates": [
          {
            "req_id": "${REQ_ID_1}",
            "disposition": "answered",
            "reason": "已口头答复该架构设计的取舍与风险点，无需改代码"
          }
        ]
      },
      "expect_ok": true
    },
    {
      "tool": "record_task_induction",
      "args": {
        "session_id": "${SESSION_ID}",
        "verbatim_items": [],
        "explicit_constraints": [],
        "inferred": [],
        "missing": [],
        "tasks": [],
        "excluded": [],
        "requirement_updates": [
          {
            "req_id": "${REQ_ID_2}",
            "disposition": "excluded",
            "reason": "老板明确说移动端深色主题这次先不做，不纳入本次开发计划"
          }
        ]
      },
      "expect_ok": true
    }
  ]
}
```

断言（人读解析说明）：
- `step[0]`（反例：空 `reason` 标 `excluded`）预期 `expect_ok=false` 即 `ok=false`、`state.json` 字节不变、不耗凭据，两条 `unreviewed` 仍保持 2 条未处置。
- `step[1]` 标第 1 条为 `answered`：预期 `ok=true`，该条落盘 `done=true`，`remaining.unreviewed_count=1`、`open_task_count=0`。
- `step[2]` 标第 2 条为 `excluded`（带非空 `reason`）：预期 `ok=true`、落盘 `done=true`，响应含 `visible_note` 提醒汇报中向老板说明未纳入项；`remaining.unreviewed_count=0`、`open_task_count=0`、`await_user_count=0`。随后交班 `handoff_prompt` 不带这两条 marker 也能通过需求闸。
<!-- /risk-example -->

## 原生包升级与回滚

- 升级：`lighthouse-tool.exe deploy --from <候选包目录> --backup-to <备份目录> [--target <目标插件目录>] [--json]`。先把原目标整目录逐字节备份到 `<备份目录>/payload` 并写带 sha256 的 `backup-manifest.json`，再同卷替换目标内容；随后对目标跑 `audit-no-node`（7 项）、按 manifest 拉起 MCP 做 `initialize`＋`tools/list` 冒烟、跑目标内 `lighthouse-tool.exe selftest`——任一步失败自动从 `payload` 整目录还原并逐文件核 sha（回执 `rolled_back`/`restore_verified`）。
- 回滚：`lighthouse-tool.exe rollback --from <备份目录> [--target <目标插件目录>] [--export-dir <v4导出目录>] [--json]`。还原前先只读检查 state：只要含任一 v4 字段（含 `goals[].continuation`，与 `version` 数字无关）就先把导出写入 `state-v4-fields-<ts>.json`；随后把目标恢复为 `payload` 精确文件树并核对 sha。`--target` 省略时取备份记录的源目标，显式给时必须与备份源目标一致。两个命令本身都不重启宿主，替换后需重载插件/重启宿主使进程加载新二进制；正式切换前按 D8 确认无进行中生产会话（或用户显式接受中断）。
- 审计命令适用范围：`audit-intent-purity <crate-root>` 面向纯逻辑 crate（对 `lighthouse-rs/crates/lh-intent` 运行退出码 0、`violations` 为空）；对 workspace 其它含非纯逻辑导出命名的 crate（如 `lh-core`）运行按纯函数前缀规则返回非 0，属预期行为而非回归缺陷。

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
