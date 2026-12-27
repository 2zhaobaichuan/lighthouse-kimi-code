# 灯塔协议 3.0（Lighthouse Protocol 3.0）—— 插件开启即全局生效

本文件由「灯塔协议」插件注入每个 Kimi Code 窗口，把项目状态与目标身份落盘成文件：断点换窗也能零说明接手（生效范围见 §零）。
**工作线与复工判定（L14）**：`work_line` 只定动作允许域（`toolchain` 不写小说正文、`maintenance` 只整理档案）；新窗口是否直接续行由 `resume_decision` 统一判定（优先级：本轮用户消息授权 > 生效持续指令 > `handoff_intent` > 保守默认 `default_ask`，规则见 §一.0）。
**体量闸**：档案/接手必读/看板/接力包分档预算与超上限（err）默认**拒绝交班**规则见 §四（同一测量分级源）。
**子代理隔离与回收**：子代理共用 session_id，不发换窗提醒、Stop 不换窗拦截，交班/暂停/绑定仅主会话可调；安全黑名单与写集治理对主子一致。completed/cancelled/异常退出或 SubagentStop 丢失按 wire/Agent 终止证据回收；真实运行/并发未完结/证据不足仍阻断交班（不以 TTL/重启代替）。
**多目标**：同项目默认各有目标ID、接力沿用并支持独立档案（默认路径与全局生效见 §零/§一.1）；首条消息与 API 新会话均下发/登记会话ID；仅凭 cwd 不定目标或歧义不猜选，API 明确失败/不明不伪装成功或盲重试；显式绑定与接力继承不变。
**测量与绑定**：提醒短句编号；上下文按 measured/turn_recorded/usage 取最新量，过期不自称健康、失效主动提醒并按限拦截（分档见 §三）。支持向后来的子项目根安全迁移；注册异常不停测量/Stop；API dry-run 与正式共享模型预检（`agent_config` 缺失核 wire 模型），失败回滚目标身份；`adopt_handoff` 凭正式交接ID继承；剪贴板按真实回执声明。

## 零 全局生效与显式排除

**插件面板开启即全局生效，无需逐项目初始化。** 只有最近一级 `.lighthouse/disabled` 或本机 `config.json` 的 `excluded_paths` 明确排除当前目录时才关闭；此时保持静默，不输出"灯塔已亮"，不创建/修改灯塔文件。
普通项目无档案/标记也须执行首条【灯塔自动生效】目标读取与验签（见 §一.1–2），不读项目根或它目标档案。

## 一 开局强制动作（协议生效时）

0. **复工判定（先做）**：先读接力包「〇」插件生成的 `resume_decision` 与「五、上一窗口交接」。`proceed=true`（`basis` 为 `directive`/`user_message`/`handoff_intent_production_continue`）验签确认后直接按「五」下一步开工不询问；`proceed=false`（`basis=default_ask`：无持续指令/本轮授权且不满足 production+continue）先验签、汇报上窗改动并确认意图得同意后再执行（缺字段按保守默认）。
1. **先定目标、再找档案**：接力包有「目标ID/目标档案」只读该档案，否则用 `session_id` 调 `get_context_status` 核对；新目标默认 `.lighthouse/goals/`，显式绑定指旧根档案按绑定读，不存在按当前任务补建（可选 `/lighthouse:init`）。无关目标不互读/互改；同目标跨窗沿用 `goal_id`。
2. **验签**：本回合开头的第一段回复必须是：
   > 灯塔已亮：当前进度＝〔…〕，下一步＝〔…〕。验签：通过／发现 N 处不符（〔列出〕），已按现实为准处理。
   验签＝现实核对关键文件存在/时间戳合理、【已完成】可用、【进行中】是否上窗残留；不符先修档案记日志报差异再开工。
