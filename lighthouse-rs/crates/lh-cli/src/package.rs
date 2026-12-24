//! Windows candidate bundle builder: 2 native executables plus 8 text/json files,
//! `SYSTEM.md` assembled from clean `SYSTEM_BASE_TEMPLATE` plus five capability sections
//! (with shared reminder copy), single-source anchor edits for docs, `audit-no-node` 7/7.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::audit_no_node::{audit_no_node, contains_word_node_ci};
use crate::sha256::sha256_hex;

pub const PACKAGE_FILES: [&str; 10] = [
    "assets/接手必读模板.md",
    "bin/lighthouse-mcp.exe",
    "bin/lighthouse-tool.exe",
    "commands/init.md",
    "commands/selftest.md",
    "commands/status.md",
    "kimi.plugin.json",
    "README.md",
    "skills/lighthouse-protocol/SKILL.md",
    "SYSTEM.md",
];

pub const SECTION_TITLES: [&str; 5] = [
    "## 六 意图闸（能力一）",
    "## 七 写集与自动清理（能力二）",
    "## 八 自然语言归纳（能力三）",
    "## 九 持续指令（能力五）",
    "## 十 过程真相可查（只读取证，零写入、不重放交接）",
];

pub const SECTION_BUDGETS: [usize; 5] = [20, 16, 12, 8, 8];
pub const SYSTEM_MAX_BYTES: usize = 32_768;
pub const SYSTEM_MAX_ADDED_LINES: usize = 64;

const MANIFEST_DESCRIPTION: &str = "灯塔协议 3.0（Rust 原生实现）：目标接力、嵌套目标迁移、意图与写集治理、过程真相可查、持续指令与自动续行。助手、钩子与自检全部内置为原生可执行文件，无需外部脚本运行时。";

const MANIFEST_SHORT_DESCRIPTION: &str =
    "灯塔协议 3.0（Rust 原生版）：目标接力、意图与写集治理、过程真相与持续指令";

const MANIFEST_LONG_DESCRIPTION: &str = "灯塔协议 3.0（Rust 原生版）：目标档案与接力、嵌套项目根安全迁移、目标身份与人工接力绑定、意图闸与写集治理、归纳结构校验、过程真相只读取证与持续指令自动续行。助手、生命周期钩子与自检全部内置为原生可执行文件（2 个可执行文件、默认 17 个 MCP 工具、11 个钩子通道含 PreToolUse 写集与硬禁止拦截），包自包含无需外部脚本运行时。三项能力开关 governance_enabled、trace_enabled、continuation_enabled 默认开启，关闭即分别回到对应前序行为。提供 deploy 整包升级（先备份、自检失败自动还原）与 rollback 整包还原（先导出 state v4 字段再逐文件核 sha 还原）。仅支持 Windows。";

pub const SYSTEM_BASE_TEMPLATE: &str = include_str!("../assets/SYSTEM.base.md");

pub const SEC_INTENT: &str = r#"## 六 意图闸（能力一）
- `classification`：`complete`/`material_gap`/`error`/`conflict`/`overreach` 5 枚举；`gate` 出参 `complete|ask|self_fill_continue|hard_stop|off`。模型经 `record_intent_review` 声明，插件不做 NL 分类/关键词猜缺口，未声明按 `complete`。
- 真实用户消息经 UPS stdout 注入固定提醒（下接常量原文）：剔除 `is_steer:true` 与 `【灯塔自动提醒 · 非用户输入】`、`<hook_result`、`<notification`；`self_fill` 注入、`off` 不注入，无会话级限流字段。
- 6 封闭缺口码：普通码 `G-TARGET`（产出物不明）、`G-SCOPE`（写入位置不明）；`G-CONFIRM`（补全待确认）不占普通码 `intent_gate_ask_budget` 预算；`G-IRREV`＝不可逆删除/清空重要数据、外部推送/发布/上传、花钱、凭据越权写入、正式接入或不可轻易回滚系统变更（普通源码/文档编辑不算 `G-IRREV`）；及 `G-CONFLICT`、`G-PERM`。
- `G-CONFIRM` 真值表：入 `material_gap`；`decision=ask` 允许（混普通码各算预算、混三码优先）；`decision=continue` 在 `self_fill` 允许（须 `assumptions` 非空含 `basis`/`impact_if_wrong`）、在 `ask` 拒并给 `must_ask_before`；`decision=stop` 允许。纯 `complete` 拒 `ask`，`complete+continue` 允许。
- 有效模式＝会话 `intent.mode`（合法优先）→ `config.intent_gate`（`ask`/`self_fill`/`off`），无 `scope` 劫持。`mode_action` 双向切 `self_fill`/`ask`；`scope`（session/global）仅随 `mode_action` 生效（单传拒，缺省取 `intent_gate_scope_default`）；须 `source_quote` ≤500 字非空白过原话核验＋`assert_main_caller`（截断名归一），`session_id` 归属一致。
- `off` 只写审计返 `gate:"off"`，不改 state/config、忽略模式改写（仅用户改 config 或明确要求开关 `off`）。`classification` 为 `error`/`conflict`/`overreach` 只能 `stop`；三码 `G-IRREV`/`G-CONFLICT`/`G-PERM` 不得 `continue`（只能 `ask`/`stop`）；`hard_stop` 永不被 `self_fill` 覆盖。
- 普通码 `G-TARGET`/`G-SCOPE` 按码计数（`intent_gate_ask_budget` 默认 3 仅配置给）；`ask` 下 `material_gap+continue` 拒，预算用尽连 `ask` 也拒只剩 `stop`；`complete` 不得 `ask`。
- 非实质缺口填 `assumptions[]`（含 `basis`/`impact_if_wrong`）选安全默认不打断；`explicit_constraints` 被 `tasks[].constraints` 引用且 `preserved_verbatim` 每条 `verbatim` trim 非空白、为真实用户消息连续子串（拒空串/跨段拼接），`decision=continue` 不吞原要求。
- `hard_stop` 每 prompt 至多 `exit 2` 一次（`stop_blocked_once` 防循环、新 prompt 复位）；未过闸缺 `intent`/`induction_failed` 不在 Stop 输出，改在下一次 UPS 补投（`intent_missing_notified` 仅输出时置位，`self_fill`/`off` 不发缺闸催促、`off` 不关归纳提醒）；提醒只走 UPS stdout，Pre/Post 无死 stdout，Post/compact 活提醒走 `/steer`。
- `governance_enabled=false` 治理回退（不动核心交班）。写入顺序：锁内重校验→审计→config（如需，快照失败回滚）→state；审计只证调用记录，不证明 state/config 已提交。"#;

