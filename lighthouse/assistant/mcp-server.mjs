// 灯塔协议 · 内置换窗助手（MCP server，stdio）2.8.0
// 2.7.2：测量过期不再判健康（status=stale*/healthy=null）；诊断字段随结果返回。
// 2.7.1：按子代理 wire/Agent 终止证据回收残留标记；真实运行与证据不足继续 fail-closed。
// 由 kimi.plugin.json 声明，随会话自动启动，无需用户额外安装任何东西。
// 协议：MCP（JSON-RPC 2.0，换行分隔消息，stdio 传输），零第三方依赖。
//
// 2.6：全局默认生效；目标默认独立档案；cwd 多候选拒绝猜读；显式切换目标不带当前档案。
//
// 2.4 关键变化（子代理隔离）：
// - request_window_switch / adopt_handoff / defer_handoff 只接受主会话调用：有子代理运行 → 拒绝；
//   从会话 wire 的 tool.call 记录反查调用来源，非 main 或查不到 → 拒绝（fail-closed）。
// - 2026-10-22 事故：回读子代理 #11 在父会话里调用 request_window_switch 生成了新会话。
//
// 2.1 关键变化：
// - 显式 session_id 找不到时直接报错，绝不回退到 current（消灭交班到别的窗口）
// - 多窗口且未传 session_id 时拒绝交班，并要求传本窗口 id
// - 交接必须带「本项目所需能力」与「用户长期指令与阶段目标」；缺项默认拒绝，必须显式 allow_missing_context
// - api 模式写审计记录（.lighthouse/relay/），不再写消费文件（避免同一指令执行两次/阻塞下一次交班）
// - 新增 get_relay_context / defer_handoff；handoffs 记录目标会话 id

import fs from 'node:fs';
import path from 'node:path';
import * as lib from './lib.mjs';

const SERVER_NAME = 'lighthouse-assistant';
const SERVER_VERSION = '2.8.0';

// ---------- 会话解析 ----------

function activeSessions(state) {
  const now = Date.now();
  return Object.entries(state.sessions)
    .filter(([, s]) => s && s.status === 'active' && now - (s.last_seen || 0) < lib.LIVE_SESSION_MS)
    .map(([id, s]) => ({ id, ...s }));
}

function sessionExists(state, id) {
  return !!(id && state.sessions[id]);
}

// 交班目标：必须显式给出 session_id（任何窗口都不做 current 兜底）。
// 不知道 id 时先用 get_context_status(cwd=项目目录) 反查，或从首条消息/提醒里取。
function resolveTargetSession(state, wantedId) {
  const wanted = (wantedId || '').toString().trim() || null;
  if (!wanted) {
    throw new Error('必须传 session_id（本窗口会话ID）。助手不会再用 current 兜底，以免交班到别的窗口。'
      + '不知道 id 时，先用 get_context_status(cwd=项目目录) 反查，或从首条用户消息/提醒里取。');
  }
  if (!sessionExists(state, wanted)) {
    throw new Error(`会话 ${wanted} 不在助手状态里（可能已被裁剪或 id 有误）。`
      + '请使用本窗口提醒里的 session_id；助手不会再用 current 兜底，以免交班到别的窗口。');
  }
  return { id: wanted, ...state.sessions[wanted] };
}

function stripMeasure(m) {
  if (!m) return null;
  const { cache, ...rest } = m;
  return rest;
}

function samePath(a, b) {
  const norm = (s) => {
    let v = path.resolve(String(s)).replace(/[\\/]+/g, '/').replace(/\/$/, '');
    if (process.platform === 'win32') v = v.toLowerCase();
    return v;
  };
  return norm(a) === norm(b);
}

function sessionCwdOf(s) {
  if (!s) return null;
  return lib.resolveSessionCwd(s.id) || (s.cwd_source === 'disk' || s.cwd_source === 'server' ? s.cwd : null) || null;
}

function requireProjectDir(cwd) {
  if (!cwd || typeof cwd !== 'string' || !path.isAbsolute(cwd)) {
    throw new Error(`拒绝交班：项目目录不是绝对路径（${cwd || '空'}）。`);
  }
  let isDir = false;
  try { isDir = fs.statSync(cwd).isDirectory(); } catch { /* 忽略 */ }
  if (!isDir) throw new Error(`拒绝交班：项目目录不存在（${cwd}）。`);
  return cwd;
}

function updateRelayRecordSafely(file, updates) {
  if (!file) return { ok: false, error: '无审计记录路径' };
  try {
    lib.updateRelayRecord(file, updates);
    return { ok: true, error: null };
  } catch (err) {
    const message = err && err.message ? err.message : String(err);
    lib.log('relay record update failed:', file, message);
    return { ok: false, error: message };
  }
}

function upsertGoalForRequest(state, goal, sessionId, allowNestedRootMigration = false) {
  return lib.upsertGoal(state, {
    id: goal.id,
    projectRoot: goal.project_root,
    sessionId,
    title: goal.title,
    objective: goal.objective,
    archivePath: goal.archive_path,
    allowNestedRootMigration,
  });
}

// ---------- 子代理隔离：交班类写操作只许主会话发起（2.4）----------
// 背景：子代理与主会话共用 session_id，MCP 工具参数里的 session_id 不能证明调用者。
// 两层校验：
//   ① 有子代理正在运行（SubagentStart 标记 / 子代理 wire 最近活动）→ 直接拒绝；
//   ② 从本会话所有 agent 的 wire 尾部找刚刚发起的同名 tool.call，调用者必须是 main。
// 查不到来源时 fail-closed：宁可让主会话重试一次，也不让子代理把窗口交班掉。

function isSwitchToolName(name) {
  const s = String(name || '').toLowerCase();
  return s.includes('request_window_switch') || s.includes('request_wi_');
}

function isDeferToolName(name) {
  return String(name || '').toLowerCase().includes('defer_handoff');
}

function isAdoptToolName(name) {
  return String(name || '').toLowerCase().includes('adopt_handoff');
}

function reconcileSessionSubagents(state, sessionId) {
  const sess = state.sessions[sessionId] || null;
  if (!lib.subagentMarkers(sess).length) return;
  const recovered = lib.updateState(s => lib.reconcileSubagentMarkers(s, sessionId), { required: false });
  if (!Array.isArray(recovered) || !recovered.length) return;
  for (const name of recovered) delete sess.subagents[name];
  sess.subagent_last_seen = Date.now();
  lib.log('subagent-recovered', sessionId, recovered.join(','));
}

function runningSubagentIds(state, sessionId) {
  reconcileSessionSubagents(state, sessionId);
  const sess = state.sessions[sessionId] || null;
  return lib.runningSubagents(sessionId, sess).map(s => s.agentId);
}

async function assertMainCaller({ state, sessionId, action, matcher }) {
  const subs = runningSubagentIds(state, sessionId);
  if (subs.length) {
    throw new Error(`拒绝${action}：本会话有子代理正在运行或刚刚活跃（${subs.join('、')}）。`
      + '灯塔交班/暂停/人工接力绑定只能由主会话在子代理全部结束后发起；请先等子代理完成（或让它退出）。'
      + '若它已经结束，插件会依据 wire/Agent 回执自动回收标记；证据不足时仍保持阻断，请勿跳过检查。'
      + '（2.4 子代理隔离：子代理与主会话共用 session_id，不能只在参数里带 session_id 就当作主会话。）');
  }
  const retryDelays = [50, 150, 350, 500];
  let hit = null;
  for (let attempt = 0; attempt <= retryDelays.length; attempt++) {
    hit = lib.findRecentToolCall(sessionId, matcher)
      || lib.findRecentToolCall(sessionId, matcher, { maxBytes: 16 * 1024 * 1024 });
    if (hit) break;
    if (attempt === retryDelays.length) break;
    await new Promise(resolve => setTimeout(resolve, retryDelays[attempt]));
  }
  if (hit) {
    const subsAfter = runningSubagentIds(lib.loadState(), sessionId);
    if (subsAfter.length) {
      throw new Error(`拒绝${action}：等待调用凭据期间检测到子代理正在运行或刚刚活跃（${subsAfter.join('、')}），请等其全部结束。`);
    }
  }
  if (!hit) {
    throw new Error(`拒绝${action}：已短暂等待 wire.jsonl 落盘，仍无法从会话记录确认本次调用来自主会话。`
      + '请核对本窗口 session_id 并重试；若这是子代理调用，请停止——子代理不得交班/暂停/绑定灯塔目标。');
  }
  if (hit.agentId !== lib.MAIN_AGENT_ID) {
    throw new Error(`拒绝${action}：本次调用来自子代理 ${hit.agentId}，不是主会话。`
      + '子代理不得执行灯塔交班/暂停/目标绑定；请把结论返回主会话，由主会话决定是否交班。'
      + '（2026-10-22 事故修复：子代理曾用父会话 session_id 触发换窗。）');
  }
  return hit;
}

function switchCallMatcher(sessionId, prompt, dryRun) {
  return (ev) => {
    if (!isSwitchToolName(ev.name)) return false;
    const args = ev.args || {};
    if (String(args.session_id || '').trim() !== sessionId) return false;
    if (!!args.dry_run !== dryRun) return false;
    // 服务端已对 prompt 做 trim；wire 里是原始参数，这里同样 trim 后再比
    const p = String(args.handoff_prompt || '').trim();
    if (p === prompt) return true;
    // 极端情况下空白/编码被归一化：用「长度 + 前 200 字符」兜底
    return p.length === prompt.length && p.slice(0, 200) === prompt.slice(0, 200);
  };
}

function deferCallMatcher(sessionId, reasonRaw) {
  return (ev) => {
    if (!isDeferToolName(ev.name)) return false;
    const args = ev.args || {};
    if (String(args.session_id || '').trim() !== sessionId) return false;
    if (reasonRaw != null && String(args.reason || '') !== String(reasonRaw)) return false;
    return true;
  };
}