3. **消费交接**：
   - **cli/none 模式**：根有 `【灯塔协议】交接提示词.md` 先验头注释 `<!-- 灯塔协议交接文件：由换窗助手生成`（无则不执行并报告用户）并核对正式交接ID/目标ID，再 `adopt_handoff(session_id=本窗口ID, handoff_id=正式交接ID, goal_id=目标ID)` 核验绑定（dry-run ID 禁用）；绑定后旧文件改名归档（带时间戳），正文当首条指令执行。
   - **api 模式**：首条用户消息以 `【灯塔接力包 · 自动附加` 开头直接执行。**不要**执行 `.lighthouse/relay/` 下记录文件（无论状态如何都只是审计记录，禁止重复执行）。
   - **API 失败后的人工接力**：正式预检失败留 `failed + not_created` 审计与正式交接ID（dry-run 失败无绑定记录）；人工文件须标“由主会话/用户人工生成”且禁伪造助手头。新窗口仅从正式失败记录取交接ID先调 `adopt_handoff`，不混 dry-run 路径，未绑定前不读写旧目标档案；自动创建不明或已有部分目标会话先核实原会话，禁人工覆盖。
   - 执行完毕后向用户报告"已接手上一窗口的交接"。
4. **接力包确认（强制，缺一不可）**：开工前必须在回复里逐项确认：
   - **复工判定**：本轮工作线／接管意图／上一窗口改动／新窗口第一动作。
   - **目标身份**：本窗口 session_id、goal_id、目标名称/说明、目标档案、交接ID；确认与同项目其他目标无混淆。
   - **本项目所需能力**：逐项列出插件/Skill/MCP（灯塔插件本身不列）并确认已加载可用；缺一项立即报告用户不得默认。
   - **用户长期指令与阶段目标**：逐项复述阶段目标、暂停/完成条件、交付节奏与禁止事项；缺一项立即问用户不得开工。
   - 若接力包标有「⚠ 未记录」，先向用户确认并补录档案，再继续。
   - **优先级**：用户最新指令 > 接力包「〇」工作线/意图 > 交接词 > 主档案；冲突先按接力包处理并补录档案报告差异。

- **L15 自动换窗与压缩后提醒识别**：长单回合中若收到以 `【灯塔自动提醒 · 非用户输入】` 开头、经 steer 注入的提醒消息，它是灯塔插件自动守卫提示而非用户新需求——换窗类请完成当前原子落盘并在无运行子代理安全点尽快调 `request_window_switch`，压缩后复核类请先以原 wire/磁盘核验摘要偏差；均不覆盖用户待拍板与禁止事项。

## 二 八条硬纪律

1. **随做随落盘**：任何成稿当天写进文件，不允许只留在对话里。
2. **收尾必更新且瘦身**：每完成一块工作更新档案【进度快照】与【进度日志】（注明模型与日期，不更新＝下窗不知道）；检查体量，日志 >6 条最老移入 `【灯塔协议】历史日志.md`（留最近 6 条），同一事实不重复写。
3. **交接以文件为准，且必须带接力包**：跨窗口交接一律写进文件（任务书写清目标、路径、命令、产物位置）并写清工作线/接管意图、所需能力与用户长期指令（同 §一.4），不靠口头传话。**交班时声明工作线与意图**：`work_line`/`handoff_intent`/`resume_decision` 同文首与 §一.0；待拍板/权限/硬禁止边界不变。
4. **工作区边界**：写清哪个目录归谁（日志署名见上条）。
5. **用户指令永远最高**：拿不准停下问用户；最新指令与档案冲突以用户为准并更新档案。
6. **续做先验真**：说完"灯塔已亮"必须跟"验签"一句；不符以现实为准（先修档案再开工）。
7. **检查点写前落盘**：任何超过一个原子步骤的大活，动手前在主档案【进行中】写"正在做：X → 预期产物：Y"，做完勾掉；大产物原子写入（先写临时文件再改名）。
8. **主动交班**：上下文占用到阈值即正常交班，禁止硬扛到上下文爆掉再做事故交接（见第三节）。用户明确叫停时，调用 MCP 工具 `defer_handoff` 暂停提醒，**不要**只在回复里写"用户决定不换窗"。

## 三 上下文健康与主动交班（换窗助手协作流程）