pub const SEC_SCOPE: &str = r#"## 七 写集与自动清理（能力二）
- 三级授权：A 局部（任务产物本身，在 `write_scope` 内）；B 直接相关（编译错/调用点/同模块测试，在 scope 内或经 `declare_write_scope` 的 `extend_of` 追加）；C 跨出（其余改动须问用户）。`write_scope` 为路径前缀集合，未声明＝空集（仅显式任务产物 A 级）。
- 正面自动清理：先 `declare_write_scope` 声明直接相关范围（勿只列单文件）；scope 内主动自动清理代码山/死代码、自动重构过时劣质实现、顺手修 bug 不问；批前 `begin_write_batch`、批后测试并 `record_scope_evidence`；跨出 scope 或命中 C 级才问。
- `extend_of` 不宽于原声明（文件取目录、目录取本身）且必填 `reason`。六类硬禁止：破坏性、外部副作用（推送/发布/上传）、正式接入、凭据、用户决策物（冻结文件/档案/报告）、依赖变更（加包/lockfile）；任务本身授权硬禁止项也不降级，仍走 C 级明示授权（不扩大范围）。
- `deny_actions` 默认 6 类：`git_push`/`publish`/`reset_hard`/`credential_write`/`dependency_change`/`delete_non_temp`，PreToolUse 命中 `exit 2`；按命令段引号感知解析（跳过 `cd`/`VAR=val`/`-C`/`-c`，`echo` 引号文本不误拦）；`deny_action:*` 已拦截项记 `resolved:true`，不进阻断池、不触发 Stop 拦截或自降级。
- 凭据与删除：`credential_write` 只判写（`.env`/`.env.*`/`id_rsa`/`id_ed25519`/凭据 token 文件，`id_rsa.pub` 与只读 `cat`/`grep`/`ls` 不判）；`delete_non_temp` 拦非临时文件删除（`rm`/`del`/`Remove-Item` 等），豁免须当批 `begin_write_batch` 列出目标且 `delete_confirmation_quote` 过原话核验，临时目录/`.tmp` 不拦。
- Bash 写目标：`>`/`tee`/`cp`/`mv`/`sed -i` 写目标按 `Write` 同规则查 scope 并计 Post `actual_paths`；`strict` 下 `has_unparsed_write_like` 拒并提示拆命令/声明，`advisory` 记提示；覆盖常见 shell 写操作，非图灵完备 shell 100% 静态证明。
- 五上限在 `autonomy`（`max_files=12`/`max_loc=400`、`task_total_files=40`/`task_total_loc=1200`、`max_scope_extensions=3`），`limits` 只收紧取 min。收紧至 0 非空批拒：`ReduceTo` 仅 `verbatim_fillable` 三条件（剩余文件 ≥1、已结算 LOC 未超、`max_files>=1`）满足时可照填，否则给摘要＋不可直接照填＋出路（结清 open 或真 `user_quote` 开新任务）。
- `task_id` 插件签发复用；`new_task_approved_by_user:true` 须 `user_quote` 过 `quote_verify` 原话核验（机械子串匹配，伪造拒「原话未在用户真实消息中找到」）；路径合法化后 `out_of_scope` 经 `reconcile_violations` 收敛 `resolved:true`。
- `begin_write_batch` 硬闸（`estimated_files >= paths.len()`、scope 内、双上限、未结清 `task_total_exceeded` 拒开新批）＋`purpose`（`task_product` 默认/`refactor`/`cleanup`/`bugfix`）与 `autonomy.cleanup/refactor/bugfix` 三开关：`false` 时对应 `purpose` 拒自动继续需确认，`true` 允许按 A/B 继续；批后跑测试并 `record_scope_evidence`：`user_waived_test` 仅 `purpose=="task_product"` 且 `user_quote` 过原话核验有效，B 级豁免拒，无 pass 未豁免返 `ok:false, requires_c_level:true`。
- 预算违规单源 `reconcile_violations`：`budget_used.task_total_*`＝settle 实际＋open 估计（`recompute_scope_budget`）；超 `task_total_*` 无真 `user_quote` 返 `ok:false, requires_c_level:true` 批保持 open 可重报，有真 `user_quote` 记 C 级确认并结算使 `task_total_exceeded` 转 `resolved:true`（`effective_scope_limits` 记确认超额不改 config）；`loc_deviation` 确认记 `resolved:true` 并在 `violations` 列出；`estimate_exceeded` 留 `resolved:false` 不进 Stop；`unbatched_write` 补开批合规结清才 `resolved`。
- 可逆性 `vcs_state`（`vcs_clean`/`backup_verified`/`unavailable`）与 `write_scope_enforce`：`advisory`（默认）Pre 不 `exit 2`、stdout 空，提醒走 `/steer` 与 UPS；`strict` 越界/未开批 Pre `exit 2`，Stop 仅对未解决 `out_of_scope`/`unbatched_write`/`task_total_exceeded` 拦一次（`strict_enforcement_active`）。这三类新建未解决项触发 `downgraded_advisory=true` 自降级后 Pre/Stop 均不 strict 阻断；恢复须 `declare_write_scope(restore_enforcement=true, user_quote=<真原话>)`（`unavailable` 安全降级优先）。"#;

pub const SEC_INDUCTION: &str = r#"## 八 自然语言归纳（能力三）
- 长段/重复且有缺失需求先用 `record_task_induction` 交结构卡：`verbatim_items`（含 `duplicate_of`）、`explicit_constraints`、`inferred`（含 `basis`/`if_wrong`）、`missing`（含 `why_blocking`）、`tasks`（含 `acceptance`/`constraints`/`from`）、`excluded`、`dedupe_map`；显式约束、推断假设、缺失项分栏不混写。
- 六条规则中 N1—N4 为机械引用完整（违反拒绝）：N1 每个 `verbatim_item` 被某任务 `from` 引用或在 `excluded[]` 有理由；N2 `duplicate_of` 目标存在且 `dedupe_map` 无环；N3 每个 `explicit_constraints[].id` 至少被一个任务引用；N4 每个任务 `acceptance[]` 非空。
- N5 跨能力一致（违反拒绝）：`missing[]` 中 `why_blocking=true` 的项必须有对应 `G-*` 缺口码联动意图闸；N6 启发式警告（不拒绝）：两个任务 `acceptance` 完全相同判为重复，要求合并去重。
- 「用户明确不做」的项放 `excluded[]` 写 `reason`，不硬塞进 `tasks`；语义去重（两句是否同义）、限制是「必须/建议」、任务粒度划分由模型判断。
- 插件承诺是**结构不漏，不是语义正确**：N1 只保证已列出的原句有去处，挡不住「用户说了但没提取进 `verbatim_items` 的句子」，后者由独立对抗审查抽样承担。
- 治理开关 `governance_enabled=false` 时归纳工具/提醒按 L10 回退关闭；插件故障只记日志降级，绝不阻断交班/测量等核心路径。"#;

pub const SEC_CONTINUATION: &str = r#"## 九 持续指令（能力五）
- 工作线（`work_line`）只定允许域（`toolchain` 不写小说正文、`maintenance` 只整理档案），续行看插件 `resume_decision`（优先级：本轮用户消息 > 持续指令 > `handoff_intent` > 保守默认）。
- 用户明确「一直做／别停」类原话才 `record_continuation_directive(action="grant")`：`source_quote` 真实用户原话（非空白 ≤500 字，经 `quote_verify` 纯机械子串原话核验、剔除 hook/steer/通知，伪造拒 `ok:false`/`status:rejected`，不做语义分类）；仅主会话（`assert_main_caller` 截断名归一），`goal_id` 绑定目标、`mode="until_done"`、`scope` 非空合法、`stop_conditions` 含 `goal_complete` 与 `quota_exhausted`；撤销用 `action="revoke"`（同样验原话）置 `status=revoked` 保留 `directive_id`/`source_quote`，新窗口回保守确认。
- `user_message_authorizes_continue=true` 附 `user_continue_quote`（`basis=user_message` 优先）：因引用可能是较早原话超出窗口，仅验非空 ≤500 字结构，不强做原话子串核验以免误卡交班。
- 持续指令不覆盖「待用户拍板」事项（只停该事项请裁决）、权限/审批闸、硬禁止与不可逆确认；`continuation_enabled` 默认 true，`continuation_enabled=false` 隐藏工具并全回 2.8.0 保守行为。"#;

pub const SEC_TRACE: &str = r#"## 十 过程真相可查（只读取证，零写入、不重放交接）
四个位置：①目标档案 `.lighthouse/goals/`（`goal_*.md`）②交接提示词、`.lighthouse/relay/*.md`（`audit_only` 只读审计）与历史日志 ③会话轨迹 `wire.jsonl` ④落盘产物；对应四个工具：`trace_archive`／`trace_relay`／`trace_wire`／`trace_artifacts`。
先查再答：问“之前怎么做的／上一窗口改过什么／窗口是否中断”时先调工具取证再答；查过仍不确定就问用户，不把“记不清”当历史已丢。
先定位再精读：按 `suggested_order`（档案 → 交接/接力 → 轨迹 → 产物）用小预算分页＋`cursor` 续读（总返回 ≤20000 字符），`trace_artifacts` 的 `paths` >200 会被拒，不存在整文件读取入参。
压缩后先复核：`found=false` 仅表示当前查询条件下未命中证据，不等于历史已被抹除；`trace_wire` 的 `interrupted` 按末行 JSON 与 `prompt.completed.reason` 两条机械规则给出，运行中会话结合 mtime 交叉核对。
- `trace_enabled=false` 时隐藏 4 个 trace 工具并拒调用（按未知工具返回），同时 L15 `post_compact_verify` 直接 Skip（0 GET/0 POST、不写去重标记）；`context_switch` 换窗提醒不受 `trace_enabled` 影响照常工作。"#;