function adoptCallMatcher(sessionId, handoffId) {
  return (ev) => {
    if (!isAdoptToolName(ev.name)) return false;
    const args = ev.args || {};
    return String(args.session_id || '').trim() === sessionId
      && String(args.handoff_id || '').trim() === handoffId;
  };
}

// ---------- 工具实现 ----------

function toolGetContextStatus(args = {}) {
  const state = lib.loadState();
  const cfg = lib.loadConfig();
  const wanted = (args.session_id || '').toString().trim() || null;
  const wantedGoal = (args.goal_id || '').toString().trim() || null;

  let target = null;
  let ambiguous = false;
  let candidates = [];
  const candidateOf = s => {
    const goal = lib.goalForSession(state, s.id);
    return {
      session_id: s.id, cwd: sessionCwdOf(s), status: s.status, last_seen: s.last_seen || null,
      goal_id: goal.id, goal_title: goal.title || null,
    };
  };

  if (wanted) {
    if (!sessionExists(state, wanted)) {
      throw new Error(`会话 ${wanted} 不存在或已被裁剪。请使用本窗口提醒里的 session_id；`
        + '不要凭猜测传 id，助手不会回退到其他窗口。');
    }
    target = { id: wanted, ...state.sessions[wanted] };
  } else if (wantedGoal) {
    const matches = activeSessions(state).filter(s => lib.goalForSession(state, s.id).id === wantedGoal);
    if (!matches.length) throw new Error(`目标 ${wantedGoal} 没有活动会话；请改用明确 session_id，或核对 goal_id。`);
    if (matches.length > 1) {
      ambiguous = true;
      candidates = matches.map(candidateOf);
    } else target = matches[0];
  } else if (args.cwd) {
    const wantedCwd = path.resolve(String(args.cwd));
    const active = activeSessions(state);
    const matches = active.filter(s => {
      const c = sessionCwdOf(s);
      return c && (samePath(c, wantedCwd) || samePath(lib.findProjectRoot(c) || c, lib.findProjectRoot(wantedCwd) || wantedCwd));
    });
    if (matches.length === 0) {
      throw new Error(`cwd 没有匹配到活动会话：${wantedCwd}。请传本窗口 session_id 或 goal_id，或确认项目目录正确。`);
    }
    if (matches.length > 1) {
      ambiguous = true;
      candidates = matches.map(candidateOf);
    } else target = matches[0];
  } else {
    const active = activeSessions(state);
    if (active.length > 1) {
      ambiguous = true;
      candidates = active.map(candidateOf);
    } else if (active.length === 1) {
      target = active[0];
    } else {
      target = lib.getCurrentSession(state);
    }
  }

  if (ambiguous) {
    return {
      healthy: null,
      status: 'ambiguous',
      session_id: null,
      goal_id: wantedGoal,
      measured: null,
      ambiguous: true,
      candidates,
      threshold: cfg.threshold,
      enforce: cfg.enforce,
      hint: '有多个候选会话；为避免串目标，本次不在顶层选中会话，也不读取任何候选的测量值。候选列表只用于识别；请按 goal_id/goal_title 判断，再用本窗口 session_id 或唯一 goal_id 重新查询。',
    };
  }

  if (!target) {
    return {
      healthy: null,
      status: 'no_session',
      threshold: cfg.threshold,
      enforce: cfg.enforce,
      note: '暂无已注册的活动会话（钩子尚未上报）。',
    };
  }

  const diskCwd = lib.resolveSessionCwd(target.id);
  const cwd = sessionCwdOf(target);
  const m = lib.measureSession(target.id, cfg, target);
  if (m && m.cache) {
    lib.updateState(s => {
      const sess = s.sessions[target.id];
      if (sess) sess.measure = m.cache;
    }, { required: false });
  }

  reconcileSessionSubagents(state, target.id);
  const sess = state.sessions[target.id] || target;
  const projectOn = cwd ? lib.projectEnabled(cwd, cfg) : false;
  const subagentsRunning = lib.runningSubagents(target.id, sess).map(s => s.agentId);
  let status = 'healthy';
  let healthy = null;
  let hint = '上下文健康。';

  // 测量过期即不得算健康：过期数据只能当“上次已知值”，不能用来镇定、不能用来压制提醒。
  const measureInvalid = !!m && !m.fresh;
  const staleAgeHuman = m && m.age_ms != null ? `${Math.round(m.age_ms / 1000)}s` : '未知';

  if (sess.status === 'handed_off') {
    status = 'handed_off';
    hint = '本窗口已交班，请勿重复交班；继续任务请在新窗口操作。若用户又在本窗口说话，本窗口会被复活为 active。';
  } else if (sess.status === 'ended') {
    status = 'ended';
    hint = '本会话已结束；如需继续，请新建/恢复会话。';
  } else if (!m) {
    status = 'unknown';
    hint = '无法测量（wire.jsonl 不存在或没有 token 计数事件）。请确认会话已产生 LLM 调用；'
      + '不要把它当作“健康”。';
  } else if (measureInvalid) {
    // 关键修正：过期测量绝不返回 healthy=true。
    status = m.session_busy ? 'stale_busy' : 'stale';
    healthy = null;
    hint = `测量已过期：上次测量于 ${staleAgeHuman} 前（tokens=${m.tokens}`
      + `${m.pct != null ? `，约 ${m.pct}%` : ''}；时限 ${Math.round((m.fresh_window_ms || 0) / 1000)}s）。`
      + '这个数字只能当“上次已知值”，不能当作当前健康状态。'
      + (m.session_busy
        ? `会话仍在推进（wire 最新 LLM 事件 ${m.latest_llm_at ? new Date(m.latest_llm_at).toISOString() : '未知'}，`
          + `来源 ${m.source || '未知'}），说明测量链路没有跟上：请先收拢产物并按灯塔协议交班，不要继续加长本窗口。`
        : '当前没有检测到新的 LLM 推进（会话可能只是空闲）；下次模型响应后会自动重新测量。');
  } else if (!m.limit_known) {
    status = 'unknown_limit';
    hint = `无法确认模型上限（modelAlias=${m.model || '未知'}），已测 tokens=${m.tokens}。`
      + '为避免误报，不按百分比告警。请设置 config.json 的 model_limit，或检查 config.toml 是否包含该模型。';
  } else if (m.pct >= cfg.threshold * 100) {
    status = 'unhealthy';
    healthy = false;
    hint = '上下文不健康：请按灯塔协议执行主动交班（先更新接手必读.md，再调用 request_window_switch 并带上本窗口 session_id）。';
  } else {
    healthy = true;
    hint = `上下文健康（测量来源 ${m.source || '未知'}，年龄 ${staleAgeHuman}）。`;
  }

  if (ambiguous) {
    hint += ` 注意：当前有 ${candidates.length} 个活动窗口，本结果可能不是你的窗口；请传本窗口 session_id。`;
  }
  if (sess.skip_until && sess.skip_until > Date.now()) {
    hint += ` 用户已叫停换窗，提醒暂停至 ${new Date(sess.skip_until).toISOString()}。`;
  }
  if (subagentsRunning.length) {
    hint += ` 注意：本会话有子代理正在运行或刚刚活跃（${subagentsRunning.join('、')}），子代理回合不会触发换窗提醒；`
      + '此时交班/暂停会被拒绝；已完成的回合会按终止证据自动回收，证据不足或仍在运行时保持阻断。';
  }
  if (!projectOn) {
    const excluded = cwd ? lib.projectExcluded(cwd, cfg) : null;
    hint += ` 当前目录已被${excluded ? ` excluded_paths（${excluded}）` : ' .lighthouse/disabled'}明确排除，助手不会主动提醒或拦截；`
      + '普通项目无需档案、enabled 或 init。';
  }

  return {
    session_id: target.id,
    cwd,
    cwd_source: diskCwd ? 'disk' : (target.cwd_source || null),
    cwd_trusted: !!diskCwd,
    cwd_hint: target.cwd_hint || null,
    project_enabled: projectOn,
    project_root: cwd ? lib.findProjectRoot(cwd) : null,
    goal: lib.goalForSession(state, target.id),
    status,
    measured: stripMeasure(m),
    measurement: m ? {
      source: m.source || null,
      age_ms: m.age_ms,
      fresh: m.fresh,
      fresh_window_ms: m.fresh_window_ms,
      measurement_behind: m.measurement_behind,
      session_busy: m.session_busy,
      wire_active: m.wire_active,
      wire_size: m.wire_size,
      latest_event_at: m.latest_event_at,
      latest_event_type: m.latest_event_type,
      latest_llm_at: m.latest_llm_at,
      cache_hit: m.cache_hit,
      cache_invalid_reason: m.cache_invalid_reason,
      miss_reason: m.miss_reason,
      read_windows: m.read_windows,
      reason: m.reason,
    } : null,
    threshold: cfg.threshold,
    healthy,
    ambiguous,
    candidates,
    subagents_running: subagentsRunning,
    alerts: sess.alerts || null,
    skip_until: sess.skip_until || 0,
    skip_reason: sess.skip_reason || null,
    enforce: cfg.enforce,
    hint,
  };
}