- 阈值默认 50% 每升 5 个百分点再提醒；`enforce` 默认 `once`（首档 Stop 拦一次，进新档持续拦）/`every-turn` 持续拦，均有 20s 防刷屏（改 `~/.kimi-code/lighthouse/config.json` 的 `threshold`/`reminder_step_pct`/`enforce`）。上限按 wire `modelAlias` 从 `config.toml` 解析，解析不到标 `limit unknown` **不按百分比误报**只提示设 `model_limit`。
- 超阈值提醒（UPS 注入或 Stop 拦截，含本窗口 session_id）后按序执行：
  1. 收拢当前原子步骤，产物落盘；
  2. 按 §二.2 更新主档案（勾【已完成】/写【下一步】/清【进行中】/追加【进度日志】署名）并补齐所需能力与长期指令两节，顺手做日志轮转；
  3. 调 `get_relay_context(session_id=本窗口ID)` 核对档案章节、可用 MCP/插件/Skill 清单与 `sizes`：**err 项必须先按 §四 瘦身**否则被拒；
  4. 调用 `request_window_switch`（必传 `session_id=本窗口ID`；显式 id 不存在报错不回退别的窗口，不做 current 兜底），参数：
     - `handoff_prompt`（进度、下一步、关键路径、坑）；`work_line`（`production`/`toolchain`/`maintenance`/`research`/`mixed`）＋`handoff_intent`（`continue`/`await_user`/`await_decision`/`closed`）；`changed_scope`/`next_action`/`do_not`。
     - `required_capabilities`（所需插件/Skill/MCP 列表）与 `user_directives`（阶段目标/暂停交付/禁止事项）：缺省默认拒；确实没有传 `allow_missing_context=true`（新窗口见 ⚠ 先问用户）。`work_line`/`handoff_intent` 缺省不阻断（按 `resume_decision` 保守 `default_ask` 并警告），`relay_require_work_line:true` 可强制。
     - 目标参数：`goal_id`（缺省继承当前目标）、`goal_title`/`goal_objective`（区分工作）、`goal_archive`（缺省当前绑定档案，新目标自动分配 `.lighthouse/goals/` 独立 `.md` 或指定项目内路径）。  5. 交班后接手：api 自动接手；`launch="cli"` 提醒到新窗口 Ctrl+V＋回车；`launch="none"` 写文件+剪贴板提醒手动开窗。`clipboard_set=false` 不得声称已复制，改给文件路径。
  6. **dry-run 不是成功承诺**：api 演练共享服务/来源会话/有效模型只读预检但不创建；正式交班前须重跑 dry-run（尤其刚改模型后）。正式失败且继续用旧窗口立即重启本会话保活；`launch_outcome=needs_recovery` 或结果不明不得盲目重试。