pub const README_EDITS: [(&str, &str); 14] = [
    (
        "三层功能，一个插件，助手代码**完全内置**（不需要用户额外安装任何程序，只需要本机有 Node.js ≥ 18）。",
        "三层功能，一个插件，助手代码、生命周期钩子与自检全部内置为 **Rust 原生可执行文件**（Windows 包自包含，无需安装外部脚本运行时）。",
    ),
    (
        "- **复工判定**：工作线不是 production 或接管意图不是 continue → 只验签、汇报、问用户；缺字段同样等待用户，不得顺推项目生产；",
        "- **复工判定**：按插件生成的 `resume_decision` 执行（本轮用户消息授权 > 生效持续指令 > `handoff_intent` > 保守默认 `default_ask`）：`proceed=true`（directive/user_message/production+continue）时验签确认后直接按「五」开工；`proceed=false` 时先验签汇报确认；`work_line` 只定允许域（`toolchain` 不写小说正文），待拍板/权限/硬禁止照常停；",
    ),
    (
        "## MCP 工具一览",
        "## MCP 工具一览\n\n默认（`governance_enabled`／`trace_enabled`／`continuation_enabled` 全为 `true`）共 **17** 个工具：基础 6＋治理 6＋过程真相 4＋持续指令 1。",
    ),
    (
        "| `request_window_switch` | 目标化交班：handoff_prompt、session_id、goal_id/goal_title/goal_objective/goal_archive、work_line/handoff_intent、changed_scope/next_action/do_not、能力/用户指令、体量/缺失豁免与 dry_run；仅主会话 |",
        "| `request_window_switch` | 目标化交班：handoff_prompt、session_id、goal_id/goal_title/goal_objective/goal_archive、work_line/handoff_intent、changed_scope/next_action/do_not、能力/用户指令、体量/缺失豁免与 dry_run；仅主会话 |\n| `record_intent_review` | ICG 意图闸（6 缺口码含 `G-CONFIRM`，`mode_action` 双向切换与原话/主会话核验，按码预算与 `G-IRREV` 收窄） |\n| `declare_write_scope` | 写集声明与经 `extend_of` 追加（`limits` 只收紧、`restore_enforcement`、`new_task_approved_by_user` 配 `user_quote` 原话核验） |\n| `begin_write_batch` | 写前批预算硬闸（scope 路径、五上限、`purpose`/`autonomy` 联动、`delete_confirmation_quote`） |\n| `record_scope_evidence` | 批次证据与实际回填 `budget_used`、`user_waived_test` 限 `task_product`＋原话核验、违规 `resolved` 如实回传 |\n| `record_task_induction` | 归纳结构卡 N1–N6 校验（N1–N5 拒绝、N6 警告）与审计 |\n| `get_governance_state` | 只读治理状态视图（意图/写集/归纳状态、`continuation` 块、审计索引） |\n| `trace_archive` | 目标档案四节原文有界分段（`cursor`/`max_chars`；只读不做摘要） |\n| `trace_relay` | 交接提示词、`.lighthouse/relay` 审计记录、历史日志有界分页检索（只读不重放） |\n| `trace_wire` | 会话 `wire.jsonl` 有界检索与中断判定（无整文件读取入参；只读） |\n| `trace_artifacts` | 落盘产物存在性/大小/mtime/`sha256` 核验（`paths` ≤200；只读） |\n| `record_continuation_directive` | 登记/撤销目标级持续指令（仅主会话、goal 绑定、`source_quote` 原话机械核验、审计失败即拒） |\n\nL14 兼容面：`request_window_switch` 另收可选 `user_message_authorizes_continue`／`user_continue_quote` 并返回 `resume_decision`；`get_context_status`／`get_relay_context`／`get_governance_state` 顶层含 `continuation` 块（无指令或关开关时为 `null`）。\n- 原话核验与信任边界：`source_quote`／`user_quote`／`preserved_verbatim`／`mode_action` 的 `source_quote` 只读 `main/wire.jsonl` 中真实用户消息（`turn.prompt` 与 `origin.kind=user` 的 `turn.steer`、非 model-tool 的 `skill_activation` 之 `display_text` 或 `trigger=user-slash` 的 `args` 用户参数）并逐块剔除 hook、技能正文、系统 steer、接力与通知文本，做纯字符串子串匹配、不做自然语言语义分类；与本地 state/config 处于同一文件系统信任边界（防护工具入参层编造授权，不声称防直接改文件者篡改）。`user_continue_quote` 仅做非空 ≤500 字结构校验，避免较早原话误卡正常交班。\n- 违规生命周期与预算：`budget_used` ＝已结清实际＋open 估计（settle 用实际替换估计）；`out_of_scope`/`unbatched_write`/`task_total_exceeded` 可经合法化或结清收敛 `resolved:true`；`deny_action:*` 已拦截未执行项与结算确认的 `loc_deviation` 记 `resolved:true` 不进 Stop/自降级；`estimate_exceeded` 仅状态记录不阻断；`downgraded_advisory` 自降级后 Pre/Stop 不再 strict 阻断，恢复需 `restore_enforcement`＋真 `user_quote` 且 `vcs_state=unavailable` 时安全降级优先。\n- 体量分档预算：`.lighthouse/goals/` 目标档案 ok ≤12,000、warn 上限 16,000（>16,000 为 err）；非目标接手必读 ok ≤8,000、warn 上限 14,000；看板 6,000/10,000、接力包 8,000/16,000；目标档案 warn/err 按 `sizes.advice` 的最大章节与精确差值瘦身，仅进度日志 >6 条才建议移入历史日志。",
    ),
    (
        "  - `model_limit=null` 自动；`log_max_bytes=2MB` / `log_keep=3`；`api_timeout_ms=6000` / `api_attempts=2`。",
        "  - `model_limit=null` 自动；`log_max_bytes=2MB` / `log_keep=3`；`api_timeout_ms=6000` / `api_attempts=2`。\n  - 扩展与治理开关（默认均 `true`）：`governance_enabled=false` 关闭 6 个治理工具与治理 hook 分支；`trace_enabled=false` 隐藏 4 个 `trace_*` 工具且 L15 压缩后核验 `/steer` 也不发（`context_switch` 换窗提醒不受影响）；`continuation_enabled=false` 隐藏 `record_continuation_directive` 并停用续行采纳。\n  - `intent_gate=ask|self_fill|off`（默认 `ask`）：6 码中 `G-TARGET`/`G-SCOPE` 普通码按码预算 `intent_gate_ask_budget`（默认 3）计数，`G-CONFIRM` 不占该预算，`mode_action` 作用域省略时取 `intent_gate_scope_default`；`write_scope_enforce=advisory|strict`（默认 `advisory`）。\n  - `deny_actions` 默认 6 类（含 `delete_non_temp`；`credential_write` 只拦写不拦只读且覆盖 `.env.*`；Bash 加依赖命令命中 `dependency_change`；常见 Bash 写目标纳入写集扫描，非图灵完备 shell 语法的 100% 静态证明）；`autonomy` 五项上限及 `autonomy.cleanup/refactor/bugfix` 三开关真实门控 `begin_write_batch.purpose`（为 `false` 时对应目的批次需用户确认）。",
    ),
    (
        "- 提醒没出现：确认 Node ≥18 在 PATH；看 heartbeat/guard error；unknown_limit 时设置 model_limit。",
        "- 提醒没出现：确认插件在面板启用且已重载进程、`bin/lighthouse-tool.exe` 存在；看 `heartbeat`/guard error 日志；`unknown_limit` 时设置 `model_limit`。",
    ),
    (
        "- 性能：2.5 实测 MCP 冷启动+initialize 约 76–81ms。API 重试等待为异步，不阻塞其他 MCP 请求；会话目录有正向缓存，显式停用/排除目录跳过周期测量。若仍慢，重点看 API 超时/重试与每次 PostToolUse 的 Node 钩子进程，而非 MCP initialize。",
        "- 性能：原生可执行直接拉起；API 请求不阻塞其他 MCP 请求的 `ping` 处理；会话目录有正向缓存，显式停用/排除目录跳过周期测量。若仍慢，重点看 API 超时/重试与 `PostToolUse` 钩子耗时，而非 `initialize` 冷启动。",
    ),
    (
        "- 自检：`node ~/.kimi-code/plugins/managed/lighthouse/assistant/selftest.mjs`。2.8.0 工作副本基线为 275 项通过，覆盖嵌套根事故的嵌套项目根、有效模型 dry-run、失败身份回滚、部分创建保留、人工目标绑定、主会话凭据落盘竞态与剪贴板真实回执；历史 2.7.1 基线为 208 项。",
        "- 自检：`\"$HOME/.kimi-code/plugins/managed/lighthouse/bin/lighthouse-tool.exe\" selftest`（临时环境原生全量回归：账 A 274 项对应 275 次执行口径＋R 账 28 项＝302 PASS；`--real` 对真实环境做独立少量只读体检，常规 4 项、范围 2–6 项，不跑账 A/R 全量回归）。",
    ),
    (
        "## 故障排查",
        "## 原生包升级与回滚\n\n- 升级：`lighthouse-tool.exe deploy --from <候选包目录> --backup-to <备份目录> [--target <目标插件目录>] [--json]`。先把原目标整目录逐字节备份到 `<备份目录>/payload` 并写带 sha256 的 `backup-manifest.json`，再同卷替换目标内容；随后对目标跑 `audit-no-node`（7 项）、按 manifest 拉起 MCP 做 `initialize`＋`tools/list` 冒烟、跑目标内 `lighthouse-tool.exe selftest`——任一步失败自动从 `payload` 整目录还原并逐文件核 sha（回执 `rolled_back`/`restore_verified`）。\n- 回滚：`lighthouse-tool.exe rollback --from <备份目录> [--target <目标插件目录>] [--export-dir <v4导出目录>] [--json]`。还原前先只读检查 state：只要含任一 v4 字段（含 `goals[].continuation`，与 `version` 数字无关）就先把导出写入 `state-v4-fields-<ts>.json`；随后把目标恢复为 `payload` 精确文件树并核对 sha。`--target` 省略时取备份记录的源目标，显式给时必须与备份源目标一致。两个命令本身都不重启宿主，替换后需重载插件/重启宿主使进程加载新二进制；正式切换前按 D8 确认无进行中生产会话（或用户显式接受中断）。\n\n## 故障排查",
    ),
    (
        "## 结构\n\n```text\nkimi.plugin.json          # 插件清单（hooks / MCP / skills / commands / systemPrompt）\nSYSTEM.md                 # 第一层：注入每个窗口的强制协议（全局默认与显式排除）\nskills/lighthouse-protocol/   # 全量规程技能\ncommands/                 # /lighthouse:init、:status、:selftest\nhooks/context-guard.mjs   # 生命周期钩子（测量+提醒+压缩重置+会话注册）\nassistant/lib.mjs         # 核心库（测量缓存/状态锁/目标档案/接力包/API/日志轮转）\nassistant/mcp-server.mjs  # MCP 工具（6 个，含 adopt_handoff）\nassistant/selftest.mjs    # 自检脚本\nassets/接手必读模板.md     # 九段骨架模板\n```",
        "## 版本兼容\n\n- 发布形态为 **Windows bundle**（`interface.platforms=[\"windows\"]`）；`version` 与 `PLUGIN_VERSION`/`SERVER_VERSION` 单源一致（当前 `3.0`），原生实现与增量能力见本文件与 `SYSTEM.md`。\n- **自包含口径边界**：本包“无外部脚本依赖”仅指本插件包自包含——包内不含脚本源码文件或 `package.json`/`node_modules`、清单与命令体不调用外部脚本解释器、自检由原生可执行完成。宿主主程序 `kimi.exe` 自身对脚本命令的内置解释器兜底行为、以及 `plugins/managed/` 下其他插件各自的运行时依赖，均不属于本包自包含承诺的范围，也不因本包切换而改变。\n- 运行中的可执行文件不能用截断写覆盖升级（M00-D 实测报占用错误）；升级/回滚用上面的 `deploy`/`rollback` 走备份、重命名旁路、自检失败自动回滚；替换后需重载插件或重启宿主生效。\n\n## 结构\n\n```text\nkimi.plugin.json          # 插件清单（MCP 指 ./bin/lighthouse-mcp.exe，11 个 hook 指 .\\bin\\lighthouse-tool.exe）\nSYSTEM.md                 # 第一层：注入每个窗口的强制协议（含意图闸/写集/归纳/持续指令/过程真相增量）\nREADME.md                 # 人类文档（自包含说明、17 工具、升级与回滚说明）\nskills/lighthouse-protocol/   # 全量规程技能（SKILL.md）\ncommands/                 # /lighthouse:init、:status、:selftest（自检调 Rust CLI）\nassets/接手必读模板.md     # 九段骨架模板（与 init 内嵌模板一致）\nbin/lighthouse-mcp.exe     # MCP stdio 原生可执行（长驻，stdout 仅协议帧，默认 17 工具）\nbin/lighthouse-tool.exe    # hook 与 CLI 统一入口（10 个基础通道＋pre-tool-use 通道、9 个子命令含 hook）\n```",
    ),
    (
        "改的是技能/插件/脚本时填 `toolchain` + `await_user`，新窗口只验签、汇报、问用户「还有没有其他需求」，**不得**按档案「下一步」顺推项目生产。缺这两个字段时按 `await_user` 保守处理。",
        "`work_line` 只定动作允许域（`toolchain` 不写小说正文）；新窗口是否直接续行看插件生成的 `resume_decision`（本轮用户消息授权 > 生效持续指令 > `handoff_intent` > 保守默认）：`proceed=true` 时按「下一步」直接开工，`proceed=false`（`default_ask`）时先验签、汇报并确认。",
    ),
    (
        "- **子代理回合不提醒、不拦截（2.4）**：`SubagentStart`/`SubagentStop` 维护运行标记，有真实 agentId 时优先使用；子代理运行期间 Stop/压缩/PostToolUse 跳过。2.7.1 按终止证据自动回收 completed/cancelled/异常退出与缺失 Stop 的残留，真实运行仍阻断。",
        "- **子代理隔离边界（2.4 与工具治理）**：`SubagentStart`/`SubagentStop` 维护运行标记，有真实 agentId 优先；子代理回合不发换窗提醒、`Stop` 不做换窗拦截，交班/暂停/人工绑定工具仅主会话可调；**安全黑名单与写集治理对所有工具调用（含子代理）一律生效**，真实 PreToolUse/PostToolUse 不因运行中或残留子代理标记跳过 `deny_actions` 与写集审计（仅 L15 换窗提醒对真实活跃子代理按精确判据跳过）。2.7.1 按终止证据自动回收 completed/cancelled/异常退出与缺失 Stop 的残留。",
    ),
    (
        "缺省按 await_user；可用 `relay_require_work_line:true` 强制",
        concat!(
            "续行由 `resume_decision` 统一判定（缺省无授权时保守 `default_ask`）；`work_line` 只定允许域；可用 `relay_require_work_line:true` 强制",
            "\n\n- **L09 状态与交班合同边界**：dry-run 的 `last_user_prompt_at` 快照在状态锁内一致读取与写入；快照为 `0` 表示 dry-run 时尚无用户输入（2.8.0 行为对等的 0 哨兵边界：其后用户输入推进时间戳并改变正式文本时不按时间戳判 stale，非零快照则任何新消息均判 stale 拒绝），此为正式合同边界。`expected_current_handoff_id` 在同会话同目标复活后再次交班时强制必填且须等于当前 head、主动传入时必校验相等；非复活普通正式交班未传时不强制必填。"
        ),
    ),
    (
        "# 灯塔协议 · 换窗助手（Kimi Code 插件）2.8.0",
        "# Lighthouse 协议（灯塔协议）3.0 · 插件包说明",
    ),
];

