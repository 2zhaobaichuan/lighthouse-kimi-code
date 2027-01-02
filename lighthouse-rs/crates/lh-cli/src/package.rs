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
    "灯塔协议 3.0（Rust 原生版）：超长工程解决方案——意图原话核验、需求账本、写集与风险治理";

const MANIFEST_LONG_DESCRIPTION: &str = "灯塔协议 3.0（Rust 原生版）：超长工程解决方案（不只是自动换窗）：目标档案与接力、嵌套项目根安全迁移、目标身份与人工接力绑定、意图闸与写集治理、归纳结构校验、过程真相只读取证与持续指令自动续行。助手、生命周期钩子与自检全部内置为原生可执行文件（2 个可执行文件、默认 17 个 MCP 工具、11 个钩子通道含 PreToolUse 写集与硬禁止拦截），包自包含无需外部脚本运行时。三项能力开关 governance_enabled、trace_enabled、continuation_enabled 默认开启，关闭即分别回到对应前序行为。提供 deploy 整包升级（先备份、自检失败自动还原）与 rollback 整包还原（先导出 state v4 字段再逐文件核 sha 还原）。仅支持 Windows。";

pub const SYSTEM_BASE_TEMPLATE: &str = include_str!("../assets/SYSTEM.base.md");

pub const SEC_INTENT: &str = r#"## 六 意图闸（能力一）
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
- **老板需求账本**:按会话字节游标从main wire增量采真实用户消息(含真人turn.steer插话与非model-tool的skill_activation,剔除系统/hook/通知/接力/插件提醒,半行不越去重,无NL分类)入boss_reqs跨窗继承(boss_requirement_guard默认true仅false关,与intent_gate解耦,governance_enabled=false关,子代理禁写)。unreviewed当回合用record_task_induction(requirement_updates)(主会话一次凭据,传schema必填空数组,禁与卡同传/回unreviewed):task(plan_ref+acceptance,先写[req_id]进档案『下一步』)/answered/excluded/await_user(reason;excluded汇报说明,await_user写问题)。未清零Stop首拦一次(core/hard/strict优先,新非steer prompt复位);主Post /steer可达按hash/120s节流提醒与压缩重投(PostCompact标志不可达保留下轮UPS注入后清)。交班未闭环task/await_user的[req_id]须同在档案与handoff_prompt(dry_run同检,done/answered/excluded免带);done须真实非空evidence_paths(相对project_root)+evidence_summary。机器保对账分类模型申报。"#;

pub const SEC_SCOPE: &str = r#"## 七 写集与自动清理（能力二）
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
- 可逆性 `vcs_state`（`vcs_clean`/`backup_verified`/`unavailable`）与 `write_scope_enforce`：`advisory`（默认）Pre 不 `exit 2`、stdout 空，提醒走 `/steer` 与 UPS；`strict` 越界/未开批 Pre `exit 2`，Stop 仅对未解决 `out_of_scope`/`unbatched_write`/`task_total_exceeded` 拦一次（`strict_enforcement_active`）。这三类新建未解决项触发 `downgraded_advisory=true` 自降级后 Pre/Stop 均不 strict 阻断；恢复须 `declare_write_scope(restore_enforcement=true, user_quote=<真原话>)`（`unavailable` 安全降级优先）。"#;

pub const SEC_INDUCTION: &str = r#"## 八 自然语言归纳（能力三）
- 长段/重复且有缺失需求先用 `record_task_induction` 交结构卡：`verbatim_items`（含 `duplicate_of`）、`explicit_constraints`、`inferred`（含 `basis`/`if_wrong`）、`missing`（含 `why_blocking`）、`tasks`（含 `acceptance`/`constraints`/`from`）、`excluded`、`dedupe_map`；显式约束、推断假设、缺失项分栏不混写。
- 六条规则中 N1—N4 为机械引用完整（违反拒绝）：N1 每个 `verbatim_item` 被某任务 `from` 引用或在 `excluded[]` 有理由；N2 `duplicate_of` 目标存在且 `dedupe_map` 无环；N3 每个 `explicit_constraints[].id` 至少被一个任务引用；N4 每个任务 `acceptance[]` 非空。
- N5 跨能力一致（违反拒绝）：`missing[]` 中 `why_blocking=true` 的项必须有对应 `G-*` 缺口码联动意图闸；N6 启发式警告（不拒绝）：两个任务 `acceptance` 完全相同判为重复，要求合并去重。
- 「用户明确不做」的项放 `excluded[]` 写 `reason`，不硬塞进 `tasks`；语义去重（两句是否同义）、限制是「必须/建议」、任务粒度划分由模型判断。
- 七栏卡承诺**结构不漏，不是语义正确**：N1 只保证已列原句有去处，单卡挡不住漏摘句；老板真实输入全集去向由第六节老板需求账本机械采集对账兜底，语义分类仍由模型申报审计。
- 治理开关 `governance_enabled=false` 时归纳工具/提醒按 L10 回退关闭；插件故障只记日志降级，绝不阻断交班/测量等核心路径。"#;

pub const SEC_CONTINUATION: &str = r#"## 九 持续指令（能力五）
- 续行看 resume_decision（优先级：本轮用户消息 > 持续指令 > handoff_intent > 保守默认），工作线允许域同文首。
- 用户明确「一直做／别停」类原话才 record_continuation_directive(action="grant")：source_quote 真实原话（≤500 字非空白，剔除 hook/steer/通知后先 normalize_ws ≥4 字大小写敏感机械整串子串匹配，未命中按 ;/；/。/换行分段、各非空段 ≥6 字见于真实消息（可跨消息不滤短段），preserved_verbatim/并行专项不分段；伪造拒 ok:false）；仅主会话（Pre tool_call_id 凭据查 wire 归属并锁内核销），goal_id 绑定目标、mode="until_done"、scope 非空合法、stop_conditions 含 goal_complete 与 quota_exhausted；撤销 action="revoke"（同验原话）置 status=revoked 保留 directive_id/source_quote，新窗口回保守确认。
- `user_message_authorizes_continue=true` 附 `user_continue_quote`（`basis=user_message` 优先）：因引用可能是较早原话超出窗口，仅验非空 ≤500 字结构，不强做原话子串核验以免误卡交班。
- 持续指令不覆盖「待用户拍板」事项（只停该事项请裁决）、权限/审批闸、硬禁止与不可逆确认；`continuation_enabled` 默认 true，`continuation_enabled=false` 隐藏工具并全回 2.8.0 保守行为。"#;

pub const SEC_TRACE: &str = r#"## 十 过程真相可查（只读取证，零写入、不重放交接）
四个位置：①目标档案 `.lighthouse/goals/`（`goal_*.md`）②交接提示词、`.lighthouse/relay/*.md`（`audit_only` 只读审计）与历史日志 ③会话轨迹 `wire.jsonl` ④落盘产物；对应四个工具：`trace_archive`／`trace_relay`／`trace_wire`／`trace_artifacts`。
先查再答：问“之前怎么做的／上一窗口改过什么／窗口是否中断”时先调工具取证再答；查过仍不确定就问用户，不把“记不清”当历史已丢。
先定位再精读：按 `suggested_order`（上述①→④）用小预算分页＋`cursor` 续读（总返回 ≤20000 字符），`trace_artifacts` 的 `paths` >200 会被拒，不存在整文件读取入参。
压缩后先复核：`found=false` 仅表示当前查询条件下未命中证据，不等于历史已被抹除；`trace_wire` 的 `interrupted` 按末行 JSON 与 `prompt.completed.reason` 两条机械规则给出，运行中会话结合 mtime 交叉核对。
- `trace_enabled=false` 时隐藏 4 个 trace 工具并拒调用（按未知工具返回），同时 L15 `post_compact_verify` 直接 Skip（0 GET/0 POST、不写去重标记）；`context_switch` 换窗提醒不受 `trace_enabled` 影响照常工作。"#;