function toolGetMonitorState() {
  const state = lib.loadState();
  for (const id of Object.keys(state.sessions)) reconcileSessionSubagents(state, id);
  const cfg = lib.loadConfig();
  const cur = lib.getCurrentSession(state);
  const active = activeSessions(state);
  const allActive = Object.values(state.sessions).filter(s => s && s.status === 'active').length;
  let logSize = null;
  try { logSize = fs.statSync(lib.LOG_FILE).size; } catch { /* 忽略 */ }

  return {
    server_version: SERVER_VERSION,
    current_session: cur ? { id: cur.id, cwd: cur.cwd, status: cur.status, last_seen: cur.last_seen } : null,
    active_sessions: active.map(s => ({
      id: s.id, cwd: s.cwd || null, cwd_source: s.cwd_source || null,
      alerts: s.alerts, skip_until: s.skip_until || 0, last_seen: s.last_seen,
    })),
    stale_active_sessions: Math.max(0, allActive - active.length),
    threshold: cfg.threshold,
    launch: cfg.launch,
    enforce: cfg.enforce,
    reminder_step_pct: cfg.reminder_step_pct,
    model_limit: cfg.model_limit,
    relay_require_context: cfg.relay_require_context,
    model_limit_note: 'model_limit=null 时按会话 wire 的 modelAlias 从 config.toml 解析；'
      + '解析不到会标记 limit unknown 并且不按百分比告警（不会猜）。',
    sessions: Object.fromEntries(Object.entries(state.sessions).map(([id, s]) => [id, {
      cwd: s.cwd || null,
      cwd_source: s.cwd_source || null,
      status: s.status,
      goal_id: s.goal_id || lib.defaultGoalId(id),
      goal_title: s.goal_title || null,
      activation_status: s.activation_status || null,
      handoff_id: s.handoff_id || null,
      alerts: s.alerts,
      skip_until: s.skip_until || 0,
      last_seen: s.last_seen,
      subagents: s.subagents || {},
      subagents_running: lib.runningSubagents(id, s).map(x => x.agentId),
      measure: s.measure ? {
        tokens: s.measure.last_tokens,
        limit: s.measure.last_limit,
        limit_known: s.measure.last_limit_known,
        updated_at: s.measure.updated_at,
      } : null,
    }])),
    goals: Object.values(state.goals || {}).map(g => ({
      id: g.id, title: g.title || null, objective: g.objective || null,
      project_root: g.project_root || null, archive_path: g.archive_path || null,
      last_session_id: g.last_session_id || null, status: g.status || 'active', updated_at: g.updated_at || null,
    })),
    handoffs: state.handoffs.slice(-10),
    state_file: lib.STATE_FILE,
    log_file: lib.LOG_FILE,
    log_size: logSize,
    state_version: state.version,
  };
}

function toolGetRelayContext(args = {}) {
  const state = lib.loadState();
  const cfg = lib.loadConfig();
  let cwd = null;
  let goal = null;
  let archivePath = null;
  let targetSessionId = null;
  const wantedGoal = (args.goal_id || '').toString().trim() || null;

  if (wantedGoal) {
    goal = state.goals && state.goals[wantedGoal];
    if (!goal) throw new Error(`目标 ${wantedGoal} 不存在。请用 get_monitor_state 核对目标清单，不要猜测 goal_id。`);
    cwd = goal.project_root || null;
    archivePath = goal.archive_path || null;
  } else {
    const wanted = (args.session_id || '').toString().trim() || null;
    let target = null;
    if (wanted) {
      if (!sessionExists(state, wanted)) throw new Error(`会话 ${wanted} 不存在或已被裁剪。`);
      target = { id: wanted, ...state.sessions[wanted] };
    } else {
      let candidates = activeSessions(state);
      if (args.cwd) {
        const wantedCwd = path.resolve(String(args.cwd));
        candidates = candidates.filter(s => {
          const c = sessionCwdOf(s);
          return c && (samePath(c, wantedCwd) || samePath(lib.findProjectRoot(c) || c, lib.findProjectRoot(wantedCwd) || wantedCwd));
        });
        if (!candidates.length) {
          throw new Error(`cwd 没有匹配到活动会话：${wantedCwd}。cwd 只定位项目，不能代替目标身份；请传本窗口 session_id 或 goal_id。`);
        }
      }
      if (candidates.length > 1) {
        throw new Error(`当前有 ${candidates.length} 个候选窗口，无法安全判断读哪个目标的档案。`
          + '请传本窗口 session_id 或 goal_id；不会仅凭 cwd 猜读项目根或其他目标档案。');
      }
      const cur = args.cwd ? null : lib.getCurrentSession(state);
      target = candidates[0] || cur;
    }
    if (target) {
      targetSessionId = target.id;
      cwd = sessionCwdOf(target);
      goal = lib.goalForSession(state, target.id);
      archivePath = goal.archive_path || null;
    }
  }

  if (!cwd) {
    throw new Error('无法确定项目目录与目标：请传本窗口 session_id 或 goal_id。');
  }
  requireProjectDir(cwd);
  const projectRoot = lib.findProjectRoot(cwd) || cwd;
  if (!goal || !goal.id) throw new Error('无法确定目标档案：请传本窗口 session_id 或 goal_id，不得只按目录猜测。');
  if (targetSessionId && lib.canMigrateGoalToNestedRoot(state, {
    id: goal.id, projectRoot, sessionId: targetSessionId, automatic: true,
  })) {
    const localArchive = path.join(projectRoot, lib.ARCHIVE_FILENAME);
    const nextArchive = archivePath && lib.pathWithin(projectRoot, archivePath)
      ? archivePath
      : (fs.existsSync(localArchive) ? localArchive : lib.defaultGoalArchive(projectRoot, goal.id));
    lib.updateState(s => {
      if (!lib.canMigrateGoalToNestedRoot(s, {
        id: goal.id, projectRoot, sessionId: targetSessionId, automatic: true,
      })) throw new Error('目标共享或项目根状态已变化，取消自动迁移。');
      lib.upsertGoal(s, {
        id: goal.id, projectRoot, sessionId: targetSessionId,
        title: goal.title, objective: goal.objective, archivePath: nextArchive,
        allowNestedRootMigration: true,
      });
    }, { required: true });
    goal = lib.goalForSession(lib.loadState(), targetSessionId);
    archivePath = goal.archive_path;
  }
  if (!goal.project_root) goal = { ...goal, project_root: projectRoot };
  archivePath = lib.resolveGoalArchive(projectRoot, archivePath, goal.id);

  const relay = lib.readRelayContext(projectRoot, archivePath);
  const available = lib.listAvailableCapabilities(projectRoot);
  const sizes = lib.measureArchive(projectRoot, '', archivePath);
  return {
    cwd,
    project_root: projectRoot,
    goal,
    project_enabled: lib.projectEnabled(cwd, cfg),
    archive_path: relay.archive_path,
    archive_exists: relay.archive_exists,
    sections: {
      capabilities: relay.capabilities,
      user_directives: relay.user_directives,
      next_steps: relay.next_steps,
      pending_decisions: relay.pending_decisions,
      work_line: relay.work_line,
      handoff_intent: relay.handoff_intent,
    },
    missing: {
      capabilities: relay.capabilities_missing,
      user_directives: relay.user_directives_missing,
    },
    sizes,
    available,
    config: { threshold: cfg.threshold, launch: cfg.launch, enforce: cfg.enforce, relay_require_context: cfg.relay_require_context, relay_require_work_line: !!cfg.relay_require_work_line },
    hint: '把 sections.capabilities 与 sections.user_directives 原样传给 request_window_switch；'
      + '并按本轮实际情况传 work_line（production/toolchain/maintenance/research/mixed）与 handoff_intent（continue/await_user/await_decision/closed）：'
      + '改的是技能/插件/档案 → work_line=toolchain 或 maintenance 且 handoff_intent=await_user，禁止让新窗口顺推项目生产。'
      + '缺失项先问用户，不要默认。available 只是本机清单，不代表本会话已加载；'
      + '新窗口仍需逐项确认。灯塔插件本身强制加载，不需要列入。'
      + 'sizes 是三份必读文件的体量分级（ok/warn/err）：交班前 err 项必须先瘦身，否则 request_window_switch 会拒绝。',
  };
}

