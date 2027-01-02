//! Lighthouse MCP server protocol skeleton (mcp-server.mjs:1351-1602).
//!
//! Newline-delimited JSON-RPC 2.0 over stdio; a bounded work queue (4 workers) feeding a
//! single locked stdout writer. All tool logic lives in `lh-core`.

use std::io::{BufRead, BufReader, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;

use lh_core::js::{js_string, js_trim, js_truthy};
use lh_core::log::log;
use lh_core::paths::Paths;
use lh_core::tools::dispatch_tool;
use serde_json::{Map, Value};

pub const SERVER_NAME: &str = "lighthouse-assistant";
pub const SERVER_VERSION: &str = lh_core::PLUGIN_VERSION;
pub const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";

const WORKER_COUNT: usize = 4;
const QUEUE_CAPACITY: usize = 16;

/// The six tools (mcp-server.mjs:1353-1512), verbatim. Order: get_context_status,
/// get_monitor_state, get_relay_context, adopt_handoff, defer_handoff, request_window_switch.
const TOOLS_JSON: &str = r#"[
  {
    "name": "get_context_status",
    "description": "查看上下文健康状态。多窗口并存时强烈建议传本窗口 session_id（首条用户消息/提醒里会给出）；不传且存在多个活动窗口时结果会标记 ambiguous。测量不到会返回 status=unknown（不会谎报健康）；模型上限未知时返回 status=unknown_limit 且不按百分比告警。subagents_running 列出本会话正在运行的子代理（2.4）。",
    "inputSchema": {
      "type": "object",
      "properties": {
        "session_id": {
          "type": "string",
          "description": "本窗口的会话ID（如 session_xxx）。多窗口时必传，避免看到/操作别的窗口。"
        },
        "cwd": {
          "type": "string",
          "description": "项目目录绝对路径（可选）：没有 session_id 时，按项目目录匹配活动会话（要求唯一）。"
        },
        "goal_id": {
          "type": "string",
          "description": "目标ID（可选）：同项目多会话时按目标精确识别；同一目标有多个活动窗口仍会返回歧义。"
        }
      }
    }
  },
  {
    "name": "get_monitor_state",
    "description": "查看换窗助手内部状态：当前监视窗口、活动窗口、阈值、enforce、交班历史（含目标会话 id）、状态/日志文件与日志大小。",
    "inputSchema": { "type": "object", "properties": {} }
  },
  {
    "name": "get_relay_context",
    "description": "读取项目的接力上下文：接手必读.md 里的「本项目所需能力（插件/Skill/MCP）」「用户长期指令与阶段目标」「下一步」「待拍板」，以及本机可用 MCP/插件/Skill 清单。交班前先调用它，把所需能力与用户长期指令原样传给 request_window_switch；缺项先问用户。",
    "inputSchema": {
      "type": "object",
      "properties": {
        "session_id": { "type": "string", "description": "本窗口会话ID；不传则用当前窗口。" },
        "goal_id": { "type": "string", "description": "目标ID（可选，优先于 session_id/cwd）：读取该目标自己的项目根与档案。" },
        "cwd": { "type": "string", "description": "项目目录绝对路径（可选）：仅在能匹配唯一活动目标时使用；多候选会拒绝猜读。" }
      }
    }
  },
  {
    "name": "adopt_handoff",
    "description": "人工接力新窗口用真实 handoff_id 绑定既有目标：核对主会话调用、当前项目、目标ID与交接状态后，把当前会话与交接记录关联。用于 cli/none 消费文件，或 API 明确未创建目标会话后的人工兜底；不会执行交接文件、不会重放创建请求。子代理调用、伪造ID、跨项目或结果不明的交接一律拒绝。",
    "inputSchema": {
      "type": "object",
      "properties": {
        "session_id": { "type": "string", "description": "人工接力新窗口自己的 session_id；必传。" },
        "handoff_id": { "type": "string", "description": "正式交接记录中的 handoff_id；不要使用 dry-run ID。" },
        "goal_id": { "type": "string", "description": "可选核对：人工接力包声明的目标ID，必须与交接记录一致。" }
      },
      "required": ["session_id", "handoff_id"]
    }
  },
  {
    "name": "defer_handoff",
    "description": "用户明确叫停换窗时调用：暂停本窗口的换窗提醒 N 分钟（默认 60，最大 1440）。只写一句话“不换窗”不会生效，必须调用本工具。**仅主会话可用（2.4）**：子代理调用或调用来源不明（wire 凭据缺失/不属于主会话）一律拒绝；本会话有后台子代理正在运行时主会话仍可调用本工具暂停提醒（真正交班 request_window_switch 在子代理运行时仍拒绝）。",
    "inputSchema": {
      "type": "object",
      "properties": {
        "session_id": { "type": "string", "description": "本窗口会话ID；必传（任何窗口都不做 current 兜底）。" },
        "reason": { "type": "string", "description": "用户叫停的原因（写进状态与日志）。" },
        "minutes": { "type": "number", "description": "暂停分钟数，默认 60，范围 1-1440。" }
      },
      "required": ["session_id"]
    }
  },
  {
    "name": "request_window_switch",
    "description": "",
    "inputSchema": {
      "type": "object",
      "properties": {
        "handoff_prompt": {
          "type": "string",
          "description": "上一窗口交接正文：当前进度、下一步、关键文件绝对路径、坑与注意事项。"
        },
        "session_id": {
          "type": "string",
          "description": "本窗口会话ID（首条用户消息/提醒里会给出）。必传，否则拒绝交班。"
        },
        "goal_id": {
          "type": "string",
          "description": "目标ID：缺省沿用当前会话目标；同一目标的接力窗口必须一致。填写既有目标可显式汇合，但禁止跨项目。"
        },
        "goal_title": {
          "type": "string",
          "description": "目标名称：用于同项目多会话候选列表与新会话标题；应能区分互不相关的工作。"
        },
        "goal_objective": {
          "type": "string",
          "description": "目标说明：本目标要完成什么、完成边界是什么；不改变用户长期指令。"
        },
        "goal_archive": {
          "type": "string",
          "description": "目标档案（可选）：项目目录内的 Markdown 路径或相对路径。缺省用当前目标绑定档案；新目标自动分配 .lighthouse/goals/ 独立档案；显式切换目标时不带当前会话档案。"
        },
        "required_capabilities": {
          "type": "string",
          "description": "本项目所需能力（插件/Skill/MCP，灯塔除外）的 Markdown 列表；缺省时自动读接手必读.md 对应章节。"
        },
        "user_directives": {
          "type": "string",
          "description": "用户长期指令与阶段目标（完成到什么程度暂停、交付节奏、禁止事项）的 Markdown 列表；缺省时自动读档案。"
        },
        "work_line": {
          "type": "string",
          "enum": ["production", "toolchain", "maintenance", "research", "mixed"],
          "description": ""
        },
        "handoff_intent": {
          "type": "string",
          "enum": ["continue", "await_user", "await_decision", "closed"],
          "description": ""
        },
        "changed_scope": {
          "type": "string",
          "description": "上一窗口改动的对象范围，例如「技能本体（condense-novel-engine），项目文件零改动」——防止新窗口把\"工具链改了\"误当\"项目已达新标准\"。"
        },
        "next_action": {
          "type": "string",
          "description": "新窗口第一动作（一句话），例如「向用户汇报技能改进情况，并问还有没有其他需求」。"
        },
        "do_not": {
          "type": "string",
          "description": "禁止事项 Markdown 列表（本窗口交接专用的硬禁止），例如「不得执行小说项目生产」「不得按档案下一步顺推」。"
        },
        "allow_missing_context": {
          "type": "boolean",
          "description": "确实没有所需能力/用户长期指令时传 true；接力包会带 ⚠ 让新窗口先向用户确认。"
        },
        "allow_oversize": {
          "type": "boolean",
          "description": ""
        },
        "expected_current_handoff_id": {
          "type": "string",
          "description": "当前 head 的 handoff_id（R06）：同一会话同一目标复活后再次正式交班必须传入，且必须等于当前 head；缺失或与当前 head 不符时拒绝正式交班。dry-run 不要求。"
        },
        "state_manifest": {
          "type": ["object", "null"],
          "description": "状态胶囊 capsule envelope（R11/R12，可选）：提供时校验必需字段与 manifest_path/manifest_sha256 复算、goal_id/generation/parent_handoff_id 匹配；通过后原样落盘 state_manifest，并在响应返回派生 capsule_status。缺失或 null 走 legacy 路径（legacy_unverified=true）。"
        },
        "dry_run": {
          "type": "boolean",
          "description": "true 时校验并预览（含目录/配对/接力包；api 还共享正式建窗的服务、来源会话与有效模型只读预检），不写交接文件、不改交班状态或目标绑定、不建会话/窗口；可能回收已终止子代理标记、写日志，并尝试写剪贴板且如实返回结果。"
        },
        "user_message_authorizes_continue": {
          "type": "boolean",
          "description": "可选，缺省 false：本轮用户消息是否明确授权新窗口继续（语义真伪由调用方模型判断，插件只验结构与 user_continue_quote 非空 ≤500 字）；true 时 resume_decision.basis=user_message 优先于持续指令。"
        },
        "user_continue_quote": {
          "type": "string",
          "description": "可选，≤500 字：本轮用户授权继续的原话引用；user_message_authorizes_continue=true 时必填（缺失/空/超长则入参错误、不生成接力包）；插件不做关键词判定。"
        }
      },
      "required": ["handoff_prompt", "session_id"]
    }
  },
  {
    "name": "record_intent_review",
    "description": "ICG 意图闸与补全评审：校验分类（complete/material_gap/error/conflict/overreach/quality_risk）/6 缺口码闭集（含补全确认 G-CONFIRM）/约束引用/假设/任务与模式真值表；可选 dialogue_mode=A|B 切换对话模式口径（A 纯问答只许 complete+continue；B 含执行意图默认补全直做——continue 必填 refined_requirement、material_gap+continue 须完整 assumptions，error/conflict/overreach/quality_risk 只能 stop 且必填 adjudication{issue,recommendation,options} 供用户裁决；省略 dialogue_mode 走旧口径）。preserved_verbatim 与 mode_action 的 source_quote 做真实用户消息机械子串核验（不做自然语言语义分类），mode_action 切模式另需主会话调用凭据。普通调用返回 ok/gate/rejected_reason/asks_remaining/must_ask_before/audit_file。可选 risk_consent 子对象登记/撤销风险确认：与本轮意图评审合并进同一主流程单事务（主会话专属 provenance 一次凭据核销，可同传 mode_action/scope/source_quote 一次原子完成；内层 source_quote 省略回退顶层，两者都给各自核验），写 state.goals[goal_id].risk_consent 按 goal_id 跨窗继承且摘要含 covered_risk_kinds；intent_gate=off 时仍写 risk_consent 但忽略 mode_action 并给 note；不豁免硬底线也不改硬闸。",
    "inputSchema": {
      "type": "object",
      "properties": {
        "session_id": { "type": "string", "description": "本窗口会话ID；必传。" },
        "classification": {
          "type": "string",
          "enum": ["complete", "material_gap", "error", "conflict", "overreach", "quality_risk"],
          "description": "意图分类：complete=需求完整／material_gap=有实质缺口／error=要求错误／conflict=冲突／overreach=越权／quality_risk=无明显错误但按当前理解执行会效果差/品质差（必须 stop 并附 adjudication 供用户裁决）。"
        },
        "gaps": {
          "type": "array",
          "items": {
            "type": "object",
            "properties": {
              "code": { "type": "string", "enum": ["G-TARGET", "G-SCOPE", "G-CONFIRM", "G-IRREV", "G-CONFLICT", "G-PERM"] },
              "detail": { "type": "string" }
            }
          },
          "description": "缺口码闭集（G-TARGET/G-SCOPE/G-CONFIRM/G-IRREV/G-CONFLICT/G-PERM）：G-TARGET/G-SCOPE 占询问预算；G-CONFIRM 为补全版待确认（不占 G-TARGET/G-SCOPE 询问预算）；G-IRREV 仅指高风险不可逆或外部动作（不可逆删除/清空重要数据、外部推送/发布/上传、花钱、凭据越权写入、正式接入或不可轻易回滚的系统变更，普通源码/文档文件编辑不算 G-IRREV），G-CONFLICT 约束互斥，G-PERM 超出授权写集。"
        },
        "explicit_constraints": {
          "type": "array",
          "items": {
            "type": "object",
            "properties": { "id": { "type": "string" }, "text": { "type": "string" } }
          },
          "description": "显式约束（可为空）。"
        },
        "preserved_verbatim": {
          "type": "array",
          "items": {
            "type": "object",
            "properties": { "constraint_id": { "type": "string" }, "verbatim": { "type": "string" } }
          },
          "description": "逐字保留片段，每条 verbatim 须非空白且为真实用户消息子串。"
        },
        "assumptions": {
          "type": "array",
          "items": {
            "type": "object",
            "properties": {
              "id": { "type": "string" },
              "text": { "type": "string" },
              "basis": { "type": "string" },
              "impact_if_wrong": { "type": "string" }
            }
          },
          "description": "补全假设（每条须有 basis 与 impact_if_wrong）。"
        },
        "tasks": {
          "type": "array",
          "items": {
            "type": "object",
            "properties": {
              "id": { "type": "string" },
              "text": { "type": "string" },
              "acceptance": { "type": "array", "items": { "type": "string" } },
              "constraints": { "type": "array", "items": { "type": "string" } }
            }
          },
          "description": "任务与完成判据。"
        },
        "mode_action": {
          "type": "string",
          "enum": ["self_fill", "ask"],
          "description": "仅用户明确说不暂停/恢复询问时使用；省略不改模式；off 不能经此开启。"
        },
        "source_quote": {
          "type": "string",
          "description": "mode_action 时必填真实用户原话引用 ≤500 字（插件做 wire 原话子串核验与主会话凭据核验）；与 risk_consent 同传时也作 mode_action 原话，并在 risk_consent.source_quote 省略时回退作为风险授权/撤销留痕原话。"
        },
        "scope": { "type": "string", "enum": ["session", "global"], "description": "模式作用域 session|global，仅 mode_action 非空时生效；单独传 scope 会被拒绝；省略时取 intent_gate_scope_default。" },
        "decision": { "type": "string", "enum": ["ask", "continue", "stop"], "description": "决策：问用户／继续／停下。" },
        "dialogue_mode": {
          "type": "string",
          "enum": ["A", "B"],
          "description": "对话模式（推荐申报；省略走旧真值表兼容）：A=纯问答（只提问求解释/知识讨论、不含让模型做事的意思）：只允许 classification=complete、decision=continue、gaps=[]，直接解释后等待用户下一步；B=含执行意图（含条件式「如果…就…」或直接要求做事，拿不准按 B）：默认①用户可能没说全②要求可能重复/包含/矛盾需重推整理③按人类满意的优质完成形态倒推（必要时联网调查），无问题直接执行；矛盾/错误或 quality_risk 必须 decision=stop 并在 adjudication 写清问题与意见供用户裁决。"
        },
        "refined_requirement": {
          "type": "string",
          "description": "B 模式补全后的完整要求/优质完成形态（去重、去矛盾、补全未说完部分）；dialogue_mode=B 且 decision=continue 时必填非空白。"
        },
        "adjudication": {
          "type": "object",
          "description": "dialogue_mode=B 且 decision=stop 时必填：停下时向用户说明问题并给出意见/建议选项供其裁决。",
          "properties": {
            "issue": { "type": "string", "description": "发现的矛盾/错误/品质风险等问题（非空白）。" },
            "recommendation": { "type": "string", "description": "你的意见/推荐方案（非空白）。" },
            "options": { "type": "array", "items": { "type": "string" }, "description": "可选：给用户裁决的建议选项列表（每项非空白）。" }
          }
        },
        "risk_consent": {
          "type": "object",
          "description": "可选：任务危险/敏感操作风险确认与预授权登记（省略或为 null 时保持普通意图闸原行为，含 R10 子代理普通意图申报合同）。传非空对象时与本轮意图评审并入同一主流程、同一 update_state_try 锁内闭包：要求主会话 Pre provenance（子代理 set/revoke 一律拒）并一次核销凭据，可同传 mode_action/scope/顶层 source_quote；存 state.goals[goal_id].risk_consent（摘要含 covered_risk_kinds，仅 active pre_authorized 覆盖的具体 R-* 码），正常同时写会话 intent.gate/mode，intent_gate=off 时不写普通意图状态仅写风险。",
          "properties": {
            "mode": {
              "type": "string",
              "enum": ["no_risk_task", "ask_on_risk", "pre_authorized"],
              "description": "三档风险确认模式：no_risk_task（本任务无危险直接连续做＋非技术停问提示）/ask_on_risk（危险前停问裁决）/pre_authorized（范围内风险免问）。action=set 时必填；action=revoke 时可省略。"
            },
            "action": {
              "type": "string",
              "enum": ["set", "revoke"],
              "default": "set",
              "description": "set 登记/更新（默认）或 revoke 撤销（置 status=revoked 并保留原授权审计字段）。无论设置或撤销，传 risk_consent 均要求主会话 provenance 通过，子代理一律拒绝。"
            },
            "approved_risk_kinds": {
              "type": "array",
              "items": {
                "type": "string",
                "enum": ["R-DELETE", "R-EXTERNAL", "R-SPEND", "R-CRED", "R-PROD", "R-SYS", "R-UNTRUSTED_EXEC", "R-ALL"],
                "description": "封闭风险类型码或 R-ALL（独立于意图闸 G-* 缺口码）。"
              },
              "description": "pre_authorized 时必填非空；no_risk_task/ask_on_risk 时须为空数组或省略（不产生豁免）；R-ALL 不得与其它码混传且要求 source_quote 含全部/所有/任何与危险/风险关键词。"
            },
            "source_quote": {
              "type": "string",
              "description": "pre_authorized 或放宽/扩大既有授权时必填（省略或为 null 时回退采用顶层非空 source_quote）；非空白且 UTF-16 ≤500 码元，走 verify_verbatim_quote 严格单条真实用户消息连续子串核验（拒跨段拼接、伪造与接力包/hook/通知/steer/插件提醒注入文本）。与顶层 source_quote 同时提供且不一致时各自独立核验、不要求同句。revoke 与收紧模式可选（revoke 省略时亦回退顶层 source_quote 作撤销留痕并核验），提供即核验。"
            },
            "expires_at": {
              "type": "integer",
              "description": "可选绝对到期毫秒时间戳，须满足 now < expires_at <= now+86400000（合理任务期上限 24h）；now >= expires_at 即判 expired 失效。goal_complete/撤销同样失效。"
            },
            "assumptions": {
              "type": "array",
              "items": {
                "type": "object",
                "properties": {
                  "id": { "type": "string" },
                  "text": { "type": "string" },
                  "basis": { "type": "string" },
                  "impact_if_wrong": { "type": "string" }
                },
                "description": "单条非技术代决假设（basis 与 impact_if_wrong 必填非空白）。"
              },
              "description": "老板明确授权非技术代决时记录假设（每条 basis/impact_if_wrong 非空），并在交付汇报集中列出。"
            }
          }
        }
      },
      "required": ["session_id", "classification", "decision"]
    }
  },
  {
    "name": "declare_write_scope",
    "description": "三级授权写集声明：limits 只可收紧、task_id 由插件签发、extend_of 追加须落在已有声明父域内且给 reason，并计算 vcs_clean/backup_verified/unavailable 三态；开新任务或恢复 strict 须附 user_quote 通过真实用户消息原话核验；在已声明 scope 内对任务直接相关代码可主动重构/清理/修 bug。",
    "inputSchema": {
      "type": "object",
      "properties": {
        "session_id": { "type": "string", "description": "本窗口会话ID；必传。" },
        "task_id": { "type": ["string", "null"], "description": "首次省略；后续复用插件回显值，不得传入新值。" },
        "new_task_approved_by_user": { "type": "boolean", "description": "仅当用户显式批准开新任务时 true。" },
        "restore_enforcement": { "type": "boolean", "description": "true 时须附 user_quote 通过原话核验才将 downgraded_advisory 恢复为 false；本次 vcs_state 为 unavailable 时保持安全降级不恢复 false。" },
        "user_quote": { "type": ["string", "null"], "description": "开新任务（new_task_approved_by_user=true）、restore_enforcement=true 或 paths 含项目外路径时必填，须为真实用户消息子串（原话核验，非仅审计）。" },
        "paths": { "type": "array", "items": { "type": "string" }, "description": "项目内相对路径或绝对路径（目录以 / 结尾；自动归一为规范写集路径）；含项目外路径须附真 user_quote 授权。" },
        "extend_of": { "type": ["string", "null"], "description": "追加到已有 scope_id。" },
        "reason": { "type": ["string", "null"], "description": "extend_of 必填的追加理由。" },
        "limits": {
          "type": "object",
          "properties": {
            "max_files": { "type": "integer" },
            "max_loc": { "type": "integer" },
            "task_total_files": { "type": "integer" },
            "task_total_loc": { "type": "integer" },
            "max_scope_extensions": { "type": "integer" }
          },
          "description": "只能收紧，不得超过配置值。"
        }
      },
      "required": ["session_id", "paths"]
    }
  },
  {
    "name": "begin_write_batch",
    "description": "写入前申报本批 estimated_files/estimated_loc/paths（具体文件）与 purpose，校验批序号、每批与任务累计硬闸、扩展计数、估计下界、purpose 与 autonomy 三开关（cleanup/refactor/bugfix）联动及 delete_confirmation_quote 原话核验；存在未结清 task_total_exceeded（未通过改报正确实际值结清或真用户 user_quote 确认原超支批）时拒开新批（9c），结清对应批后自动恢复。",
    "inputSchema": {
      "type": "object",
      "properties": {
        "session_id": { "type": "string" },
        "task_id": { "type": "string" },
        "scope_id": { "type": "string" },
        "batch_index": { "type": "integer" },
        "estimated_files": { "type": "integer" },
        "estimated_loc": { "type": "integer" },
        "paths": { "type": "array", "items": { "type": "string" } },
        "purpose": { "type": "string", "enum": ["task_product", "refactor", "cleanup", "bugfix"], "default": "task_product", "description": "批次目的，默认 task_product；cleanup/refactor/bugfix 须对应 autonomy 开关为 true 才放行。" },
        "delete_confirmation_quote": { "type": ["string", "null"], "description": "删除确认用户原话，经原话核验后放行本批 paths 内非临时删除。" },
        "reason": { "type": ["string", "null"], "description": "可选，仅审计。" }
      },
      "required": ["session_id", "task_id", "scope_id", "batch_index", "estimated_files", "estimated_loc", "paths"]
    }
  },
  {
    "name": "record_scope_evidence",
    "description": "按实际回填记录某批改了什么（files_changed/loc_changed）与测试是否通过；无 pass 测试且未获用户豁免则降 C 级询问；user_waived_test 仅限 task_product 且 user_quote 原话核验通过；实际累计超 task_total_* 须改报正确值或附真 user_quote 确认，对应批成功 settle 后 task_total_exceeded 自动收敛 resolved；loc_deviation 记为 resolved:true 已确认信息项并在返回 violations 列出 detail；estimate_exceeded 保留估计偏差状态记录但不触发 Stop/9c/降级。",
    "inputSchema": {
      "type": "object",
      "properties": {
        "session_id": { "type": "string" },
        "task_id": { "type": "string" },
        "batch_id": { "type": "string" },
        "files_changed": { "type": "array", "items": { "type": "string" } },
        "loc_changed": { "type": "integer" },
        "tests": {
          "type": "array",
          "items": {
            "type": "object",
            "properties": {
              "path": { "type": "string" },
              "result": { "type": "string", "enum": ["pass", "fail", "missing"] },
              "command": { "type": "string" }
            }
          }
        },
        "user_waived_test": { "type": "boolean", "description": "仅 purpose=task_product 的任务产物批次可豁免，且须 user_quote 通过原话核验。" },
        "user_quote": { "type": ["string", "null"], "description": "豁免测试或实际超 task_total_* 时的 C 级用户确认原话，做真实用户消息子串核验。" }
      },
      "required": ["session_id", "task_id", "batch_id", "files_changed", "loc_changed", "tests"]
    }
  },
  {
    "name": "record_task_induction",
    "description": "自然语言归纳结构校验：去重/不吞句/约束引用/acceptance 非空/blocking 缺口带码；成功写审计与 induction 六字段，同 hash 不重复落全文。可选 requirement_updates 非空数组走主会话专属老板需求账本处置（仅主会话 Pre 凭据一次核销，整批原子回滚；单独处置时传齐 required 归纳空数组 [] 且不与非空归纳卡同传，跳过 N1–N4 且不增 count/task_count）；done=true 的相对 evidence_paths 相对 project_root 解析。",
    "inputSchema": {
      "type": "object",
      "properties": {
        "session_id": { "type": "string" },
        "verbatim_items": {
          "type": "array",
          "items": {
            "type": "object",
            "properties": {
              "id": { "type": "string" },
              "text": { "type": "string" },
              "duplicate_of": { "type": ["string", "null"] }
            }
          }
        },
        "explicit_constraints": {
          "type": "array",
          "items": {
            "type": "object",
            "properties": { "id": { "type": "string" }, "text": { "type": "string" } }
          }
        },
        "inferred": {
          "type": "array",
          "items": {
            "type": "object",
            "properties": {
              "id": { "type": "string" },
              "text": { "type": "string" },
              "basis": { "type": "string" },
              "if_wrong": { "type": "string" }
            }
          }
        },
        "missing": {
          "type": "array",
          "items": {
            "type": "object",
            "properties": {
              "id": { "type": "string" },
              "text": { "type": "string" },
              "why_blocking": { "type": "boolean" },
              "gap_code": { "type": ["string", "null"] }
            }
          }
        },
        "tasks": {
          "type": "array",
          "items": {
            "type": "object",
            "properties": {
              "id": { "type": "string" },
              "text": { "type": "string" },
              "acceptance": { "type": "array", "items": { "type": "string" } },
              "constraints": { "type": "array", "items": { "type": "string" } },
              "from": { "type": "array", "items": { "type": "string" } }
            }
          }
        },
        "dedupe_map": {
          "type": "array",
          "items": {
            "type": "object",
            "properties": {
              "from": { "type": "array", "items": { "type": "string" } },
              "to": { "type": "string" }
            }
          },
          "description": "可选去重映射。"
        },
        "excluded": {
          "type": "array",
          "items": {
            "type": "object",
            "properties": {
              "id": { "type": "string" },
              "text": { "type": "string" },
              "reason": { "type": "string" }
            }
          }
        },
        "requirement_updates": {
          "type": "array",
          "description": "可选：老板需求账本处置列表（1..=50 条且无重复 req_id，主会话专属，一次 Pre 凭据原子提交，不允许改回 unreviewed）。单独处置时传齐顶层 required 归纳空数组 []。done 规则：task 默认 false，done=true 须 evidence_paths 真实存在非空普通文件＋非空 evidence_summary；answered/excluded 省略 done 或传 false（服务端落盘 done=true）；await_user 强制 done=false；非 task 显式传 done:true 拒。",
          "items": {
            "type": "object",
            "properties": {
              "req_id": { "type": "string", "description": "目标账本真实 req_id（从 get_context_status.boss_requirements.open_items 或 UPS/Stop 提醒取得）。" },
              "disposition": { "type": "string", "enum": ["task", "answered", "excluded", "await_user"] },
              "plan_ref": { "type": "string", "description": "task 必填非空且 ≤200 字符（对应目标档案『下一步』位置）。" },
              "acceptance": { "type": "array", "items": { "type": "string" }, "description": "task 必填非空字符串数组（1..=20 项且每项非空白）。" },
              "reason": { "type": "string", "description": "answered/excluded/await_user 必填非空且 ≤500 字符（answered 答复摘要、excluded 不纳入原因并在汇报说明、await_user 待老板拍板的具体问题）；task 可选。" },
              "done": { "type": "boolean", "default": false, "description": "仅 disposition=task 可显式传 true（须配 evidence_paths 与 evidence_summary）或 false；非 task 省略或传 false。" },
              "evidence_paths": { "type": "array", "items": { "type": "string" }, "description": "task done=true 必填 1..=20 个存在且 len>0 的普通文件路径（相对路径相对 project_root 解析；解析并 canonicalize 后必须在 project_root 容器内，根外绝对路径/.. 越界/外部符号链接拒，落盘存规范化路径）。" },
              "evidence_summary": { "type": "string", "description": "task done=true 必填非空，写清测试/审查/验收结论。" }
            },
            "required": ["req_id", "disposition"]
          }
        }
      },
      "required": ["session_id", "verbatim_items", "explicit_constraints", "inferred", "missing", "tasks", "excluded"]
    }
  },
  {
    "name": "get_governance_state",
    "description": "只读查看本会话治理状态：intent/scope/induction 小字段、enforcement 与审计文件名索引；不返回审计全文。",
    "inputSchema": {
      "type": "object",
      "properties": {
        "session_id": { "type": "string", "description": "可选；不传时用当前会话。" }
      }
    }
  },
  {
    "name": "trace_archive",
    "description": "只读取证（位置1 目标档案）：按 goal_id 返回档案四节（所需能力/用户长期指令/下一步/待拍板）原文的有界分段与行号定位，与 get_relay_context 同一解析器、不做摘要。max_chars 默认 8000、硬上限 20000（单次返回总字符 ≤20000），cursor 不透明续读；零写入、不迁移 state。found 区分找到与未找到证据。",
    "inputSchema": {
      "type": "object",
      "properties": {
        "goal_id": { "type": "string" },
        "cursor": { "type": "string" },
        "max_chars": { "type": "number" }
      },
      "required": ["goal_id"]
    }
  },
  {
    "name": "trace_relay",
    "description": "只读取证（位置2 交接与接力）：按 goal_id 定位项目根，有界分页检索交接提示词、.lighthouse/relay/*.md（只读审计记录 audit_only=true，不重放）与【灯塔协议】历史日志。since 可选（epoch 毫秒数或 YYYY-MM-DD / YYYY-MM-DDTHH:MM:SS(.sss)?Z，按 mtime 过滤）；max_items 默认 50/硬上限 200、max_chars 默认 8000/硬上限 20000（总返回 ≤20000 字符）；返回 items/total/source_counts/truncated/next_cursor/evidence/found。零写入。",
    "inputSchema": {
      "type": "object",
      "properties": {
        "goal_id": { "type": "string" },
        "since": { "type": ["number", "string"] },
        "cursor": { "type": "string" },
        "max_items": { "type": "number" },
        "max_chars": { "type": "number" }
      },
      "required": ["goal_id"]
    }
  },
  {
    "name": "trace_wire",
    "description": "只读取证（位置3 会话轨迹 wire.jsonl）：流式有界检索（绝不整文件入内存，无返回全文入参），支持 agent_id（默认 main；main 或非 main 得 agent_kind）、event_types（兼容顶层 type 与 context.append_loop_event 内嵌 event.type，如 tool.call/tool.result/content.part/turn.ended/prompt.completed）、keyword（字面子串）、time_range（{start,end}，闭区间）过滤与 cursor/max_items（默认50/硬200）/max_chars（默认8000/硬20000，总返回 ≤20000）分页。返回 interrupted 及两类中断判据（末行 JSON 解析失败／最近 prompt.completed.reason != completed）、行号 evidence 与有界 snippet；零写入。",
    "inputSchema": {
      "type": "object",
      "properties": {
        "session_id": { "type": "string" },
        "agent_id": { "type": "string" },
        "event_types": { "type": "array", "items": { "type": "string" } },
        "keyword": { "type": "string" },
        "time_range": {
          "type": "object",
          "properties": {
            "start": { "type": ["number", "string"] },
            "end": { "type": ["number", "string"] }
          }
        },
        "cursor": { "type": "string" },
        "max_items": { "type": "number" },
        "max_chars": { "type": "number" }
      },
      "required": ["session_id"]
    }
  },
  {
    "name": "trace_artifacts",
    "description": "只读取证（位置4 落盘产物）：核验 paths 的 exists/size/mtime（epoch 毫秒）与可选 sha256（with_sha256 默认 false，流式计算），不依赖对话记忆。paths 条目硬上限 200，超过直接 ok:false＋rejected_reason 且完全不执行（executed:false）；可选 cursor/max_chars（默认8000/硬20000，单次返回 ≤20000）用于多路径有界翻页；逐项含 exists/found/evidence，顶层 found 表示至少一项存在；零写入。",
    "inputSchema": {
      "type": "object",
      "properties": {
        "paths": { "type": "array", "items": { "type": "string" } },
        "with_sha256": { "type": "boolean" },
        "cursor": { "type": "string" },
        "max_chars": { "type": "number" }
      },
      "required": ["paths"]
    }
  },
  {
    "name": "record_continuation_directive",
    "description": "",
    "inputSchema": {
      "type": "object",
      "properties": {
        "session_id": { "type": "string", "description": "本窗口会话ID；必传，且仅主会话调用有效。" },
        "goal_id": { "type": "string", "description": "目标ID；必须存在于 state.goals 且等于当前会话绑定目标。" },
        "action": { "type": "string", "enum": ["grant", "revoke"], "description": "grant=登记或覆盖持续指令；revoke=撤销当前活跃持续指令。" },
        "mode": { "type": "string", "enum": ["until_done"], "description": "grant 必填；模式封闭枚举，目前仅 until_done（allow_subagent_parallel=true 专项授权时不需要）。" },
        "scope": { "type": "array", "items": { "type": "string", "enum": ["production", "toolchain", "maintenance", "research", "mixed"] }, "description": "grant 必填；非空工作线允许域子集，当前 work_line 在其中才生效（allow_subagent_parallel=true 专项授权时不需要）。" },
        "stop_conditions": { "type": "array", "items": { "type": "string", "enum": ["goal_complete", "quota_exhausted", "blocked_no_next_step", "hard_gate_requires_user", "user_revoke"] }, "description": "grant 必填；封闭枚举数组，须同时包含 goal_complete 与 quota_exhausted（allow_subagent_parallel=true 专项授权时不需要）。" },
        "source_quote": { "type": "string", "description": "" },
        "allow_subagent_parallel": { "type": "boolean", "description": "可选 true：老板专项批准子代理并行（独立于普通持续指令，普通任务持续指令不豁免子代理等待守卫）。action=grant 时只需 session_id、goal_id、action=grant、allow_subagent_parallel=true、source_quote（同一真实用户消息连续子串、含「子代理」或 subagent），可选 minutes 默认 60（1-1440），无需 mode/scope/stop_conditions；写会话 subagent_parallel_until 放行主窗口干活工具。action=revoke 且 allow_subagent_parallel=true 时验真原话撤销该并行授权。" },
        "minutes": { "type": "number", "description": "仅 allow_subagent_parallel=true 专项并行授权使用的有效分钟数：默认 60，范围夹取 1-1440；普通持续指令分支不使用。" }
      },
      "required": ["session_id", "goal_id", "action", "source_quote"]
    }
  }
]"#;