pub const SKILL_EDITS: [(&str, &str); 9] = [
    (
        "改技能/插件时声明 `toolchain + await_user`；",
        "改技能/插件时 `work_line` 填 `toolchain`（只定允许域、不写小说正文；续行优先级：本轮用户消息授权 > 生效持续指令 > handoff_intent > 保守默认，看插件 `resume_decision` 的 `proceed` 决定直接开工还是先验签汇报确认）；",
    ),
    (
        "0. **复工判定（2.2 增，先做）**：读接力包「〇、本轮工作线与接管意图」。\n   - 工作线不是 `production`，或接管意图是 `await_user` / `await_decision` / `closed` → 只允许 ①验签 ②汇报上一窗口改了什么 ③问用户「还有没有其他需求」；**禁止**项目生产（写正文/炼句/建库/派写手），禁止按「档案下一步」顺推。\n   - 只有 `production` + `continue` 才可按交接词开工；缺字段按 `await_user` 处理。",
        "0. **复工判定**：优先看接力包「〇」里插件生成的 `resume_decision` 与「五、上一窗口交接」。\n   - `proceed=false`（如 `basis=default_ask`：无生效持续指令、未授权本轮继续且不满足 `production+continue`）→ 先完成 ①验签 ②汇报上一窗口改动 ③向用户询问确认下一步，得到明确同意或本轮用户已明确授权后再执行；缺字段按保守默认处理。`proceed=true`（`basis` 为 `directive`／`user_message`／`handoff_intent_production_continue`）→ 完成验签与接力包确认后直接按「五」下一步开工，不问「还有没有其他需求」；`work_line` 只定允许域（`toolchain` 不写小说正文），待拍板/权限审批/硬禁止/不可逆确认始终照常停。",
    ),
    (
        "**工具链改进线默认 `await_user`**（新窗口只汇报、问用户还有没有其他需求）；",
        "无生效持续指令且未传本轮继续授权时，非 production 线按 `default_ask` 保守停问；有生效持续指令或本轮授权时按插件 `resume_decision` 可直接 `continue`；",
    ),
    (
        "- 自检：`node ~/.kimi-code/plugins/managed/lighthouse/assistant/selftest.mjs`（临时环境全量回归）；`--real` 只读检查真实环境；`/lighthouse:selftest` 命令会调用它。2.8.0 工作副本验收基线为 275/275，含嵌套根事故的嵌套项目根、有效模型预检、失败回滚、人工目标绑定与真实剪贴板回执回归。",
        "- 自检：`\"$HOME/.kimi-code/plugins/managed/lighthouse/bin/lighthouse-tool.exe\" selftest`（临时环境全量回归：274 A＋28 R＝302 PASS；`--real` 对真实环境做独立少量只读体检，常规 4 项、范围 2–6 项，不跑账 A/R 全量回归）；`/lighthouse:selftest` 命令会调用它。覆盖 2.4 子代理隔离、2.8 嵌套项目根/有效模型/完整回滚/人工接力，以及 state v4、治理与 trace/持续指令开关回归。",
    ),
    (
        "- 需要 Node.js ≥ 18；`cli` 模式目前仅 Windows（其他平台会明确报错，请用 api/none）。",
        "- 本包为 Windows 原生可执行自包含包，无需外部脚本运行时；`cli` 模式目前仅 Windows（其他平台会明确报错，请用 `api`/`none`）。",
    ),
    (
        "- **钩子层**：`SubagentStart` / `SubagentStop` 维护运行标记，同时提供时优先记录真实 `agentId`；子代理运行期间，`Stop` 不拦截、不发换窗提醒，`PreCompact`/`PostCompact`/`PostToolUse` 跳过。子代理再也不会被\"上下文 50%\"提醒逼着交班。",
        "- **钩子层（2.4 与工具治理边界）**：`SubagentStart` / `SubagentStop` 维护运行标记，同时提供时优先记录真实 `agentId`；子代理运行期间不发换窗提醒、`Stop` 不做换窗拦截，`PreCompact`/`PostCompact` 保持隔离；**安全黑名单与写集治理对所有工具调用（含子代理）一律生效**，`pre-tool-use`/`post-tool-use` 不因运行中或残留子代理标记跳过 `deny_actions` 与写集审计（仅 L15 换窗 `/steer` 对真实活跃子代理按精确判据跳过）。",
    ),
    (
        "工作线/接管意图缺省不阻断（默认 `await_user` 保守处理）",
        "工作线/接管意图缺省不硬拦交班（续行由 `resume_decision` 判定，无授权时保守 `default_ask` 并写警告）",
    ),
    (
        "   - **体量闸（2.3）**：接手必读 ≤8,000／看板 ≤6,000／接力包 ≤8,000 字符为 ok；超 err（14,000／10,000／16,000）默认**拒绝交班**，确实必须超长才传 `allow_oversize=true` 并写明原因。",
        "   - **体量闸（分档预算）**：目标档案 ≤12,000／非目标接手必读 ≤8,000／看板 ≤6,000／接力包 ≤8,000 字符为 ok；err 上限分别为 16,000／14,000／10,000／16,000，超 err 默认**拒绝交班**（确须超长才传 `allow_oversize=true` 并写明原因）；目标档案 warn/err 按 `sizes.advice` 最大章节与精确差值瘦身，进度日志 >6 条才建议轮转历史日志。",
    ),
    (
        "- [ ] 体量在预算内（2.3）：档案 ≤8,000／看板 ≤6,000／接力包 ≤8,000 字符；日志只留最近 6 条",
        "- [ ] 体量在预算内：目标档案 ≤12,000（非目标接手必读 ≤8,000）／看板 ≤6,000／接力包 ≤8,000 字符为 ok；进度日志 >6 条时再轮转最老条目",
    ),
];