async function toolAdoptHandoff(args = {}) {
  const state = lib.loadState();
  const target = resolveTargetSession(state, args.session_id);
  const handoffId = String(args.handoff_id || '').trim();
  if (!handoffId) throw new Error('人工接力绑定必须传 handoff_id；不要凭目标名或时间猜交接身份。');
  const rec = state.handoffs.find(h => h && h.id === handoffId);
  if (!rec) throw new Error(`交接 ${handoffId} 不在助手状态里；静态签名或手写文件不能代替真实交接记录。`);
  const requestedGoal = String(args.goal_id || '').trim();
  if (requestedGoal && requestedGoal !== rec.goal_id) {
    throw new Error(`交接 ${handoffId} 属于目标 ${rec.goal_id || '未分配'}，与传入 goal_id=${requestedGoal} 不符。`);
  }
  if (!rec.goal_id) throw new Error(`交接 ${handoffId} 没有目标身份，不能用于人工接力绑定。`);
  if (rec.to && rec.to !== target.id) {
    throw new Error(`交接 ${handoffId} 已由会话 ${rec.to} 接收，不能再绑定到 ${target.id}。`);
  }
  const checkFailureSafety = (record) => {
    if (record.status !== 'failed') return;
    const legacyPreflightFailure = /agent_config\.model.*为空|未配置模型/.test(record.error || '');
    if (record.launch_outcome !== 'not_created' && !legacyPreflightFailure) {
      throw new Error(`交接 ${handoffId} 的自动创建结果不明或已有部分会话，禁止人工绑定覆盖；请先核实原目标会话。`);
    }
  };
  checkFailureSafety(rec);
  if (!['failed', 'launched', 'delivered'].includes(rec.status) && rec.to !== target.id) {
    throw new Error(`交接 ${handoffId} 当前状态为 ${rec.status}，尚未达到可人工接手的安全点。`);
  }

  const cwd = sessionCwdOf(target);
  requireProjectDir(cwd);
  const projectRoot = lib.findProjectRoot(cwd) || cwd;
  if (!samePath(rec.project_root || rec.cwd, projectRoot)) {
    throw new Error(`交接 ${handoffId} 属于 ${rec.project_root || rec.cwd}，当前会话项目是 ${projectRoot}；拒绝跨项目绑定。`);
  }
  await assertMainCaller({
    state, sessionId: target.id, action: '人工接力目标绑定',
    matcher: adoptCallMatcher(target.id, handoffId),
  });

  const goal = lib.updateState(s => {
    const latest = s.handoffs.find(h => h && h.id === handoffId);
    const latestTarget = s.sessions[target.id];
    if (!latest || !latestTarget) throw new Error(`交接 ${handoffId} 或目标会话在绑定过程中被裁剪`);
    if (!latest.goal_id || (requestedGoal && latest.goal_id !== requestedGoal)) {
      throw new Error(`交接 ${handoffId} 的目标身份已变化，拒绝绑定。`);
    }
    if (latest.to && latest.to !== target.id) throw new Error(`交接 ${handoffId} 已由 ${latest.to} 接收`);
    checkFailureSafety(latest);
    if (!['failed', 'launched', 'delivered'].includes(latest.status) && latest.to !== target.id) {
      throw new Error(`交接 ${handoffId} 当前状态为 ${latest.status}，不能人工接手。`);
    }
    if (!samePath(latest.project_root || latest.cwd, projectRoot)) {
      throw new Error(`交接 ${handoffId} 的项目根已变化，拒绝绑定。`);
    }
    const otherAdoption = s.handoffs.find(h => h && h.id !== handoffId && h.to === target.id);
    if (otherAdoption) throw new Error(`当前会话已接收另一交接 ${otherAdoption.id}，拒绝并发改绑。`);
    if (latestTarget.handoff_id && latestTarget.handoff_id !== handoffId) {
      throw new Error(`当前会话已绑定另一交接 ${latestTarget.handoff_id}，拒绝覆盖。`);
    }
    const currentGoal = lib.goalForSession(s, target.id);
    if (currentGoal.id !== lib.defaultGoalId(target.id) && currentGoal.id !== latest.goal_id) {
      throw new Error(`当前会话已绑定另一目标 ${currentGoal.id}，不能用手工交接覆盖。`);
    }
    if (currentGoal.id !== latest.goal_id && currentGoal.archive_path) {
      let existingText = null;
      try {
        existingText = fs.readFileSync(currentGoal.archive_path, 'utf8');
      } catch (err) {
        if (err.code !== 'ENOENT') {
          throw new Error(`当前默认目标档案存在但无法读取：${currentGoal.archive_path}（${err.message}）；拒绝将其当作不存在。`);
        }
      }
      if (existingText && existingText.trim()) {
        throw new Error(`当前默认目标已有实质档案 ${currentGoal.archive_path}，拒绝自动覆盖；请先由用户裁决保留或合并。`);
      }
    }
    const newer = s.handoffs.find(h => h && h.from === latest.from && h.id !== handoffId && (h.at || 0) > (latest.at || 0));
    if (newer) throw new Error(`来源会话已有更新的交接 ${newer.id}，请使用最新正式交接ID。`);
    const source = s.sessions[latest.from];
    if (source && source.status === 'active' && source.goal_id
        && source.goal_id !== latest.goal_id && source.goal_id !== lib.defaultGoalId(latest.from)) {
      throw new Error(`来源会话已转入另一目标 ${source.goal_id}，本次旧交接不得收拢它。`);
    }
    const adopted = lib.upsertGoal(s, {
      id: latest.goal_id, projectRoot, sessionId: target.id,
      title: latest.goal_title, objective: latest.goal_objective,
      archivePath: latest.goal_archive,
    });
    latest.to = target.id;
    latest.manual_adoption = {
      at: Date.now(), from_status: latest.status,
      previous_to: rec.to || null,
    };
    latestTarget.handoff_id = handoffId;
    latestTarget.activation_status = 'prompt_seen';
    if (source && source.status === 'active') {
      source.status = 'handed_off';
      source.handoff_owner = handoffId;
    }
    if (s.current === latest.from) s.current = target.id;
    return adopted;
  }, { required: true });
  const audit = updateRelayRecordSafely(rec.record_file, { targetSession: target.id });
  const warnings = audit.ok ? [] : [`审计记录未更新：${audit.error}；目标绑定已写入 state，请以 state 为准。`];
  lib.log('adopt_handoff:', handoffId, 'target=', target.id, 'goal=', goal.id, 'record_updated=', audit.ok);
  return {
    ok: true,
    session_id: target.id,
    handoff_id: handoffId,
    source_session: rec.from,
    source_status: lib.loadState().sessions[rec.from]?.status || null,
    project_root: projectRoot,
    goal,
    archive_path: goal.archive_path,
    record_updated: audit.ok,
    warnings,
    next_steps: [
      '目标身份已与真实交接记录对齐；现在读取返回的 archive_path 并按现实验签。',
      '若自动交班曾失败，本工具只绑定人工新窗口，不会重放创建请求或执行审计记录。',
      ...warnings,
    ],
  };
}

async function toolDeferHandoff(args = {}) {
  const state = lib.loadState();
  const target = resolveTargetSession(state, args.session_id);
  if (target.status === 'handed_off') {
    return { ok: true, session_id: target.id, note: '该会话已交班，无需再暂停提醒。' };
  }
  const minutes = Math.max(1, Math.min(24 * 60, Number(args.minutes) || 60));
  const until = Date.now() + minutes * 60000;
  const reason = String(args.reason || '').slice(0, 500);
  await assertMainCaller({
    state,
    sessionId: target.id,
    action: '暂停换窗提醒',
    matcher: deferCallMatcher(target.id, args.reason == null ? null : String(args.reason)),
  });
  lib.updateState(s => {
    const sess = s.sessions[target.id];
    if (!sess) throw new Error(`会话 ${target.id} 在暂停过程中被裁剪`);
    sess.skip_until = until;
    sess.skip_reason = reason || '用户叫停换窗';
    sess.alerts.soft = true;
    sess.alerts.stop = true;
  }, { required: true });
  lib.log('defer_handoff:', target.id, 'minutes=', minutes, 'reason=', reason);
  return {
    ok: true,
    session_id: target.id,
    skip_until: new Date(until).toISOString(),
    minutes,
    reason: reason || '用户叫停换窗',
    note: '已暂停本窗口的换窗提醒；到期后自动恢复。用户再次叫停可再次调用。',
  };
}

