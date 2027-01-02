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

## 六 意图闸（能力一）
- `classification`：`complete`/`material_gap`/`error`/`conflict`/`overreach`/`quality_risk` 6 枚举；`gate` 出参 `complete|ask|self_fill_continue|hard_stop|off`。模型经 `record_intent_review` 声明，插件不做 NL 分类/关键词猜缺口，未声明按 `complete`。
- 真实用户消息经 UPS stdout 注入固定提醒（下接原文）：剔除 `is_steer:true` 与 `【灯塔自动提醒 · 非用户输入】`、`<hook_result`、`<notification`；`self_fill` 注入、`off` 不注入，无限流字段。
- 6 封闭缺口码：普通码 `G-TARGET` 产出物不明、`G-SCOPE` 写入位置不明（按码占 `intent_gate_ask_budget` 默认 3）；`G-CONFIRM` 补全待确认不占预算；`G-IRREV`＝不可逆删/清重要数据、外推发布上传、花钱、凭据越权写、正式接入/难回滚系统变更（普通源码/文档编辑不算）；及 `G-CONFLICT`、`G-PERM`。
- 旧口径（无 `dialogue_mode`）`G-CONFIRM` 真值表：入 `material_gap`；`decision=ask` 允许（混普通码各算预算、混三码优先）；`decision=continue` 在 `self_fill` 允许（须 `assumptions` 非空含 `basis`/`impact_if_wrong`）、在 `ask` 拒并给 `must_ask_before`；`decision=stop` 允许。纯 `complete` 拒 `ask`，`complete+continue` 允许。
- 有效模式＝会话 `intent.mode`（合法优先）→ `config.intent_gate`（`ask`/`self_fill`/`off`），无 `scope` 劫持。`mode_action` 双向切 `self_fill`/`ask`；`scope` 仅随 `mode_action` 生效（单传拒，缺省取 `intent_gate_scope_default`）；须 `source_quote` ≤500 字非空白过原话核验＋`assert_main_caller`（截断名归一），`session_id` 归属一致。
- `off` 只写审计返 `gate:"off"`，不改 state/config、忽略模式改写（仅用户改 config 或明确要求开关 `off`）。`classification` 为 `error`/`conflict`/`overreach`/`quality_risk` 只能 `stop`；三码 `G-IRREV`/`G-CONFLICT`/`G-PERM` 不得 `continue`（只能 `ask`/`stop`）；`hard_stop` 永不被 `self_fill` 覆盖。
- 普通码 `G-TARGET`/`G-SCOPE` 按码计数（`intent_gate_ask_budget` 默认 3 仅配置给）；旧口径 `ask` 下 `material_gap+continue` 拒，预算用尽连 `ask` 也拒只剩 `stop`；`complete` 不得 `ask`。
- 非实质缺口填 `assumptions[]`（含 `basis`/`impact_if_wrong`）选安全默认；`explicit_constraints` 被 `tasks[].constraints` 引用且 `preserved_verbatim` 每条 `verbatim` trim 非空白、为真实用户消息连续子串（拒空串/跨段拼接），`decision=continue` 不吞原要求。
- `hard_stop` 每 prompt 至多 `exit 2` 一次（`stop_blocked_once` 防循环、新 prompt 复位）；未过闸缺 `intent`/`induction_failed` 不在 Stop 输出，改在下一次 UPS 补投（`intent_missing_notified` 仅输出时置位，`self_fill`/`off` 不发缺闸催促、`off` 不关归纳提醒）。
- `governance_enabled=false` 治理回退（不动核心交班）。写入序：锁内复核→审计→config(失败回滚)→state；审计只证调用记录。
- **风险工作流**:按本次实际操作判危险(deploy脚本不部署不触发,临时发布也触发);老板已表态(直接做别停/遇风险问我/危险也自己处理)复述不重问,已点名授权对象不重问。7类:R-DELETE非临时大删清/R-EXTERNAL外推发布上传/R-SPEND花钱/R-CRED凭据写发/R-PROD生产数据切流/R-SYS系统防护全局非点名改/R-UNTRUSTED_EXEC未验证高危执行;排除临时目录/.tmp/target/测试缓存、普通源码文档编辑、可回滚重构受控测试、只读查资料。无危险→连做且首次带「本次连续执行；非技术拍板事项我仍会停下问你（除非你已明确授权我代决）」可登no_risk_task;涉危险未表态先做只读/设计/非敏感测试,一次问清危险点(对象范围原因)+三档(含推荐默认)+非技术说明,未答不做危险。
- **一口气做完四件套**(主会话Pre凭据+真原话,子代理禁写risk_consent;纯技术自决,非技术默认停问除非授权代决):①risk_consent{mode:pre_authorized,approved_risk_kinds:[R-*码]}可同传classification/decision/mode_action原子完成;内层source_quote省回退顶层、都给各自核验;R-ALL原话含全部/所有/任何+危险/风险;covered_risk_kinds只列覆盖R-*码(无R-ALL/HB-*)。②mode_action:self_fill(默认session域,顶层source_quote真原话,可同传)切非技术代决:非三硬码按self_fill带assumptions(basis/impact_if_wrong)续做并汇报代决;G-IRREV/G-CONFLICT/G-PERM与hard_stop仍停(intent_gate=off仍写风险忽略mode_action见note)。③跨窗一直做=record_continuation_directive按§九grant(until_done)→resume_decision basis=directive。④并行=老板原话同句含子代理/subagent才grant(allow_subagent_parallel=true,同句连续子串原话,可选minutes);普通until_done不豁免,未授权并行用TaskOutput/TaskList或结束回合唤醒——等子代理非等老板。
- **硬闸与底线**:risk_consent不改deny_actions/写集/删除确认。删非临时:.tmp/target/临时目录免确认,其余预授权也拿真原话开§七begin_write_batch确认批(delete_confirmation_quote+paths,免问人不免开批核验);其余五类deny_actions(含git_push)无批豁免,Bash git push恒Pre exit 2(浏览器上传不走Bash不受此拦),shell免拦须老板改config.json deny_actions或授权模型改(附真user_quote写集授权)。5类HB-*(凭据外泄/违法破解/未点名对象金额付费/未备份不可恢复清空/宿主强I/O锁压测)含R-ALL永不豁免须点名,法律红线不豁免。中途covered_risk_kinds外新危险停原子边界留成果请裁决再更新;子代理遇危险报主会话。示例见README;叫停action=revoke可同传mode_action=ask。
- **老板需求账本**:按会话字节游标从main wire增量采真实用户消息(含真人turn.steer插话与非model-tool的skill_activation,剔除系统/hook/通知/接力/插件提醒,半行不越去重,无NL分类)入boss_reqs跨窗继承(boss_requirement_guard默认true仅false关,与intent_gate解耦,governance_enabled=false关,子代理禁写)。unreviewed当回合用record_task_induction(requirement_updates)(主会话一次凭据,传schema必填空数组,禁与卡同传/回unreviewed):task(plan_ref+acceptance,先写[req_id]进档案『下一步』)/answered/excluded/await_user(reason;excluded汇报说明,await_user写问题)。未清零Stop首拦一次(core/hard/strict优先,新非steer prompt复位);主Post /steer可达按hash/120s节流提醒与压缩重投(PostCompact标志不可达保留下轮UPS注入后清)。交班未闭环task/await_user的[req_id]须同在档案与handoff_prompt(dry_run同检,done/answered/excluded免带);done须真实非空evidence_paths(相对project_root)+evidence_summary。机器保对账分类模型申报。
- 意图闸提醒：用户表达可能不完整/有省略。判定用 record_intent_review 并申报 dialogue_mode：A=纯提问/知识讨论且不含做事要求→直接解释后等用户下一步（只许 complete+continue、空 gaps）；B=含执行意图（含条件式「如果…就…」或直接要求，拿不准按 B）→默认①用户可能没说全②要求可能重复/包含/矛盾，需重推整理③按人类满意的优质完成形态倒推（必要时联网调查）；有矛盾/错误，或虽无错但会致效果差/品质差（classification=quality_risk）→必须 decision=stop 并在 adjudication 写清 issue、recommendation、options 供用户裁决；否则直接执行（continue 必填 refined_requirement；material_gap+continue 须完整 assumptions，G-CONFIRM 需确认走 ask）。补全不得违背原意、保留原话约束。改代码先声明 write_scope、批前 begin_write_batch、批后 record_scope_evidence 结清；scope 内清理代码山/重构/修 bug 不逐项问。