static TOOLS: OnceLock<Value> = OnceLock::new();

fn build_tools_value() -> Value {
    let mut v: Value = serde_json::from_str(TOOLS_JSON).expect("embedded TOOLS JSON must parse");
    let overrides: [(&str, Option<&str>, &str); 6] = [
        (
            "request_window_switch",
            None,
            lh_core::copy::SWITCH_TOOL_DESC,
        ),
        (
            "request_window_switch",
            Some("work_line"),
            lh_core::copy::SWITCH_WORK_LINE_DESC,
        ),
        (
            "request_window_switch",
            Some("handoff_intent"),
            lh_core::copy::SWITCH_HANDOFF_INTENT_DESC,
        ),
        (
            "request_window_switch",
            Some("allow_oversize"),
            lh_core::copy::SWITCH_ALLOW_OVERSIZE_DESC,
        ),
        (
            "record_continuation_directive",
            None,
            lh_core::copy::CONTINUATION_TOOL_DESC,
        ),
        (
            "record_continuation_directive",
            Some("source_quote"),
            lh_core::copy::CONTINUATION_SOURCE_QUOTE_DESC,
        ),
    ];
    let arr = v.as_array_mut().expect("TOOLS JSON must be an array");
    for (tool_name, prop, desc) in overrides {
        let tool = arr
            .iter_mut()
            .find(|t| t.get("name").and_then(Value::as_str) == Some(tool_name))
            .unwrap_or_else(|| panic!("override target tool missing: {tool_name}"));
        match prop {
            None => {
                tool.as_object_mut()
                    .expect("tool object")
                    .insert("description".to_string(), Value::String(desc.to_string()));
            }
            Some(p) => {
                let slot = tool
                    .get_mut("inputSchema")
                    .and_then(|s| s.get_mut("properties"))
                    .and_then(|ps| ps.get_mut(p))
                    .and_then(Value::as_object_mut)
                    .unwrap_or_else(|| panic!("override target prop missing: {tool_name}.{p}"));
                slot.insert("description".to_string(), Value::String(desc.to_string()));
            }
        }
    }
    v
}