async function toolRequestWindowSwitch(args) {
  const prompt = (args.handoff_prompt || '').toString().trim();
  const dryRun = !!args.dry_run;
  const wantedId = (args.session_id || '').toString().trim() || null;
  const allowMissing = !!args.allow_missing_context;
  const allowOversize = !!args.allow_oversize;
  const handoffId = lib.newHandoffId();

  if (!prompt) {
    throw new Error('handoff_prompt 不能为空：请传入要在新窗口执行的完整交接提示词。');
  }
  if (prompt.length > lib.MAX_HANDOFF_PROMPT) {
    throw new Error(`handoff_prompt 过长（>${lib.MAX_HANDOFF_PROMPT} 字符，2.3 上限），请精简；`
      + '完整细节应写入接手必读.md 或单独的任务文件，接力包只留结论、路径与禁止事项。'
      + '（这是防失控硬上限，allow_oversize 也不能绕过；请先拆分或瘦身。）');
  }
  const relaySizeWarn = prompt.length > lib.HANDOFF_WARN_CHARS
    ? `接力包 ${prompt.length} 字符已超建议值 ${lib.HANDOFF_WARN_CHARS}（预算 ≤${lib.SIZE_BUDGETS.relay.ok}）：`
      + '细节请移入档案或任务文件，交接词只留结论、路径、禁止事项。'
    : null;
  const cfg = lib.loadConfig();
  const launchMode = cfg.launch;

  const state = lib.loadState();
  const cur = resolveTargetSession(state, wantedId);
  if (cur.status === 'handed_off') {
    throw new Error(`会话 ${cur.id} 已交班，请勿重复切换。若用户又在本窗口说话，请先发一条消息让本窗口复活。`);
  }
  if (cur.status === 'ended') {
    throw new Error(`会话 ${cur.id} 已结束，无法交班。请从新窗口继续。`);
  }

  // 2.4 子代理隔离：有子代理在跑 / 调用来源不是 main → 拒绝（在写任何文件、改任何状态之前）
  const caller = await assertMainCaller({
    state,
    sessionId: cur.id,
    action: '交班',
    matcher: switchCallMatcher(cur.id, prompt, dryRun),
  });

  // ---- 目标目录：只信磁盘 state.json（cli/none）或固定服务实例 metadata（api） ----
  let sessionInfo = null;
  let pinnedInstance = null;
  let apiPreflight = null;
  let cwd = null;
  if (launchMode === 'api') {
    pinnedInstance = lib.findServerInstance();
    try {
      sessionInfo = await lib.fetchSessionInfo(cur.id, { instance: pinnedInstance, tryAll: false });
    } catch (err) {
      sessionInfo = null;
      lib.log('window switch source-info preflight deferred:', cur.id, err.message);
    }
    cwd = (sessionInfo && sessionInfo.metadata && sessionInfo.metadata.cwd)
      || (sessionInfo && sessionInfo.cwd)
      || lib.resolveSessionCwd(cur.id)
      || null;
  } else {
    cwd = lib.resolveSessionCwd(cur.id) || null;
  }
  if (!cwd) {
    throw new Error(`拿不到会话 ${cur.id} 的真实项目目录（服务端 metadata 与磁盘 state.json 均不可用），`
      + '已拒绝启动（fail-closed）。不会回退到钩子事件里的 cwd（它可能是客户端安装目录）。');
  }
  requireProjectDir(cwd);
  if (!lib.projectEnabled(cwd, cfg)) {
    throw new Error('拒绝交班：当前目录被 .lighthouse/disabled 或 excluded_paths 明确排除。'
      + '请先由用户解除排除；无档案、无 enabled 的普通项目不需要 init，可直接交班。');
  }
  if (launchMode === 'api' && dryRun) {
    apiPreflight = await lib.preflightKimiSession({
      sessionId: cur.id, sessionInfo, instance: pinnedInstance,
      sessionState: state.sessions[cur.id],
    });
    if (!apiPreflight.ok) {
      throw new Error(`api 交班预检失败：${apiPreflight.error} 未进入交班预留，未改交班状态或目标绑定，未创建新会话。`);
    }
    pinnedInstance = apiPreflight.instance;
    sessionInfo = apiPreflight.sessionInfo;
  }
  const projectRoot = lib.findProjectRoot(cwd) || cwd;

  // 默认继承当前目标；显式换到另一 goal_id 时只能继承那个目标，不能带当前会话档案过去。
  const sessionGoal = lib.goalForSession(state, cur.id);
  const requestedGoalId = (args.goal_id || '').toString().trim();
  const goalId = requestedGoalId || sessionGoal.id || lib.defaultGoalId(cur.id);
  const registeredGoal = state.goals && state.goals[goalId] ? state.goals[goalId] : null;
  const switchingGoal = !!requestedGoalId && requestedGoalId !== sessionGoal.id;
  const inheritedGoal = switchingGoal ? (registeredGoal || {}) : { ...(registeredGoal || {}), ...sessionGoal };
  const explicitArchiveRaw = (args.goal_archive || '').toString().trim();
  const explicitArchive = explicitArchiveRaw
    ? lib.resolveGoalArchive(projectRoot, explicitArchiveRaw, goalId) : '';
  const nestedMigration = !!(registeredGoal && registeredGoal.project_root
    && !samePath(registeredGoal.project_root, projectRoot)
    && !switchingGoal && explicitArchive
    && lib.pathWithin(projectRoot, explicitArchive)
    && lib.canMigrateGoalToNestedRoot(state, { id: goalId, projectRoot, sessionId: cur.id }));
  if (registeredGoal && registeredGoal.project_root && !samePath(registeredGoal.project_root, projectRoot) && !nestedMigration) {
    throw new Error(`目标 ${goalId} 已属于 ${registeredGoal.project_root}，当前项目是 ${projectRoot}；拒绝跨项目串接。`
      + '若是本项目后来建立了自己的档案，请由当前已绑定会话显式传子项目内的 goal_archive；无关目标与兄弟项目仍禁止迁移。');
  }
  const goal = {
    ...inheritedGoal,
    id: goalId,
    project_root: projectRoot,
    title: (args.goal_title || '').toString().trim() || inheritedGoal.title
      || (sessionInfo && sessionInfo.title) || null,
    objective: (args.goal_objective || '').toString().trim() || inheritedGoal.objective || null,
  };
  goal.archive_path = lib.resolveGoalArchive(projectRoot, explicitArchive || inheritedGoal.archive_path, goalId);

  // ---- 体量闸：测量本目标实际档案，而不是误读同项目另一目标 ----
  const sizeReport = lib.measureArchive(projectRoot, prompt, goal.archive_path);
  if (sizeReport.verdict === 'err' && !allowOversize) {
    throw new Error('交接被拒绝（体量闸）：以下文件超出预算上限。\n'
      + sizeReport.advice.map(t => `- ${t}`).join('\n')
      + `\n体量：接手必读 ${sizeReport.archive.chars}／看板 ${sizeReport.board.chars}／接力包 ${sizeReport.relay.chars} 字符。`
      + '\n处理方式：先按上面建议瘦身（日志轮转到历史文件、删重复版本号、细节移出接力包），再重试；'
      + '确认必须超长时传 allow_oversize=true。');
  }

  const archive = lib.readRelayContext(projectRoot, goal.archive_path);
  const pkg = lib.buildRelayPackage({
    cwd: projectRoot,
    handoffPrompt: prompt,
    sessionId: cur.id,
    capabilities: args.required_capabilities,
    userDirectives: args.user_directives,
    workLine: args.work_line,
    handoffIntent: args.handoff_intent,
    changedScope: args.changed_scope,
    nextAction: args.next_action,
    doNot: args.do_not,
    archive,
    config: cfg,
    goal,
    handoffId,
  });

  const workLineBlocks = !!(cfg.relay_require_work_line && pkg.work_line_missing);
  if (pkg.missing && cfg.relay_require_context && !allowMissing) {
    throw new Error('交接被拒绝：接力包缺少必要内容。\n'
      + `缺失项：${pkg.warnings.join('；')}\n`
      + `处理方式：① 先读 ${archive.archive_path} 的对应章节并补录；`
      + '② 或通过 required_capabilities / user_directives 传入（可先用 get_relay_context 取可用清单）；'
      + '③ 确实没有就传 allow_missing_context=true（新窗口会看到 ⚠ 并先向用户确认）。');
  }
  if (workLineBlocks) {
    throw new Error('交接被拒绝：本机开启了 relay_require_work_line，必须明确传 work_line 与 handoff_intent。'
      + 'allow_missing_context 只豁免能力/用户指令，不能豁免工作线安全闸。');
  }

  const finalPrompt = pkg.block;
  if (finalPrompt.length > 80000) {
    throw new Error(`接力包过长（${finalPrompt.length} 字符）：请精简 handoff_prompt 或档案章节（上限 80000）。`);
  }

  const warnings = [...pkg.warnings, ...((apiPreflight && apiPreflight.warnings) || [])];
  if (relaySizeWarn) warnings.push(relaySizeWarn);
  if (sizeReport.verdict !== 'ok') {
    for (const tip of sizeReport.advice) {
      if (!warnings.some(w => w.includes(tip))) warnings.push(`体量：${tip}`);
    }
  }

  const consumePath = path.join(projectRoot, lib.HANDOFF_FILENAME);
  let consumeExists = false;
  try { consumeExists = fs.statSync(consumePath).isFile(); } catch { /* 忽略 */ }
  if (consumeExists) {
    throw new Error(`已存在未消费的交接文件：${consumePath}。`
      + '请先让新窗口消费它，或手动改名归档后重试。'
      + (launchMode === 'api' ? '（api 模式下这个旧文件可能被新窗口误读，因此拒绝绕过。）' : ''));
  }

  if (dryRun) {
    const clipOk = process.env.LIGHTHOUSE_NO_CLIPBOARD === '1' ? false : lib.setClipboard(finalPrompt);
    const dryWarnings = [...warnings];
    if (!clipOk) dryWarnings.push('剪贴板未写入；dry-run 的文件/状态/建窗检查不受影响，但不能把提示词当作已复制。');
    lib.log('window switch: dry-run from=', cur.id, 'mode=', launchMode, 'cwd=', cwd,
      'caps=', !!pkg.capabilities, 'dirs=', !!pkg.user_directives, 'clipboard=', clipOk);
    return {
      ok: true,
      dry_run: true,
      mode: launchMode,
      caller_agent: caller.agentId,
      handoff_file: null,
      handoff_id: handoffId,
      goal,
      clipboard_set: clipOk,
      preflight: launchMode === 'api' ? {
        checked: true,
        server: true,
        model: apiPreflight.model,
        model_source: apiPreflight.model_source,
        cwd_field: sessionInfo && sessionInfo.metadata && sessionInfo.metadata.cwd ? 'metadata.cwd'
          : (sessionInfo && sessionInfo.cwd ? 'cwd' : 'disk'),
      } : { checked: true, server: false },
      relay_package: {
        goal_id: goal.id,
        handoff_id: handoffId,
        capabilities: pkg.capabilities || null,
        user_directives: pkg.user_directives || null,
        work_line: pkg.work_line,
        work_line_known: pkg.work_line_known,
        handoff_intent: pkg.handoff_intent,
        handoff_intent_known: pkg.handoff_intent_known,
        must_await_user: pkg.must_await_user,
        warnings: dryWarnings,
        size_report: sizeReport,
      },
      handoff_preview: finalPrompt.slice(0, 4000),
      next_steps: [
        '这是演练：未写交接文件、未进入交班预留、未改交班状态或目标绑定、未启动新会话/窗口；可能回收已终止子代理标记并写日志。'
          + (launchMode === 'api' ? '本地服务、来源会话与有效模型的只读预检已通过；不代表后续创建请求必然成功。' : '目录与接力包校验已通过。'),
        clipOk ? '提示词已写入剪贴板，可预览。' : '提示词未写入剪贴板；请使用 handoff_preview 或正式交接生成的文件。',
      ],
    };
  }

  // ---- 先在锁内预留交接；同项目的 cli/none 消费文件不允许并发覆盖 ----
  let prev;
  let recordFile = null;
  let handoffFile = null;
  prev = lib.updateState(s => {
    const sess = s.sessions[cur.id];
    if (!sess) throw new Error(`会话 ${cur.id} 在交班过程中被裁剪`);
    if (sess.status === 'handed_off') throw new Error(`会话 ${cur.id} 已交班，请勿重复切换`);
    if (launchMode === 'cli' || launchMode === 'none') {
      const conflict = s.handoffs.find(h => {
        if (!h || h.from === cur.id || !['cli', 'none'].includes(h.method)) return false;
        if (!h.cwd || !samePath(h.project_root || h.cwd, projectRoot)) return false;
        if (['preparing', 'launching', 'created'].includes(h.status)) return Date.now() - (h.at || 0) < 15 * 60 * 1000;
        return h.status === 'launched' && h.handoff_file && fs.existsSync(h.handoff_file);
      });
      if (conflict) throw new Error(`项目已有进行中的交接 ${conflict.id}（来源 ${conflict.from}），拒绝覆盖同一消费文件。`);
    }
    const prevStatus = sess.status;
    const prevCurrent = s.current;
    const prevHandoffOwner = sess.handoff_owner || null;
    const prevSessionGoal = {
      goal_id: sess.goal_id || null,
      goal_title: sess.goal_title || null,
      goal_objective: sess.goal_objective || null,
      goal_archive: sess.goal_archive || null,
    };
    const prevGoal = s.goals && s.goals[goal.id] ? { ...s.goals[goal.id] } : null;
    sess.status = 'handed_off';
    sess.handoff_owner = handoffId;
    upsertGoalForRequest(s, goal, cur.id, nestedMigration);
    const reservedGoal = { ...s.goals[goal.id] };
    s.handoffs.push({
      id: handoffId,
      from: cur.id,
      to: null,
      rollback_source: { ...prevSessionGoal },
      rollback_owner: prevHandoffOwner,
      rollback_status: prevStatus,
      cwd,
      project_root: projectRoot,
      goal_id: goal.id,
      goal_title: goal.title || null,
      goal_objective: goal.objective || null,
      goal_archive: goal.archive_path,
      at: Date.now(),
      handoff_file: (launchMode === 'cli' || launchMode === 'none') ? consumePath : null,
      record_file: null,
      method: launchMode,
      status: 'preparing',
      warnings,
      capabilities: !!pkg.capabilities,
      user_directives: !!pkg.user_directives,
    });
    if (s.current === cur.id) s.current = null;
    return { prevStatus, prevCurrent, prevHandoffOwner, prevSessionGoal, prevGoal, reservedGoal };
  }, { required: true });

  const rollback = (cause, {
    launchOutcome = 'not_created', preserveGoal = false, partialSessionId = null,
  } = {}) => lib.updateState(s => {
    const sess = s.sessions[cur.id];
    let sourceGoalRestored = false;
    let goalRestored = false;
    const reservedSessionGoal = {
      goal_id: goal.id,
      goal_title: prev.reservedGoal.title || null,
      goal_objective: prev.reservedGoal.objective || null,
      goal_archive: prev.reservedGoal.archive_path || null,
    };
    let restoreGoal = prev.prevSessionGoal;
    let restoreOwner = prev.prevHandoffOwner;
    let restoreStatus = prev.prevStatus;
    let previousOwnerId = prev.prevHandoffOwner;
    let chainValid = true;
    const visited = new Set([handoffId]);
    while (previousOwnerId) {
      if (visited.has(previousOwnerId)) { chainValid = false; break; }
      visited.add(previousOwnerId);
      const previous = s.handoffs.find(h => h && h.id === previousOwnerId);
      if (!previous) { chainValid = false; break; }
      if (previous.status !== 'failed' || previous.manual_adoption) break;
      if (!previous.rollback_source) { chainValid = false; break; }
      restoreGoal = previous.rollback_source;
      restoreOwner = previous.rollback_owner || null;
      restoreStatus = previous.rollback_status || restoreStatus;
      previousOwnerId = previous.rollback_owner || null;
    }
    if (sess) {
      const ownsHandoff = sess.handoff_owner === handoffId;
      if (ownsHandoff && chainValid && sess.status === 'handed_off') sess.status = restoreStatus;
      const unchanged = ownsHandoff && chainValid && Object.entries(reservedSessionGoal)
        .every(([key, value]) => (sess[key] || null) === value);
      if (unchanged) {
        Object.assign(sess, restoreGoal);
        sourceGoalRestored = true;
      }
      if (ownsHandoff && chainValid) {
        if (restoreOwner) sess.handoff_owner = restoreOwner;
        else delete sess.handoff_owner;
      }
    }
    const rec = s.handoffs.find(h => h.id === handoffId);
    if (rec) {
      rec.status = 'failed';
      rec.error = cause;
      rec.failed_at = Date.now();
      rec.launch_outcome = launchOutcome;
      if (partialSessionId) rec.to = partialSessionId;
    }
    const currentGoal = s.goals && s.goals[goal.id];
    const goalFields = ['project_root', 'title', 'objective', 'archive_path', 'last_session_id'];
    const goalUnchanged = currentGoal && goalFields
      .every(key => (currentGoal[key] || null) === (prev.reservedGoal[key] || null));
    if (!preserveGoal && goalUnchanged && chainValid) {
      const otherRefs = Object.entries(s.sessions || {}).some(([id, other]) => id !== cur.id
        && other && other.goal_id === goal.id);
      const otherReceivers = s.handoffs.some(h => h && h.id !== handoffId && h.goal_id === goal.id && h.to);
      if (!otherRefs && !otherReceivers) {
        if (prev.prevGoal) s.goals[goal.id] = { ...prev.prevGoal };
        else delete s.goals[goal.id];
        goalRestored = true;
      }
    }
    if (s.current == null && prev.prevCurrent && s.sessions[prev.prevCurrent]
        && s.sessions[prev.prevCurrent].status === 'active') s.current = prev.prevCurrent;
    return { sourceGoalRestored, goalRestored };
  }, { required: true });

  const rollbackSafely = (cause, options = {}) => {
    try { return { result: rollback(cause, options), error: null }; }
    catch (err) {
      const message = err && err.message ? err.message : String(err);
      lib.log('window switch rollback failed:', handoffId, message);
      return { result: null, error: message };
    }
  };
  const preservePartialSession = (targetId) => {
    if (!targetId) return { ok: false, error: null };
    try {
      lib.updateState(s => {
        const rec = s.handoffs.find(h => h.id === handoffId);
        if (!rec) throw new Error(`交接 ${handoffId} 在恢复目标注册时被裁剪`);
        rec.to = targetId;
        if (!s.sessions[targetId]) lib.registerSession(s, targetId, cwd, 'server', 'server');
        const target = s.sessions[targetId];
        if (target.goal_id && target.goal_id !== goal.id && target.goal_id !== lib.defaultGoalId(targetId)) {
          throw new Error(`目标会话 ${targetId} 已绑定其他目标 ${target.goal_id}，拒绝覆盖`);
        }
        upsertGoalForRequest(s, goal, targetId, nestedMigration);
        target.handoff_id = handoffId;
        target.activation_status = target.activation_status || 'pending';
      }, { required: true });
      return { ok: true, error: null };
    } catch (err) {
      const message = err && err.message ? err.message : String(err);
      lib.log('partial session registration failed:', handoffId, targetId, message);
      return { ok: false, error: message };
    }
  };

  // ---- 预留成功后再写审计记录与消费文件 ----
  try {
    recordFile = lib.writeRelayRecord(projectRoot, {
      sourceSession: cur.id,
      handoffId,
      status: 'preparing',
      content: finalPrompt,
      extra: warnings.length ? `⚠ 交接警告：\n${warnings.map(w => `- ${w}`).join('\n')}` : '',
    });
    handoffFile = recordFile;
    if (launchMode === 'cli' || launchMode === 'none') {
      handoffFile = lib.writeConsumeFile(projectRoot, {
        sourceSession: cur.id, content: finalPrompt, handoffId, goalId: goal.id,
      });
    }
    lib.updateState(s => {
      const rec = s.handoffs.find(h => h.id === handoffId);
      if (!rec) throw new Error(`交接 ${handoffId} 在写文件时被裁剪`);
      rec.record_file = recordFile;
      rec.handoff_file = handoffFile;
      rec.status = 'launching';
    }, { required: true });
  } catch (err) {
    updateRelayRecordSafely(recordFile, { status: 'failed', error: err.message });
    if (handoffFile && handoffFile !== recordFile) { try { fs.unlinkSync(handoffFile); } catch { /* 忽略 */ } }
    const recovery = rollbackSafely(err.message);
    throw new Error(`交接文件准备失败：${err.message}（交接ID：${handoffId}）`
      + (recovery.error ? `；状态回滚也失败：${recovery.error}` : '；来源会话身份与状态已回滚'));
  }

  const clipOk = process.env.LIGHTHOUSE_NO_CLIPBOARD === '1' ? false : lib.setClipboard(finalPrompt);

  // ---- 启动接力会话/窗口；API create 后立即注册目标会话 ----
  let auditUpdateError = null;
  let launch;
  if (launchMode === 'none') {
    launch = { ok: true, mode: 'none' };
  } else if (launchMode === 'api') {
    launch = await lib.launchKimiSession({
      sessionId: cur.id,
      cwd,
      handoffPrompt: finalPrompt,
      sessionInfo,
      instance: pinnedInstance,
      preflight: apiPreflight,
      goalTitle: goal.title,
      handoffId,
      onCreated: async ({ sessionId: newId, workspaceId }) => {
        lib.updateState(s => {
          const rec = s.handoffs.find(h => h.id === handoffId);
          if (!rec) throw new Error(`交接 ${handoffId} 在创建目标后被裁剪`);
          rec.to = newId;
          rec.status = 'created';
          rec.workspace_id = workspaceId || null;
          lib.registerSession(s, newId, cwd, 'server', 'server');
          upsertGoalForRequest(s, goal, newId);
          s.sessions[newId].handoff_id = handoffId;
          s.sessions[newId].activation_status = 'pending';
        }, { required: true });
        const audit = updateRelayRecordSafely(recordFile, { targetSession: newId, status: 'created' });
        if (!audit.ok) auditUpdateError = audit.error;
      },
    });
  } else {
    launch = lib.launchKimiWindow(cwd);
  }

  if (!launch.ok) {
    updateRelayRecordSafely(recordFile, {
      targetSession: launch.partial_session_id || null, status: 'failed', error: launch.error,
    });
    const recovery = rollbackSafely(launch.error || 'unknown', {
      launchOutcome: launch.outcome || 'unknown',
      preserveGoal: !!launch.partial_session_id,
      partialSessionId: launch.partial_session_id || null,
    });
    const preserved = launch.partial_session_id
      ? preservePartialSession(launch.partial_session_id) : { ok: false, error: null };
    if (launchMode === 'cli' && handoffFile) {
      try { fs.unlinkSync(handoffFile); } catch { /* 忽略 */ }
    }
    const orphan = launch.partial_session_id
      ? `（目标会话 ${launch.partial_session_id} 已创建或结果不明；registration_preserved=${preserved.ok}`
        + `${preserved.error ? `，登记错误：${preserved.error}` : ''}；请核实后恢复，勿盲目重试）`
      : (launch.outcome === 'not_created'
        ? '（明确未创建目标会话；人工兜底可使用本条正式交接ID，勿使用 dry-run ID）'
        : '（创建结果不明；请先查看会话列表，勿盲目重试）');
    const clipboardNote = clipOk
      ? '提示词已写入剪贴板'
      : `提示词未写入剪贴板，请读取审计记录${recordFile ? `：${recordFile}` : ''}`;
    const recoveryNote = recovery.error
      ? `来源会话回滚失败：${recovery.error}`
      : (recovery.result && recovery.result.sourceGoalRestored
        ? '来源会话身份与状态已恢复'
        : '来源会话状态已恢复；目标字段存在后续变更，未覆盖');
    throw new Error(`新会话/窗口启动失败：${launch.error}。${recoveryNote}`
      + `${launchMode === 'cli' ? '，消费文件已清理' : ''}（交接ID：${handoffId}；审计记录：${recordFile}；${clipboardNote}）${orphan}`);
  }

  lib.updateState(s => {
    const rec = s.handoffs.find(h => h.id === handoffId);
    if (!rec) throw new Error(`交接 ${handoffId} 在启动成功后被裁剪`);
    rec.status = 'launched';
    rec.to = launch.session_id || null;
    rec.record_file = recordFile;
    rec.handoff_file = handoffFile;
    rec.launched_at = Date.now();
    rec.warnings = [...warnings, ...(launch.warnings || [])];
    if (launch.session_id && s.sessions[launch.session_id]) {
      s.sessions[launch.session_id].activation_status = 'delivered';
    }
  }, { required: true });
  const deliveredAudit = updateRelayRecordSafely(recordFile, {
    targetSession: launch.session_id || null, status: launchMode === 'api' ? 'delivered' : 'launched',
  });
  if (!deliveredAudit.ok) auditUpdateError = deliveredAudit.error;
  const allWarnings = [...new Set([...warnings, ...(launch.warnings || [])])];
  if (auditUpdateError) allWarnings.push(`审计记录更新失败：${auditUpdateError}；会话状态已保存，请以 state 为准核对。`);
  if (!clipOk && launchMode !== 'api') allWarnings.push('剪贴板未写入；请使用交接文件，不要要求用户 Ctrl+V。');

  lib.log('window switch:', launchMode, 'from=', cur.id, 'to=', launch.session_id || '(manual)', 'cwd=', cwd,
    'caps=', !!pkg.capabilities, 'dirs=', !!pkg.user_directives, 'warnings=', allWarnings.length);

  const relayNote = allWarnings.length
    ? `注意：接力包有警告（${allWarnings.join('；')}），新窗口会先向你确认缺失项。`
    : '接力包已包含所需能力与用户长期指令。';

  if (launchMode === 'api') {
    return {
      ok: true,
      dry_run: false,
      mode: launchMode,
      handoff_id: handoffId,
      goal,
      caller_agent: caller.agentId,
      handoff_file: recordFile,
      record_file: recordFile,
      clipboard_set: clipOk,
      relay_package: {
        goal_id: goal.id,
        handoff_id: handoffId,
        capabilities: pkg.capabilities || null,
        user_directives: pkg.user_directives || null,
        work_line: pkg.work_line,
        work_line_known: pkg.work_line_known,
        handoff_intent: pkg.handoff_intent,
        handoff_intent_known: pkg.handoff_intent_known,
        must_await_user: pkg.must_await_user,
        warnings: allWarnings,
        size_report: sizeReport,
      },
      new_session: { id: launch.session_id, title: launch.title, workspace_id: launch.workspace_id, ws_note: launch.ws_note,
        model: launch.model, model_source: launch.model_source },
      next_steps: [
        `新会话「${launch.title}」已自动创建并注入接力包（id=${launch.session_id}），无需 Ctrl+V。`,
        relayNote,
        '新会话首条回复应逐项确认：所需能力是否齐全、用户长期指令是否复述；缺项它会先问用户。',
        '监视目标会在新会话首次非心跳事件时自动切过去（交接状态已提前登记）。',
        '旧窗口现在可以收工：把收尾做完，然后结束回合。',
      ],
    };
  }

  if (launchMode === 'none') {
    return {
      ok: true,
      dry_run: false,
      mode: launchMode,
      handoff_id: handoffId,
      goal,
      caller_agent: caller.agentId,
      handoff_file: handoffFile,
      record_file: recordFile,
      clipboard_set: clipOk,
      relay_package: {
        goal_id: goal.id,
        handoff_id: handoffId,
        capabilities: pkg.capabilities || null,
        user_directives: pkg.user_directives || null,
        work_line: pkg.work_line,
        work_line_known: pkg.work_line_known,
        handoff_intent: pkg.handoff_intent,
        handoff_intent_known: pkg.handoff_intent_known,
        must_await_user: pkg.must_await_user,
        warnings: allWarnings,
        size_report: sizeReport,
      },
      next_steps: [
        clipOk
          ? 'launch="none"：已写交接文件与接力记录、复制到剪贴板，但没有自动创建会话/窗口。'
          : 'launch="none"：已写交接文件与接力记录，但剪贴板未写入；没有自动创建会话/窗口。',
        clipOk
          ? '请提示用户：新建/打开窗口后按 Ctrl+V＋回车，或让新窗口读取项目根的【灯塔协议】交接提示词.md。'
          : `请让新窗口读取交接文件：${handoffFile}；不要使用空剪贴板粘贴。`,
        relayNote,
        '旧窗口现在可以收工。',
      ],
    };
  }

  return {
    ok: true,
    dry_run: false,
    mode: launchMode,
    handoff_id: handoffId,
    goal,
    caller_agent: caller.agentId,
    handoff_file: handoffFile,
    record_file: recordFile,
    clipboard_set: clipOk,
    relay_package: {
      goal_id: goal.id,
      handoff_id: handoffId,
      capabilities: pkg.capabilities || null,
      user_directives: pkg.user_directives || null,
      work_line: pkg.work_line,
      work_line_known: pkg.work_line_known,
      handoff_intent: pkg.handoff_intent,
      handoff_intent_known: pkg.handoff_intent_known,
      must_await_user: pkg.must_await_user,
      warnings: allWarnings,
      size_report: sizeReport,
    },
    new_window: launch,
    next_steps: [
      clipOk
        ? '请提醒用户：到新窗口按 Ctrl+V 粘贴接力包并回车（提示词已在剪贴板；项目根也有交接文件）。'
        : `剪贴板未写入；请提醒用户直接打开交接文件：${handoffFile}，不要按 Ctrl+V。`,
      relayNote,
      '旧窗口现在可以收工：把收尾做完，然后结束回合。',
      '监视目标会在用户于新窗口发消息时自动切过去（也可用 session_id 精确指定）。',
    ],
  };
}