pub const INIT_EDITS: [(&str, &str); 1] = [(
    "**工具链改进线一律 `await_user`**——新窗口只汇报、问用户，不得按「下一步」开工。",
    "**工作线只定允许域**：`work_line` 填 production/toolchain/maintenance/research/mixed（`toolchain` 不写小说正文）；续行看插件 `resume_decision`（优先级：本轮用户消息授权 > 生效持续指令 > `handoff_intent` > 保守默认，无授权非 production+continue 时先验签、汇报、确认），并保留工作线/接管意图标签供插件解析。",
)];

pub const SELFTEST_MD_EDITS: [(&str, &str); 3] = [
    (
        "```bash\nnode ~/.kimi-code/plugins/managed/lighthouse/assistant/selftest.mjs\n```",
        "```bash\n\"$HOME/.kimi-code/plugins/managed/lighthouse/bin/lighthouse-tool.exe\" selftest\n```",
    ),
    (
        "- 若用户想看真实环境的只读体检：`node ~/.kimi-code/plugins/managed/lighthouse/assistant/selftest.mjs --real`（只读，不写状态）。",
        "- 若用户想看真实环境的只读体检：`\"$HOME/.kimi-code/plugins/managed/lighthouse/bin/lighthouse-tool.exe\" selftest --real`（只读，不写状态；独立少量真实环境检查项，常规 4 项、范围 2–6 项，不跑账 A/R 全量回归）。",
    ),
    (
        "- 默认在临时 `KIMI_CODE_HOME` 造夹具",
        "- Rust 原生自检共 302 项（账 A 274 项＋R 账 28 项）；`--real` 不跑上述全量账本，改为对真实环境做独立少量只读检查（常规 4 项、范围 2–6 项）；默认在临时 `KIMI_CODE_HOME` 造夹具",
    ),
];

const EXPECTED_HOOK_CHANNELS: [(&str, &str); 10] = [
    ("PostToolUse", "post-tool-use"),
    ("UserPromptSubmit", "user-prompt-submit"),
    ("SessionHeartbeat", "heartbeat"),
    ("Stop", "stop"),
    ("SessionStart", "session-start"),
    ("SessionEnd", "session-end"),
    ("SubagentStart", "subagent-start"),
    ("SubagentStop", "subagent-stop"),
    ("PreCompact", "pre-compact"),
    ("PostCompact", "post-compact"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageBuildReport {
    pub out_dir: PathBuf,
    pub files: Vec<(String, u64, String)>,
    pub kimi_plugin_json_sha256: String,
    pub system_md_bytes: usize,
    pub system_md_lines: usize,
    pub added_section_lines: usize,
    pub audit_pass: usize,
    pub audit_fail: usize,
}

pub fn replace_once(text: &str, old: &str, new: &str) -> Result<String, String> {
    let count = text.matches(old).count();
    if count != 1 {
        let summary: String = old.chars().take(60).collect();
        return Err(format!(
            "replace_once 锚点计数不匹配：期望 1，实测 {count}（锚点摘要：{summary}）"
        ));
    }
    Ok(text.replacen(old, new, 1))
}

pub fn apply_anchor_edits(
    text: &str,
    edits: &[(&str, &str)],
    label: &str,
) -> Result<String, String> {
    let mut cur = text.replace("\r\n", "\n");
    for (idx, (old, new)) in edits.iter().enumerate() {
        cur = replace_once(&cur, old, new)
            .map_err(|e| format!("{label} 第 {} 组替换失败：{e}", idx + 1))?;
    }
    Ok(ensure_single_trailing_lf(&cur))
}

pub fn ensure_single_trailing_lf(text: &str) -> String {
    let mut out = text.trim_end_matches('\n').to_string();
    out.push('\n');
    out
}

pub fn normalize_lf(text: &str) -> String {
    text.replace("\r\n", "\n")
}

pub fn build_candidate_system() -> Result<String, String> {
    build_candidate_system_from_base(SYSTEM_BASE_TEMPLATE)
}

pub fn build_candidate_system_from_base(base_system: &str) -> Result<String, String> {
    let base_lf = normalize_lf(base_system);
    let base_clean = ensure_single_trailing_lf(&base_lf);
    if base_clean.trim().is_empty() {
        return Err("基础模板 base_clean 为空".to_string());
    }
    if !base_clean.contains("## 五 越简单越能活") || base_clean.contains("## 六 意图闸")
    {
        return Err("基础模板缺少 §五 或意外包含五段正文标题".to_string());
    }
    for bad in [
        "禁止让新窗口顺推项目生产",
        "若本窗口改的是技能/插件/脚本",
        "只有确实在做项目生产",
        "工作线不是 `production`",
        "工作线不是 production，或接管意图",
        "**交班时必须判定工作线**",
        "只有「工作线＝production 且接管意图＝continue」",
        "只有「工作线＝production 且 接管意图＝continue」",
        "intent_prompted",
    ] {
        if base_clean.contains(bad) {
            return Err(format!("基础模板 base_clean 含旧标记/禁句：{bad}"));
        }
    }
    let sec6_full = format!("{SEC_INTENT}\n- {}", lh_core::copy::INTENT_GATE_REMINDER);
    let sections = [
        sec6_full.as_str(),
        SEC_SCOPE,
        SEC_INDUCTION,
        SEC_CONTINUATION,
        SEC_TRACE,
    ];
    let clean_sections: Vec<&str> = sections.iter().map(|s| s.trim_end_matches('\n')).collect();
    let mut candidate = String::with_capacity(base_clean.len() + 16_000);
    candidate.push_str(base_clean.trim_end_matches('\n'));
    for sec in &clean_sections {
        candidate.push_str("\n\n");
        candidate.push_str(sec);
    }
    candidate.push('\n');
    validate_system_budget(&base_clean, &candidate)?;
    if candidate.len() >= 32_000 {
        return Err(format!(
            "SYSTEM.md 字节数 {} 超出安全目标 32000（硬上限 {SYSTEM_MAX_BYTES}）",
            candidate.len()
        ));
    }
    Ok(candidate)
}

pub fn validate_system_budget(
    base_replaced: &str,
    candidate_system: &str,
) -> Result<(usize, usize), String> {
    let Some(suffix) = candidate_system.strip_prefix(base_replaced) else {
        return Err("SYSTEM.md 候选文本未以 base_replaced 为前缀（前段保真失败）".to_string());
    };
    if candidate_system.len() >= SYSTEM_MAX_BYTES {
        return Err(format!(
            "SYSTEM.md 字节数 {} 超出上限 {}",
            candidate_system.len(),
            SYSTEM_MAX_BYTES - 1
        ));
    }
    let body = suffix.strip_suffix('\n').unwrap_or(suffix);
    let physical_lines: Vec<&str> = if body.is_empty() {
        Vec::new()
    } else {
        body.split('\n').collect()
    };
    let physical_count = physical_lines.len();
    if physical_count > SYSTEM_MAX_ADDED_LINES {
        return Err(format!(
            "suffix 含空行物理行数 {physical_count} 超预算 {SYSTEM_MAX_ADDED_LINES}"
        ));
    }
    let mut section_nonblank = [0usize; 5];
    let mut section_seen = [false; 5];
    let mut current: Option<usize> = None;
    let mut last_idx = 0usize;
    for line in &physical_lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut matched_heading = None;
        for (idx, title) in SECTION_TITLES.iter().enumerate() {
            if *line == *title || trimmed == *title {
                matched_heading = Some(idx);
                break;
            }
        }
        if let Some(idx) = matched_heading {
            if section_seen[idx] || (idx > 0 && !section_seen[idx - 1]) || idx < last_idx {
                return Err(format!("五段标题顺序或次数异常：第 {} 段", idx + 1));
            }
            section_seen[idx] = true;
            last_idx = idx;
            current = Some(idx);
            section_nonblank[idx] += 1;
            continue;
        }
        match current {
            Some(idx) => section_nonblank[idx] += 1,
            None => return Err(format!("suffix 在首个标题前出现非空行：{trimmed}")),
        }
    }
    for idx in 0..5 {
        if !section_seen[idx] {
            return Err(format!("缺少第 {} 段标题 {}", idx + 1, SECTION_TITLES[idx]));
        }
        if section_nonblank[idx] == 0 || section_nonblank[idx] > SECTION_BUDGETS[idx] {
            return Err(format!(
                "第 {} 段非空行数 {} 超出预算 1..={}",
                idx + 1,
                section_nonblank[idx],
                SECTION_BUDGETS[idx]
            ));
        }
    }
    let nonblank_total: usize = section_nonblank.iter().sum();
    if nonblank_total > SYSTEM_MAX_ADDED_LINES {
        return Err(format!(
            "五段非空行总和 {nonblank_total} 超预算 {SYSTEM_MAX_ADDED_LINES}"
        ));
    }
    Ok((nonblank_total, physical_count))
}

fn meta_is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        return meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    }
    #[allow(unreachable_code)]
    false
}