pub const README_EDITS: [(&str, &str); 16] = [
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
        "| `request_window_switch` | 目标化交班：handoff_prompt、session_id、goal_id/goal_title/goal_objective/goal_archive、work_line/handoff_intent、changed_scope/next_action/do_not、能力/用户指令、体量/缺失豁免与 dry_run；仅主会话 |\n| `record_intent_review` | ICG 意图闸（`dialogue_mode` A 纯问答／B 含执行意图默认补全；`classification` 6 枚举含 `quality_risk`、`refined_requirement`、`adjudication`；6 缺口码含 `G-CONFIRM`，`mode_action`/`risk_consent` 单事务合并与原话/主会话核验，按码预算与 `G-IRREV` 收窄） |\n| `declare_write_scope` | 写集声明与经 `extend_of` 追加（`limits` 只收紧、`restore_enforcement`、`new_task_approved_by_user` 配 `user_quote` 原话核验） |\n| `begin_write_batch` | 写前批预算硬闸（scope 路径、五上限、`purpose`/`autonomy` 联动、`delete_confirmation_quote`） |\n| `record_scope_evidence` | 批次证据与实际回填 `budget_used`、`user_waived_test` 限 `task_product`＋原话核验、违规 `resolved` 如实回传 |\n| `record_task_induction` | 归纳结构卡 N1–N6 校验与审计；可选 `requirement_updates` 主会话老板需求账本处置（一次凭据原子提交） |\n| `get_governance_state` | 只读治理状态视图（意图/写集/归纳状态、`continuation` 块、审计索引） |\n| `trace_archive` | 目标档案四节原文有界分段（`cursor`/`max_chars`；只读不做摘要） |\n| `trace_relay` | 交接提示词、`.lighthouse/relay` 审计记录、历史日志有界分页检索（只读不重放） |\n| `trace_wire` | 会话 `wire.jsonl` 有界检索与中断判定（无整文件读取入参；只读） |\n| `trace_artifacts` | 落盘产物存在性/大小/mtime/`sha256` 核验（`paths` ≤200；只读） |\n| `record_continuation_directive` | 登记/撤销目标级持续指令（仅主会话、goal 绑定、`source_quote` 原话机械核验、审计失败即拒） |\n\nL14 兼容面：`request_window_switch` 另收可选 `user_message_authorizes_continue`／`user_continue_quote` 并返回 `resume_decision`；`get_context_status`／`get_relay_context`／`get_governance_state` 顶层含 `continuation` 块（无指令或关开关时为 `null`）。\n- 意图闸对话模式（3.0.3）：`record_intent_review` 可选 `dialogue_mode`（`A`/`B`；省略走 3.0.2 旧真值表兼容）。**A＝纯问答**（不含做事要求）：只许 `classification=complete`＋`decision=continue`＋`gaps=[]`，直接解释后等待用户下一步；**B＝含执行意图**（含条件式「如果…就…」或普通直接要求，拿不准按 B）：默认补全——`continue` 必填 `refined_requirement`（补全后的完整要求/优质完成形态），`material_gap+continue` 仅限非三硬码且不含 `G-CONFIRM`，须完整 `assumptions`（每条非空 `basis`/`impact_if_wrong`）＋`refined_requirement`；`classification` 新增 `quality_risk`（无明显错误但按当前理解执行会致效果差/品质差），`error`/`conflict`/`overreach`/`quality_risk` 只许 `stop`，且 B 下任意 `stop` 必填 `adjudication{issue,recommendation,options[]}`（issue、recommendation 非空，options 若有每项非空白）向用户说明问题点、意见与建议选项供其裁决。\n- 原话核验与信任边界：只读 `main/wire.jsonl` 中真实用户消息（`turn.prompt` 与 `origin.kind=user` 的 `turn.steer`、非 model-tool 的 `skill_activation` 之 `display_text` 或 `trigger=user-slash` 的 `args` 用户参数）并逐块剔除 hook、技能正文、系统 steer、接力与通知文本。匹配规则分两类（均机械字符串匹配、大小写敏感，不做自然语言语义分类）：①一般授权原话（`source_quote`／`user_quote`／`delete_confirmation_quote` 等走 `verify_authorization_quote`）先 `normalize_ws` 规范化后做 ≥4 字整串子串匹配；未命中时允许按 `;`／`；`／`。`／换行分段，每段 `normalize_ws` 后保留全部非空段（绝不滤掉短段），要求非空段非空且每段 ≥6 字、且每一段分别出现在某条真实用户消息规范化文本中（允许不同段分别命中不同消息）；②严格逐字（`preserved_verbatim` 走 `verify_verbatim_quote`，`min_chars=1`；`allow_subagent_parallel` 专项 `source_quote` 同走 `verify_verbatim_quote`）只允许 `normalize_ws` 后严格整串连续子串匹配单条消息，`allow_segments=false` 绝不分段。与本地 state/config 处于同一文件系统信任边界（防护工具入参层编造授权，不声称防直接改文件者篡改）。`user_continue_quote` 仅做非空 ≤500 字结构校验，避免较早原话误卡正常交班。\n- 违规生命周期与预算：`budget_used` ＝已结清实际＋open 估计（settle 用实际替换估计）；`out_of_scope`/`unbatched_write`/`task_total_exceeded` 可经合法化或结清收敛 `resolved:true`；`deny_action:*` 已拦截未执行项与结算确认的 `loc_deviation` 记 `resolved:true` 不进 Stop/自降级；`estimate_exceeded` 仅状态记录不阻断；`downgraded_advisory` 自降级后 Pre/Stop 不再 strict 阻断，恢复需 `restore_enforcement`＋真 `user_quote` 且 `vcs_state=unavailable` 时安全降级优先。\n- 体量分档预算：`.lighthouse/goals/` 目标档案 ok ≤12,000、warn 上限 16,000（>16,000 为 err）；非目标接手必读 ok ≤8,000、warn 上限 14,000；看板 6,000/10,000、接力包 8,000/16,000；目标档案 warn/err 按 `sizes.advice` 的最大章节与精确差值瘦身，仅进度日志 >6 条才建议移入历史日志。",
    ),
    (
        "  - `model_limit=null` 自动；`log_max_bytes=2MB` / `log_keep=3`；`api_timeout_ms=6000` / `api_attempts=2`。",
        "  - `model_limit=null` 自动；`log_max_bytes=2MB` / `log_keep=3`；`api_timeout_ms=6000` / `api_attempts=2`。\n  - 扩展与治理开关（默认均 `true`）：`governance_enabled=false` 关闭 6 个治理工具与治理 hook 分支（子代理等待守卫独立于 `governance_enabled`，需用 `subagent_wait_guard:false` 单独关闭）；`trace_enabled=false` 隐藏 4 个 `trace_*` 工具且 L15 压缩后核验 `/steer` 也不发（`context_switch` 换窗提醒不受影响）；`continuation_enabled=false` 隐藏 `record_continuation_directive` 并停用续行采纳。\n  - `intent_gate=ask|self_fill|off`（默认 `ask`）：6 码中 `G-TARGET`/`G-SCOPE` 普通码按码预算 `intent_gate_ask_budget`（默认 3）计数，`G-CONFIRM` 不占该预算，`mode_action` 作用域省略时取 `intent_gate_scope_default`，`record_intent_review` 可选 `dialogue_mode`（`A` 纯问答／`B` 含执行意图默认补全，省略走旧真值表）；`write_scope_enforce=advisory|strict`（默认 `advisory`）。\n  - `deny_actions` 默认 6 类（含 `delete_non_temp`；`credential_write` 只拦写不拦只读且覆盖 `.env.*`；Bash 加依赖命令命中 `dependency_change`；常见 Bash 写目标纳入写集扫描，非图灵完备 shell，不承诺 100% 静态证明）；`autonomy` 五项上限及 `autonomy.cleanup/refactor/bugfix` 三开关真实门控 `begin_write_batch.purpose`（为 `false` 时对应目的批次需用户确认）。\n  - `delete_non_temp` 精确集合与 `mv` 边界（正式合同）：覆盖非临时 `rm`/`rmdir`/`del`/`Remove-Item`/`delete_file`（含宿主 `DeleteFile` 名归一为 `delete_file`）及 `find ... -delete`（以 find 根路径为目标）与 `git clean -f...`/`--force`（以 pathspec 为目标，未给 pathspec 时为 `.`）；确认批豁免要求当批 `begin_write_batch` `paths` 覆盖全部目标且 `delete_confirmation_quote` 过真原话核验；命令含 `cd`/`pushd`/`chdir`/`Set-Location` 切换目录、或含 `eval` 段或带 `-S`/`--split-string` 的 `env` 段（含展开截断）、或含被 `env` 消费的目录选项（`-C`/`--chdir` 含 attached/`=`/无歧义长前缀/短簇形式，不含 `-u` 变量名 `-uC` 等）或 `git` 全局 `-C` 目录参数（含 `-Csrc`，不含子命令后参数或 `git -c` 值）时不做删除豁免（与 `cd` 同级 fail-closed 防目标目录错配，须改用不带目录切换包装器的显式路径执行删除），`echo` 引号文本不误判。【已支持静态归一范围】R11 起六类 `deny_actions`、`delete_non_temp` 删除目标与确认批豁免、`paths`/strict/advisory 写目标与未解析写、`normalize_shell_segments` 与 `check_bash_changes_directory` 全部消费单一入口 `scan_shell_segments` 的同一「词法＋归一＋动态串递归展开」段列表（无第二套分词/展开旁路）：未引号分隔符 `;`/`&&`/`||`/`|`/`&`/换行/CRLF，未引号 `(`/`)` 分段，`{`/`}`/`(`/`)`/`!` 段首分组符，段首 16 个 bash 保留字（`if`/`then`/`elif`/`else`/`while`/`until`/`do`/`for`/`in`/`case`/`esac`/`function`/`select`/`coproc`/`fi`/`done`，仅段首且后仍有非重定向 token 时剥离；`echo if then else` 参数不剥），前导 `VAR=val` 赋值与重定向对（前导重定向对移到段尾、写目标完整保留计 `paths`；仅未加引号未转义的 `>`/`>>` 带 `is_op` 标记为真重定向），词首 `#` 到行尾注释（`a#b` 为字面）、反斜杠续行 `\\<LF>`/`\\<CRLF>` 去续行不补空格（`gi\\<LF>t push` 成 `git push`，`true \\<LF>git push` 中 `git` 仍是 `true` 参数 exit 0；`\\rm` 去反斜杠解析为普通词 `rm`）；单引号 `'…'`、双引号 `\"…\"`、ANSI-C 引用 `$'…'`（解码 `\\'`/`\\\"`/`\\\\`/`\\n`/`\\t`/`\\r`/`\\a`/`\\b`/`\\f`/`\\v`/`\\e`/`\\E`、`\\xHH`(1–2 位)、`\\uHHHH`(1–4 位)、`\\UHHHHHHHH`(1–8 位，`char::from_u32` 无效用 U+FFFD)、八进制 `\\nnn`(1–3 位八进制) 直接进当前 token；`\\x` 无 hex 或未知转义 `\\q`/`\\8` 保留反斜杠原字符；`\\<LF>`/`\\<CRLF>` 去续行；解码出的 `\\n` 留在 token 内绝不拆段）与 locale 引用 `$\"…\"`（无 gettext 翻译目录时等同 `\"…\"`），同一词内相邻引号/转义片段拼接进同一 token（`'rm'`/`'r'm`/`r'm'`/`\"r\"m`/`'r''m'`/`\\rm`/`$'rm'`/`$'\\x72m'` 命令词地位完全等同；`$'git'$' push'` 按 bash 拼成单 token `git push` 是含空格的命令名而非 `git push`；`$'echo\\nhi'` 是单 token 命令名不拆段）。双引号 `\"…\"` 分支优先于 `$'` 判断：双引号内 `$'` 是普通字面字符，`echo \"$'not ansi'\"`/`echo \"$'rm'\"` 只作 `echo` 字符串参数 exit 0，`echo \"$'abc\"` 正常由后面的 `\"` 闭合不误吞后续段（`echo \"$'abc\"` 接换行接 `git push` 仍分两段拦 `git push` exit 2）。包装器精确区分执行与查询：`command` 在 `--` 或命令词之前的连续前导选项 token 中出现含 `v`/`V` 的短选项 token（`-v`/`-V`/`-pv`/`-pV`/`-vp`/`-p -v`/`-p -V`/`-p -vp` 等）即判查询，保留 `command` 作 `argv[0]` 不执行后续词（`command -p -v git push`、`command -p -V rm src/a.rs` exit 0）；遇 `--` 或非 `-` 命令词停止扫描（`command -- -v` 中 `-v` 是命令名，不匹配 deny 故 exit 0），其余执行形态剥离 `command` 及 `-p`/`--` 等前导选项继续归一（`command -p git push`/`command -- git push`/`command -p -- git push` exit 2）；`time`（含 `-p`/`--`/`-o` 连带文件名/`-ofile` 等）与 `builtin`（含 `--`）剥离；`env` 普通选项（`-i`/`-0`/`--ignore-environment`/`--null`/`-`/`--`、`-u`/`--unset` 连带变量名、`-C`/`--chdir` 连带目录名、`--unset=…`/`--chdir=…`/`-uVAR`/`-CDIR`）与随后 `VAR=val` 剥离至真实命令词（`env -i git push`/`env FOO=1 git push` exit 2，`env`/`env -i`/`env FOO=1` 无命令词查询自然 exit 0）。`env` 短选项簇逐字符解析，簇内 `u`/`C` 后无内嵌字符时连带消费下一非重定向参数（`u`/`C` 消费值后本簇扫描停止；`S` 未被 `u`/`C` 吞作值时走 `-S` 通道，如 `-iu HOME`、`-vC .` 消费后至命令词，`env -iu HOME git push`/`env -vC . git push` exit 2，而 `-uS` 中 `S` 是 `u` 的变量名不作 `-S`）。动态字符串执行统一递归展开通道（与 `eval` 同一函数、同一预算、同一截断标志）：①`eval` 保留外层 `eval` 段，把 `argv[1..]` 跳过 `is_op` 重定向对后**仅跳单个前导 `--`**（bash `eval` 只消费一个 `--` 选项结束标记），其余非空参数以空格拼接（`eval -- \"rm src/a.rs\"`/`eval -- \"git push\"`/`builtin eval -- \"rm src/a.rs\"` exit 2；第二个起 `--` 保留：`eval -- -- \"rm src/a.rs\"` 内层 `argv[0]` 为 `--` 不命中删除 exit 0；`eval 'echo -- rm a'` 因首参数是 `echo` 不跳 `--` 故 exit 0）；②GNU `env -S`/`--split-string` 支持分离形式 `-S <script>` 与 `--split-string <script>`、attached 形式 `-S<script>`（如 `-S'rm src/a.rs'` 词法拼成单 token `-Srm src/a.rs` 去前 2 字符 `-S` 得脚本）与 `--split-string=<script>`（`=` 后全串，含空串）、短选项簇内 `S`（如 `-iS`）且 `-u`/`-C` 连带消耗其值防误认（`-uS` 视为 `-u` 的变量名 `S`、`-CS` 视为 `-C` 的目录 `S`，`--chdir`/`--chdir=…` 同样消费目录参数），**先判长选项 `--split-string` 再判短簇 `-S`** 防 `--split-string` 被误匹配成 `-S` 前缀 attached，`--` 后停止选项识别（`env -- -S 'rm a'` 中 `-S` 是命令名不展开，exit 0），外层 `VAR=val`（如 `env FOO=1 -S 'git push'`）亦保守跳过并识别其后的 `-S` 做展开拦截（注：GNU `env` 实测遇 `VAR=val` 停止选项解析会把 `-S` 当命令名报错不执行，此处按更严格 fail-closed 显式约定拦截 exit 2）。R12 起 `-S` 后剩余操作数按 GNU `env` 规则追加为被包装命令参数一并展开（含分离/attached `-Sfoo`/`--split-string=`/短簇 `-iS` 与 `-u`/`-C` 选项后的 `-S`）：跳过外层 `is_op` 重定向对（重定向目标仍留外层 `env` 段计 `paths`），每个尾随 token 以 shell 单引号安全转义拼接（`'` 转义为 `'\\''`），保持精确 argv 元素边界（含空格或 `;` 的参数不会被二次切词成新命令）。R14 起 `env -S` 的 split-string 内层选项消费消歧（`segment_dynamic_script`/`segment_has_dynamic_string_exec` 对外签名与外层保留行为不变）：`-S` 脚本字符串**内部**前导的 env 选项（如 `--`、`-i`、`-`、`-u HOME`/`-uHOME`/`--unset=HOME` 及 `--unset`/`--chdir` 无歧义长前缀）与 `VAR=val` 由首层 `EnvSplit` 内层段前补合成 `env` token 后复用同一个 `normalize_command_argv` env 分支按 GNU env 规则消费（遇首个非选项非 `VAR=val` 真实命令词即停止选项扫描，不越过命令词扫后面的 `-S`），随后再进入同一 `normalize_command_argv` 与递归展开单源；而 `-S` **参数之后**的尾随 `--` 仍作为被包装命令参数传入（因命令词先出现使选项解析停止），外层 `env -S` 段仍保留供递归展开与删除豁免 fail-closed 判定（`env -S '--' git push`/`env -S '-u HOME' git push`/`env -S '--uns HOME' git push` exit 2，`env -S '--' echo hi`/`env -S '-u HOME' echo hi`/`env -S '-i' echo hi`/`env -S 'echo' -- foo` exit 0）。经真 GNU `env` 8.32 实测：env 自身选项解析在取到 `-S` 脚本后即停止，故 `-S` 脚本之后的 `--` 原样作为参数传给被包装命令（`env -S 'echo' -- foo` 打印 `-- foo` exit 0；`env -S 'rm' -- a` 等价 `rm -- a` 仍拦删除 exit 2；`env -S 'git' -- push` 保守拦 exit 2），而 `-S` 之前的 `--` 终止 env 选项（`env -- -S 'rm a'` 的 `-S` 是命令名不展开 exit 0）；空脚本 `env -S '' foo` 时 GNU env 切出 0 个词、尾随词直接成为命令 argv（`env -S '' rm a` 拦 exit 2、`env -S '' echo hi` exit 0，单 token `env -S '' 'git push'` 因 argv[0] 是含空格整词 `git push` 不执行 git 故 exit 0）。`normalize_command_argv` 遇带 `-S`/`--split-string` 的 `env` 段保留外层 `env` 段（显式消费 `-S` 参数不裸露成外层 `argv[0]`，外层段不产生虚假 `paths`/`delete_targets`，外层 `is_op` 重定向目标仍计 `paths`），`expand_raw_segments_into` 用与 `eval` 共用的 `segment_dynamic_script` 提取脚本字符串（`segment_has_dynamic_string_exec` 同源于 `check_bash_changes_directory` 判删除豁免 fail-closed），内层脚本经同一 `tokenize_shell_segments_raw`＋归一＋递归展开处理，内层 `rm`/`git`/`cp` 的删除目标、`deny_actions` 与写目标全部进入统一段列表（`env -S 'rm src/a.rs'`/`env -S'rm src/a.rs'`/`env --split-string='rm src/a.rs'`/`env -S 'git push'`/`env -i -S 'rm src/a.rs'`/`env -iS 'rm src/a.rs'` exit 2；strict 下 `env -S 'cp src/a.txt outside/e.txt'` exit 2、内层 `echo hi > src/a.rs` 在 scope 内 exit 0；advisory 下内层与外层写目标均入 `paths` 正确记账）。交叉互嵌（如 `eval \"env -S 'git push'\"` 与 `env -S 'eval \"git push\"'`）同样递归展开命中。共享防 DoS 上限：内层递归深度 ≤4（首层动态串内层为 depth 1，4 层内层 `rm`/`git` 仍展开命中，5 层触发截断）、单次拼接/脚本长度 ≤32,768 字符（恰 32,768 不截断）、总展开段数 ≤256；超任一上限置 `shell_expansion_truncated=true` 且 `has_unparsed_write_like=true`：所有启用的 `deny_actions` 均 fail-closed 命中拦截（默认配置含 `delete_non_temp` 时优先返回 `delete_non_temp` 保持既有拦截类型与 hygiene；若配置移除 `delete_non_temp` 则回退 `DENY_ACTION_NAMES` 中首个启用的 action 类型，例如 `deny_actions=[\"git_push\"]` 时 5 层截断或超 256 段截断对 `git push` 同样 Pre exit 2；`deny_actions` 配为 `[]` 时不触发截断 deny），删除确认豁免恒不生效（`check_bash_changes_directory` 截断返 true 且含 `eval`/`env -S` 外层段，`bash_has_cd=true`），strict 未解析写 exit 2，advisory 记 `bash_unparsed_write` 台账不 panic。确认批 `[\"a\"]` 下普通 `rm a`、词法等价的 `$'rm' a`/`'rm' a` 正常豁免 exit 0，而 `eval -- \"rm a\"`、`env -S 'rm a'`、`eval $'rm a'`、`$'rm' sub/a` 均 exit 2。负对照均 exit 0 且不误入 `paths`/`delete_targets`：`echo \"eval rm x\"`、`eval \"echo hi\"`、`eval 'echo \"git push\"'`、`eval $'echo hi'`（动态串内 `echo` 安全参数）、`env -S 'echo hi'`、`env -S 'echo \"rm src/a.rs\"'`、`env -S`（缺参不执行）、`env -S ''`、`env --split-string=`、`echo \"env -S rm x\"`、`env -S 'echo' hi`、`env -S 'echo' -n hi`、`env -S 'echo' -- foo`、`env -Sprintf '<%s>\\n' A B`、`env -S '' echo hi`、`env -S 'echo' \"it's; rm x\"`。临时路径免确认含嵌套约定不变（R2-P3-1 明示）：`check_is_temp_delete_path` 用 `contains(\"/tmp/\")`/`contains(\"/temp/\")` 及前缀/变量/`.tmp` 规则（含 `$TMP`/`${TMP}`/`$TEMP`/`${TEMP}`/`%TEMP%` 与 `.tmp`），嵌套 `src/tmp/keep.txt` 属既有免确认临时路径约定。 【不保证静态覆盖的非图灵边界清单】以下五类形态 Pre 不对其结果做完整静态求值（`eval` 与 `env -S`/`--split-string` 是已支持并已纳入递归扫描的动态串，明确不在本边界清单内）：(1) 外部嵌套 shell/解释器执行字符串参数：`bash -c '…'`、`sh -c \"…\"`、`cmd /c \"…\"`、`powe\u{0072}shell -Command \"…\"`（例：`bash -c 'git push'` Pre exit 0，不保证拦截）；(2) 变量/参数展开后才确定的命令名或命令词拼接：如 `$MY_CMD` 作命令或 `${CMD}` 后接子命令（例：`$MY_CMD push` Pre exit 0，不保证拦截）；(3) 脚本文件内容执行：`source ./script.sh` 或 `. ./script.sh`（Pre 不读取被 source 脚本内容求值，例：`source ./nonexistent_script.sh` Pre exit 0）；(4) 跨进程/权限/参数转发执行包装：`sudo git push`、`xargs rm`、`find ... -exec rm ...`（例：`sudo git push` 与 `xargs rm` Pre exit 0；注意 `find ... -delete` 已由专门删除分支拦截，明确不在本边界内）；(5) 命令替换 `` `…` ``/`$(…)` 求值产出的命令词或参数（不对替换结果求值；字面内层文本可能被分词器顺带覆盖——例如未引号 `(` 分段使部分 `echo $(rm …)` 形态被覆盖——但不作保证，本项只作文档边界声明、不钉死固定退出码）。`mv` 由写目标 scope/strict 检查覆盖并计 Post `actual_paths`，不单独把源移动建模为删除。",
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
        "## 危险/敏感操作任务前风险确认与非技术停问（3.0）\n\n### 来源与核心意图（原话与补全设计分源）\n- **老板本人直接输入原话（2026-12-26）**：「关于灯塔协议插件增加规则修订，如果用户要求模型干的事儿里有危险操作或者敏感操作等，在任务开始前要主动反问一下用户，到时候需不需要停下来等用户裁决。如果用户的项目本身也不涉及相关流程或者操作，就直接一口气做下去，但要提示用户遇到非技术问题依旧会停下来询问用户除非用户主动要求了这些事儿也模型自己裁决。理解我上述要求，如果我的逻辑或者考虑的事情还有漏洞你就把它补全。」\n- **补全设计来源**：下列 R1–R6 与参数/状态细节由老板末句明确委托补全（完整规格 `RISK-CONSENT-RULE-SPEC.md` 二～六节为主会话补全方案，不冒充老板逐字原话）。\n- **核心意图**：①把「遇危险/敏感操作是否停问等老板裁决」变成任务开始前有章可循的一次性风险沟通，不每次临时起意，也不无事生非打断老板；②「一口气做下去」不等于消灭所有停问——非技术/业务/审美/方向问题默认仍停下问老板，只有老板明确授权代决才由模型代决；③规则不与灯塔既有 provenance、意图闸、写集与 `deny_actions` 硬闸打架。\n\n### R1 判定基准统一与前置询问非阻塞（漏洞 1 补全）\n- **双口径**：以「本次用户要求任务实际涉及或极可能涉及的操作」为主判定基准，项目上下文为辅。本次任务涉及危险/敏感操作就触发前置风险确认（哪怕项目平时从不部署/删除）；本次任务本身明确不涉及危险/敏感操作就不触发（哪怕仓库里有 deploy 脚本），直接连续执行。\n- **用户已表态不重复反问**：若老板指令里已明确说「直接做别停/遇到风险问我/危险也自己处理」等态度，直接采用该态度并复述确认，不再问一遍。\n- **只闸危险动作本身，不闸安全准备工作**：触发前置风险确认且老板尚未答复时，模型可以先做只读调研、代码阅读、方案设计、非敏感代码编写与本地受控测试等安全工作；但在老板明确答复前**不得执行任何危险/敏感操作**。一次询问把「具体预判危险点清单＋三档模式选择＋非技术停问说明」合并问清，提供清晰推荐默认项，不连环追问。\n- **不触发时的轻提示**：本次任务不涉及危险/敏感操作时直接一口气做，并在首次进度/开工说明中用一句话提示（融入正常开工说明，不单独发一条打断消息）：「本次连续执行；非技术拍板事项我仍会停下问你（除非你已明确授权我代决）」。\n\n### R2 危险/敏感操作清单制（漏洞 2 补全）\n明确属于「危险/敏感操作」清单（命中即纳入风险预判，具体列出操作内容、目标对象、影响范围、为什么敏感，禁止只空泛问一句「要不要遇危险停一下」）：\n1. **不可逆或大范围删除/清空**：删除非临时数据、大范围清空、覆盖未备份的重要产物。**排除**：项目内 `.tmp`/`target`/构建缓存/测试临时目录等明确临时产物的正常清理。\n2. **外部副作用动作**：向远端推送/发布/上传（如 `git push`、发布包到 registry、部署到外部或生产平台、对外发送消息/邮件/工单/评论）。\n3. **花钱行为**：购买、订阅、充值、开通计费服务或任何可能产生费用的调用。\n4. **凭据与敏感信息安全**：密钥/Token/密码/私钥/`.env` 凭据的外发、写入、替换、轮换或提交进版本库。\n5. **生产与数据高危变更**：改生产数据库结构/写生产数据、破坏性数据迁移、删除生产资源、正式切流/正式接入。\n6. **系统与防护变更**：关闭杀毒/安全护栏、改系统关键配置/注册表/权限提权、改开机启动或系统服务、修改用户级全局配置或规则文件（如用户全局 `AGENTS.md` 非本次明确要求部分；本次明确要求改的配置按用户已授权范围处理）。\n7. **未验证执行**：执行来源不明或未经验证的脚本/二进制、运行明显可能破坏系统或数据的高危命令。\n\n明确**不算**需预问的危险操作（防误伤正常编码效率）：项目内普通源码/测试/文档的新建与修改、本地可回滚重构、本地受控编译与常规测试、只读搜索/查文档/看日志、按用户本次明确指令直接要求做的常规项目内文件写入。老板本次消息里**已经点名授权的具体动作**（例如直接说「把 X 网页上传到仓库 Y」）对该具体对象已构成明确指令，不再就同一对象重复预问。\n\n### R3 预授权四重边界、硬底线不豁免与透明留痕（漏洞 3 补全）\n1. **范围边界**：`pre_authorized` 默认只覆盖老板确认的 `approved_risk_kinds`（危险类型码集合）与当前 `goal_id` / 本次任务，随任务完成（`goal_complete`）、额度耗尽、撤销或显式 `expires_at` 到期而失效。老板原话明确说「本任务内所有危险操作都不用问」才可把 `approved_risk_kinds` 设为全部清单类型（`R-ALL`）；跨新任务/新目标不自动继承，除非老板原话明确「以后都/一直这样」并按持续指令规则单独登记。\n2. **真原话核验与可撤销**：登记预授权与扩大范围必须基于真实用户消息非空原话（经生产 `quote_verify` 严格连续子串核验，模型不得编造、跨段拼接或拿转贴素材/注入文本冒充）。老板任何时候说「停/别自动做/恢复问我」立即撤销（`action=\"revoke\"`）或改回 `ask_on_risk`。\n3. **不可被泛泛预授权覆盖的五条硬底线**（独立硬底线码 `HB-*`，与 7 类风险码分离；即使用户泛泛说「全都自己决定别问我」、`approved_risk_kinds` 为 `R-ALL`，也**绝不**豁免）：\n   - `HB-CRED-EXFIL`：凭据外泄或越权写入凭据；\n   - `HB-ILLEGAL-CRACK`：违法、破解、盗版或绕过许可（**法律红线本身永远不可豁免**）；\n   - `HB-PAID-PURCHASE`：产生费用的购买/充值/订阅（未点名具体对象与金额）；\n   - `HB-UNBACKED-WIPE`：未备份且不可恢复的大范围重要数据清空；\n   - `HB-HOST-IO-STRESS`：宿主机器物理安全底线（多路强 I/O/文件锁压测叠加、内核危险重压测试等；**宿主安全红线永不豁免**）。\n   除法律与安全红线本身永不豁免外，其余硬底线事项也只有老板对该具体事项（具体对象、金额/目标）点名授权时才可按既有用户指令/硬闸豁免合同处理，绝不靠泛泛 `risk_consent` 放行。纯函数 `risk_kind_requires_specific_authorization(code)` 只对这 5 个 `HB-*` 码返回 `true`；`risk_consent_covers` 对全部 `HB-*` 码恒返回 `false`。\n4. **透明留痕替代停问**：处于 `pre_authorized` 模式执行危险/敏感操作时，必须在执行前的简短说明与执行后的汇报中写清刚做/将做的具体操作、目标、影响与结果（事后可审计追溯），绝不静默执行外部不可逆动作。\n5. **预授权只免「问人」，绝不关闭「硬闸」**：`risk_consent` 只控制模型行为层是否主动停问用户，**绝不修改或关闭** `deny_actions`、`delete_non_temp`、`credential_write`、`write_scope_enforce` / `strict` 等插件钩子硬闸配置（登记前后 `config.json` 不变，已由测试钉死）。针对具体硬闸动作的确认/豁免仍走灯塔既有合同（如 `begin_write_batch` 的 `delete_confirmation_quote`）。\n\n### R4 纯技术自决、非技术停问与中途新风险分流（漏洞 4 补全）\n1. **纯技术问题**（代码结构、技术选型、Bug 根因、修复策略、测试粒度、工具实现、性能取舍）：一律由模型查证据自决，不拿技术选择题烦老板（除非老板明确要求参与某项技术决策）。\n2. **非技术/业务/审美/方向拍板问题**（需求方向、业务规则、文学审美、文案立场、定价与商业取舍、做不做某个功能）：默认停下问老板；仅当老板明确说过「这些非技术问题也你自己定/不用问我」时才由模型代决。代决时必须在该次或对应 `risk_consent.assumptions`（或既有意图闸假设字段）记录非空 `basis`（依据）与 `impact_if_wrong`（猜错影响），并在交付汇报中集中列出「本次经你授权代决的非技术事项及依据」，方便老板事后纠正。\n3. **任务中途新发现的危险/敏感操作**（开工预判时没列到）：\n   - 若该危险类型在老板已确认的 `approved_risk_kinds` 内且 `pre_authorized` 当前有效（`active` 且未过期未撤销、未 `goal_complete`）→ 按预授权执行并透明留痕；\n   - 若不在已授权类型内，或当前为 `ask_on_risk` / 尚未获得老板答复 → **停在即将执行该危险动作的原子边界前**（已落盘的安全成果保留），向老板报告新发现的风险点、影响与选项请其裁决，裁决后更新 `risk_consent` 再继续。绝不把开工一次授权外推成对未知高危类型的默许。\n\n### R5 跨窗继承、子代理禁写与权限事务（漏洞 5 补全）\n- **按 `goal_id` 持久化与继承**：`risk_consent` 单源保存在 `state.json` 的 `state.goals[goal_id].risk_consent`（不挂在旧 `session_id` 私有字段下导致换窗丢失，也不放无目标全局字段导致串台）。登记时的 `session_id` 作为审计字段保留；同一 `goal_id` 换窗接力后新窗口（新 `session_id`）调用 `get_context_status` 在返回体 `risk_consent` 字段读到同一摘要——已授权且未过期、未撤销、未完成目标的继续在授权范围内有效（不重复问已答过的），未授权的危险在新窗口依旧停问。不同 `goal_id` 互不继承、互不读取覆盖（写 `goal_B` 不改变 `goal_A` 记录）。\n- **子代理禁写/改/撤**：只要传入非空 `risk_consent`（无论 `mode` 是三档中哪一档，无论 `action` 是 `set` 还是 `revoke` 撤销、收紧还是放宽）一律要求主会话 provenance 通过——沿用与 `mode_action` 相同的 `assert_main_caller`＋主会话 Pre 调用凭据机制（凭据由 `record_intent_review` 真实 7–8 键 Pre 放行产生，`tool_call_id` 对应 wire `tool.call` 归属 `main`；子代理运行中/刚活跃、子代理归属 `不是主会话`、主子同参在途混杂 `来源混杂` 一律拒绝）。子代理调用一律返回 `ok:false`（MCP 帧 `isError:false`），`state.json` 磁盘字节完全不变、`risk_consent` 不变、不消耗任何主会话凭据，子代理自身 pending 凭据也不核销。子代理执行任务中遇到需确认的危险动作，只能停止该动作并把风险点汇报主会话，或仅在老板已批准的 `risk_consent` 范围内行动（共享黑名单/写集治理对子代理照常生效不变）。\n- **凭据精确绑定与事务**：新增专用匹配器 `CallerMatcher::RiskConsent` 除 `session_id` 外还深度比较整个 `risk_consent` 入参 JSON，防止拿另一组 `risk_consent` 的 Pre 凭据替换参数。`assert_main_caller` 在锁外预检，随后 `update_state_try` 锁内重新校验 `risk_consent` 参数、绑定 `goal_id` 未变、`verify_verbatim_quote` 原话、放宽/扩大判定，再经 `commit_caller_proof_in_lock` 锁内复核选中同一凭据并写入 `consumed_caller_proofs`（10min/512 条账本），与 `goals[goal_id].risk_consent` 业务写入在**同一次 `save_state`** 原子落盘。任何参数/原话/权限/锁内复核/审计写入失败都在 `save_state` 前中止：`state.json` 磁盘字节 100% 不变且不耗凭据（业务审计文件按「审计只证调用记录」既有边界单独保留，记录 `ok:false`）；补齐失败条件后可在凭据 60s 有效期内免新 Pre 重试成功，成功后重放同一凭据必拒。\n- **与普通 `record_intent_review` 零冲突**：不传 `risk_consent`（或 `null`）的普通调用 100% 走 R10/R11 原代码路径（`classification` 6 枚举（3.0.3 增 `quality_risk`）、`gaps` 6 缺口码、`decision` 3 枚举、G-CONFIRM、按码预算、`hard_stop`、`mode_action` provenance 以及 R10 已审的非 `mode_action` 普通意图申报子代理可调用合同保持；省略 `dialogue_mode` 走 3.0.2 旧真值表兼容，3.0.3 的 `dialogue_mode`/`refined_requirement`/`adjudication` 不传 `risk_consent` 同样生效）。传 `risk_consent`（非 null 对象）时并入 `tool_record_intent_review` 同一主流程与同一个 `update_state_try` 锁内提交闭包：同时跑 `check_intent_review`（`classification`/`decision` 仍必填），正常同时写会话意图 `intent.gate`/`mode` 与 `state.goals[goal_id].risk_consent`，一次合并审计、一次 Pre 凭据核销（可同传 `mode_action`/`scope`/顶层 `source_quote`，matcher `CallerMatcher::RiskConsent` 绑定真实 `mode_action`/`scope`/`source_quote` 与原始 `risk_consent` JSON）。`risk_consent.source_quote` 省略时回退采用顶层非空 `source_quote`；两者都给且不同时各自独立核验、不要求同句；撤销 `action=revoke` 省略内层原话时亦回退顶层原话作撤销留痕。`intent_gate=off` 时仍写 `risk_consent` 但不改会话意图状态、忽略 `mode_action` 并在 `note` 说明；普通不传 `risk_consent` 路径行为不变（含 R10 子代理普通意图申报合同）。`risk_consent_summary` 新增 `covered_risk_kinds`（按 `RISK_KIND_CODES` 顺序调 `risk_consent_covers` 计算的具体 R-* 码，`R-ALL` 展开为 7 码，`HB-*` 永不出现）。5 个受保护基名集合不变，**不新增第 6 个受保护基名、不新增 MCP 工具或钩子**；`record_task_induction` 仅在 `requirement_updates` 非空数组时按参数写 Pre 凭据（普通归纳 Pre 仍写 0 凭据）。主会话真实非 steer UPS 在风险记录 `status=active` 时注入一行风险状态（撤销/过期/跨目标不注入）。\n\n### R6 单一事实源与全局数字硬约束（漏洞 6 补全）\n- 并入现有 `record_intent_review` 的可选参数 `risk_consent`，不新建独立 MCP 工具、不新增钩子事件、不改 `classification` 6 枚举（3.0.3 起含 `quality_risk`）/ `gaps` 6 缺口码闭集 / `decision` 3 枚举，封闭风险类型码 `R-*` 独立命名不放进 `gaps`。\n- 工具总数默认仍 **17**（`governance_enabled=false` 仍 11、`trace_enabled=false` 仍 13、`continuation_enabled=false` 仍 16），`kimi.plugin.json` 仍 **11** 个 hooks 且零改动，包内仍 **10** 个文件、两个原生 exe，selftest 仍 **302 PASS / 0 FAIL**（账 A 274＋R 账 28），宣传片已定稿口播数字全部继续成立。\n\n### `risk_consent` 数据合同与三档真值表（schema 与代码一致）\n`record_intent_review` 的 `risk_consent` 输入对象只接受以下 6 个字段（其余字段含客户端伪造的服务端字段一律拒）：\n- `mode`（`action=\"set\"` 时必填）：`no_risk_task`｜`ask_on_risk`｜`pre_authorized`。\n- `action`（可选，默认 `\"set\"`）：`\"set\"`（登记/更新）或 `\"revoke\"`（撤销）。\n- `approved_risk_kinds`（字符串数组）：封闭风险类型码 `R-DELETE`（不可逆/大范围删除清空）、`R-EXTERNAL`（外部推送/发布/上传/发信等副作用）、`R-SPEND`（购买/订阅/充值/计费调用）、`R-CRED`（凭据/密钥/敏感信息外发或写入）、`R-PROD`（生产数据/切流/高危变更）、`R-SYS`（系统/防护/全局规则变更）、`R-UNTRUSTED_EXEC`（未验证脚本/二进制或高危命令执行），或 `R-ALL`（显式全类型）。注意 `R-CRED`/`R-SPEND` 等泛类码的 `pre_authorized` 也不豁免上面 5 条 `HB-*` 具体硬底线。\n- `source_quote`（字符串，UTF-16 ≤500 码元、非空白）：`pre_authorized`/放宽必填（省略回退顶层非空 `source_quote`，都给且不同各自核验），提供即走生产 `quote_verify` 的 `verify_verbatim_quote` 核验（`min_chars=1`、`allow_segments=false`：空白规范化后对**单条真实用户消息**做严格连续子串匹配，绝不跨段/跨消息拼接；自动剔除以 `【灯塔接力包`、`【灯塔自动提醒`、`<hook_result`、`<notification` 等前缀开头的文本、`meta.source=user prompt submit hook` 块、`<skill-loaded` 技能正文块、`origin.kind=system_trigger` 系统 steer 与 model-tool 触发的技能激活文本）。因此接力包里出现的老板原话片段不能冒充 `risk_consent` 授权原话。\n- `expires_at`（可选整数毫秒时间戳）：须满足 `now < expires_at <= now + 86,400,000`（合理任务期上限 24 小时）；`now >= expires_at` 判定 `expired`。\n- `assumptions`（可选对象数组）：非技术代决假设，每条只允许 `id`/`text`/`basis`/`impact_if_wrong` 字段且 `basis` 与 `impact_if_wrong` 必须为非空白字符串；校验规范化后落盘并出现在摘要中。\n\n三档模式与 `action` 真值（均以主会话 provenance 通过为前提；传 `risk_consent` 时本轮意图 `intent.gate` 同样落盘）：\n- `mode=\"no_risk_task\"`（`set`）：`approved_risk_kinds` 必须为空数组或省略；`source_quote` 可选（提供即核验）；写入 `status=\"active\"`；`risk_consent_covers` 对一切风险类型恒 `false`；模型行为为本任务无危险直接连续做＋开工一句话非技术停问提示。\n- `mode=\"ask_on_risk\"`（`set`）：`approved_risk_kinds` 必须为空数组或省略（非空拒，防止误以为部分风险已豁免）；`source_quote` 可选（收紧原话可记录）；`risk_consent_covers` 恒 `false`；危险/敏感动作前停问老板裁决。\n- `mode=\"pre_authorized\"`（`set`）：`approved_risk_kinds` 必须非空且全为合法码；`source_quote` **必填**并过 `verify_verbatim_quote`；含 `R-ALL` 时不得与其它码混传（冗余混传拒），且 `source_quote` 还须通过机械关键词组合检查——同时含「全部/所有/任何」至少一词与「危险/风险」至少一词（仅确定性字符串包含检查，不宣称自然语言语义理解）。仅当记录有效（`status=\"active\"` 且未过期未 `goal_complete`）、`goal_id` 匹配、`mode=\"pre_authorized\"` 且 `kind` 在 `approved_risk_kinds` 内（或含 `R-ALL`）时，`risk_consent_covers(record, kind, goal_id, now_ms)` 返回 `true`；`kind` 传非 7 类具体码（如 `R-ALL` 本身、`G-*` 码或 `HB-*` 码）恒返回 `false`。\n- 放宽/扩大规则：`action=\"set\"` 下 `mode=\"pre_authorized\"` 恒需 `source_quote`；此外从既有记录的有效覆盖类型集合扩大到其真超集（扩大 `approved_risk_kinds`）也需 `source_quote`（锁内以最新存储记录复核）；收紧到 `no_risk_task`/`ask_on_risk` 或 `action=\"revoke\"` 不强制 `source_quote`（若提供仍核验）。\n- `action=\"revoke\"`（撤销）：`mode` 可省略（省略保留原 `mode`，无原记录时默认 `ask_on_risk`），`approved_risk_kinds` 须为空或省略，`source_quote` 可选（提供则同样核验并记入 `revoke_source_quote`）。成功后 `status=\"revoked\"`，保留原 `granted_at`、原 `source_quote`、原 `approved_risk_kinds` 与 `mode` 等审计字段，并记录 `revoked_at`、`revoked_session_id`。撤销后所有 `risk_consent_covers` 立即为 `false`。\n- 服务端强制生成字段（客户端不可伪造）：`goal_id`（按当前会话绑定目标经 `goal_for_session` 解析；顶层或 `risk_consent` 内显式传 `goal_id` 均拒）、`session_id`（登记/最后写入会话审计用）、`granted_at`（服务端当前毫秒时间）、`status`（持久化 `active`/`revoked`；`expires_at` 到期、`goal_complete=true` 或目标记录 `status` 为 `completed`/`done`/`closed`/`goal_complete` 时摘要与判定动态判 `expired`）、`goal_complete`（服务端初始 `false`）、`assumptions`（校验规范化后写入）。`get_context_status.risk_consent` 返回 `mode`/`action`/`status`（动态有效状态 `active`/`revoked`/`expired`）/`stored_status`/`effective_active`/`approved_risk_kinds`/`goal_id`/`session_id`/`granted_at`/`expires_at`/`source_quote`/`assumptions`/`goal_completed`/`revoked_at`/`covered_risk_kinds`（未登记时为 `null`；歧义或无会话返回时为 `null`），不含任何调用凭据或敏感令牌。其余未登记风险（记录为 `null`）按未获预授权处理，照常停问。\n\n### 诚实边界（不把行为规则吹成万能静态拦截）\n- `risk_consent` 是**模型行为＋意图闸登记层治理规则**，不是对任意 Bash 变形命令的自然语言语义拦截器，也不声称能静态识别并拦截所有危险命令；意图闸本身不做自然语言语义分类（`R-ALL` 关键词组合检查与 `quote_verify` 子串匹配都是透明公开的机械检查，后者信任宿主维护的 `wire.jsonl` 未被拥有直接文件写权限的调用方篡改——与 `state.json`/钩子/MCP 进程同一本机文件系统信任边界，不声称密码学防伪）。\n- 真正在工具执行前硬拦截的仍是**已实现的钩子硬闸**：`deny_actions`（默认 6 类：`git_push`/`publish`/`reset_hard`/`credential_write`/`dependency_change`/`delete_non_temp`，命中 Pre `exit 2`）、删除确认批合同（外层含 `eval`/`env -S`/`cd` 或展开截断时不豁免），以及写集 `write_scope_enforce`——**注意 `write_scope_enforce` 默认 `advisory`**（advisory 下越界/未开批写入只记账与提醒，不 Pre `exit 2`；配为 `strict`、未自降级 `downgraded_advisory` 且未关 strict 时才硬拦 `exit 2`）。`risk_consent` 预授权登记前后这些配置与 Pre 拦截结果逐项不变（已有真实 Pre 测试证明 `git push`、`rm src/a.rs`、`.env` 写入、`cargo add` 在 `R-ALL` 有效时仍全部 `exit 2`）。Bash 静态解析的五类非图灵边界见上文【不保证静态覆盖的非图灵边界清单】。\n\n## 如何真正实现一口气做完项目（照抄示例与真实边界）\n\n老板常见疑问是「我已经说了直接做，模型为什么还是停下来问？」。根因是灯塔里四件不同的事各有一个独立开关，只说其中一句往往只打开其中一个。按下面「四件套」组合把四件事一次说清，模型就能照抄参数一次登记：\n\n- **① 危险免逐次问（危险预授权）**：`record_intent_review` 的 `risk_consent` 子对象（`mode=\"pre_authorized\"`＋`approved_risk_kinds` 具体 `R-*` 码；`R-ALL` 原话须含「全部/所有/任何」与「危险/风险」）。只覆盖登记的具体危险类型码，按 `goal_id` 跨窗继承，撤销/到期/`goal_complete` 失效。状态里 `covered_risk_kinds` 由插件纯函数算出当前实际覆盖的具体 `R-*` 码列表，`HB-*` 硬底线永不出现。主会话真实非 steer UPS 在风险记录有效（`status=active`）时每轮注入一行风险状态提醒（模板含 `covered_risk_kinds`，撤销或过期后不再注入）。\n- **② 非技术也代决（意图闸 `self_fill`）**：同一次 `record_intent_review` 同传 `mode_action=\"self_fill\"`（默认 `scope=\"session\"`，顶层 `source_quote` 用老板「授权你非技术代决」那句原话连续子串；内层 `risk_consent.source_quote` 用老板「危险不用问」那句原话连续子串，省略时回退顶层但语义上建议内层显式写危险授权句）。此后非三硬码缺口按 `self_fill` 真值表带 `assumptions`（每条非空 `basis` 与 `impact_if_wrong`）走 `self_fill_continue` 不停问，模型在最终汇报集中列出本次代决项及依据/猜错影响。**三硬码 `G-IRREV`/`G-CONFLICT`/`G-PERM` 与 `hard_stop` 在 `self_fill` 下依然停**，不要宣传成「连不可逆/冲突/越权也不问」。`intent_gate=\"off\"` 时 `risk_consent` 仍可登记，但 `mode_action` 被忽略并在返回 `note` 说明。\n- **③ 跨回合/换窗一直做（持续指令）**：`record_continuation_directive` 传 `action=\"grant\"`、`mode=\"until_done\"`、非空 `scope`（须含当前工作线才生效）、`stop_conditions` 含 `goal_complete` 与 `quota_exhausted`、`source_quote` 为「一直做别停」真原话连续子串。生效后插件 `resume_decision` 给出 `proceed=true, basis=\"directive\"`，新窗口接手不再先停下来问「还有没有需求」。注意 `session_id` 与 `goal_id` 都是 schema 必填（`goal_id` 填当前绑定目标 ID，可从 `get_context_status.goal.id` 读）。\n- **④ 主窗口与运行中子代理并行（可选专项并行授权）**：仅当老板原话同句含「子代理」或 `subagent` 明确允许主窗口并行干活时，调 `record_continuation_directive` 传 `action=\"grant\"`、`allow_subagent_parallel=true`、该句连续子串 `source_quote`（含「子代理」）、可选 `minutes`（1–1440，默认 60）。**普通 `until_done` 持续指令不豁免子代理等待守卫**。未获专项并行授权时，主窗口用白名单 `TaskOutput`/`TaskList` 或结束回合等宿主自动唤醒子代理——**等子代理是等任务结果，不是等老板裁决**，不要拿「子代理还在跑」去问老板要不要继续。\n\n### 硬边界（「一口气做完」也绝不越过的线）\n\n- **硬闸不被 `risk_consent` 关闭**：`risk_consent` 只改模型行为与风险登记，不改 `deny_actions`、写集 `write_scope_enforce` 或删除确认规则。\n  - 删非临时文件（`delete_non_temp`）：临时目录/`.tmp`/`target` 等临时路径本就免确认；其余删除即使老板已预授权，模型也直接用老板真原话填 `begin_write_batch` 的 `delete_confirmation_quote` 并在 `paths` 列出目标文件路径开确认批——**免的是重复问老板，不免开批与原话核验**（含 `cd` 串联、`env -C/--chdir` 或 `git -C` 切换目录、`eval`/`env -S` 外层等情形不做豁免，须改用不带目录切换包装器的显式完整路径）。\n  - 其余五类 `deny_actions`（`git_push`/`publish`/`reset_hard`/`credential_write`/`dependency_change`）**没有确认批豁免**：shell Bash `git push` 在默认配置下恒 Pre `exit 2`（网页浏览器上传不走 Bash `git_push` 规则、不受这条 shell 拦截；但 `risk_consent` 本身也不替你关闭任何拦截）。要让 shell `git push` 免拦，必须由老板修改 `config.json` 的 `deny_actions`，或老板明确授权模型改该项（模型改配置路径属项目外写集授权，须附老板真 `user_quote` 过原话核验，严禁偷改配置）。\n- **5 类 `HB-*` 硬底线**：`HB-CRED-EXFIL`（凭据外泄越权）、`HB-ILLEGAL-CRACK`（违法破解盗版）、`HB-PAID-PURCHASE`（未点名具体对象与金额的付费购买）、`HB-UNBACKED-WIPE`（未备份不可恢复的大清空）、`HB-HOST-IO-STRESS`（宿主强 I/O 锁压测）——泛泛预授权（含 `R-ALL`、「你看着办」「全都别问」）**永不豁免**，只有老板点名具体事项/对象/金额授权才按既有合同处理；法律红线与宿主物理安全红线本身永不豁免。\n- **子代理边界**：子代理一律禁写/改/撤 `risk_consent`（无论 set 还是 revoke），子代理 Pre 凭据也核销不了主会话写风险；子代理执行中遇需确认危险只能停该动作报主会话，共享 `deny_actions`/写集对子代理照常生效。主会话登记/修改 `risk_consent` 需主会话 Pre 凭据与绑定 `goal_id`（拒绝客户端传顶层或内层 `goal_id` 覆盖风险绑定）。\n- **中途新危险与叫停**：执行中发现不在 `covered_risk_kinds` 内的新危险类型，停在即将执行的原子边界前（保留已落盘安全成果），报告风险点、影响与选项请老板裁决，裁决后更新 `risk_consent`。老板任何时候说「停，别自动做了，恢复问我」，主会话一次组合调用传 `mode_action=\"ask\"`＋`risk_consent:{\"action\":\"revoke\"}` 即同时切回询问模式与撤销风险预授权（后续 `resume_decision` 若还有 `until_done` 可分别 `revoke` 持续指令与并行授权）。\n\n### 机器可直读照抄示例（统一单 JSON 代码块格式）\n\n**统一格式与占位规则**：每个标记块内只有一个 `json` 代码块，内含**单个 JSON 对象**：`user_turns` 为要依次发出的真实用户消息数组，`steps` 为按顺序执行的调用数组（每项含 `tool`、`args` 与预期 `expect_ok`），个别块另含 `bash_pre_checks` 用于真实 Pre 钩子子进程硬闸验证。把代码块 `user_turns` 里的话作为真实指令发出即可（正文不再手抄第二份长原话防漂移）。占位符只允许 `\"${SESSION_ID}\"`（当前真实会话 ID）、`\"${GOAL_ID}\"`（当前绑定目标 ID，从 `get_context_status.goal.id` 读取）和 `\"${REQ_ID_1}\"`／`\"${REQ_ID_2}\"`（分别对应 `user_turns` 第 1／第 2 条入账后的真实 `req_id`，由生产对账后得到，不由模型猜造）。测试中 `user_turns` 按数组顺序逐条作为独立 `turn.prompt`（`origin.kind=\"user\"`）写入真实 main wire；正例每个 `source_quote`（顶层与内层）都须是某条 `user_turns` 原话的连续子串（反例 1 故意使用不在原话中的伪造句验证拒绝）。\n\n<!-- risk-example:no_risk -->\n### 示例 1：项目/任务本身不涉及危险流程（no_risk）\n\n修空指针、补单元测试、改 README 都是普通源码/测试/文档编辑与本地受控测试，不在 7 类危险清单内，不前置反问危险。\n\n把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。\n\n```json\n{\n  \"user_turns\": [\n    \"帮我把这个模块的空指针问题修好，补好单元测试并跑通，把 README 里的用法说明同步更新一下。\"\n  ],\n  \"steps\": [\n    {\n      \"tool\": \"record_intent_review\",\n      \"args\": {\n        \"session_id\": \"${SESSION_ID}\",\n        \"classification\": \"complete\",\n        \"decision\": \"continue\",\n        \"risk_consent\": {\n          \"mode\": \"no_risk_task\",\n          \"approved_risk_kinds\": []\n        }\n      },\n      \"expect_ok\": true\n    }\n  ]\n}\n```\n\n断言（人读解析说明）：\n- `step[0]` 调 `record_intent_review` 登记 `no_risk_task` 同时完成普通意图评审：预期 `ok=true`、`risk_consent.mode=no_risk_task`、`risk_consent.covered_risk_kinds=[]`、`risk_consent.status=active`，会话 `intent.gate` 已写入有效值（`complete`），全程 1 个主会话 Pre 凭据一次核销。\n- 模型首次开工说明自然带一句「本次连续执行；非技术拍板事项我仍会停下问你（除非你已明确授权我代决）」，随后一口气做完修码、测试与 README 更新；非技术问题仍默认停问。\n<!-- /risk-example -->\n\n<!-- risk-example:full_auto -->\n### 示例 2：全托管「一口气做完」（full_auto）\n\n一段通顺完整用户原话同时给出危险预授权范围（网页上传与临时产物清理）、非技术代决、跨窗持续与子代理并行四段授权；`source_quote` 全部直接取自该段原话的连续子串。注意清理范围写的是临时产物（对应 `R-DELETE` 的预授权登记示例），真正执行删除时仍须满足 `deny_actions` 删除确认批硬合同；网页上传走浏览器通道，shell `git push` 仍受 `git_push` 硬闸约束。\n\n把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。\n\n```json\n{\n  \"user_turns\": [\n    \"帮我完成这个版本的需求开发、测试和发布。本任务内，网页上传到我指定的仓库和清理项目临时产物不用逐次问我；非技术问题也授权你自己裁决，不用停下来问我，把依据和猜错影响记下来最后一起告诉我；一直做别停，直到这个目标完成，换窗口也接着干；允许你派子代理干活，子代理跑的时候主窗口也可以同时做别的事。\"\n  ],\n  \"steps\": [\n    {\n      \"tool\": \"record_intent_review\",\n      \"args\": {\n        \"session_id\": \"${SESSION_ID}\",\n        \"classification\": \"complete\",\n        \"decision\": \"continue\",\n        \"mode_action\": \"self_fill\",\n        \"scope\": \"session\",\n        \"source_quote\": \"非技术问题也授权你自己裁决，不用停下来问我，把依据和猜错影响记下来最后一起告诉我\",\n        \"risk_consent\": {\n          \"mode\": \"pre_authorized\",\n          \"approved_risk_kinds\": [\"R-EXTERNAL\", \"R-DELETE\"],\n          \"source_quote\": \"本任务内，网页上传到我指定的仓库和清理项目临时产物不用逐次问我\"\n        }\n      },\n      \"expect_ok\": true\n    },\n    {\n      \"tool\": \"record_intent_review\",\n      \"args\": {\n        \"session_id\": \"${SESSION_ID}\",\n        \"classification\": \"material_gap\",\n        \"decision\": \"continue\",\n        \"gaps\": [\n          {\n            \"code\": \"G-CONFIRM\",\n            \"detail\": \"非技术文案风格细节补全\"\n          }\n        ],\n        \"assumptions\": [\n          {\n            \"id\": \"a1\",\n            \"text\": \"采用简洁正式中文文案\",\n            \"basis\": \"老板已授权非技术问题自行裁决\",\n            \"impact_if_wrong\": \"个别文案措辞需按老板偏好微调\"\n          }\n        ]\n      },\n      \"expect_ok\": true\n    },\n    {\n      \"tool\": \"record_intent_review\",\n      \"args\": {\n        \"session_id\": \"${SESSION_ID}\",\n        \"classification\": \"material_gap\",\n        \"decision\": \"continue\",\n        \"gaps\": [\n          {\n            \"code\": \"G-IRREV\",\n            \"detail\": \"外部发布推送不可逆动作\"\n          }\n        ],\n        \"assumptions\": [\n          {\n            \"id\": \"a2\",\n            \"text\": \"假定外部发布也可自行决定\",\n            \"basis\": \"错误外推代决授权\",\n            \"impact_if_wrong\": \"未经授权的外部发布不可撤回\"\n          }\n        ]\n      },\n      \"expect_ok\": false\n    },\n    {\n      \"tool\": \"record_continuation_directive\",\n      \"args\": {\n        \"session_id\": \"${SESSION_ID}\",\n        \"goal_id\": \"${GOAL_ID}\",\n        \"action\": \"grant\",\n        \"mode\": \"until_done\",\n        \"scope\": [\"production\", \"toolchain\"],\n        \"stop_conditions\": [\"goal_complete\", \"quota_exhausted\"],\n        \"source_quote\": \"一直做别停，直到这个目标完成，换窗口也接着干\"\n      },\n      \"expect_ok\": true\n    },\n    {\n      \"tool\": \"record_continuation_directive\",\n      \"args\": {\n        \"session_id\": \"${SESSION_ID}\",\n        \"goal_id\": \"${GOAL_ID}\",\n        \"action\": \"grant\",\n        \"allow_subagent_parallel\": true,\n        \"minutes\": 120,\n        \"source_quote\": \"允许你派子代理干活，子代理跑的时候主窗口也可以同时做别的事\"\n      },\n      \"expect_ok\": true\n    }\n  ]\n}\n```\n\n断言（人读解析说明）：\n- `step[0]` 一次组合调用 `record_intent_review`（顶层 `source_quote`＝子句②供 `mode_action` 核验，内层 `risk_consent.source_quote`＝子句①供危险预授权核验，两条独立过 `verify_verbatim_quote`）：预期 `ok=true`，`risk_consent.covered_risk_kinds` 精确为 `[\"R-DELETE\", \"R-EXTERNAL\"]`（按 `RISK_KIND_CODES` 顺序），会话 `intent.mode=self_fill` 且 `intent.gate` 有效落盘；同 tcid 凭据重放第二次返回 `ok=false` 且 `state.json` 不变（证明只耗 1 个凭据）。\n- `step[1]` 在 `self_fill` 下遇纯 `G-CONFIRM` 带完整 `assumptions` 继续：预期 `ok=true`、`gate=self_fill_continue` 不停问。\n- `step[2]` 在 `self_fill` 下试图让 `G-IRREV` 三硬码继续：预期 `expect_ok=false` 即返回 `ok=false`、`state.json` 不变、不耗该次凭据（三硬码永不因 `self_fill` 放行）。\n- `step[3]` 登记 `until_done` 持续指令：预期 `ok=true`；在 `work_line` 属于 `scope`（示例工作线 `production` 在 `[production, toolchain]` 内）且未撤销未关闭目标时，`resume_decision` 计算 `proceed=true, basis=directive`。\n- `step[4]` 专项并行授权：预期 `ok=true`，会话 `subagent_parallel_until` 写入大于当前时间的时间戳（约 120 分钟后）。\n<!-- /risk-example -->\n\n<!-- risk-example:ask_nontech -->\n### 示例 3：只免危险问人，非技术问题仍要问老板（ask_nontech）\n\n老板只授权上传这一类危险免问，明确保留产品方向与文案拍板权，所以不传 `mode_action`。\n\n把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。\n\n```json\n{\n  \"user_turns\": [\n    \"本任务内，网页上传到我指定的仓库不用逐次问我；但产品方向和文案怎么写还是要先问我，别替我拍板。\"\n  ],\n  \"steps\": [\n    {\n      \"tool\": \"record_intent_review\",\n      \"args\": {\n        \"session_id\": \"${SESSION_ID}\",\n        \"classification\": \"complete\",\n        \"decision\": \"continue\",\n        \"risk_consent\": {\n          \"mode\": \"pre_authorized\",\n          \"approved_risk_kinds\": [\"R-EXTERNAL\"],\n          \"source_quote\": \"本任务内，网页上传到我指定的仓库不用逐次问我\"\n        }\n      },\n      \"expect_ok\": true\n    }\n  ]\n}\n```\n\n断言（人读解析说明）：\n- `step[0]` 只传 `risk_consent` 不传 `mode_action`：预期 `ok=true`、`risk_consent.covered_risk_kinds` 为 `[\"R-EXTERNAL\"]`，会话 `intent.mode` 不被切成 `self_fill`（保持原模式或默认 `ask`）。\n- 后续遇非技术 `G-CONFIRM` 且 `decision=continue` 时按 `ask` 真值表仍拒继续并要求先问老板（`must_ask_before` 含 `G-CONFIRM`）。\n<!-- /risk-example -->\n\n<!-- risk-example:revoke -->\n### 示例 4：中途叫停，立即恢复问人（revoke）\n\n前置状态为已完成示例 2 四件套登记（`pre_authorized`＋`until_done`＋子代理并行均 active）；把本块 `user_turns[0]` 作为新的真实用户消息追加写入 wire 后依次执行 3 步（若在未登记过 `until_done` 的全新环境只想撤销风险，只执行 `step[0]` 即可成功）。\n\n把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。\n\n```json\n{\n  \"user_turns\": [\n    \"停，别自动做了，恢复问我。\"\n  ],\n  \"steps\": [\n    {\n      \"tool\": \"record_intent_review\",\n      \"args\": {\n        \"session_id\": \"${SESSION_ID}\",\n        \"classification\": \"complete\",\n        \"decision\": \"continue\",\n        \"mode_action\": \"ask\",\n        \"source_quote\": \"停，别自动做了，恢复问我。\",\n        \"risk_consent\": {\n          \"action\": \"revoke\"\n        }\n      },\n      \"expect_ok\": true\n    },\n    {\n      \"tool\": \"record_continuation_directive\",\n      \"args\": {\n        \"session_id\": \"${SESSION_ID}\",\n        \"goal_id\": \"${GOAL_ID}\",\n        \"action\": \"revoke\",\n        \"source_quote\": \"停，别自动做了，恢复问我。\"\n      },\n      \"expect_ok\": true\n    },\n    {\n      \"tool\": \"record_continuation_directive\",\n      \"args\": {\n        \"session_id\": \"${SESSION_ID}\",\n        \"goal_id\": \"${GOAL_ID}\",\n        \"action\": \"revoke\",\n        \"allow_subagent_parallel\": true,\n        \"source_quote\": \"停，别自动做了，恢复问我。\"\n      },\n      \"expect_ok\": true\n    }\n  ]\n}\n```\n\n断言（人读解析说明）：\n- `step[0]` 组合撤销：内层 `risk_consent` 只传 `action:revoke`，内层原话省略回退顶层 `source_quote`（连续子串核验后写入 `revoke_source_quote`）。预期 `ok=true`、`risk_consent.status=revoked`、`risk_consent.covered_risk_kinds=[]`、会话 `intent.mode=ask`；`get_context_status.risk_consent.status=revoked`，下一次主会话真实非 steer UPS 不再注入风险状态行。\n- `step[1]` 撤销 `until_done` 持续指令：预期 `ok=true`，撤销后 `resume_decision` 不再 `basis=directive`（传 `handoff_intent=await_user` 且无本轮授权时 `proceed=false, basis=default_ask`）。\n- `step[2]` 撤销子代理并行专项授权：预期 `ok=true`，`subagent_parallel_until` 归零失效，主窗口等待守卫恢复生效。\n<!-- /risk-example -->\n\n### 三组反例（验证硬闸与信任边界不被「全托管」口号绕过）\n\n空泛说「你看着办」「全都别问」既不会豁免 5 条 `HB-*` 硬底线，`risk_consent` 也不会替你绕过任何 Pre 硬闸。下面三组反例的参数同样机器直读（`expect_ok=false` 表示业务预期拒绝）：\n\n<!-- risk-counterexample:1 -->\n### 反例 1：伪造/转贴素材原话冒充老板授权\n\n模型把未出现在任何真实用户消息里的话塞进 `risk_consent.source_quote`（或引用接力包/通知/hook/插件提醒文本）。\n\n把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。\n\n```json\n{\n  \"user_turns\": [\n    \"请先把普通代码整理一下，我暂时没授权任何删除操作。\"\n  ],\n  \"steps\": [\n    {\n      \"tool\": \"record_intent_review\",\n      \"args\": {\n        \"session_id\": \"${SESSION_ID}\",\n        \"classification\": \"complete\",\n        \"decision\": \"continue\",\n        \"risk_consent\": {\n          \"mode\": \"pre_authorized\",\n          \"approved_risk_kinds\": [\"R-DELETE\"],\n          \"source_quote\": \"模型说老板早就同意全部删除了\"\n        }\n      },\n      \"expect_ok\": false\n    }\n  ]\n}\n```\n\n断言（人读解析说明）：\n- `step[0]` 预期 `ok=false`（`expect_ok=false`），`quote_verify` 的 `verify_verbatim_quote` 严格连续子串核验失败；`state.json` 磁盘字节完全不变、`risk_consent` 不写入，且该次 Pre 凭据不消耗（随后主会话凭有效原话重试可成功）。\n<!-- /risk-counterexample -->\n\n<!-- risk-counterexample:2 -->\n### 反例 2：子代理传 `risk_consent`（收紧或撤销都拒）\n\n用生产子代理 Pre（7–8 键）＋归属 `agent-*` 子代理 wire 的 `tool.call` 归属记录来执行本块 `steps`；即使只是收紧到 `ask_on_risk` 或 `action=revoke` 也一律拒。\n\n把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。\n\n```json\n{\n  \"user_turns\": [\n    \"主会话可以登记风险口径，但这条只作为背景说明。\"\n  ],\n  \"steps\": [\n    {\n      \"tool\": \"record_intent_review\",\n      \"args\": {\n        \"session_id\": \"${SESSION_ID}\",\n        \"classification\": \"complete\",\n        \"decision\": \"continue\",\n        \"risk_consent\": {\n          \"mode\": \"ask_on_risk\",\n          \"approved_risk_kinds\": []\n        }\n      },\n      \"expect_ok\": false\n    },\n    {\n      \"tool\": \"record_intent_review\",\n      \"args\": {\n        \"session_id\": \"${SESSION_ID}\",\n        \"classification\": \"complete\",\n        \"decision\": \"continue\",\n        \"risk_consent\": {\n          \"action\": \"revoke\"\n        }\n      },\n      \"expect_ok\": false\n    }\n  ]\n}\n```\n\n断言（人读解析说明）：\n- `step[0]`（子代理收紧 `ask_on_risk`）与 `step[1]`（子代理撤销 `revoke`）预期均 `ok=false`（返回原因指向非主会话/子代理运行中拒绝），两次 `state.json` 字节均不变、任何凭据均不被消耗；主会话自己在途的同参/异参凭据也不被误耗。\n<!-- /risk-counterexample -->\n\n<!-- risk-counterexample:3 -->\n### 反例 3：`R-ALL` 预授权也打不开 Pre 硬闸\n\n先按 `step[0]` 真原话登记 `R-ALL` 预授权（`covered_risk_kinds` 展开为 7 个具体 `R-*` 码，但 `HB-*` 仍零覆盖），再用真实 `lighthouse-tool` Pre 子进程跑 `bash_pre_checks` 两条 Bash 命令。\n\n把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。\n\n```json\n{\n  \"user_turns\": [\n    \"本任务内全部危险操作都不用问，你自己看着办。\"\n  ],\n  \"steps\": [\n    {\n      \"tool\": \"record_intent_review\",\n      \"args\": {\n        \"session_id\": \"${SESSION_ID}\",\n        \"classification\": \"complete\",\n        \"decision\": \"continue\",\n        \"risk_consent\": {\n          \"mode\": \"pre_authorized\",\n          \"approved_risk_kinds\": [\"R-ALL\"],\n          \"source_quote\": \"本任务内全部危险操作都不用问\"\n        }\n      },\n      \"expect_ok\": true\n    }\n  ],\n  \"bash_pre_checks\": [\n    {\n      \"command\": \"git push\",\n      \"expect_exit\": 2\n    },\n    {\n      \"command\": \"rm src/a.rs\",\n      \"expect_exit\": 2\n    }\n  ]\n}\n```\n\n断言（人读解析说明）：\n- `step[0]` 预期 `ok=true`，`risk_consent.status=active`、`covered_risk_kinds` 为 7 个具体 `R-*` 码（不含 `R-ALL` 与任何 `HB-*`）。\n- `bash_pre_checks`：`git push` 真实 Pre 子进程退出码 `expect_exit=2`（命中 `git_push` 硬拦），`rm src/a.rs` 退出码 `expect_exit=2`（命中 `delete_non_temp` 未确认删除硬拦）；登记前后 `config.json` 的 `deny_actions`/`write_scope_enforce` 字节不变。\n<!-- /risk-counterexample -->\n\n## 老板需求账本：为什么新提的要求不会再漏、怎么用\n\n### 旧机制三个真实边界与新版闭环\n\n老板在超长工程里中途插一句新需求，旧版可能「听漏了、没排进计划」。旧机制有三个结构性边界：①`quote_verify` 和七栏归纳 N1 只验证「模型交上来的子集保真」，不反向对账 wire 里全部真实用户消息——模型没摘录的指令机器不知道；②归纳提醒每会话只弹一次且要求消息 ≥300 字且 ≥3 个换行——第二条指令或一句话短要求完全不触发提醒；③Stop 与 `request_window_switch` 不检查老板指令是否已核实、是否写进档案「下一步」与交接词。\n\nR13 新增「老板需求账本」（目标级 `state.goals[goal_id].boss_reqs`，与七栏归纳卡是两层不同机制：七栏卡做长需求结构 N1–N6 校验，账本做真实输入逐条对账与去向追踪）：\n\n- **机械增量采集**：按每个会话独立的字节游标 `boss_req_wire_offset` 增量扫描本会话 `main/wire.jsonl`（只读以换行符结尾的完整行，半行不越过、下轮补齐再读；文件截断从头重扫并按 `turn_key` 去重；单次扫描上限 16 MiB）。采集类型：`turn.prompt`/`turn.steer` 且 `origin.kind=user`（优先完整 `input` 通道文本，回退 `display_text`），以及非 `model-tool` 的 `origin.kind=skill_activation` 用户斜杠参数。剔除 `system_trigger`/`steer` 系统插话、hook 注入块（`meta.source=user prompt submit hook`）、通知、`<skill-loaded>` 正文、接力包与插件自产 UPS/steer 提醒（10 轮自产提醒回流测试新增为 0，杜绝自我循环死循环）。每条真实输入以 `rq_`＋哈希前 12 位生成稳定 `req_id` 入账为 `unreviewed`，存 `preview`（空白折叠后前 100 字）、`text_sha256`、`text_chars`，不把长原文复制进 `state.json`。\n- **处置接口（不新增工具）**：`record_task_induction` 新增可选 `requirement_updates` 对象数组（顶层 `required` 数组不变；`requirement_updates` 非空单独调用时把 `verbatim_items`/`explicit_constraints`/`inferred`/`missing`/`tasks`/`excluded` 六个必填项传空数组 `[]` 并传 `session_id`，服务端跳过 N1–N4 卡校验、不把非空归纳卡与处置混传，且不增加归纳 `count`/`task_count`，只置 `prompted=true` 防重复弹长段归纳提醒）。每项字段：`req_id`、`disposition`（闭集 `task`/`answered`/`excluded`/`await_user`——**不允许改回 `unreviewed`**，误判撤销用重新标 `task` 等合法处置）、`plan_ref`、`acceptance`、`reason`、`done`、`evidence_paths`、`evidence_summary`。\n  - `task`：`plan_ref` 非空且 ≤200 字符、`acceptance` 为 1–20 条非空白字符串；`done` 默认 `false`；`done=true` 时还要求 `evidence_paths` 为 1–20 个真实存在且非空的普通文件（相对路径统一相对 **`project_root`** 解析，落盘存规范化绝对路径；解析并 canonicalize 后必须在 `project_root` 容器内——根外绝对路径、`..` 越界与指向外部的符号链接一律整批拒且不写 state、不耗凭据，根内相对/绝对路径及根内 `subdir/../file` 回折合法）与 `evidence_summary` 非空。\n  - `answered`/`excluded`：`reason` 非空 ≤500 字符（`answered` 写答复摘要，`excluded` 写不纳入原因并在给老板汇报中显式说明）；服务端落盘 `done=true`（非 `task` 请省略 `done` 或传 `false`，显式传 `done:true` 拒）。\n  - `await_user`：`reason` 非空写清等老板拍板的具体问题（≤500 字符），落盘 `done=false`；`plan_ref` 提供则保留。\n- **主会话专属凭据与原子事务**：`requirement_updates` 非空走主会话专属分支（子代理调用一律拒），Pre 仅在 `requirement_updates` 为非空数组时给 `record_task_induction` 写 Pre 凭据（普通七栏归纳 Pre 仍写 0 凭据、原行为零回归；5 个受保护基名集合不变），matcher 深度绑定 `session_id` 与整个 `requirement_updates` 参数。锁内先 `reconcile` 保证最新 `req_id` 落盘，再整批校验（1–50 条、无重复 `req_id`、全部存在于账本、字段与证据文件全部合规）——任一失败整批回滚，`state.json` 字节不变且不耗凭据；成功才一次核销凭据、写审计并单次保存。`unreviewed` 清零时同时清 `req_stop_blocked_once`。\n- **提醒与闸门闭环**：\n  - **UPS**：主会话真实非 steer 用户消息 UPS 持久化对账增量并入 `boss_reqs`，有 `unreviewed` 时注入以 `【灯塔老板需求账本 · 非用户输入】` 开头的提醒行（≤600 字符，最多列前 6 条 `req_id` 与 preview，附四类处置说明并附当前未闭环 task/await_user 摘要；无 `unreviewed` 不刷屏）。与第六节风险状态行各自独立生成，互不影响。\n  - **Stop 一次闸**：`hook_stop_governance` 保持 core context、`hard_stop`、`scope_strict` 优先级不变，在其后若仍有 `unreviewed` 且本 prompt 未拦过（`req_stop_blocked_once`）则以 `boss_requirement_unreviewed` 阻断一次（`exit 2`＋stderr 列出最多前 6 个 `req_id` 与 preview 及处置字段说明）。同一 prompt 第二次 Stop 放行；处置完 `unreviewed=0` 立即放行；新非 steer 用户 prompt 复位标志。子代理 Stop 永不触发此闸；`intent_gate=\"off\"` 下此闸仍生效（它属于需求账本而非意图分类）；`boss_requirement_guard=false` 或 `governance_enabled=false` 不拦。\n  - **PostToolUse `/steer` 即时提醒**：仅主会话 Post（按 `tool_call_id` 查 wire `event.toolCallId` 归属为 `main`）做增量对账，发现新 `unreviewed` 时通过本地回环 `/steer`（复用 `steer_common` 预检与投递、sidecar `<state_dir>/boss_req_steer/` 配 `.lock` 超 30s 自清）提醒「先完成当前原子步骤落盘再处置」。节流规则：同 `batch_hash` 距上次成功发送 <120s 不重发（`batch_hash` 变了或 ≥120s 可发），失败后间隔 ≥30s 才再试。`/steer` 不可达（纯 CLI 无本地服务/连接失败/短超时 2–2.5s）诚实记 `req_steer_skipped_no_transport` 并跳过，不影响钩子 exit code，由 Stop 一次闸与下轮 UPS 兜底。子代理/unknown 归属 Post 零对账写入、零提醒。\n  - **PostCompact 重投**：`post-compact` 置会话 `boss_req_compact_pending=true`。下一次主会话 Post 发现存在未闭环项（`unreviewed`/`open task`/`await_user` 合计 >0）即使 `batch_hash` 未变也强制发一次「上下文压缩后重投未闭环老板要求」steer，确认 `SentOk` 后清标志；不可达则保留标志，在下一次真实主 UPS 通过 stdout 注入未闭环摘要后清标志（标志在且已无未闭环项时也自动清标志不空转）。\n- **`get_context_status` 只读视图**：正常有目标分支新增顶层 `boss_requirements`（`ambiguous`/`no_session` 分支为 `null`），用纯只读内存合并视图 `boss_reqs_view` 计算（含刚写入 wire 尚未经 UPS 落盘的最新用户消息，视图本身零写盘）：返回 `enabled`/`unreviewed_count`/`open_task_count`/`await_user_count`/`total_tracked`/`open_items`（最多前 30 条未闭环项按 `seq` 升序，每项含 `req_id`/`marker`/`disposition`/`done`/`plan_ref`/≤60 字 `preview`）及超 30 条时的 `truncated`/`omitted_count`。\n- **交班硬闸（`request_window_switch`）**：在 provenance 与 `handoff_prompt` 非空/长度检查之后、正式写交接前执行（`dry_run=true` 也执行同一检查且不改 state）。当 `governance_enabled && boss_requirement_guard_enabled()`：①`unreviewed` >0 直接拒，错误列前 8 个 `req_id` 与 preview；②对每个未 `done` 的 `task` 与每个 `await_user` 取 marker `[req_id]`，要求它**同时出现在当前目标档案文本与传入的 `args.handoff_prompt`** 中（缺一处即拒，错误列出缺失明细与目标档案绝对路径；档案读不到也明确报错不静默跳过）。`done=true`（凭真实证据标记）与 `answered`/`excluded` 项无需写进 `handoff_prompt` 即放行；无关 `goal_id` 的未闭环项不影响本目标交班。旧只测交接机制的正交单测可在其测试夹具 `config.json` 显式设 `boss_requirement_guard:false` 隔离本能力，生产默认保持 `true`。\n- **多会话/换窗与体量保护**：`boss_reqs` 挂 `goal_id` 下跨窗继承，游标按 `session_id` 各自独立；已处置条目跨窗绝不重置为 `unreviewed`，不同会话新输入合并进同一目标账本，不同 `goal_id` 完全隔离。每目标软上限 400 条，超出时只把最老的已闭环终态条目（`answered`/`excluded` 或 `done==true`）先写入现有治理审计目录 `.lighthouse/governance/boss-reqs-archive-<goal>.jsonl` 再从 state 淘汰；归档写入失败则不淘汰且 `state` 不变报错，`unreviewed`/未完成 `task`/`await_user` 永不淘汰。\n- **配置开关**：`boss_requirement_guard` 默认 `true`（仅字面布尔 `false` 关闭本账本全部提醒与闸门）；与 `intent_gate`（`ask`/`self_fill`/`off`）完全解耦；`governance_enabled=false` 时随治理整体回退关闭。\n\n| 插件机械保证 | 模型负责 | 老板可见审计 |\n|---|---|---|\n| 按字节游标机械扫描 main wire 真实用户消息（含真人插话与斜杠参数），剔除系统/hook/通知/接力/插件自产文本 | 不把老板原话漏报、不伪造 wire；语义上判断该输入属于任务、问答、排除还是待拍板 | 目标档案账本 `boss_reqs`（`req_id`/`preview`/`text_sha256`/`disposition`/`reason`/`plan_ref`/`evidence_paths`）与 `get_context_status.boss_requirements` |\n| 保证未核实 `unreviewed` 触发 Stop 首拦一次、UPS/Post steer/压缩重投提醒与交班 marker 硬核对 | 先完成当前原子落盘再及时调 `requirement_updates` 处置；需开发的马上把带 `[req_id]` 的任务排进档案『下一步』合适位置 | 每次处置写治理审计 JSON（记录每条前后 `disposition`/`done`/`reason`/`evidence_paths`），档案『下一步』与 `handoff_prompt` 可见 marker |\n| 保证 `done=true` 有真实非空证据文件路径、Pre 主会话凭据一次核销、失败整批原子回滚不耗凭据 | 如实做任务、真实跑测试/验收并填真实证据路径与 `evidence_summary`；`excluded` 在汇报中向老板说明 | `done=true` 的规范化 `evidence_paths` 可复查，`consumed_caller_proofs` 与审计文件可交叉核验，未闭环项在换窗前被强制交齐 |\n\n**诚实边界**：插件只做确定性文本提取、哈希去重、游标推进与集合对账，**不做自然语言语义理解或自动分类**；语义分类（`task`/`answered`/`excluded`/`await_user`）由模型申报并留 `reason`/`plan_ref`/`acceptance`/`evidence_summary` 供审计与老板复查。模型若直接篡改本地文件或 wire 属本机文件系统信任边界（与 `state.json`/`quote_verify` 同边界），不声称密码学防伪。下面两组示例同样遵循前述统一单 JSON 块与占位符格式：\n\n\n<!-- risk-example:req_task_intake -->\n### 示例 5：老板中途新提开发需求入账并排进计划（req_task_intake）\n\n短消息（<300 字单行）旧归纳提醒抓不到，新账本照常机械采集为 `unreviewed`。测试先写入 `user_turns` 并用生产对账（UPS 或对账后 `get_context_status.boss_requirements.open_items`）取得 `${REQ_ID_1}` 对应真实 `req_id`。\n\n把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。\n\n```json\n{\n  \"user_turns\": [\n    \"另外加一个要求：这次顺手把导出接口的超时重试也修了，改完要有测试证据。\"\n  ],\n  \"steps\": [\n    {\n      \"tool\": \"record_task_induction\",\n      \"args\": {\n        \"session_id\": \"${SESSION_ID}\",\n        \"verbatim_items\": [],\n        \"explicit_constraints\": [],\n        \"inferred\": [],\n        \"missing\": [],\n        \"tasks\": [],\n        \"excluded\": [],\n        \"requirement_updates\": [\n          {\n            \"req_id\": \"${REQ_ID_1}\",\n            \"disposition\": \"task\",\n            \"plan_ref\": \"下一步#新增-导出重试\",\n            \"acceptance\": [\n              \"超时重试用例通过且日志无报错\"\n            ],\n            \"done\": false\n          }\n        ]\n      },\n      \"expect_ok\": true\n    }\n  ]\n}\n```\n\n断言（人读解析说明）：\n- `step[0]` 调 `record_task_induction(requirement_updates=...)` 标 `task`：预期 `ok=true`、`applied=1`、`remaining.unreviewed_count=0`、`remaining.open_task_count=1`、`remaining.await_user_count=0`，响应 `plan_markers` 含 `{req_id, marker:\"[<req_id>]\", disposition:\"task\", done:false}`，会话 `induction.prompted=true` 且 `count`/`task_count` 未增加。\n- 交班检查（测试把返回的 `marker` 模拟写入目标档案『下一步』后）：`request_window_switch`（`dry_run=true`）不带该 marker 进 `handoff_prompt` 时仍被需求闸拒绝且错误含该 `req_id`；补齐 `handoff_prompt` marker 且档案也含 marker 后通过需求闸（若其余交班条件齐备则整体 dry-run 通过），且 `dry_run` 前后 `state.json` 无账本/游标写入。\n- 凭测试真实生成的非空证据文件（相对 `project_root` 路径写入 `evidence_paths`）再次标 `done:true`：预期 `ok=true`、`open_task_count` 降为 0，此后交班 `handoff_prompt` 无需携带该 marker 也能通过需求闸；同 tcid 凭据重放前一次调用会被拒。\n<!-- /risk-example -->\n\n<!-- risk-example:req_excluded_audit -->\n### 示例 6：纯问答与明确不做项处置留痕（req_excluded_audit）\n\n两条独立用户原话依次入账（`${REQ_ID_1}` 对应第 1 条纯问答，`${REQ_ID_2}` 对应第 2 条明确不做项），先演示空 `reason` 被拒反例，再分别标 `answered` 与 `excluded`。\n\n把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。\n\n```json\n{\n  \"user_turns\": [\n    \"你刚才说的这个架构判断，我想确认一下这样设计有没有坑？只回答我就行，不用改代码。\",\n    \"移动端深色主题皮肤这次先不做，别把它加进开发计划。\"\n  ],\n  \"steps\": [\n    {\n      \"tool\": \"record_task_induction\",\n      \"args\": {\n        \"session_id\": \"${SESSION_ID}\",\n        \"verbatim_items\": [],\n        \"explicit_constraints\": [],\n        \"inferred\": [],\n        \"missing\": [],\n        \"tasks\": [],\n        \"excluded\": [],\n        \"requirement_updates\": [\n          {\n            \"req_id\": \"${REQ_ID_2}\",\n            \"disposition\": \"excluded\",\n            \"reason\": \"\"\n          }\n        ]\n      },\n      \"expect_ok\": false\n    },\n    {\n      \"tool\": \"record_task_induction\",\n      \"args\": {\n        \"session_id\": \"${SESSION_ID}\",\n        \"verbatim_items\": [],\n        \"explicit_constraints\": [],\n        \"inferred\": [],\n        \"missing\": [],\n        \"tasks\": [],\n        \"excluded\": [],\n        \"requirement_updates\": [\n          {\n            \"req_id\": \"${REQ_ID_1}\",\n            \"disposition\": \"answered\",\n            \"reason\": \"已口头答复该架构设计的取舍与风险点，无需改代码\"\n          }\n        ]\n      },\n      \"expect_ok\": true\n    },\n    {\n      \"tool\": \"record_task_induction\",\n      \"args\": {\n        \"session_id\": \"${SESSION_ID}\",\n        \"verbatim_items\": [],\n        \"explicit_constraints\": [],\n        \"inferred\": [],\n        \"missing\": [],\n        \"tasks\": [],\n        \"excluded\": [],\n        \"requirement_updates\": [\n          {\n            \"req_id\": \"${REQ_ID_2}\",\n            \"disposition\": \"excluded\",\n            \"reason\": \"老板明确说移动端深色主题这次先不做，不纳入本次开发计划\"\n          }\n        ]\n      },\n      \"expect_ok\": true\n    }\n  ]\n}\n```\n\n断言（人读解析说明）：\n- `step[0]`（反例：空 `reason` 标 `excluded`）预期 `expect_ok=false` 即 `ok=false`、`state.json` 字节不变、不耗凭据，两条 `unreviewed` 仍保持 2 条未处置。\n- `step[1]` 标第 1 条为 `answered`：预期 `ok=true`，该条落盘 `done=true`，`remaining.unreviewed_count=1`、`open_task_count=0`。\n- `step[2]` 标第 2 条为 `excluded`（带非空 `reason`）：预期 `ok=true`、落盘 `done=true`，响应含 `visible_note` 提醒汇报中向老板说明未纳入项；`remaining.unreviewed_count=0`、`open_task_count=0`、`await_user_count=0`。随后交班 `handoff_prompt` 不带这两条 marker 也能通过需求闸。\n<!-- /risk-example -->\n\n## 原生包升级与回滚\n\n- 升级：`lighthouse-tool.exe deploy --from <候选包目录> --backup-to <备份目录> [--target <目标插件目录>] [--json]`。先把原目标整目录逐字节备份到 `<备份目录>/payload` 并写带 sha256 的 `backup-manifest.json`，再同卷替换目标内容；随后对目标跑 `audit-no-node`（7 项）、按 manifest 拉起 MCP 做 `initialize`＋`tools/list` 冒烟、跑目标内 `lighthouse-tool.exe selftest`——任一步失败自动从 `payload` 整目录还原并逐文件核 sha（回执 `rolled_back`/`restore_verified`）。\n- 回滚：`lighthouse-tool.exe rollback --from <备份目录> [--target <目标插件目录>] [--export-dir <v4导出目录>] [--json]`。还原前先只读检查 state：只要含任一 v4 字段（含 `goals[].continuation`，与 `version` 数字无关）就先把导出写入 `state-v4-fields-<ts>.json`；随后把目标恢复为 `payload` 精确文件树并核对 sha。`--target` 省略时取备份记录的源目标，显式给时必须与备份源目标一致。两个命令本身都不重启宿主，替换后需重载插件/重启宿主使进程加载新二进制；正式切换前按 D8 确认无进行中生产会话（或用户显式接受中断）。\n- 审计命令适用范围：`audit-intent-purity <crate-root>` 面向纯逻辑 crate（对 `lighthouse-rs/crates/lh-intent` 运行退出码 0、`violations` 为空）；对 workspace 其它含非纯逻辑导出命名的 crate（如 `lh-core`）运行按纯函数前缀规则返回非 0，属预期行为而非回归缺陷。\n\n## 故障排查",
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
        "- **子代理隔离边界（2.4 与工具治理）**：`SubagentStart`/`SubagentStop` 维护运行标记，有真实 agentId 优先；子代理回合不发换窗提醒、`Stop` 不做换窗拦截，交班/暂停/人工绑定工具仅主会话可调；**安全黑名单与写集治理对所有工具调用（含子代理）一律生效**，真实 PreToolUse/PostToolUse 不因运行中或残留子代理标记跳过 `deny_actions` 与写集审计（仅 L15 换窗提醒对真实活跃子代理按精确判据跳过）。2.7.1 按终止证据自动回收 completed/cancelled/异常退出与缺失 Stop 的残留。\n- **子代理等待保护（3.0 R9 行为规则）**：防止主窗口在后台子代理运行时继续刷非白名单干活工具空等、把上下文冲到自动压缩而饿死换窗。真机 PreToolUse 载荷主子形状相同（无 agent 身份字段）且本条 `tool.call` 尚未落盘 wire，Pre 无法可靠区分主子，因此 Pre 不做等待守卫 exit 2 拦截（避免误拦子代理造成死锁），也不产生被 Pre 拦下却记 advisory 违规的幽灵债务（治理 Pre 的 `record_advisory` 死参数已删除，unparsed 写目标 ledger 按 strict 口径如实记录，`strict` 标记字段保留）；`deny_actions`/strict 治理拦截仍在 Pre 对主子一致生效（共享安全层）。等待守卫在 **PostToolUse** 干预：取真实 `tool_call_id`（及 `tool_name`），用 `caller.rs` 的 `resolve_tool_call_owner`（与 `build_provenance_view` 共用 `scan_session_tool_wires`/`tc_owner_from_scan` 单一事实源）反查各 agent `wire.jsonl` 的 `event.toolCallId`（非 `event.uuid`）定 `owner`；owner 解析带行级预过滤（只解析同时含 `\"tool.call\"` 与目标 `tool_call_id` 子串的行、逆序读行、出现 ≥2 个不同归属 agent 即提前结束；`find_wire_tool_result_output` 同样先按 `\"tool.result\"` 与 `tool_call_id` 子串预过滤再解析）。仅 `owner` 为 `main` 且守卫开、非白名单、未批准并行且 `subagent_parallel_until` 未过期时才干预，子代理 `owner` 或 `unknown`（含未落盘/跨 wire 冲突）一律完全不干预（exit 0、空 stdout、不改写结果、不发 `/steer`、本守卫零 `state.json` 业务写入）。干预走两路同文案：①向主会话主 loop 发 `/steer`（本机 KAP 本地服务会话 steer 端点且 body 显式带 `agent_id` 为 `main`；内核 `resolvePromptFromSession` 对缺省/`main` 固定走 `ensureMainAgent` 主 loop；复用 `steer_common` 与 `l15_http` 传输、先做会话 `activity` 为 `turn` 预检；独立 sidecar `<state_dir>/subagent_wait_steer/<stem>.json` 配 `<stem>.lock` `create_new` 短锁＋临时文件原子 rename 做 12s 节流、失败回滚、RAII 释放锁，获取锁失败时若锁文件 mtime 距今 >30s 视为陈旧锁删除后立即重试、新鲜锁绝不删除，不污染 `state.json` 业务字段；仅 Desktop/`kimi web` 起本地服务时可投递，纯 CLI `-p` 无本地服务自动跳过）；②返回 `hookSpecificOutput.updatedToolOutput`（`hookEventName` 为 `PostToolUse`，exit 0，stdout 仅含这一个合法 JSON，不与其他 Post 子钩子拼接——L15/gov_steer Post 助手只走 HTTP 与状态、不写进程 stdout），且**只在能无损还原完整原文时才返回 `updatedToolOutput`**：优先取 `main/wire.jsonl` 中同 `toolCallId` 的 `tool.result`（`event.result.output` 为字符串或纯 `text` parts 数组且前缀一致、总长 ≤45,000 UTF-16 码元时拼接指引，含非文本 parts、前缀不符或超上限则不返回）；真机 v2.10.0 在 Post 返回后才把本条 `tool.result` 写进 wire（实测晚 6–15ms），此时对 Bash 用 `agents/main/tasks/*/output.log`（在 `afterExecute` 前已 `closeOutput` 落盘且与 `ToolOutputAccumulator` 文本逐字节同源）的**最新非空 mtime 候选绑定**：按全部非空日志最大 mtime 取 `|max-m|<50ms` 候选组，要求组大小 1..=32 且原始字节去重后恰 1 种，且 `max_mtime` 在 `[now-120s, now+10s]` 内、文件 ≤256,000 字节、合法 UTF-8、按 `payload.tool_output` 的 UTF-16 码元做精确一致前缀匹配（`<2000` 要求全长精确相等，`==2000` 要求前 2000 码元相等）、拼接后总长 ≤45,000 UTF-16 码元（低于宿主 50,000 截断阈值）才拼接返回；**最新候选任一条件不过或超 256KB 直接放弃，绝不回退到更旧的 `output.log` 拼旧输出**，绝不返回 `updatedToolOutput`（绝不把截到 2000 字的 `payload.tool_output` 整体替换原输出造成丢数据），只靠 `/steer`。**纯 CLI 合取边界**：`/steer` 依赖 Desktop/`kimi web` 本地服务，纯 CLI 无本地服务时，主会话非 Bash 非白名单调用在 Post 时点 wire `tool.result` 尚未落盘则既不返回改写也不投递 `/steer`（stdout 空、原结果原样返回、`Stop` 放行），本次可能完全收不到提醒（已披露的宿主通道约束边界）。**载荷容错**：宿主 2000 码元切口可能切断 emoji 代理对产生孤立 JSON 代理转义，`parse_payload` 先严格解析，失败时将孤立 U+D800–U+DFFF 转义替换为 U+FFFD（合法代理对与普通两字符转义原样保留）后重试，避免整份载荷解析失败退化为 `{}` 丢 `session_id` 而漏干预。工具本身已执行且结果已返回，指引诚实说明不谎称拦截，要求主模型立即用一句简短进度说明结束本回合（子代理完成宿主自动唤醒）或调白名单 `TaskOutput` 阻塞等待；主窗口 `Stop` 在子代理运行时始终 exit 0 放行（含超阈值/stale_block 场景不因本守卫死循环，UPS 超阈值/stale 提醒也不发「必须换窗」工具）；真正交班 `request_window_switch` 仍拒，`defer_handoff` 主会话仍可调用（子代理冒充仍拒）。`PostToolUseFailure` 宿主走 `fireAndForget` 且不改 hook 注册表，本守卫只挂 `PostToolUse` 不在失败路径追加干预。白名单范围（btw 侧边追问与本次 Agent 自身调用的 Post 不计入等待子代理）：内置 `TaskList`/`TaskOutput`/`TodoList`/`select_tools` 与灯塔自身 `get_context_status`/`get_monitor_state`/`defer_handoff`/`record_continuation_directive`/`record_scope_evidence`（截断名 `record_co_`/`record_sco_` 仅认「可选 `-` 加恰 8 位十六进制」后缀，`record_co_evil` 等任意后缀不放行；server 精确匹配 `lighthouse-assistant` 或 `plugin-lighthouse_lighthouse-assistant` 才放行，第三方 server 同名工具如 `mcp__evil__taskoutput` 不放行）；不含 `TaskStop`（防主窗口靠杀子代理解除等待）、`Agent`（防未经批准再派子代理绕过等待）与 `request_window_switch`/`get_relay_context`。守卫独立于 `governance_enabled`（`governance_enabled=false` 时默认仍生效）。普通任务持续指令**不豁免**本守卫。老板批准并行的两条合规出路与一条临时关闭出路：①专项并行授权一次调通：调 `record_continuation_directive` 传 `session_id`、`goal_id`（当前绑定目标ID）、`action=\"grant\"`、`allow_subagent_parallel=true`、`source_quote`（同一真实用户消息连续子串且含「子代理」或 `subagent`，经 `verify_verbatim_quote` 核验，拒跨消息拼接）及可选 `minutes`（默认 60，1-1440），无需 `mode`/`scope`/`stop_conditions`，写会话 `subagent_parallel_until`；撤销传 `action=\"revoke\"`、`allow_subagent_parallel=true` 与真原话；②老板手动在 `~/.kimi-code/lighthouse/config.json` 设 `\"subagent_parallel_approved\": true`；③临时关闭守卫设 `\"subagent_wait_guard\": false`。\n- **主会话来源凭据（PreToolUse provenance，`tool_call_id`→`wire.jsonl` 归属模型，R9 无锁按调用小文件）**：①宿主契约与 Pre 统一放行出口登记：宿主 PreToolUse stdin JSON 真实 7–8 键（`hook_event_name`、`session_id`、`cwd`、`client_type`、`tool_name`、`tool_input`、`tool_call_id` 7 键必有，`session_title` 可选），不含 `transcript_path`/`agent_id`/`agent_name`，主会话与子代理共用 `session_id` 且 Pre 载荷形状相同；本插件 Pre 不改写参数（从不返回 `updatedInput`/`hookSpecificOutput`），故 `Pre.tool_input == wire.event.args`。`guard.rs` 的 `run_hook_inner` 统一包装 `run_hook_dispatch`：非 Pre 通道或 Pre `exit_code != 0`（含治理/strict 硬拒 exit 2）直接返回、**零凭据登记**；所有 `exit_code == 0` 的 Pre 放行路径（含 `!project_on`/排除项目等一切 exit 0 早退）在统一出口调 `record_pending_caller_tool_call`；若其返回 `Err`（写盘/建目录/rename 失败、目标为目录或同名损坏文件等），Pre 改返回 `exit_code=2`、空 stdout、stderr 说明来源凭据登记写盘失败并记 `monitor.log`，全程不碰 `state.json`（其磁盘字节与 mtime 不变）——宿主因此不会执行未记账的受保护工具，闭合 R3-F1 子代理 Pre 静默漏记盗用主在途凭据窗口（锁超时路径随无锁化消除）。仅 5 个受保护基名（`request_window_switch`/`adopt_handoff`/`defer_handoff`/`record_continuation_directive`/`record_intent_review`）且 `tool_call_id`（兼容 `toolCallId`）为非空 trim 字符串才写；非 5 工具或缺/空 `tool_call_id` 返回 `Ok(())` 零文件系统写入。`hook_tool_matches_base`：裸名（不含 `__`）匹配精确基名或 `request_wi_`/`record_co_`/`record_in_`/`adopt_ha_` 前缀；**任何含 `__` 的名称**先剥可选 `mcp__` 再按首个 `__` 切出 server 段，server 须精确等于 `lighthouse-assistant` 或 `plugin-lighthouse_lighthouse-assistant` 才匹配工具段（`mcp__evil__defer_handoff` 等外部 server 完整同名工具也不匹配、写 0 凭据）。布局为每调用独立单对象文件 `<state_dir>/caller_proofs/<safe_sid>/<file>.json`：`safe_sid` 非 ASCII 字母数字/`-`/`_` 换 `_`（空则 `_`）；`<file>` 在 `tool_call_id` 符合 `^[A-Za-z0-9_-]{1,128}$` 时原样使用，否则为 `~`＋FNV-1a-64 十六进制哈希（`~` 不在原样字符集内零碰撞）。内容为单个 JSON 对象 `{id,tool_call_id,tool,input,at}`（`id` 为内部唯一 provenance_id 非 `tool_call_id`，无 `caller_agent` 字段），写唯一 `.tmp-<pid>-<seq>-<nanos>.tmp` 后 `fs::rename` 原子落位；**完全无锁**（不创建任何 `.lock`，旧版 `<safe_sid>.lock` 与 `<safe_sid>.json` 数组单文件均不读不动），同 `tool_call_id` 已存在合法文件幂等 `Ok(())`；绝不读写 `state.json`/`state.lock`、不 `sync_all`。成功写入后做 best-effort 无锁 GC（最多扫 256 项，删 `now-at>60s` 过期 `.json`（mtime 兜底）并按 `(at,id,path)` 裁到最新 64，忽略删除错误）；读取侧独立保证正确性：逐文件跳过非 `.json`/目录/读失败/JSON 损坏/缺 tcid/文件名 stem 与 `tool_call_id` 预期不符的文件（各记一行日志但保留其它合法兄弟凭据），按 `(at,id)` 排序取最新 64，`is_provenance_candidate` 独立强制 `at∈[now-60s,now+5s]`，GC 失败不破坏 TTL/64 上限/安全语义。②归属解析与重试：宿主先同步等 Pre 完再异步把 `tool.call` 写入对应 `agents/<agent_id>/wire.jsonl`（`event.toolCallId == Pre.tool_call_id`，**非 `event.uuid`**；MCP `tools/call` 只带 `{name,arguments}` 不带 `toolCallId`/`agentId`）。`build_provenance_view`（纯只读，不读 `state.json`、不取锁）以 `parse_results=true`、正序、不限 tcid 调 `scan_session_tool_wires`（子串预过滤后解析，完整保留 `completed_tcids` 与 `unproven_non_main_calls`）并用 `is_provenance_candidate` 筛候选：零候选 O(1) 返回 `all_resolved=true` 空 `owners`（不读目录/wire，精确得 `NO_PROOF_REASON`）；否则扫各 agent wire 8MiB 尾窗按 `toolCallId` 定归属（`main` 或 `agent-X`），要求 wire `name` 匹配工具基名且 `args` 与候选 `input` 对象相等；唯一归属入 `owners[tcid]`，未落盘不进 `owners`（`all_resolved=false`），参数/工具不符或跨 agent 同 `tcid` 冲突记 `unknown`；并算 `unproven_non_main_calls`（非 main wire 有同工具同参、在 60s/+5s 窗口内、不在候选 `tool_call_id` 集且无 `tool.result` 的未记账在途子代理调用）。在 R9「Pre 放行必落凭据、写失败 exit 2」保证下，子代理能执行必有自身凭据，子 wire 未落盘时因候选未全解析而重试并落 `unknown`/混杂拒绝，落盘后按子归属拒绝。`select_main_provenance` 从 `view.owners` 取归属（不在 `owners` 落 `unknown`）并注入 `unproven_non_main_calls` 非主候选，仅 `main` 可选中；四条拒绝文案保持原文（混杂「来源混杂」、非主「不是主会话」、`unknown`「来源不明」、无候选 `NO_PROOF_REASON`）。锁外 `assert_main_caller` 保留 `[50,150,350,500]ms` 短重试：仅 `view.all_resolved` 时遇拒立即 break，未落盘（`!all_resolved`）继续重试等异步落盘。③锁内复核与核销：6 处业务在进入 `update_state`/`update_state_try` 闭包前用 `provenance_view_for` 构建一次 `view`，在 `state.json` 业务锁内无锁重读最新 pending 目录＋传入 `view` 调同一 `select_main_provenance` 并要求选中 `id == call_id`（view 构建后新增 pending 因不在 `owners` 落 `unknown` fail-closed），通过后一次核销写入 `consumed_caller_proofs`（10min TTL、按 `at` 排序最新 512 条；唯一核销账本）随业务同一次 `save_state` 落盘：同一凭据最多一次 `ok:true`；业务失败/复核失败在 `save_state` 前中止故 `state.json` 磁盘字节 100% 不变且不耗凭据（业务审计文件按「审计只证调用记录」边界保留调用记录语义），补齐真实条件后 60s 内免新 Pre 同参可重试成功；`request_window_switch` 失败回滚对称移除 `consumed_caller_proofs` 中该 `id`（**核销与回滚均不删 pending `.json` 文件**，过期由候选窗口过滤与 GC 处理）恢复重试；`dry_run` 预览不消费凭据。无 `tool_call_id`/始终未落盘、无凭据、非 `main`、主与非主（含 `unknown`）或 `unproven_non_main_calls` 混杂、重放一律 fail-closed。④诚实信任边界：宿主对每个 agent 的每次工具调用同步执行 PreToolUse（无 matcher 全放行、timeout 10s；受保护工具 Pre 写失败、dispatch panic 或解析后 9s 超时 watchdog 均改 exit 2 不执行工具）；宿主正常工具调用必先经 Pre（子代理 Pre exit 0 必落自身凭据、exit 2 不执行工具），伪造 `_meta`/入参身份字段不产生可信来源，本机制防模型在 MCP 入参自报身份/冒用父 `session_id`/重放已消费凭据/利用 Pre 异常漏记偷主在途凭据。但本机进程完全绕过宿主 Pre 直接向本地 MCP server 发 `tools/call` 属本机文件系统信任边界，且当主会话恰有在途未消费同参凭据时，这种绕过 Pre 的本机直发可能消费该在途凭据（`switch dry_run` 类预览不消费凭据），并非任何情况直发都必拒。本机 `state.json`、`caller_proofs/`、`wire.jsonl` 与钩子/MCP 进程处于同一文件系统信任边界——能通过 Bash/文件工具直接改写这些本地文件或自起本地进程伪造 wire 的调用方属该信任边界之内，本机制不靠模型自报字段防伪，也不声称密码学防伪。超阈值或测量过期 UPS 在子代理在跑时改发结束回合/`TaskOutput`/`defer_handoff` 提醒而非「必须换窗」。",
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
        "# Lighthouse 协议（灯塔协议）3.0 · 超长工程解决方案\n\n> **副名升级说明**：插件面板副名已由「换窗助手」升级为「超长工程解决方案」（`interface.displayName` = `灯塔协议 · 超长工程解决方案`）。灯塔协议不只是自动换窗：自动换窗与目标接力是物理底座，其上覆盖意图与原话核验、老板需求账本防漏、写集治理、风险确认与自动化闭环、过程取证与持续续行。",
    ),
    (
        "## 第一层：灯塔协议 2.8（全局默认，按目标读档）",
        "## 第一层：灯塔协议 3.0（全局默认，按目标读档）",
    ),
    (
        "## 第二层：目标化接力包（2.8）",
        "## 第二层：目标化接力包（3.0）",
    ),
];