## 七 写集与自动清理（能力二）
- 三级授权：A 局部（任务产物本身，在 `write_scope` 内）；B 直接相关（编译错/调用点/同模块测试，在 scope 内或经 `declare_write_scope` 的 `extend_of` 追加）；C 跨出（其余改动须问用户）。`write_scope` 为路径前缀集合，未声明＝空集（仅显式任务产物 A 级）。
- 正面自动清理：先 `declare_write_scope` 声明直接相关范围（勿只列单文件）；scope 内主动自动清理代码山/死代码、自动重构过时劣质实现、顺手修 bug 不问；批前 `begin_write_batch`、批后测试并 `record_scope_evidence`；跨出 scope 或命中 C 级才问。
- `extend_of` 不宽于原声明（文件取目录、目录取本身）且必填 `reason`。六类硬禁止：破坏性、外部副作用（推送/发布/上传）、正式接入、凭据、用户决策物（冻结文件/档案/报告）、依赖变更（加包/lockfile）；任务本身授权硬禁止项也不降级，仍走 C 级明示授权（不扩大范围）。
- `deny_actions` 默认 6 类：`git_push`/`publish`/`reset_hard`/`credential_write`/`dependency_change`/`delete_non_temp`，PreToolUse 命中 `exit 2`；按命令段引号感知解析（跳过 `cd`/`VAR=val`/`-C`/`-c`，`echo` 引号文本不误拦）；`deny_action:*` 已拦截项记 `resolved:true`，不进阻断池、不触发 Stop 拦截或自降级。
- 凭据与删除：`credential_write` 只判写（`.env`/`.env.*`/`id_rsa`/`id_ed25519`/凭据 token 文件，`id_rsa.pub` 与只读 `cat`/`grep`/`ls` 不判）；`delete_non_temp` 拦 `rm`/`rmdir`/`del`/`Remove-Item`/`delete_file`/`find -delete`/`git clean -f`，豁免须当批 `begin_write_batch` 列出目标且 `delete_confirmation_quote` 过原话核验，临时/`.tmp` 不拦；`cd` 串联删除不豁免，`mv` 走写目标 scope/strict。
- Bash 写目标：`>`/`tee`/`cp`/`mv`/`sed -i` 写目标按 `Write` 同规则查 scope 并计 Post `actual_paths`；`strict` 下 `has_unparsed_write_like` 拒并提示拆命令/声明，`advisory` 记提示；覆盖常见 shell 写操作；非图灵完备 shell，不承诺 100% 静态证明。
- 五上限在 `autonomy`（`max_files=12`/`max_loc=400`、`task_total_files=40`/`task_total_loc=1200`、`max_scope_extensions=3`），`limits` 只收紧取 min。收紧至 0 非空批拒：`ReduceTo` 仅 `verbatim_fillable` 三条件（剩余文件 ≥1、已结算 LOC 未超、`max_files>=1`）满足时可照填，否则给摘要＋不可直接照填＋出路（结清 open 或真 `user_quote` 开新任务）。
- `task_id` 插件签发复用；`new_task_approved_by_user:true` 须 `user_quote` 过 `quote_verify` 原话核验（机械子串匹配，伪造拒「原话未在用户真实消息中找到」）；路径合法化后 `out_of_scope` 经 `reconcile_violations` 收敛 `resolved:true`。
- `begin_write_batch` 硬闸（`estimated_files >= paths.len()`、scope 内、双上限、未结清 `task_total_exceeded` 拒开新批）＋`purpose`（`task_product` 默认/`refactor`/`cleanup`/`bugfix`）与 `autonomy.cleanup/refactor/bugfix` 三开关：`false` 时对应 `purpose` 拒自动继续需确认，`true` 允许按 A/B 继续；批后跑测试并 `record_scope_evidence`：`user_waived_test` 仅 `purpose=="task_product"` 且 `user_quote` 过原话核验有效，B 级豁免拒，无 pass 未豁免返 `ok:false, requires_c_level:true`。
- 预算违规单源 `reconcile_violations`：`budget_used.task_total_*`＝settle 实际＋open 估计（`recompute_scope_budget`）；超 `task_total_*` 无真 `user_quote` 返 `ok:false, requires_c_level:true` 批保持 open 可重报，有真 `user_quote` 记 C 级确认并结算使 `task_total_exceeded` 转 `resolved:true`（`effective_scope_limits` 记确认超额不改 config）；`loc_deviation` 确认记 `resolved:true` 并在 `violations` 列出；`estimate_exceeded` 留 `resolved:false` 不进 Stop；`unbatched_write` 补开批合规结清才 `resolved`。
- 可逆性 `vcs_state`（`vcs_clean`/`backup_verified`/`unavailable`）与 `write_scope_enforce`：`advisory`（默认）Pre 不 `exit 2`、stdout 空，提醒走 `/steer` 与 UPS；`strict` 越界/未开批 Pre `exit 2`，Stop 仅对未解决 `out_of_scope`/`unbatched_write`/`task_total_exceeded` 拦一次（`strict_enforcement_active`）。这三类新建未解决项触发 `downgraded_advisory=true` 自降级后 Pre/Stop 均不 strict 阻断；恢复须 `declare_write_scope(restore_enforcement=true, user_quote=<真原话>)`（`unavailable` 安全降级优先）。