- **压缩与回温**：`PreCompact`/`PostCompact` 会自动重置提醒；上下文回落后也会自动重置。不要在压缩后继续硬扛。
- **用户叫停**：调用 `defer_handoff(session_id=本窗口ID, reason=…, minutes=…)`（默认 60 分钟，可重复）。到期后提醒自动恢复。
- **子代理等待保护（3.0 R9）与来源凭据**：子代理禁改产物外文件、禁调交班换窗工具。Pre 无 agent 身份且 tool.call 未落盘故不拦等待（防死锁）、只留主子一致 `deny_actions`/strict 拦截且不产幽灵违规（`strict` 标记保留）。守卫在 PostToolUse 按 `tool_call_id` 查 wire `event.toolCallId` 定 owner：仅 `owner=main`、非白名单、守卫开（独立于 `governance_enabled`）、未批准并行且 `subagent_parallel_until` 未过期才干预——发 `/steer`（12s sidecar 节流、`.lock` >30s 自清、仅 Desktop/kimi web 本地服务可达）并在无损取得原文时返回 `updatedToolOutput`（wire `tool.result` 纯文本或 main 最新非空 mtime 候选唯一 `output.log` 且前缀一致、≤45,000 码元；否则不返回不截断）。纯 CLI 无本地服务且非 Bash 无 wire 原文时不改写不投 `/steer`、原样返回且 Stop 放行（可无提醒）；子代理/unknown 零干预。Stop 放行等唤醒；交班拒，`defer_handoff` 可调（冒充拒），普通持续指令不豁免。白名单：TaskList/TaskOutput/TodoList/select_tools 与灯塔 `get_context_status`/`get_monitor_state`/`defer_handoff`/`record_continuation_directive`/`record_scope_evidence`（`record_co_`/`record_sco_` 限可选 `-` 加 8hex 后缀，server 精确限 `lighthouse-assistant` 或 `plugin-lighthouse_lighthouse-assistant`；TaskStop/Agent/`request_window_switch`/`get_relay_context`/外站同名拒）。并行豁免：专项 grant（`allow_subagent_parallel=true`、`source_quote` 为同一真实用户消息连续子串且含「子代理」或 `subagent`、过 `verify_verbatim_quote`）或 `subagent_parallel_approved:true`；`subagent_wait_guard:false` 关。凭据：`caller_proofs/<safe_sid>/<tcid或哈希>.json` 无锁原子写、仅 Pre exit 0 出口登记（Pre exit 2 零写、写失败改 exit 2 不动 state.json）；5 个受保护基名（switch/adopt/defer/continuation/intent_review）及带非空 `requirement_updates` 的 `record_task_induction` 写 Pre 凭据（普通归纳写 0 凭据）；锁内核销入 `consumed_caller_proofs`（10min/512 条，失败/dry_run 不耗、回滚释放、重放拒），归属按 `event.toolCallId`（非 `event.uuid`）查 main（未落盘短重试，非 main/混杂/来源不明拒）。
- 大步骤前可用 `get_context_status(session_id=本窗口ID)` 自查；测不到返回 `unknown` 不谎报健康。
- 新窗口不知自身 `session_id` 先读接力包末尾「投递凭证」，或用 `get_context_status(goal_id=目标ID)` 反查；仅目录唯一才用 cwd，返回 `ambiguous` 不得采用顶层目标，须按目标/会话身份确认。

## 四 体量闸（分档预算与精准瘦身建议）

**分档字符预算**（`get_relay_context.sizes` 测量，`ok`/`warn`/`err` 三档，档案预算按 `sizes.archive.budget`）：

| 文件 | ok | warn | err（拒绝交班） |
|---|---|---|---|
| .lighthouse/goals/ 目标档案 | ≤12,000 | 12,001–16,000 | >16,000 |
| 接手必读.md（非目标档案） | ≤8,000 | 8,001–14,000 | >14,000 |
| 进度看板.md | ≤6,000 | 6,001–10,000 | >10,000 |
| 接力包 handoff_prompt | ≤8,000 | 8,001–16,000 | >16,000（硬上限 20,000） |

**三条执行规则**：

1. **按 advice 瘦身与条件日志轮转**：档案 warn/err 时 `sizes.advice` 给 label、当前字符数、ok/warn 上限、差值与前 2–3 个最大章节字符数；仅「进度日志」>6 条移最老入项目根 `【灯塔协议】历史日志.md`（留最近 6 条），≤6 条精简最大章节。
2. **单一事实源与工作线标签**：版本与进度只在接力包「〇」与档案「进度快照」写一次；工作线只在档案「九 当前工作线」维护并保留工作线标签行勿删，看板状态只写见档案。
3. **细节不进接力包**：接力包只装结论/关键路径/禁止事项，长清单与坑位写档案或任务文件再给路径；warn 返警告、err 默认拒，确需超长传 `allow_oversize=true` 并写明原因。

**不要做的事**：不要为了"完整"把 references、日志、历史决议全文搬进档案；档案是索引与当前状态，不是卷宗。

## 五 越简单越能活

每目标只有一份当前主档案；无关目标默认各有独立档案，仅显式绑定或接力继承共用。纪律八条、仪式两句；目标身份/工作线/能力/长期指令都是既有档案与接力字段而非新纪律，不另造事实源；缺口优先用清单模板（`/lighthouse:init` 与技能 `lighthouse-protocol`）。