fn assert_no_symlink_tree(root: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(root)
        .map_err(|e| format!("无法读取路径元数据 {}：{e}", root.display()))?;
    if meta_is_symlink_or_reparse(&meta) {
        return Err(format!("路径含符号链接/reparse point：{}", root.display()));
    }
    if !meta.is_dir() {
        return Err(format!("不是目录：{}", root.display()));
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries =
            fs::read_dir(&dir).map_err(|e| format!("读取目录失败 {}：{e}", dir.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("目录项读取失败：{e}"))?;
            let ft = entry
                .file_type()
                .map_err(|e| format!("文件类型读取失败：{e}"))?;
            if ft.is_symlink()
                || meta_is_symlink_or_reparse(&entry.metadata().map_err(|e| e.to_string())?)
            {
                return Err(format!(
                    "目录树含符号链接/reparse point：{}",
                    entry.path().display()
                ));
            }
            if ft.is_dir() {
                stack.push(entry.path());
            }
        }
    }
    Ok(())
}

fn is_mz_file(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta_is_symlink_or_reparse(&meta) || meta.len() == 0 {
        return false;
    }
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 2];
    f.read_exact(&mut head).is_ok() && &head == b"MZ"
}

fn strip_verbatim(s: &str) -> String {
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s.to_string()
    }
}

fn forward_path(path: &Path) -> String {
    strip_verbatim(&path.to_string_lossy()).replace('\\', "/")
}

fn walk_regular_files_sorted(root: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).map_err(|e| format!("read_dir {}: {e}", dir.display()))? {
            let entry = entry.map_err(|e| format!("dir entry: {e}"))?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path).map_err(|e| format!("metadata: {e}"))?;
            if meta_is_symlink_or_reparse(&meta) {
                return Err(format!("含符号链接/reparse point：{}", path.display()));
            }
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                let rel = path
                    .strip_prefix(root)
                    .map_err(|e| format!("strip_prefix: {e}"))?;
                out.push((forward_path(rel), path));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn contains_decl_forbidden(text: &str) -> Option<&'static str> {
    let lower = text.to_ascii_lowercase();
    ["node ", "node.js", ".mjs"]
        .into_iter()
        .find(|term| lower.contains(term))
}

fn build_manifest(from_node: &Path) -> Result<String, String> {
    let raw = fs::read_to_string(from_node.join("kimi.plugin.json"))
        .map_err(|e| format!("读取原 kimi.plugin.json 失败：{e}"))?;
    let value: Value =
        serde_json::from_str(&raw).map_err(|e| format!("原 manifest JSON 解析失败：{e}"))?;
    let mut map = value
        .as_object()
        .cloned()
        .ok_or_else(|| "原 kimi.plugin.json 不是 JSON 对象".to_string())?;

    map.insert(
        "version".to_string(),
        Value::String(crate::PLUGIN_VERSION.to_string()),
    );
    map.insert(
        "description".to_string(),
        Value::String(MANIFEST_DESCRIPTION.to_string()),
    );
    map.insert(
        "mcpServers".to_string(),
        json!({"lighthouse-assistant": {"command": "./bin/lighthouse-mcp.exe", "args": []}}),
    );

    let orig_hooks = map
        .get("hooks")
        .and_then(Value::as_array)
        .ok_or_else(|| "原 manifest hooks 缺失或不是数组".to_string())?;
    if orig_hooks.len() != EXPECTED_HOOK_CHANNELS.len() {
        return Err(format!(
            "原 manifest hooks 数量应为 {}，实测 {}",
            EXPECTED_HOOK_CHANNELS.len(),
            orig_hooks.len()
        ));
    }
    let mut new_hooks: Vec<Value> = Vec::with_capacity(11);
    for (idx, item) in orig_hooks.iter().enumerate() {
        let obj = item
            .as_object()
            .ok_or_else(|| format!("原 hooks[{idx}] 不是对象"))?;
        if obj.len() != 3
            || !obj.contains_key("event")
            || !obj.contains_key("command")
            || !obj.contains_key("timeout")
        {
            return Err(format!(
                "原 hooks[{idx}] 键集合超出 event/command/timeout 白名单"
            ));
        }
        let event = obj
            .get("event")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("原 hooks[{idx}].event 非字符串"))?;
        let cmd = obj
            .get("command")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("原 hooks[{idx}].command 非字符串"))?;
        let timeout = obj
            .get("timeout")
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("原 hooks[{idx}].timeout 非非负整数"))?;
        if timeout != 10 {
            return Err(format!("原 hooks[{idx}].timeout 应为 10，实测 {timeout}"));
        }
        let channel = cmd
            .split_whitespace()
            .next_back()
            .ok_or_else(|| format!("原 hooks[{idx}].command 为空"))?;
        let (exp_event, exp_channel) = EXPECTED_HOOK_CHANNELS[idx];
        if event != exp_event || channel != exp_channel {
            return Err(format!(
                "原 hooks[{idx}] (event, channel) 不匹配：实测 ({event}, {channel})，期望 ({exp_event}, {exp_channel})"
            ));
        }
        new_hooks.push(json!({
            "event": exp_event,
            "command": format!(".\\bin\\lighthouse-tool.exe hook {exp_channel}"),
            "timeout": 10,
        }));
    }
    new_hooks.push(json!({
        "event": "PreToolUse",
        "command": ".\\bin\\lighthouse-tool.exe hook pre-tool-use",
        "timeout": 10,
    }));
    map.insert("hooks".to_string(), Value::Array(new_hooks));

    let mut iface = map
        .get("interface")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_else(Map::new);
    iface.insert(
        "shortDescription".to_string(),
        Value::String(MANIFEST_SHORT_DESCRIPTION.to_string()),
    );
    iface.insert(
        "longDescription".to_string(),
        Value::String(MANIFEST_LONG_DESCRIPTION.to_string()),
    );
    iface.insert("platforms".to_string(), json!(["windows"]));
    map.insert("interface".to_string(), Value::Object(iface));

    for key in ["name", "version", "skills", "systemPromptPath", "commands"] {
        if !map.contains_key(key) {
            return Err(format!("原 manifest 缺少必需保留字段 {key}"));
        }
    }
    let out = serde_json::to_string_pretty(&Value::Object(map))
        .map_err(|e| format!("序列化 manifest 失败：{e}"))?;
    Ok(ensure_single_trailing_lf(&out))
}

fn read_text_file(path: &Path, label: &str) -> Result<String, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("{label} 不可读：{e}"))?;
    if !meta.is_file() || meta_is_symlink_or_reparse(&meta) {
        return Err(format!(
            "{label} 不是普通文件或是符号链接：{}",
            path.display()
        ));
    }
    fs::read_to_string(path).map_err(|e| format!("{label} UTF-8 读取失败：{e}"))
}