## 八 自然语言归纳（能力三）
- 长段/重复且有缺失需求先用 `record_task_induction` 交结构卡：`verbatim_items`（含 `duplicate_of`）、`explicit_constraints`、`inferred`（含 `basis`/`if_wrong`）、`missing`（含 `why_blocking`）、`tasks`（含 `acceptance`/`constraints`/`from`）、`excluded`、`dedupe_map`；显式约束、推断假设、缺失项分栏不混写。
- 六条规则中 N1—N4 为机械引用完整（违反拒绝）：N1 每个 `verbatim_item` 被某任务 `from` 引用或在 `excluded[]` 有理由；N2 `duplicate_of` 目标存在且 `dedupe_map` 无环；N3 每个 `explicit_constraints[].id` 至少被一个任务引用；N4 每个任务 `acceptance[]` 非空。
- N5 跨能力一致（违反拒绝）：`missing[]` 中 `why_blocking=true` 的项必须有对应 `G-*` 缺口码联动意图闸；N6 启发式警告（不拒绝）：两个任务 `acceptance` 完全相同判为重复，要求合并去重。
- 「用户明确不做」的项放 `excluded[]` 写 `reason`，不硬塞进 `tasks`；语义去重（两句是否同义）、限制是「必须/建议」、任务粒度划分由模型判断。
- 七栏卡承诺**结构不漏，不是语义正确**：N1 只保证已列原句有去处，单卡挡不住漏摘句；老板真实输入全集去向由第六节老板需求账本机械采集对账兜底，语义分类仍由模型申报审计。
- 治理开关 `governance_enabled=false` 时归纳工具/提醒按 L10 回退关闭；插件故障只记日志降级，绝不阻断交班/测量等核心路径。