// ---------- MCP 协议骨架（stdio，换行分隔 JSON-RPC） ----------

const TOOLS = [
  {
    name: 'get_context_status',
    description: '查看上下文健康状态。多窗口并存时强烈建议传本窗口 session_id（首条用户消息/提醒里会给出）；'
      + '不传且存在多个活动窗口时结果会标记 ambiguous。测量不到会返回 status=unknown（不会谎报健康）；'
      + '模型上限未知时返回 status=unknown_limit 且不按百分比告警。'
      + 'subagents_running 列出本会话正在运行的子代理（2.4）。',
    inputSchema: {
      type: 'object',
      properties: {
        session_id: {
          type: 'string',
          description: '本窗口的会话ID（如 session_xxx）。多窗口时必传，避免看到/操作别的窗口。',
        },
        cwd: {
          type: 'string',
          description: '项目目录绝对路径（可选）：没有 session_id 时，按项目目录匹配活动会话（要求唯一）。',
        },
        goal_id: {
          type: 'string',
          description: '目标ID（可选）：同项目多会话时按目标精确识别；同一目标有多个活动窗口仍会返回歧义。',
        },
      },
    },
  },
  {
    name: 'get_monitor_state',
    description: '查看换窗助手内部状态：当前监视窗口、活动窗口、阈值、enforce、交班历史（含目标会话 id）、'
      + '状态/日志文件与日志大小。',
    inputSchema: { type: 'object', properties: {} },
  },
  {
    name: 'get_relay_context',
    description: '读取项目的接力上下文：接手必读.md 里的「本项目所需能力（插件/Skill/MCP）」「用户长期指令与阶段目标」'
      + '「下一步」「待拍板」，以及本机可用 MCP/插件/Skill 清单。交班前先调用它，把所需能力与用户长期指令'
      + '原样传给 request_window_switch；缺项先问用户。',
    inputSchema: {
      type: 'object',
      properties: {
        session_id: { type: 'string', description: '本窗口会话ID；不传则用当前窗口。' },
        goal_id: { type: 'string', description: '目标ID（可选，优先于 session_id/cwd）：读取该目标自己的项目根与档案。' },
        cwd: { type: 'string', description: '项目目录绝对路径（可选）：仅在能匹配唯一活动目标时使用；多候选会拒绝猜读。' },
      },
    },
  },
  {
    name: 'adopt_handoff',
    description: '人工接力新窗口用真实 handoff_id 绑定既有目标：核对主会话调用、当前项目、目标ID与交接状态后，'
      + '把当前会话与交接记录关联。用于 cli/none 消费文件，或 API 明确未创建目标会话后的人工兜底；'
      + '不会执行交接文件、不会重放创建请求。子代理调用、伪造ID、跨项目或结果不明的交接一律拒绝。',
    inputSchema: {
      type: 'object',
      properties: {
        session_id: { type: 'string', description: '人工接力新窗口自己的 session_id；必传。' },
        handoff_id: { type: 'string', description: '正式交接记录中的 handoff_id；不要使用 dry-run ID。' },
        goal_id: { type: 'string', description: '可选核对：人工接力包声明的目标ID，必须与交接记录一致。' },
      },
      required: ['session_id', 'handoff_id'],
    },
  },
  {
    name: 'defer_handoff',
    description: '用户明确叫停换窗时调用：暂停本窗口的换窗提醒 N 分钟（默认 60，最大 1440）。'
      + '只写一句话“不换窗”不会生效，必须调用本工具。'
      + '**仅主会话可用（2.4）**：子代理调用、或本会话有子代理正在运行时，一律拒绝。',
    inputSchema: {
      type: 'object',
      properties: {
        session_id: { type: 'string', description: '本窗口会话ID；必传（任何窗口都不做 current 兜底）。' },
        reason: { type: 'string', description: '用户叫停的原因（写进状态与日志）。' },
        minutes: { type: 'number', description: '暂停分钟数，默认 60，范围 1-1440。' },
      },
      required: ['session_id'],
    },
  },
  {
    name: 'request_window_switch',
    description: '执行灯塔协议主动交班：组装「接力包」（工作线与接管意图 + 所需能力 + 用户长期指令 + 上一窗口交接），'
      + '写交接记录/文件、复制到剪贴板，并按 launch=api|cli|none 创建接力会话/窗口或只留给手动。'
      + '**仅主会话可用（2.4 子代理隔离）**：本会话有子代理运行、或调用来源不是主会话时，直接拒绝；'
      + '子代理不得交班，请把结论返回主会话，由主会话决定。'
      + '**交班前必须先判定本轮工作线**：work_line=production 且 handoff_intent=continue 时，新窗口才会按下一步开工；'
      + '若本窗口改的是技能/插件/脚本（toolchain）或只是整理档案，必须传 work_line 与 handoff_intent=await_user——'
      + '否则新窗口会把「档案下一步」当指令、直接推进项目生产（2.2.0 修的正是这个事故）。'
      + '缺「所需能力」或「用户长期指令」时默认拒绝；必须显式 allow_missing_context=true 才能继续（新窗口会看到 ⚠）。'
      + 'session_id 必传；显式 id 不存在会报错，不会回退到 current。',
    inputSchema: {
      type: 'object',
      properties: {
        handoff_prompt: {
          type: 'string',
          description: '上一窗口交接正文：当前进度、下一步、关键文件绝对路径、坑与注意事项。',
        },
        session_id: {
          type: 'string',
          description: '本窗口会话ID（首条用户消息/提醒里会给出）。必传，否则拒绝交班。',
        },
        goal_id: {
          type: 'string',
          description: '目标ID：缺省沿用当前会话目标；同一目标的接力窗口必须一致。填写既有目标可显式汇合，但禁止跨项目。',
        },
        goal_title: {
          type: 'string',
          description: '目标名称：用于同项目多会话候选列表与新会话标题；应能区分互不相关的工作。',
        },
        goal_objective: {
          type: 'string',
          description: '目标说明：本目标要完成什么、完成边界是什么；不改变用户长期指令。',
        },
        goal_archive: {
          type: 'string',
          description: '目标档案（可选）：项目目录内的 Markdown 路径或相对路径。缺省用当前目标绑定档案；新目标自动分配 .lighthouse/goals/ 独立档案；显式切换目标时不带当前会话档案。',
        },
        required_capabilities: {
          type: 'string',
          description: '本项目所需能力（插件/Skill/MCP，灯塔除外）的 Markdown 列表；缺省时自动读接手必读.md 对应章节。',
        },
        user_directives: {
          type: 'string',
          description: '用户长期指令与阶段目标（完成到什么程度暂停、交付节奏、禁止事项）的 Markdown 列表；缺省时自动读档案。',
        },
        work_line: {
          type: 'string',
          enum: ['production', 'toolchain', 'maintenance', 'research', 'mixed'],
          description: '本轮工作线（2.2.0 必填建议）：production＝项目生产（写正文/炼句/建库）；toolchain＝技能/插件/脚本改进；maintenance＝档案维护；research＝只读调研；mixed＝同窗内多线。缺省时读档案「当前工作线」；仍无＝unknown，新窗口按 await_user 保守处理。',
        },
        handoff_intent: {
          type: 'string',
          enum: ['continue', 'await_user', 'await_decision', 'closed'],
          description: '接管意图（2.2.0 必填建议）：continue＝新窗口可按交接词的下一步开工；await_user＝只汇报并问用户还有没有其他需求，禁止自行开工；await_decision＝等用户拍板具体事项；closed＝本轮结束。缺省＝unknown，按 await_user 处理。',
        },
        changed_scope: {
          type: 'string',
          description: '上一窗口改动的对象范围，例如「技能本体（condense-novel-engine），项目文件零改动」——防止新窗口把"工具链改了"误当"项目已达新标准"。',
        },
        next_action: {
          type: 'string',
          description: '新窗口第一动作（一句话），例如「向用户汇报技能改进情况，并问还有没有其他需求」。',
        },
        do_not: {
          type: 'string',
          description: '禁止事项 Markdown 列表（本窗口交接专用的硬禁止），例如「不得执行小说项目生产」「不得按档案下一步顺推」。',
        },
        allow_missing_context: {
          type: 'boolean',
          description: '确实没有所需能力/用户长期指令时传 true；接力包会带 ⚠ 让新窗口先向用户确认。',
        },
        allow_oversize: {
          type: 'boolean',
          description: '体量闸（2.3）放行：接手必读/看板/接力包超预算上限（err）时，默认拒绝交班；确实必须超长时传 true 并在交接词里写明原因。',
        },
        dry_run: {
          type: 'boolean',
          description: 'true 时校验并预览（含目录/配对/接力包；api 还共享正式建窗的服务、来源会话与有效模型只读预检），不写交接文件、不改交班状态或目标绑定、不建会话/窗口；可能回收已终止子代理标记、写日志，并尝试写剪贴板且如实返回结果。',
        },
      },
      required: ['handoff_prompt', 'session_id'],
    },
  },
];

