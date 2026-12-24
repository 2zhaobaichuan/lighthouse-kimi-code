//! Shared governance reminder copy (single source of truth for hook and prompt texts).

pub const INTENT_GATE_REMINDER: &str = "意图闸提醒：用户表达可能不完整/有省略。先理解并对抗式审查补全用户真实意图（保留原话约束、不违背原意、推断标假设）；默认简要给出补全版请用户确认是否是其真实要求（缺口码 G-CONFIRM）。若用户已要求不暂停/不喜欢暂停，或缺口仅属非关键细节，则标假设后直接按补全版继续。补全不得与原要求对抗；原命令本身有错误/冲突/越权必须停下询问。判定用 record_intent_review。改代码先声明 write_scope（覆盖任务直接相关代码范围），在 scope 内主动自动清理代码山/重构劣质过时实现/修 bug 不逐项问；每批 begin_write_batch 并跑测试 record_scope_evidence 结清。";

pub const INTENT_MISSING_REMINDER: &str = "未过意图闸：本会话尚无有效 record_intent_review 结果。请先按意图闸规则做补全评审（补全确认用 G-CONFIRM）；原命令错误/冲突/越权必须停下。";

pub const INDUCTION_REMINDER: &str = "长需求：先归纳（去重／分离显式·推断·缺失／列任务+完成判据），再用 `record_task_induction` 落库";

pub const INDUCTION_FAILED_REMINDER: &str = "本回合 record_task_induction 返回 ok:false 且尚未修正：请修正归纳的引用完整性/环/acceptance 后重新落库。";

pub const SWITCH_TOOL_DESC: &str = "执行灯塔协议主动交班：组装「接力包」（工作线与接管意图 + 所需能力 + 用户长期指令 + 上一窗口交接），写交接记录/文件、复制到剪贴板，并按 launch=api|cli|none 创建接力会话/窗口或只留给手动。**仅主会话可用（2.4 子代理隔离）**：本会话有子代理运行、或调用来源不是主会话时，直接拒绝；子代理不得交班，请把结论返回主会话，由主会话决定。`work_line` 只定动作允许域（`toolchain` 不写小说正文、`maintenance` 只整理档案）；新窗口是否直接续行由插件生成的 `resume_decision` 统一判定，续行优先级＝本轮用户消息授权 > 生效持续指令 > `handoff_intent` > 保守默认：有生效持续指令（`basis=directive`）或本轮明确授权继续（`user_message_authorizes_continue=true`，`basis=user_message`）或满足 `production`+`continue` 时 `proceed=true`，新窗口完成验签与确认后直接按「五、上一窗口交接」下一步开工、不问「还有没有其他需求」；不满足时回保守默认 `basis=default_ask`、`proceed=false`（先验签、汇报、向用户确认后执行，是保守确认而非绝对禁止）。缺「所需能力」或「用户长期指令」时默认拒绝；必须显式 `allow_missing_context=true` 才能继续（新窗口会看到 ⚠ 并先确认）。`session_id` 必传；显式 id 不存在会报错，不会回退到 current。`dry_run=true` 校验预览不建窗。";

pub const SWITCH_WORK_LINE_DESC: &str = "本轮工作线 `work_line`：只定动作允许域（`toolchain` 不写小说正文、`maintenance` 只整理档案），续行由插件 `resume_decision` 统一判定，`work_line` 本身不按值反推 `await_user`。枚举：`production`＝项目生产（写正文/炼句/建库）；`toolchain`＝技能/插件/脚本改进（不写小说正文）；`maintenance`＝档案维护整理；`research`＝只读调研；`mixed`＝同窗内多线。缺省时读档案「当前工作线」，仍无＝`unknown` 并写警告；未开 `relay_require_work_line` 时不硬拦交班，但续行按 `resume_decision` 保守默认 `default_ask` 处理。";