## 九 持续指令（能力五）
- 续行看 resume_decision（优先级：本轮用户消息 > 持续指令 > handoff_intent > 保守默认），工作线允许域同文首。
- 用户明确「一直做／别停」类原话才 record_continuation_directive(action="grant")：source_quote 真实原话（≤500 字非空白，剔除 hook/steer/通知后先 normalize_ws ≥4 字大小写敏感机械整串子串匹配，未命中按 ;/；/。/换行分段、各非空段 ≥6 字见于真实消息（可跨消息不滤短段），preserved_verbatim/并行专项不分段；伪造拒 ok:false）；仅主会话（Pre tool_call_id 凭据查 wire 归属并锁内核销），goal_id 绑定目标、mode="until_done"、scope 非空合法、stop_conditions 含 goal_complete 与 quota_exhausted；撤销 action="revoke"（同验原话）置 status=revoked 保留 directive_id/source_quote，新窗口回保守确认。
- `user_message_authorizes_continue=true` 附 `user_continue_quote`（`basis=user_message` 优先）：因引用可能是较早原话超出窗口，仅验非空 ≤500 字结构，不强做原话子串核验以免误卡交班。
- 持续指令不覆盖「待用户拍板」事项（只停该事项请裁决）、权限/审批闸、硬禁止与不可逆确认；`continuation_enabled` 默认 true，`continuation_enabled=false` 隐藏工具并全回 2.8.0 保守行为。

## 十 过程真相可查（只读取证，零写入、不重放交接）
四个位置：①目标档案 `.lighthouse/goals/`（`goal_*.md`）②交接提示词、`.lighthouse/relay/*.md`（`audit_only` 只读审计）与历史日志 ③会话轨迹 `wire.jsonl` ④落盘产物；对应四个工具：`trace_archive`／`trace_relay`／`trace_wire`／`trace_artifacts`。
先查再答：问“之前怎么做的／上一窗口改过什么／窗口是否中断”时先调工具取证再答；查过仍不确定就问用户，不把“记不清”当历史已丢。
先定位再精读：按 `suggested_order`（上述①→④）用小预算分页＋`cursor` 续读（总返回 ≤20000 字符），`trace_artifacts` 的 `paths` >200 会被拒，不存在整文件读取入参。
压缩后先复核：`found=false` 仅表示当前查询条件下未命中证据，不等于历史已被抹除；`trace_wire` 的 `interrupted` 按末行 JSON 与 `prompt.completed.reason` 两条机械规则给出，运行中会话结合 mtime 交叉核对。
- `trace_enabled=false` 时隐藏 4 个 trace 工具并拒调用（按未知工具返回），同时 L15 `post_compact_verify` 直接 Skip（0 GET/0 POST、不写去重标记）；`context_switch` 换窗提醒不受 `trace_enabled` 影响照常工作。