fn check_text_hygiene(rel: &str, bytes: &[u8]) -> Result<(), String> {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Err(format!("{rel} 含 UTF-8 BOM"));
    }
    if bytes.contains(&b'\r') {
        return Err(format!("{rel} 含 CR 字符"));
    }
    if !bytes.ends_with(b"\n") || bytes.ends_with(b"\n\n") {
        return Err(format!("{rel} 末尾不是恰一个 LF"));
    }
    let text = std::str::from_utf8(bytes).map_err(|e| format!("{rel} 非 UTF-8：{e}"))?;
    if let Some(term) = contains_decl_forbidden(text) {
        return Err(format!("{rel} 含声明面禁词 {term:?}"));
    }
    Ok(())
}

pub fn build_windows_package(
    from_node: &Path,
    bin_dir: &Path,
    out_dir: &Path,
) -> Result<PackageBuildReport, String> {
    assert_no_symlink_tree(from_node).map_err(|e| format!("from_node 预检失败：{e}"))?;
    let required_inputs = [
        "kimi.plugin.json",
        "SYSTEM.md",
        "README.md",
        "skills/lighthouse-protocol/SKILL.md",
        "commands/init.md",
        "commands/selftest.md",
        "commands/status.md",
        "assets/接手必读模板.md",
    ];
    for rel in required_inputs {
        let p = from_node.join(rel);
        let meta =
            fs::symlink_metadata(&p).map_err(|e| format!("from_node 缺必需文件 {rel}：{e}"))?;
        if !meta.is_file() || meta_is_symlink_or_reparse(&meta) {
            return Err(format!("from_node 必需文件非普通文件：{rel}"));
        }
    }

    let out_pre_existed = match fs::symlink_metadata(out_dir) {
        Ok(meta) => {
            if meta_is_symlink_or_reparse(&meta) || !meta.is_dir() {
                return Err(format!(
                    "out_dir 已存在但不是普通目录或是链接：{}",
                    out_dir.display()
                ));
            }
            let mut it = fs::read_dir(out_dir).map_err(|e| format!("out_dir 读取失败：{e}"))?;
            if it.next().is_some() {
                return Err(format!(
                    "out_dir 已存在且非空目录，拒绝覆盖：{}",
                    out_dir.display()
                ));
            }
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(format!("out_dir 元数据读取失败：{e}")),
    };

    let mcp_exe = bin_dir.join("lighthouse-mcp.exe");
    let tool_exe = bin_dir.join("lighthouse-tool.exe");
    if !is_mz_file(&mcp_exe) || !is_mz_file(&tool_exe) {
        return Err(format!(
            "bin_dir 必须含非空 MZ 可执行文件 lighthouse-mcp.exe 与 lighthouse-tool.exe：{}",
            bin_dir.display()
        ));
    }

    let manifest_text = build_manifest(from_node)?;
    let manifest_bytes = manifest_text.as_bytes().to_vec();

    let candidate_system = build_candidate_system()?;
    let base_clean = ensure_single_trailing_lf(&normalize_lf(SYSTEM_BASE_TEMPLATE));
    let (_, added_physical) = validate_system_budget(&base_clean, &candidate_system)?;

    let readme = apply_anchor_edits(
        &read_text_file(&from_node.join("README.md"), "README.md")?,
        &README_EDITS,
        "README.md",
    )?;
    let skill = apply_anchor_edits(
        &read_text_file(
            &from_node.join("skills/lighthouse-protocol/SKILL.md"),
            "SKILL.md",
        )?,
        &SKILL_EDITS,
        "SKILL.md",
    )?;
    let init_md = apply_anchor_edits(
        &read_text_file(&from_node.join("commands/init.md"), "commands/init.md")?,
        &INIT_EDITS,
        "commands/init.md",
    )?;
    let selftest_md = apply_anchor_edits(
        &read_text_file(
            &from_node.join("commands/selftest.md"),
            "commands/selftest.md",
        )?,
        &SELFTEST_MD_EDITS,
        "commands/selftest.md",
    )?;

    let status_bytes = fs::read(from_node.join("commands/status.md"))
        .map_err(|e| format!("读取 commands/status.md 失败：{e}"))?;
    if !status_bytes.ends_with(b"\n")
        || status_bytes.ends_with(b"\n\n")
        || status_bytes.contains(&b'\r')
    {
        return Err("原 commands/status.md 非 LF 或末尾非恰一个 LF，无法原字节保留".to_string());
    }
    let template_bytes = crate::init::TEMPLATE.as_bytes().to_vec();

    let mcp_bytes = fs::read(&mcp_exe).map_err(|e| format!("读取 lighthouse-mcp.exe 失败：{e}"))?;
    let tool_bytes =
        fs::read(&tool_exe).map_err(|e| format!("读取 lighthouse-tool.exe 失败：{e}"))?;

    let entries: Vec<(&str, Vec<u8>)> = vec![
        ("kimi.plugin.json", manifest_bytes.clone()),
        ("SYSTEM.md", candidate_system.as_bytes().to_vec()),
        ("README.md", readme.into_bytes()),
        ("skills/lighthouse-protocol/SKILL.md", skill.into_bytes()),
        ("commands/init.md", init_md.into_bytes()),
        ("commands/selftest.md", selftest_md.into_bytes()),
        ("commands/status.md", status_bytes),
        ("assets/接手必读模板.md", template_bytes),
        ("bin/lighthouse-mcp.exe", mcp_bytes),
        ("bin/lighthouse-tool.exe", tool_bytes),
    ];

    for (rel, bytes) in &entries {
        if bytes.is_empty() {
            return Err(format!("内部构建产物为空：{rel}"));
        }
        if !rel.ends_with(".exe") {
            check_text_hygiene(rel, bytes)?;
        }
    }
    if let Some(term) = contains_decl_forbidden(MANIFEST_LONG_DESCRIPTION) {
        return Err(format!("longDescription 含禁词 {term:?}"));
    }
    if contains_word_node_ci("./bin/lighthouse-mcp.exe")
        || contains_word_node_ci(".\\bin\\lighthouse-tool.exe")
    {
        return Err("生成的 command 意外命中词边界检查".to_string());
    }

    let write_result = (|| -> Result<(), String> {
        fs::create_dir_all(out_dir).map_err(|e| format!("创建 out_dir 失败：{e}"))?;
        for sub in ["skills/lighthouse-protocol", "commands", "assets", "bin"] {
            fs::create_dir_all(out_dir.join(sub))
                .map_err(|e| format!("创建子目录 {sub} 失败：{e}"))?;
        }
        for (rel, bytes) in &entries {
            fs::write(out_dir.join(rel), bytes).map_err(|e| format!("写出 {rel} 失败：{e}"))?;
        }
        Ok(())
    })();

    let cleanup_partial = || {
        if !out_pre_existed {
            let _ = fs::remove_dir_all(out_dir);
            return;
        }
        for (rel, _) in &entries {
            let _ = fs::remove_file(out_dir.join(rel));
        }
        for sub in [
            "bin",
            "assets",
            "commands",
            "skills/lighthouse-protocol",
            "skills",
        ] {
            let _ = fs::remove_dir(out_dir.join(sub));
        }
    };

    type WrittenSummary = (Vec<(String, u64, String)>, usize, usize, String);
    let verify_after_write = (|| -> Result<WrittenSummary, String> {
        write_result?;
        let audit = audit_no_node(out_dir);
        if audit.pass != 7 || audit.fail != 0 {
            return Err(format!(
                "候选包自检 audit-no-node 未达 7/7：pass={} fail={}（{}）",
                audit.pass,
                audit.fail,
                audit.render_text()
            ));
        }
        let disk_files = walk_regular_files_sorted(out_dir)?;
        let mut disk_names: Vec<String> = disk_files.iter().map(|(r, _)| r.clone()).collect();
        disk_names.sort();
        let mut expected_names: Vec<String> = PACKAGE_FILES.iter().map(|s| s.to_string()).collect();
        expected_names.sort();
        if disk_names != expected_names {
            return Err(format!(
                "候选包文件集合不等于 10 文件合同：实测 {disk_names:?}"
            ));
        }
        let sys_disk = fs::read(out_dir.join("SYSTEM.md")).map_err(|e| e.to_string())?;
        if sys_disk.len() >= SYSTEM_MAX_BYTES {
            return Err("SYSTEM.md 磁盘字节数超预算".to_string());
        }
        let mut files: Vec<(String, u64, String)> = Vec::with_capacity(10);
        for (rel, path) in &disk_files {
            let bytes = fs::read(path).map_err(|e| format!("复核读取 {rel} 失败：{e}"))?;
            files.push((rel.clone(), bytes.len() as u64, sha256_hex(&bytes)));
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let kimi_sha = files
            .iter()
            .find(|(rel, _, _)| rel == "kimi.plugin.json")
            .map(|(_, _, s)| s.clone())
            .ok_or_else(|| "候选包缺 kimi.plugin.json".to_string())?;
        Ok((files, audit.pass, audit.fail, kimi_sha))
    })();

    match verify_after_write {
        Ok((files, audit_pass, audit_fail, kimi_plugin_json_sha256)) => Ok(PackageBuildReport {
            out_dir: out_dir.to_path_buf(),
            files,
            kimi_plugin_json_sha256,
            system_md_bytes: candidate_system.len(),
            system_md_lines: candidate_system.lines().count(),
            added_section_lines: added_physical,
            audit_pass,
            audit_fail,
        }),
        Err(e) => {
            cleanup_partial();
            Err(e)
        }
    }
}

const BUILD_PACKAGE_CLI_USAGE: &str = "用法：cargo run -p lh-cli --example build_package -- --from-node <2.8.0目录> --bin-dir <含两exe目录> --out <空或不存在目录>\n\
选项：--from-node  2.8.0 Node 插件源目录（只读）\n\
      --bin-dir    含 lighthouse-mcp.exe 与 lighthouse-tool.exe 的目录\n\
      --out        输出候选包目录（必须不存在或为空目录）\n\
      -h, --help   显示本说明";

struct BuildPackageCliOpts {
    from_node: PathBuf,
    bin_dir: PathBuf,
    out: PathBuf,
}

fn parse_build_package_cli_args(args: &[String]) -> Result<BuildPackageCliOpts, String> {
    let mut map: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    let mut i = 0usize;
    while i < args.len() {
        let key = args[i].as_str();
        match key {
            "--from-node" | "--bin-dir" | "--out" => {
                if map.contains_key(key) {
                    return Err(format!("重复选项 {key}"));
                }
                let Some(val) = args.get(i + 1) else {
                    return Err(format!("选项 {key} 缺少值"));
                };
                if val.is_empty() || val.starts_with("--") {
                    return Err(format!("选项 {key} 的值非法（为空或以 -- 开头）"));
                }
                map.insert(key.to_string(), val.clone());
                i += 2;
            }
            _ => {
                return Err(format!("未知选项或位置参数 {key}"));
            }
        }
    }
    for required in ["--from-node", "--bin-dir", "--out"] {
        if !map.contains_key(required) {
            return Err(format!("缺少必填选项 {required}"));
        }
    }
    let get = |k: &str| map.get(k).cloned().unwrap_or_default();
    Ok(BuildPackageCliOpts {
        from_node: PathBuf::from(get("--from-node")),
        bin_dir: PathBuf::from(get("--bin-dir")),
        out: PathBuf::from(get("--out")),
    })
}

pub fn run_build_package_cli(args: &[String]) -> (i32, String, String) {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        return (0, format!("{BUILD_PACKAGE_CLI_USAGE}\n"), String::new());
    }
    match parse_build_package_cli_args(args) {
        Ok(opts) => match build_windows_package(&opts.from_node, &opts.bin_dir, &opts.out) {
            Ok(rep) => {
                let files: Vec<Value> = rep
                    .files
                    .iter()
                    .map(|(path, bytes, sha)| json!({"path": path, "bytes": bytes, "sha256": sha}))
                    .collect();
                let out = json!({
                    "out_dir": rep.out_dir.to_string_lossy().replace('\\', "/"),
                    "files_count": rep.files.len(),
                    "kimi_plugin_json_sha256": rep.kimi_plugin_json_sha256,
                    "system_md_bytes": rep.system_md_bytes,
                    "system_md_lines": rep.system_md_lines,
                    "added_section_lines": rep.added_section_lines,
                    "audit_pass": rep.audit_pass,
                    "audit_fail": rep.audit_fail,
                    "files": files,
                });
                match serde_json::to_string_pretty(&out) {
                    Ok(s) => (0, format!("{s}\n"), String::new()),
                    Err(e) => (
                        1,
                        String::new(),
                        format!("build_package 序列化输出失败：{e}\n"),
                    ),
                }
            }
            Err(e) => (1, String::new(), format!("build_package 失败：{e}\n")),
        },
        Err(e) => (
            2,
            String::new(),
            format!("{e}\n{BUILD_PACKAGE_CLI_USAGE}\n"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn l11a_unit_replace_once_enforces_exact_count() {
        assert_eq!(replace_once("abc", "b", "X"), Ok("aXc".to_string()));
        let zero = replace_once("abc", "z", "X");
        assert!(zero.is_err() && zero.unwrap_err().contains("实测 0"));
        let two = replace_once("bab", "b", "X");
        assert!(two.is_err() && two.unwrap_err().contains("实测 2"));
    }

    #[test]
    fn l11a_unit_system_budget_rejects_over_budget_and_prefix_break() {
        let base_clean = ensure_single_trailing_lf(&normalize_lf(SYSTEM_BASE_TEMPLATE));
        let good = build_candidate_system().unwrap();
        let (nb, ph) = validate_system_budget(&base_clean, &good)
            .expect("clean template candidate passes budget");
        assert!((5..=64).contains(&nb), "nonblank total {nb} within budget");
        assert!(ph >= nb && ph <= SYSTEM_MAX_ADDED_LINES);

        let sec6_base = format!("{SEC_INTENT}\n- {}", lh_core::copy::INTENT_GATE_REMINDER);
        let cur1 = sec6_base.lines().filter(|l| !l.trim().is_empty()).count();
        assert!(cur1 <= SECTION_BUDGETS[0]);
        let mut extra_sec1 = sec6_base;
        for _ in 0..(SECTION_BUDGETS[0] + 1 - cur1) {
            extra_sec1.push_str("\n- 额外补充行");
        }
        let over_sec1 = format!(
            "{}\n{extra_sec1}\n\n{SEC_SCOPE}\n\n{SEC_INDUCTION}\n\n{SEC_CONTINUATION}\n\n{SEC_TRACE}\n",
            base_clean.trim_end_matches('\n')
        );
        let err1 = validate_system_budget(&base_clean, &over_sec1);
        assert!(err1.is_err(), "超段 1 非空行预算必须被拒");

        let bad_prefix = format!("X{good}");
        assert!(validate_system_budget(&base_clean, &bad_prefix).is_err());

        let huge = format!("{base_clean}\n\n{}\n", "a".repeat(40_000));
        assert!(validate_system_budget(&base_clean, &huge).is_err());

        let mut physical = format!("{base_clean}\n{}\n", SECTION_TITLES[0]);
        for _ in 0..70 {
            physical.push('\n');
        }
        physical.push_str(&format!(
            "{SEC_SCOPE}\n\n{SEC_INDUCTION}\n\n{SEC_CONTINUATION}\n\n{SEC_TRACE}\n"
        ));
        assert!(validate_system_budget(&base_clean, &physical).is_err());
    }

    #[test]
    fn l11a_unit_package_doc_copy_matches_real_mode_and_3_0_title() {
        let readme = apply_anchor_edits(
            include_str!("../../../tests/fixtures/lighthouse/README.md"),
            &README_EDITS,
            "README.md",
        )
        .unwrap();
        let first_line = readme.lines().next().unwrap();
        assert_eq!(first_line, "# Lighthouse 协议（灯塔协议）3.0 · 插件包说明");
        assert!(first_line.contains("3.0") && !first_line.contains("2.8.0"));
        assert!(readme.contains(
            "`--real` 对真实环境做独立少量只读体检，常规 4 项、范围 2–6 项，不跑账 A/R 全量回归"
        ));

        let skill = apply_anchor_edits(
            include_str!("../../../tests/fixtures/lighthouse/skills/lighthouse-protocol/SKILL.md"),
            &SKILL_EDITS,
            "SKILL.md",
        )
        .unwrap();
        assert!(skill.contains(
            "`--real` 对真实环境做独立少量只读体检，常规 4 项、范围 2–6 项，不跑账 A/R 全量回归"
        ));

        let selftest_md = apply_anchor_edits(
            include_str!("../../../tests/fixtures/lighthouse/commands/selftest.md"),
            &SELFTEST_MD_EDITS,
            "commands/selftest.md",
        )
        .unwrap();
        assert!(selftest_md.contains(
            "`--real` 不跑上述全量账本，改为对真实环境做独立少量只读检查（常规 4 项、范围 2–6 项）"
        ));
        assert!(
            selftest_md
                .contains("独立少量真实环境检查项，常规 4 项、范围 2–6 项，不跑账 A/R 全量回归")
        );

        for (label, text) in [
            ("README.md", &readme),
            ("SKILL.md", &skill),
            ("commands/selftest.md", &selftest_md),
        ] {
            assert!(!text.contains("仅跑账 A"), "{label} stale 仅跑账 A");
            assert!(!text.contains("仅 A 账"), "{label} stale 仅 A 账");
            assert!(!text.contains("只读跑账 A"), "{label} stale 只读跑账 A");
        }
    }
}