/// Parsed `TOOLS` array with long descriptions injected from `lh_core::copy` single source.
pub fn tools_value() -> &'static Value {
    TOOLS.get_or_init(build_tools_value)
}

/// `tools/list` flag gate: fixed-order concatenation by
/// `(governance_enabled, trace_enabled, continuation_enabled)`.
pub fn tools_for_flags(
    governance_enabled: bool,
    trace_enabled: bool,
    continuation_enabled: bool,
) -> Value {
    match tools_value().as_array() {
        Some(items) => {
            let mut out = Vec::new();
            out.extend(items.iter().take(6).cloned());
            if governance_enabled {
                out.extend(items.iter().skip(6).take(6).cloned());
            }
            if trace_enabled {
                out.extend(items.iter().skip(12).take(4).cloned());
            }
            if continuation_enabled {
                out.extend(items.iter().skip(16).take(1).cloned());
            }
            Value::Array(out)
        }
        None => tools_value().clone(),
    }
}

#[derive(Debug, Clone)]
pub struct Request {
    pub id: Value,
    pub method: Value,
    pub params: Option<Value>,
}

fn params_get<'a>(params: &'a Option<Value>, key: &str) -> Option<&'a Value> {
    params.as_ref()?.as_object()?.get(key)
}

fn jsonrpc_result(id: &Value, result: Value) -> Value {
    let mut map = Map::new();
    map.insert("jsonrpc".into(), Value::String("2.0".into()));
    map.insert("id".into(), id.clone());
    map.insert("result".into(), result);
    Value::Object(map)
}