pub const SWITCH_HANDOFF_INTENT_DESC: &str = "接管意图 `handoff_intent`（`work_line` 只定允许域）：`continue`＝表示希望续行（实际是否直接开工看插件 `resume_decision`：有 `directive`/`user_message` 授权或 `production`+`continue` 即 `proceed=true`）；`await_user`＝表示希望先汇报等用户指令（无更高优先级本轮用户消息授权或生效持续指令冲突时按保守规则处理，非绝对禁止）；`await_decision`＝等用户拍板具体事项；`closed`＝本轮结束。优先级：本轮用户消息授权 > 生效持续指令 > `handoff_intent` > 保守默认（缺省或未知时保守按 `default_ask` 先验签汇报确认）。";

pub const SWITCH_ALLOW_OVERSIZE_DESC: &str = "体量闸（分档预算）放行：`.lighthouse/goals/` 目标档案 ≤12,000 为 ok、`>16,000` 为 err；非目标 `接手必读` ≤8,000 为 ok、`>14,000` 为 err；看板 `>10,000` 为 err、接力包 `>16,000` 为 err。超 err 默认拒绝交班，确实必须超长时传 true 并在交接词里写明原因。";

pub const RELAY_CTX_HINT: &str = "把 sections.capabilities 与 sections.user_directives 原样传给 request_window_switch；传 work_line（production/toolchain/maintenance/research/mixed）与 handoff_intent（continue/await_user/await_decision/closed）。work_line 只定允许域（toolchain 不写小说正文），是否直接开工看插件 resume_decision（优先级：本轮用户消息授权 > 生效持续指令 > handoff_intent > 保守默认 default_ask）：proceed=true 直接按「五、上一窗口交接」下一步开工，proceed=false 先验签汇报确认后执行。缺失能力/指令先补录或确认不要默认编造。available 只是本机清单不代表本会话已加载；新窗口仍需逐项确认。灯塔插件本身强制加载，不需要列入。sizes 是三份必读文件的体量分级（ok/warn/err）：目标档案与非目标接手必读按 sizes.archive.budget 分档预算，err 项交班前必须先按 sizes.advice 瘦身，否则 request_window_switch 会拒绝。";

pub const CONTINUATION_TOOL_DESC: &str = "登记或撤销目标级持续指令（L14 能力五）：grant 写入 state.goals[goal_id].continuation，revoke 置 status=revoked 并保留原 directive_id 与 source_quote。仅主会话可调（2.4 子代理隔离）；goal_id 必须等于当前会话绑定目标且存在于 state.goals；source_quote（grant/revoke 均必填、非空白且 UTF-16 ≤500 字）经 quote_verify 对真实用户消息（turn.prompt 与 origin.kind=user 的 turn.steer 真人插话、skill_activation 用户斜杠唤起（trigger=user-slash）的 display_text 或 args 用户参数；剔除 hook、<skill-loaded> 技能正文、系统 steer/接力/通知等非真人文本）做纯机械子串原话核验，未找到或引用非真人消息返回拒绝且不写 state；不做自然语言语义分类；grant 另必填 mode=\"until_done\"、非空合法 scope 子集（production/toolchain/maintenance/research/mixed）、stop_conditions（封闭枚举且须同时含 goal_complete 与 quota_exhausted）。每次成功写入在 .lighthouse/governance 写全文审计并返回 audit_file；业务拒绝返回 ok:false、status:rejected。受 config continuation_enabled 开关门控（默认 true，关闭时不注册且按未知工具拒绝）。";

pub const CONTINUATION_SOURCE_QUOTE_DESC: &str = "用户原话引用：grant 与 revoke 均必填，非空白且 UTF-16 ≤500 字；经 quote_verify 对真实用户消息（turn.prompt、origin.kind=user 的 turn.steer、skill_activation 用户斜杠唤起（trigger=user-slash）的 display_text 或 args 用户参数）做纯机械子串核验（剔除 hook、<skill-loaded> 正文、系统 steer/接力/通知等非真人文本），不做自然语言语义分类；未在用户真实消息中找到则返回拒绝。";