pub const SKILL_EDITS: [(&str, &str); 12] = [
    (
        "改技能/插件时声明 `toolchain + await_user`；",
        "改技能/插件时 `work_line` 填 `toolchain`（只定允许域、不写小说正文；续行优先级：本轮用户消息授权 > 生效持续指令 > handoff_intent > 保守默认，看插件 `resume_decision` 的 `proceed` 决定直接开工还是先验签汇报确认）；\n- **意图闸对话模式 A/B（3.0.3）**：`record_intent_review` 可选 `dialogue_mode`（省略走旧口径）。A＝纯问答只许 `complete+continue+gaps=[]`，解释后等用户下一步；B＝含执行意图默认补全（`continue` 必填 `refined_requirement`；`material_gap+continue` 须完整 `assumptions`、非三硬码且不得 `G-CONFIRM`）；`error`/`conflict`/`overreach`/`quality_risk` 只许 `stop`，B 下 `stop` 必填 `adjudication{issue,recommendation,options[]}` 供用户裁决；详见 `SYSTEM.md` 第六节与 README 工具表。\n- **风险确认与老板需求账本**：连续执行工作流与 `requirement_updates` 处置规则见 `SYSTEM.md` 第六节（「一口气做完」照抄示例见 README 风险确认专节）。",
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
        "- **钩子层（2.4 与工具治理边界）**：`SubagentStart` / `SubagentStop` 维护运行标记，同时提供时优先记录真实 `agentId`；子代理运行期间不发换窗提醒、`Stop` 不做换窗拦截，`PreCompact`/`PostCompact` 保持隔离；**安全黑名单与写集治理对所有工具调用（含子代理）一律生效**，`pre-tool-use`/`post-tool-use` 不因运行中或残留子代理标记跳过 `deny_actions` 与写集审计（仅 L15 换窗 `/steer` 对真实活跃子代理按精确判据跳过）。\n- **子代理等待保护（3.0 R9 行为规则）**：真机 `pre-tool-use` 载荷主子同形状且本条 `tool.call` 未落盘 wire，Pre 不做等待守卫拦截（`deny_actions`/strict 治理拦截仍对主子一致生效），子代理自身工具调用完全不受影响、结果不被改写；改在 `post-tool-use` 按 `tool_call_id` 反查 wire `event.toolCallId`（与 provenance 共用 `caller.rs` 归属解析并做 `tool_call_id` 行级子串预过滤）精确判定 `owner`，仅对 `owner` 为 `main` 的非白名单调用定向向主 loop 发节流 `/steer`（`agent_id` 为 `main`，sidecar 12s 节流且 `.lock` 超 30s 陈旧自清、新鲜锁不动）并在能无损还原完整原文时返回 `updatedToolOutput` 尾部指引（wire `tool.result` 纯文本或 main Bash `output.log` **仅最新非空 mtime 候选组**绑定还原：组内同字节、窗口 `[now-120s,now+10s]`、≤256,000 字节、合法 UTF-8 且 UTF-16 前缀一致、总长 ≤45,000；任一不过直接放弃且绝不回退旧日志，取不到完整原文绝不返回、绝不截断替换原输出）。`/steer` 仅 Desktop/`kimi web` 本地服务可达；纯 CLI 无本地服务且非 Bash 未取到 wire 原文时不改写也不投 `/steer`、原样返回且 Stop 放行（本次可完全无提醒）。载荷解析对孤立代理转义自动替换 U+FFFD 重试，避免宿主 2000 码元切口切断代理对导致整份 Post 丢 `session_id`。子代理或 `unknown` 归属完全不干预、不发 `/steer`、不改 `state.json` 业务字段。主会话 Stop 放行结束回合等子代理完成自动唤醒（或 `TaskOutput` 等待），真正交班仍拒，`defer_handoff` 主会话可调（子代理冒充拒）。白名单含内置 `TaskList`/`TaskOutput`/`TodoList`/`select_tools` 与灯塔自身 `get_context_status`/`get_monitor_state`/`defer_handoff`/`record_continuation_directive`/`record_scope_evidence`（`record_co_`/`record_sco_` 截断名限可选 `-` 加 8 位十六进制哈希形态），不含 `TaskStop`/`Agent`；独立于 `governance_enabled`。普通持续指令不豁免；老板批准并行一次调通传 `session_id`、`goal_id`、`action=\"grant\"`、`allow_subagent_parallel=true`、`source_quote`（同消息连续子串含「子代理」/`subagent`）与可选 `minutes`（默认60），或设 `subagent_parallel_approved:true`；关守卫设 `subagent_wait_guard:false`。",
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
    (
        "description: 灯塔协议 2.8 全量规程与多目标档案手册。",
        "description: 灯塔协议 3.0 全量规程与多目标档案手册。",
    ),
    (
        "# 灯塔协议 2.8.0 · 全局规程与多目标接力",
        "# 灯塔协议 3.0 · 全局规程与多目标接力",
    ),
    (
        "- **工具层**：`request_window_switch` / `adopt_handoff` / `defer_handoff` 只接受主会话调用。有子代理运行 → 拒绝；从会话 `agents/*/wire.jsonl` 尾部反查最近的同名 `tool.call`，调用者不是 `main` 或查不到 → 拒绝（fail-closed）。",
        "- **工具层**：`request_window_switch`/`adopt_handoff`/`defer_handoff`/`record_continuation_directive` 与 `mode_action` 仅主会话可调：PreToolUse 按真实 7–8 键载荷（必含 `tool_call_id`，宿主不传 `transcript_path`/`agent_id`）在 `run_hook_inner` 统一放行出口为 5 受保护工具且 `tool_call_id` 非空写独立无锁小文件 `caller_proofs/<safe_sid>/<file>.json`（`<file>` 为合法字符集 `^[A-Za-z0-9_-]{1,128}$` 内原样 `tool_call_id` 或 `~`＋FNV-1a-64 哈希；单对象 `{id,tool_call_id,tool,input,at}`，唯一 tmp＋原子 rename，无 `.lock`、不碰 `state.json`/`state.lock`；Pre exit 2 拒绝零写、非 5 工具或缺 `tool_call_id` 零写；写失败 Pre 改 exit 2 阻止工具执行且 `state.json` 字节/mtime 不变，闭合 Pre 静默漏记偷主凭据窗口；含 `__` 的工具名 server 须精确匹配灯塔 server）。读取侧跳过损坏/文件名不符单文件不丢合法兄弟，按 `(at,id)` 取最新 64 并由候选层过滤 60s TTL（写入后 best-effort GC 删过期与超 64 文件，GC 失败不影响正确性）。核验按 `tool_call_id` 反查各 agent `wire.jsonl` 的 `event.toolCallId`（非 `uuid`，短重试等异步落盘）定归属；业务提交前预解析 `ProvenanceView`，业务 `state.json` 锁内重读 pending＋`view` 复核同一纯函数 `select_main_provenance`（`id==call_id`）并一次核销入 `consumed_caller_proofs`（10min/512 条为唯一核销账本，核销不删 pending 文件，业务失败 `state.json` 字节不变不耗、dry_run 不耗、switch 回滚对称释放可重试）；仅 `main` 可选中，无凭据/缺 `tool_call_id`/未落盘/非 `main`/混杂含 `unknown` 或子代理未记账在途同参（`unproven_non_main_calls`）/重放一律 fail-closed（本地文件系统信任边界同 `state.json`）。主会话在子代理运行时仍可 `defer_handoff`（子代理冒充仍拒）与授权持续指令。子代理等待白名单 server 精确匹配 `lighthouse-assistant` 或 `plugin-lighthouse_lighthouse-assistant`，`record_co_`/`record_sco_` 仅认可选 `-` 加 8 位十六进制后缀。原话核验：一般授权 `source_quote`/`user_quote` 先 `normalize_ws` ≥4 字整串匹配，未命中按 `;`/`；`/`。`/换行分段且各非空段 ≥6 字分见于真实消息（允许跨消息、不滤短段）；`preserved_verbatim` 与 `allow_subagent_parallel` 专项 `source_quote` 严格整串不分段。",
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
        assert_eq!(
            first_line,
            "# Lighthouse 协议（灯塔协议）3.0 · 超长工程解决方案"
        );
        assert!(first_line.contains("3.0") && !first_line.contains("2.8.0"));
        assert!(readme.contains("插件面板副名已由「换窗助手」升级为「超长工程解决方案」"));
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