fn tool_text_result(id: &Value, text: String, is_error: bool) -> Value {
    let mut content = Map::new();
    content.insert("type".into(), Value::String("text".into()));
    content.insert("text".into(), Value::String(text));
    let mut result = Map::new();
    result.insert("content".into(), Value::Array(vec![Value::Object(content)]));
    result.insert("isError".into(), Value::Bool(is_error));
    jsonrpc_result(id, Value::Object(result))
}

fn method_error(id: &Value, message: String) -> Value {
    let mut error = Map::new();
    error.insert("code".into(), Value::from(-32601));
    error.insert("message".into(), Value::String(message));
    let mut map = Map::new();
    map.insert("jsonrpc".into(), Value::String("2.0".into()));
    map.insert("id".into(), id.clone());
    map.insert("error".into(), Value::Object(error));
    Value::Object(map)
}

/// `handleRequest(req)` (mcp-server.mjs:1518-1561). Never returns an error: tool failures
/// become `result.isError=true` text frames.
pub fn handle_request(paths: &Paths, req: &Request) -> Value {
    let id = req.id.clone();
    match req.method.as_str() {
        Some("initialize") => {
            let protocol_version = match params_get(&req.params, "protocolVersion") {
                Some(v) if js_truthy(v) => v.clone(),
                _ => Value::String(DEFAULT_PROTOCOL_VERSION.into()),
            };
            let mut server_info = Map::new();
            server_info.insert("name".into(), Value::String(SERVER_NAME.into()));
            server_info.insert("version".into(), Value::String(SERVER_VERSION.into()));
            let mut capabilities = Map::new();
            capabilities.insert("tools".into(), Value::Object(Map::new()));
            let mut result = Map::new();
            result.insert("protocolVersion".into(), protocol_version);
            result.insert("capabilities".into(), Value::Object(capabilities));
            result.insert("serverInfo".into(), Value::Object(server_info));
            jsonrpc_result(&id, Value::Object(result))
        }
        Some("ping") => jsonrpc_result(&id, Value::Object(Map::new())),
        Some("tools/list") => {
            let (gov, trace, cont) = lh_core::config::load_config(paths)
                .map(|cfg| {
                    (
                        cfg.governance_enabled,
                        cfg.trace_enabled,
                        cfg.continuation_enabled,
                    )
                })
                .unwrap_or((true, true, true));
            let mut result = Map::new();
            result.insert("tools".into(), tools_for_flags(gov, trace, cont));
            jsonrpc_result(&id, Value::Object(result))
        }
        Some("tools/call") => {
            let name = params_get(&req.params, "name");
            let args = match params_get(&req.params, "arguments") {
                Some(v) if js_truthy(v) => v.clone(),
                _ => Value::Object(Map::new()),
            };
            match dispatch_tool(paths, name, &args) {
                Ok(result) => match serde_json::to_string_pretty(&result) {
                    Ok(text) => tool_text_result(&id, text, false),
                    Err(err) => tool_text_result(&id, err.to_string(), true),
                },
                Err(err) => tool_text_result(&id, err.message().to_string(), true),
            }
        }
        _ => method_error(&id, format!("未知方法：{}", js_string(&req.method))),
    }
}