function send(msg) {
  process.stdout.write(JSON.stringify(msg) + '\n');
}

async function handleRequest(req) {
  const { id, method, params } = req;
  try {
    switch (method) {
      case 'initialize':
        send({ jsonrpc: '2.0', id, result: {
          protocolVersion: params?.protocolVersion || '2024-11-05',
          capabilities: { tools: {} },
          serverInfo: { name: SERVER_NAME, version: SERVER_VERSION },
        }});
        return;
      case 'ping':
        send({ jsonrpc: '2.0', id, result: {} });
        return;
      case 'tools/list':
        send({ jsonrpc: '2.0', id, result: { tools: TOOLS } });
        return;
      case 'tools/call': {
        const name = params?.name;
        const args = params?.arguments || {};
        let result;
        if (name === 'get_context_status') result = toolGetContextStatus(args);
        else if (name === 'get_monitor_state') result = toolGetMonitorState();
        else if (name === 'get_relay_context') result = toolGetRelayContext(args);
        else if (name === 'adopt_handoff') result = await toolAdoptHandoff(args);
        else if (name === 'defer_handoff') result = await toolDeferHandoff(args);
        else if (name === 'request_window_switch') result = await toolRequestWindowSwitch(args);
        else throw new Error(`未知工具：${name}`);
        send({ jsonrpc: '2.0', id, result: {
          content: [{ type: 'text', text: JSON.stringify(result, null, 2) }],
          isError: false,
        }});
        return;
      }
      default:
        send({ jsonrpc: '2.0', id, error: { code: -32601, message: `未知方法：${method}` } });
    }
  } catch (err) {
    send({ jsonrpc: '2.0', id, result: {
      content: [{ type: 'text', text: String(err && err.message ? err.message : err) }],
      isError: true,
    }});
  }
}

let buffer = '';
let pending = 0;
let ended = false;

function maybeExit() {
  if (!ended || pending > 0) return;
  // 等 stdout 落盘/异步请求收尾，避免最后一条响应被 process.exit 截断
  setTimeout(() => process.exit(0), 50).unref();
}

process.stdin.on('data', chunk => {
  buffer += chunk.toString('utf8');
  let idx;
  while ((idx = buffer.indexOf('\n')) >= 0) {
    const line = buffer.slice(0, idx).trim();
    buffer = buffer.slice(idx + 1);
    if (!line) continue;
    let msg;
    try { msg = JSON.parse(line); } catch { continue; }
    if (msg && typeof msg === 'object') {
      if (msg.id !== undefined && msg.method) {
        pending++;
        Promise.resolve(handleRequest(msg))
          .catch(err => {
            try {
              send({ jsonrpc: '2.0', id: msg.id, result: {
                content: [{ type: 'text', text: String(err && err.message ? err.message : err) }],
                isError: true,
              }});
            } catch { /* 忽略 */ }
          })
          .finally(() => { pending--; maybeExit(); });
      }
      // 其余（通知）一律忽略
    }
  }
});

process.stdin.on('end', () => { ended = true; maybeExit(); });
lib.log('assistant mcp server started, version=', SERVER_VERSION, 'pid=', process.pid);