fn parse_request(msg: &Value) -> Option<Request> {
    let obj = msg.as_object()?;
    let id = obj.get("id")?;
    let method = obj.get("method")?;
    if !js_truthy(method) {
        return None;
    }
    Some(Request {
        id: id.clone(),
        method: method.clone(),
        params: obj.get("params").cloned(),
    })
}

fn panic_text(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "internal panic".to_string()
    }
}

fn process_one(paths: &Paths, req: Request) -> Value {
    let id = req.id.clone();
    let outcome = catch_unwind(AssertUnwindSafe(|| handle_request(paths, &req)));
    match outcome {
        Ok(response) => response,
        Err(payload) => {
            let text = panic_text(payload);
            log(paths, &format!("mcp request panicked: {text}"));
            tool_text_result(&id, text, true)
        }
    }
}

fn install_panic_hook(paths: &Paths) {
    let hook_paths = paths.clone();
    std::panic::set_hook(Box::new(move |info| {
        let message = format!("panic: {info}");
        let paths = hook_paths.clone();
        let _ = catch_unwind(AssertUnwindSafe(move || {
            log(&paths, &message);
        }));
    }));
}

type InFlight = Arc<(Mutex<usize>, Condvar)>;

fn finish_one(in_flight: &InFlight) {
    let (lock, cv) = &**in_flight;
    let mut count = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    *count = count.saturating_sub(1);
    if *count == 0 {
        cv.notify_all();
    }
}

/// Runs the stdio JSON-RPC server until stdin EOF, then drains all in-flight requests to completion
/// (matching the Node server `maybeExit` contract) so no worker is ever killed mid-transaction.
pub fn run() -> ! {
    let paths = Paths::from_env();
    install_panic_hook(&paths);
    log(
        &paths,
        &format!(
            "assistant mcp server started, version= {} pid= {}",
            SERVER_VERSION,
            std::process::id()
        ),
    );

    let (tx, rx) = mpsc::sync_channel::<Request>(QUEUE_CAPACITY);
    let rx = Arc::new(Mutex::new(rx));
    let in_flight: InFlight = Arc::new((Mutex::new(0usize), Condvar::new()));
    let stdout = Arc::new(Mutex::new(std::io::stdout()));

    for _ in 0..WORKER_COUNT {
        let rx = Arc::clone(&rx);
        let in_flight = Arc::clone(&in_flight);
        let stdout = Arc::clone(&stdout);
        let paths = paths.clone();
        thread::spawn(move || {
            loop {
                let next = {
                    let guard = rx.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    guard.recv()
                };
                let Ok(request) = next else {
                    break;
                };
                let response = process_one(&paths, request);
                {
                    let mut out = stdout
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if let Ok(line) = serde_json::to_string(&response) {
                        let _ = out.write_all(line.as_bytes());
                        let _ = out.write_all(b"\n");
                        let _ = out.flush();
                    }
                }
                finish_one(&in_flight);
            }
        });
    }

    let stdin = std::io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let mut buffer: Vec<u8> = Vec::new();
    let sender: SyncSender<Request> = tx;
    loop {
        buffer.clear();
        match reader.read_until(b'\n', &mut buffer) {
            Ok(0) => break,
            Ok(_) => {
                if buffer.last() != Some(&b'\n') {
                    break;
                }
                let line_bytes = &buffer[..buffer.len() - 1];
                let text = String::from_utf8_lossy(line_bytes);
                let line = js_trim(&text);
                if line.is_empty() {
                    continue;
                }
                let Ok(msg) = serde_json::from_str::<Value>(line) else {
                    continue;
                };
                if let Some(request) = parse_request(&msg) {
                    {
                        let (lock, _) = &*in_flight;
                        let mut count =
                            lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                        *count += 1;
                    }
                    if sender.send(request).is_err() {
                        finish_one(&in_flight);
                        break;
                    }
                }
            }
            Err(_) => break,
        }
    }
    drop(sender);

    let (lock, cv) = &*in_flight;
    let mut count = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    while *count > 0 {
        count = cv
            .wait(count)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
    }
    drop(count);
    std::process::exit(0);
}
