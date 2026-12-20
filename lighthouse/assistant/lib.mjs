// 灯塔协议 · 内置换窗助手 —— 核心库（2.8.0）
// 2.8.0：嵌套项目根安全迁移、有效模型预检与剪贴板真实结果。
// 2.7.1：按子代理 wire/Agent 终止证据回收 completed/cancelled/error 与缺失 Stop 的残留。
// 2.7：新增 reminder_step_pct 与分档提醒状态，支撑 5% 跨档提醒和 Stop 升级。
// 职责：目标身份与独立档案、全局启用/显式排除、上下文测量、会话注册、状态锁、接力包、本地 API、日志轮转。
// 运行环境：Node.js ≥ 18，零第三方依赖。被 hooks 与 MCP server 共用。
//
// 2.6 关键变化：面板开启即全局生效；新目标默认使用 .lighthouse/goals/ 独立档案，
// 已有绑定和接力继承不变；仅凭 cwd 不能代替目标身份。
//
// 2.4 关键变化（子代理隔离）：
// - 子代理（Agent/AgentSwarm 派出的 agent-N）与主会话共用 session_id；钩子可能只提供角色名，
//   有 agentId 时优先使用。2.4 用「SubagentStart/Stop 标记 + 子代理 wire 最近活动」识别运行状态；
//   2.7.1 再用结构化终止证据与 Agent 回执回收缺失 Stop 的残留，证据不足仍按运行中处理。
// - 交班类写操作（request_window_switch / adopt_handoff / defer_handoff）只接受主会话调用：
//   ① 有子代理运行 → 直接拒绝；② 从会话 wire 的 tool.call 记录反查调用来源，非 main 或查不到 → 拒绝。
//   2026-10-22 事故：回读子代理 #11 用父会话 session_id 触发了换窗。
//
// 2.1 关键变化：
// - 状态写入带文件锁 + 锁内重读（消灭并发丢失更新）
// - cwd 只信磁盘会话 state.json / 服务端 metadata，绝不信钩子事件里的 cwd
// - 模型上限按会话钉住；alias 未知时不猜、不按百分比告警（避免 182% 这类假警报）
// - 测量增量缓存：只读新增尾部；读不到新测量时返回上次已知值并标 fresh=false/stale=true，而不是 null
// - 接力包：强制携带「本项目所需能力」与「用户长期指令与阶段目标」

import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import http from 'node:http';
import { randomUUID, createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';

export const HOME = process.env.KIMI_CODE_HOME || path.join(os.homedir(), '.kimi-code');
export const SESSIONS_DIR = path.join(HOME, 'sessions');
export const STATE_DIR = path.join(HOME, 'lighthouse');
export const STATE_FILE = path.join(STATE_DIR, 'state.json');
export const LOCK_FILE = path.join(STATE_DIR, 'state.lock');
export const CONFIG_FILE = path.join(STATE_DIR, 'config.json');
export const LOG_FILE = path.join(STATE_DIR, 'monitor.log');
// 本地服务（api 模式开窗用）：实例心跳目录 + 鉴权 token
export const INSTANCES_DIR = path.join(HOME, 'server', 'instances');
export const TOKEN_FILE = path.join(HOME, 'server.token');
export const MCP_CONFIG_FILE = path.join(HOME, 'mcp.json');
export const USER_SKILLS_DIR = path.join(HOME, 'skills');
export const AGENTS_SKILLS_DIR = path.join(os.homedir(), '.agents', 'skills');
export const PLUGINS_DIR = path.join(HOME, 'plugins');
export const MANAGED_PLUGINS_DIR = path.join(PLUGINS_DIR, 'managed');

export const HANDOFF_FILENAME = '【灯塔协议】交接提示词.md';
export const HANDOFF_DONE_SUFFIX = '.已完成.md';
export const ARCHIVE_FILENAME = '【灯塔协议】接手必读.md';
export const PROJECT_META_DIR = '.lighthouse';
export const RELAY_DIR = path.join(PROJECT_META_DIR, 'relay');
export const RELAY_ENABLED_MARKER = path.join(PROJECT_META_DIR, 'enabled');
export const RELAY_DISABLED_MARKER = path.join(PROJECT_META_DIR, 'disabled');

export const STATE_VERSION = 3;
export const LOCK_STALE_MS = 15000;
export const CURRENT_STALE_MS = 5 * 60 * 1000;
export const LIVE_SESSION_MS = 30 * 60 * 1000;
export const MAX_HANDOFF_PROMPT = 20000;
export const HANDOFF_WARN_CHARS = 8000;

// ---- 子代理隔离（2.4.0，2026-10-22）----
// 子代理与主会话共用一个 session_id；钩子事件不带 agentId，所以必须自己记「谁在跑」。
// markers：SubagentStart/Stop 维护；wire 活跃时间：钩子丢失/迟到时的兜底。
export const MAIN_AGENT_ID = 'main';
export const SUBAGENT_TTL_MS = 2 * 60 * 60 * 1000;
export const SUBAGENT_WIRE_ACTIVE_MS = 2 * 60 * 1000;
export const CALLER_PROOF_WINDOW_MS = 10 * 60 * 1000;

// ---- 体量闸（2.3.0，2026-10-18）----
// 问题：灯塔只规定"写档案"，没规定"档案能长多大"。日志追加制 + 同一事实写五处，
// 结果是每换一次窗口档案就更胖一分，新窗口还没开工就吃掉大量上下文。
// 对策：三份必读文件各有字符预算，交班时自动测量并分级；超 ERR 默认拒绝交班（allow_oversize 可放行）。
export const BOARD_FILENAME = '进度看板.md';
export const HISTORY_LOG_FILENAME = '【灯塔协议】历史日志.md';
export const SIZE_BUDGETS = {
  archive: { ok: 8000, warn: 14000, label: '接手必读' },
  board: { ok: 6000, warn: 10000, label: '进度看板' },
  relay: { ok: 8000, warn: 16000, label: '接力包' },
};

// ---- 工作线与复工闸（2.2.0，2026-10-18）----
// 一个项目常有两条线：项目生产（写正文/建库）与工具链改进（技能/插件/脚本）。
// 旧版接力包只有「档案下一步」，新窗口会顺推项目生产——上一窗口改的是技能时，这是错的。
// 交班时必须声明工作线与接管意图；缺省按 await_user 保守处理（只汇报、不开工）。
export const WORK_LINES = {
  production: '项目生产（写正文/炼句/设计/建库）',
  toolchain: '工具链改进（技能本体/插件本体/脚本）',
  maintenance: '档案维护/整理/迁移',
  research: '调研/审计（只读）',
  mixed: '同一窗口内两类以上都做了',
  unknown: '未声明（按 await_user 保守处理）',
};
export const HANDOFF_INTENTS = {
  continue: '继续上一窗口的生产动作',
  await_user: '等用户指令：只汇报，不得自行开工',
  await_decision: '等用户拍板具体事项',
  closed: '本轮结束，无后续动作',
  unknown: '未声明（按 await_user 保守处理）',
};
export function normalizeEnum(value, table) {
  const v = String(value || '').trim().toLowerCase();
  if (v && Object.prototype.hasOwnProperty.call(table, v)) return { value: v, known: true };
  return { value: v || 'unknown', known: false };
}
// 从档案「当前工作线」节里按行取枚举值（避免把整节说明文字当成 work_line）
export function pickLabeledEnum(text, labels, names) {
  if (!text) return '';
  const lines = String(text).split(/\r?\n/);
  for (const ln of lines) {
    if (/(待填|待确认|未确认|⚠)/.test(ln)) continue;
    const colon = ln.search(/[：:]/);
    if (colon < 0) continue;
    const key = ln.slice(0, colon).replace(/^\s*[-*]\s*/, '').replace(/\*\*/g, '').trim();
    if (!labels.some(label => key.includes(label))) continue;
    // 只读字段冒号后的值，不能把“判定规则”等说明句当成选择。
    const value = ln.slice(colon + 1);
    const bt = [...new Set([...value.matchAll(/`([A-Za-z_]+)`/g)]
      .map(m => m[1].toLowerCase())
      .filter(v => names.includes(v)))];
    if (bt.length === 1) return bt[0];
    if (bt.length > 1) continue;
    const found = [...new Set(names.filter(n => new RegExp(`\\b${n}\\b`, 'i').test(value)))];
    if (found.length === 1) return found[0];
  }
  return '';
}

export const DEFAULT_CONFIG = {
  threshold: 0.5,                 // 上下文健康阈值（0-1；写 50 会自动按百分比归一）
  model_limit: null,              // null = 自动；显式数字 = 最高优先级
  launch: 'api',                  // api | cli | none
  enforce: 'once',                // once | every-turn
  relay_require_context: true,    // 接力包缺「所需能力/用户长期指令」时是否拒绝交班
  excluded_paths: [],             // 明确排除的绝对目录；该目录及其子目录不启用
  reminder_step_pct: 5,           // 超阈值后每上升 5 个百分点再次提醒并升级 Stop
  freshness_ms: 300000,           // 测量年龄 ≤ 此值才算新鲜；超过即不得判健康（不看 stale 标记）
  wire_active_ms: 300000,         // wire 最近活动在此窗口内视为“仍在工作”，用于判断测量失效是否该报警
  stale_remind_ms: 600000,        // 会话仍在推进、测量却失效超过此值 → 主动提醒收拢并交班
  stale_block_ms: 1200000,        // 失效超过此值且会话仍在推进 → 在 Stop 安全点拦截
  stale_remind_interval_ms: 300000, // 失效提醒重复间隔（节流，但不因同档防刷屏永久沉默）
  unknown_limit_warn_tokens: 200000,
  log_max_bytes: 2 * 1024 * 1024,
  log_keep: 3,
  state_lock_timeout_ms: 3000,
  api_timeout_ms: 6000,
  api_attempts: 2,
};

const DEFAULTS = {
  alerts: () => ({
    soft: false,
    stop: false,
    unknown_limit: false,
    last_pct: null,
    soft_band: null,
    last_soft_pct: null,
    soft_count: 0,
    stop_blocks: 0,
    last_stop_block_at: 0,
    measure_invalid_at: 0,      // 上次“测量失效”提醒时间（节流用）
    measure_invalid_count: 0,
    measure_blocks: 0,          // “测量失效”导致的 Stop 拦截次数
    last_measure_source: null,  // 最近一次有效测量的来源，便于排查
  }),
};

export function emptyAlerts() {
  return DEFAULTS.alerts();
}

// ---------- 基础工具 ----------

export function ensureDirs() {
  if (process.env.LIGHTHOUSE_READ_ONLY === '1') return;
  fs.mkdirSync(STATE_DIR, { recursive: true });
}

function rotateLogIfNeeded(cfg) {
  let st;
  try { st = fs.statSync(LOG_FILE); } catch { return; }
  if (st.size < cfg.log_max_bytes) return;
  const keep = Math.max(1, Math.min(20, Number(cfg.log_keep) || 3));
  for (let i = keep; i >= 2; i--) {
    const from = `${LOG_FILE}.${i - 1}`;
    const to = `${LOG_FILE}.${i}`;
    try { if (fs.existsSync(from)) fs.renameSync(from, to); } catch { /* 忽略 */ }
  }
  try { fs.renameSync(LOG_FILE, `${LOG_FILE}.1`); } catch { /* 忽略 */ }
}

export function log(...args) {
  ensureDirs();
  try { rotateLogIfNeeded(loadConfig()); } catch { /* 轮转失败不影响主流程 */ }
  const line = `[${new Date().toISOString()}] ${args.map(a => typeof a === 'string' ? a : JSON.stringify(a)).join(' ')}\n`;
  try { fs.appendFileSync(LOG_FILE, line, 'utf8'); } catch { /* 日志失败不影响主流程 */ }
}

export function loadJson(file, fallback) {
  try {
    const raw = fs.readFileSync(file, 'utf8');
    return JSON.parse(raw);
  } catch {
    return fallback;
  }
}

function sleepSync(ms) {
  try { Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms); } catch { /* 忽略 */ }
}

export function saveJsonAtomic(file, obj) {
  ensureDirs();
  const dir = path.dirname(file);
  const tmpPrefix = path.basename(file) + '.tmp-';
  // 清理 >1h 的失败残留 tmp
  try {
    for (const f of fs.readdirSync(dir)) {
      if (!f.startsWith(tmpPrefix)) continue;
      const full = path.join(dir, f);
      try { if (Date.now() - fs.statSync(full).mtimeMs > 3600_000) fs.unlinkSync(full); } catch { /* 忽略 */ }
    }
  } catch { /* 忽略 */ }
  // 留一份上一版备份（state 很小，代价可忽略；损坏时可人工恢复）
  try { if (fs.existsSync(file)) fs.copyFileSync(file, `${file}.bak`); } catch { /* 忽略 */ }
  const tmp = `${file}.tmp-${process.pid}-${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(obj, null, 2), 'utf8');
  for (let i = 0; ; i++) {
    try { fs.renameSync(tmp, file); return; }
    catch (err) {
      if (i >= 6) { try { fs.unlinkSync(tmp); } catch { /* 忽略 */ } throw err; }
      sleepSync(15 * (i + 1));
    }
  }
}

export function loadConfig() {
  ensureDirs();
  let user = {};
  try {
    if (fs.existsSync(CONFIG_FILE)) user = JSON.parse(fs.readFileSync(CONFIG_FILE, 'utf8'));
  } catch (err) {
    throw new Error(`灯塔配置不可读或 JSON 损坏：${CONFIG_FILE}（${err.message}）。为防误开新窗口，已停止按默认配置继续。`);
  }
  if (!user || typeof user !== 'object' || Array.isArray(user)) {
    throw new Error(`灯塔配置必须是 JSON 对象：${CONFIG_FILE}`);
  }
  const cfg = { ...DEFAULT_CONFIG, ...user };

  let th = Number(cfg.threshold);
  if (!Number.isFinite(th) || th <= 0) th = DEFAULT_CONFIG.threshold;
  if (th > 1) th = th <= 100 ? th / 100 : NaN;
  if (!(th > 0 && th <= 1)) th = DEFAULT_CONFIG.threshold;
  cfg.threshold = th;

  const ml = Number(cfg.model_limit);
  cfg.model_limit = Number.isFinite(ml) && ml > 0 ? ml : null;
  if (!['api', 'cli', 'none'].includes(cfg.launch)) cfg.launch = 'api';
  if (!['once', 'every-turn'].includes(cfg.enforce)) cfg.enforce = 'once';
  cfg.relay_require_context = cfg.relay_require_context !== false;
  if (!Array.isArray(cfg.excluded_paths)) throw new Error('灯塔配置 excluded_paths 必须是绝对目录字符串数组。');
  cfg.excluded_paths = cfg.excluded_paths.map(p => {
    if (typeof p !== 'string' || !p.trim() || !path.isAbsolute(p.trim())) {
      throw new Error(`灯塔配置 excluded_paths 含无效绝对目录：${String(p)}`);
    }
    return path.resolve(p.trim());
  });

  const reminderStep = Number(cfg.reminder_step_pct);
  cfg.reminder_step_pct = Number.isFinite(reminderStep) && reminderStep > 0
    ? Math.min(100, Math.floor(reminderStep)) : DEFAULT_CONFIG.reminder_step_pct;

  for (const key of ['unknown_limit_warn_tokens', 'log_max_bytes', 'state_lock_timeout_ms', 'api_timeout_ms', 'api_attempts',
    'freshness_ms', 'wire_active_ms', 'stale_remind_ms', 'stale_block_ms', 'stale_remind_interval_ms']) {
    const n = Number(cfg[key]);
    cfg[key] = Number.isFinite(n) && n > 0 ? Math.floor(n) : DEFAULT_CONFIG[key];
  }
  const lk = Number(cfg.log_keep);
  cfg.log_keep = Number.isFinite(lk) && lk > 0 ? Math.min(20, Math.floor(lk)) : DEFAULT_CONFIG.log_keep;
  return cfg;
}

export function loadState() {
  ensureDirs();
  let raw = null;
  if (fs.existsSync(STATE_FILE)) {
    try {
      raw = JSON.parse(fs.readFileSync(STATE_FILE, 'utf8'));
    } catch (primaryErr) {
      try {
        raw = JSON.parse(fs.readFileSync(`${STATE_FILE}.bak`, 'utf8'));
      } catch (backupErr) {
        throw new Error(`灯塔状态及备份均不可读：${STATE_FILE}（${primaryErr.message}；备份：${backupErr.message}）。已拒绝用空状态覆盖。`);
      }
    }
  }
  if (raw && (typeof raw !== 'object' || Array.isArray(raw) || !raw.sessions || typeof raw.sessions !== 'object')) {
    throw new Error(`灯塔状态结构无效：${STATE_FILE}；已拒绝按空状态继续。`);
  }
  const state = raw || { version: STATE_VERSION, current: null, sessions: {}, goals: {}, handoffs: [] };

  state.version = STATE_VERSION;
  state.handoffs = Array.isArray(state.handoffs) ? state.handoffs : [];
  if (!state.sessions || typeof state.sessions !== 'object') state.sessions = {};
  if (!state.goals || typeof state.goals !== 'object' || Array.isArray(state.goals)) state.goals = {};

  for (const [id, sess] of Object.entries(state.sessions)) {
    if (!sess || typeof sess !== 'object') { delete state.sessions[id]; continue; }
    sess.alerts = { ...DEFAULTS.alerts(), ...(sess.alerts && typeof sess.alerts === 'object' ? sess.alerts : {}) };
    if (!['active', 'handed_off', 'ended'].includes(sess.status)) sess.status = 'active';
    if (!sess.measure || typeof sess.measure !== 'object') sess.measure = null;
    // 2.7.1 优先用终止证据回收；TTL 仅是旧版本无法取得证据时的最后兜底
    if (!sess.subagents || typeof sess.subagents !== 'object' || Array.isArray(sess.subagents)) sess.subagents = {};
    for (const [name, v] of Object.entries(sess.subagents)) {
      const started = v && typeof v === 'object' ? Number(v.started_at) || 0 : 0;
      if (!name || !started || Date.now() - started > SUBAGENT_TTL_MS) delete sess.subagents[name];
    }
    if (sess.skip_until && Number(sess.skip_until) < Date.now()) {
      sess.skip_until = 0;
      sess.skip_reason = null;
      // defer 到期：重新武装提醒（否则用户叫停一次后永远不再提醒）
      sess.alerts = DEFAULTS.alerts();
    }
  }
  if (state.current && !state.sessions[state.current]) state.current = null;
  return state;
}

export function saveState(state) {
  saveJsonAtomic(STATE_FILE, state);
}

// ---------- 状态锁（消灭并发丢失更新） ----------

function lockPidAlive(pid) {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try { process.kill(pid, 0); return true; } catch (err) { return err.code === 'EPERM'; }
}

export function acquireStateLock(timeoutMs = 3000) {
  ensureDirs();
  const start = Date.now();
  const owner = randomUUID();
  for (;;) {
    try {
      const fd = fs.openSync(LOCK_FILE, 'wx');
      fs.writeSync(fd, JSON.stringify({ pid: process.pid, at: Date.now(), owner }));
      fs.closeSync(fd);
      return owner;
    } catch (err) {
      if (err.code !== 'EEXIST') throw err;
      try {
        const st = fs.statSync(LOCK_FILE);
        if (Date.now() - st.mtimeMs > LOCK_STALE_MS) {
          const lock = loadJson(LOCK_FILE, null);
          if (!lockPidAlive(Number(lock && lock.pid))) {
            try { fs.unlinkSync(LOCK_FILE); } catch { /* 忽略 */ }
            continue;
          }
        }
      } catch { /* 忽略 */ }
      if (Date.now() - start > timeoutMs) return null;
      sleepSync(20);
    }
  }
}

export function releaseStateLock(owner) {
  try {
    const lock = loadJson(LOCK_FILE, null);
    if (lock && lock.owner === owner) fs.unlinkSync(LOCK_FILE);
  } catch { /* 忽略 */ }
}

// 锁内重读 → 修改 → 保存。mutator 只能改传入的 state。
// required=true 时拿不到锁直接抛错（交班用）；钩子 required=false 时跳过本次更新（fail-open）。
export function updateState(mutator, { timeoutMs = null, required = false } = {}) {
  const cfg = loadConfig();
  const t = timeoutMs == null ? cfg.state_lock_timeout_ms : timeoutMs;
  const owner = acquireStateLock(t);
  if (!owner) {
    if (required) throw new Error('状态文件锁超时：另一个灯塔进程长时间占用 state.lock');
    log('state lock timeout; skip update');
    return null;
  }
  try {
    const state = pruneState(loadState());
    const result = mutator(state);
    pruneState(state);
    saveState(state);
    return result === undefined ? state : result;
  } finally {
    releaseStateLock(owner);
  }
}

// 状态裁剪：sessions/handoffs 不能无限增长（保留 current 与 7 天内的会话）
const PRUNE_MAX_SESSIONS = 200;
const PRUNE_MAX_HANDOFFS = 50;
const PRUNE_MAX_AGE_MS = 7 * 24 * 3600 * 1000;

export function pruneState(state) {
  state.handoffs = Array.isArray(state.handoffs) ? state.handoffs : [];
  const now = Date.now();
  for (const id of Object.keys(state.sessions)) {
    if (id === state.current) continue;
    if (now - (state.sessions[id].last_seen || 0) > PRUNE_MAX_AGE_MS) delete state.sessions[id];
  }
  const ids = Object.keys(state.sessions);
  if (ids.length > PRUNE_MAX_SESSIONS) {
    ids.sort((a, b) => (state.sessions[a].last_seen || 0) - (state.sessions[b].last_seen || 0));
    for (const id of ids.slice(0, ids.length - PRUNE_MAX_SESSIONS)) {
      if (id !== state.current) delete state.sessions[id];
    }
  }
  const goalIds = Object.keys(state.goals || {});
  if (goalIds.length > 200) {
    const referenced = new Set(Object.values(state.sessions).map(s => s && s.goal_id).filter(Boolean));
    goalIds.sort((a, b) => (state.goals[a].updated_at || 0) - (state.goals[b].updated_at || 0));
    for (const id of goalIds) {
      if (Object.keys(state.goals).length <= 200) break;
      if (!referenced.has(id)) delete state.goals[id];
    }
  }
  if (state.handoffs.length > PRUNE_MAX_HANDOFFS) state.handoffs = state.handoffs.slice(-PRUNE_MAX_HANDOFFS);
  if (state.current && !state.sessions[state.current]) state.current = null;
  return state;
}

// ---------- 模型上下文上限（自动跟随 config.toml）----------

function parseTomlString(line, key) {
  const re = new RegExp(`^${key}\\s*=\\s*(?:"([^"]*)"|'([^']*)'|([^\\s#]+))\\s*(?:#.*)?$`);
  const m = line.match(re);
  if (!m) return null;
  return m[1] ?? m[2] ?? m[3] ?? null;
}

// 解析 ~/.kimi-code/config.toml 里的模型定义：
//   [models."deepseek/deepseek-flash"]
//   model = "deepseek-flash"
//   max_context_size = 1024000
// 支持双引号/单引号段名、尾注释、下划线数字。
function readModelsConfig() {
  let text;
  try { text = fs.readFileSync(path.join(HOME, 'config.toml'), 'utf8'); } catch { return null; }
  const sizes = {};   // 段名（别名）→ max_context_size
  const byModel = {}; // 段内 model 字段 → max_context_size
  let defaultModel = null;
  let secName = null, secModel = null, secSize = null;
  const flush = () => {
    if (secName && secSize) {
      sizes[secName] = secSize;
      if (secModel) byModel[secModel] = secSize;
    }
    secName = null; secModel = null; secSize = null;
  };
  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line || line.startsWith('#')) continue;
    const sec = line.match(/^\[models\.(?:"([^"]+)"|'([^']+)')\]\s*(?:#.*)?$/);
    if (sec) { flush(); secName = sec[1] ?? sec[2]; continue; }
    if (line.startsWith('[')) { flush(); continue; }
    if (!secName) {
      const dm = parseTomlString(line, 'default_model');
      if (dm) defaultModel = dm;
      continue;
    }
    const mm = parseTomlString(line, 'model');
    if (mm) { secModel = mm; continue; }
    const ms = line.match(/^max_context_size\s*=\s*"?([\d_]+)"?\s*(?:#.*)?$/);
    if (ms) {
      const n = parseInt(ms[1].replace(/_/g, ''), 10);
      if (Number.isFinite(n) && n > 0) secSize = n;
    }
  }
  flush();
  return { sizes, byModel, defaultModel };
}

// 解析结果三态：known=true 才允许按百分比告警。
// - 显式 model_limit：最高优先级
// - alias 精确匹配段名 / 段内 model 字段：known
// - alias 给了但 config.toml 找不到：unknown（不猜）
// - alias 没给：用默认模型兜底，但 known=false（不知道本会话用的哪个模型）
export function resolveModelLimit(alias = null, config = loadConfig()) {
  if (Number(config.model_limit) > 0) {
    return { limit: Number(config.model_limit), source: 'config.json（手动指定）', known: true };
  }
  const cfg = readModelsConfig();
  if (!cfg) return { limit: null, source: 'config.toml 不可读', known: false };
  if (alias && cfg.sizes[alias]) return { limit: cfg.sizes[alias], source: `config.toml·${alias}`, known: true };
  if (alias && cfg.byModel[alias]) return { limit: cfg.byModel[alias], source: `config.toml·model=${alias}`, known: true };
  if (alias) return { limit: null, source: `config.toml 未找到模型 ${alias}`, known: false };
  if (cfg.defaultModel && cfg.sizes[cfg.defaultModel]) {
    return { limit: cfg.sizes[cfg.defaultModel], source: `默认模型 ${cfg.defaultModel}（本会话模型未确认）`, known: false };
  }
  return { limit: null, source: '未找到模型上限', known: false };
}

// ---------- 会话发现与测量 ----------

const sessionDirCache = new Map();

export function findSessionDir(sessionId) {
  if (!sessionId) return null;
  const cached = sessionDirCache.get(sessionId);
  if (cached) {
    try { if (fs.statSync(cached).isDirectory()) return cached; } catch { /* 重新发现 */ }
    sessionDirCache.delete(sessionId);
  }
  let entries;
  try { entries = fs.readdirSync(SESSIONS_DIR, { withFileTypes: true }); } catch { return null; }
  for (const e of entries) {
    if (!e.isDirectory()) continue;
    const candidate = path.join(SESSIONS_DIR, e.name, sessionId);
    try {
      if (fs.statSync(candidate).isDirectory()) {
        sessionDirCache.set(sessionId, candidate);
        return candidate;
      }
    } catch { /* 继续找 */ }
  }
  return null;
}

// 会话的真实项目目录（离线权威源）：sessions/<ws>/<sid>/state.json 的 cwd 字段。
// 钩子事件里的 cwd 在桌面客户端常常是安装目录，不可信；这里只认磁盘。
export function resolveSessionCwd(sessionId) {
  const dir = findSessionDir(sessionId);
  if (!dir) return null;
  const st = loadJson(path.join(dir, 'state.json'), null);
  const cwd = st && typeof st.cwd === 'string' && st.cwd.trim() ? st.cwd.trim() : null;
  return cwd;
}

function findWireFile(sessionId) {
  const dir = findSessionDir(sessionId);
  if (!dir) return null;
  const candidates = [
    path.join(dir, 'agents', 'main', 'wire.jsonl'),
    path.join(dir, 'wire.jsonl'),
  ];
  for (const c of candidates) {
    try { if (fs.statSync(c).isFile()) return c; } catch { /* 试下一个 */ }
  }
  return null;
}

function readRange(file, from, to) {
  const len = to - from;
  if (len <= 0) return '';
  const fd = fs.openSync(file, 'r');
  try {
    const buf = Buffer.alloc(len);
    const n = fs.readSync(fd, buf, 0, len, from);
    return buf.toString('utf8', 0, n);
  } finally {
    fs.closeSync(fd);
  }
}

// ---------- 子代理隔离：运行标记与调用来源（2.4）----------

// 会话目录下所有 agent 的 wire（main 在前），带 mtime/size。
export function listAgentWires(sessionId) {
  const dir = findSessionDir(sessionId);
  if (!dir) return [];
  const agentsDir = path.join(dir, 'agents');
  let names;
  try {
    names = fs.readdirSync(agentsDir, { withFileTypes: true })
      .filter(e => e.isDirectory())
      .map(e => e.name);
  } catch {
    return [];
  }
  if (!names.includes(MAIN_AGENT_ID)) names.unshift(MAIN_AGENT_ID);
  const out = [];
  for (const name of names) {
    const wire = path.join(agentsDir, name, 'wire.jsonl');
    let st;
    try { st = fs.statSync(wire); } catch { continue; }
    if (!st.isFile()) continue;
    out.push({ agentId: name, wire, mtime: st.mtimeMs, size: st.size });
  }
  return out;
}

// 读文件尾部（最多 maxBytes），用于低频的调用来源核对；不做全文件扫描。
function readTail(file, maxBytes) {
  let size;
  try { size = fs.statSync(file).size; } catch { return { text: '', truncated: false }; }
  const from = Math.max(0, size - maxBytes);
  return { text: readRange(file, from, size), truncated: from > 0 };
}

// 在会话所有 agent 的 wire 尾部查找最近的 tool.call。
// matcher(event, agentId, record) 返回 true 即命中；返回最近的一条（按 record.time）。
// 只读，不写任何状态；用于证明「这次工具调用是谁发的」。
export function findRecentToolCall(sessionId, matcher, {
  windowMs = CALLER_PROOF_WINDOW_MS,
  maxBytes = 2 * 1024 * 1024,
} = {}) {
  if (!sessionId || typeof matcher !== 'function') return null;
  const now = Date.now();
  let best = null;
  for (const a of listAgentWires(sessionId)) {
    const { text, truncated } = readTail(a.wire, maxBytes);
    if (!text) continue;
    const lines = text.split('\n');
    if (truncated) lines.shift(); // 起点可能是半行
    for (const line of lines) {
      if (!line || line.indexOf('"tool.call"') < 0) continue;
      let record;
      try { record = JSON.parse(line); } catch { continue; }
      const ev = record && record.event;
      if (!ev || ev.type !== 'tool.call') continue;
      const time = Number(record.time || ev.time || 0);
      if (!time || time > now + 60000 || now - time > windowMs) continue;
      let matched = false;
      try { matched = matcher(ev, a.agentId, record) === true; } catch { matched = false; }
      if (!matched) continue;
      if (!best || time > best.time) {
        best = { agentId: a.agentId, time, tool: ev.name || null, file: a.wire };
      }
    }
  }
  return best;
}

// 未过期的 SubagentStart 标记（SubagentStop 丢失时按 TTL 过期）。
export function subagentMarkers(sess, now = Date.now()) {
  if (!sess || !sess.subagents || typeof sess.subagents !== 'object') return [];
  const out = [];
  for (const [name, v] of Object.entries(sess.subagents)) {
    if (!name || !v || typeof v !== 'object') continue;
    const started = Number(v.started_at) || 0;
    if (started && now - started <= SUBAGENT_TTL_MS) out.push({ agentId: name, started_at: started, source: 'marker' });
  }
  return out;
}

const SUBAGENT_TERMINAL_REASONS = new Set([
  'completed', 'cancelled', 'canceled', 'user_cancelled', 'error', 'failed', 'aborted', 'exception', 'crashed',
]);
const SUBAGENT_TERMINAL_OUTCOMES = new Set([
  'done', 'completed', 'cancelled', 'canceled', 'error', 'failed', 'aborted', 'exception', 'crashed',
]);

function lifecycleRecordTime(record) {
  return Number(record.time || (record.event && record.event.time) || 0);
}

function lifecycleTerminalTime(record) {
  const event = record.event && typeof record.event === 'object' ? record.event : {};
  const type = String(record.type || event.type || '');
  const reason = String(record.reason || event.reason || '').toLowerCase();
  const outcome = String(record.outcome || event.outcome || '').toLowerCase();
  const time = lifecycleRecordTime(record);
  if (!time) return 0;
  if (type === 'turn.ended' && SUBAGENT_TERMINAL_REASONS.has(reason)) return time;
  if (type === 'prompt.completed' && SUBAGENT_TERMINAL_REASONS.has(reason)) return time;
  if (type === 'agent.turn.ended' && SUBAGENT_TERMINAL_OUTCOMES.has(outcome)) return time;
  return 0;
}

function readAgentLifecycle(agent) {
  const tail = readTail(agent.wire, 4 * 1024 * 1024);
  const lines = tail.text.split('\n');
  if (tail.truncated) lines.shift();
  let lastStart = 0;
  let lastTerminal = 0;
  let parseError = false;
  for (const line of lines) {
    if (!line) continue;
    let record;
    try { record = JSON.parse(line); } catch { parseError = true; continue; }
    const event = record.event && typeof record.event === 'object' ? record.event : {};
    const type = String(record.type || event.type || '');
    const time = lifecycleRecordTime(record);
    if ((type === 'agent.turn.started' || type === 'turn.started') && time) {
      lastStart = Math.max(lastStart, time);
    }
    const ended = lifecycleTerminalTime(record);
    if (ended) lastTerminal = Math.max(lastTerminal, ended);
  }
  const state = parseError ? 'unknown' : lastStart > lastTerminal ? 'running' : lastTerminal ? 'ended' : 'unknown';
  return { ...agent, lastStart, lastTerminal, state, parseError };
}

function outputAgentIds(value) {
  const ids = new Set();
  const seen = new Set();
  function visit(v, depth) {
    if (depth > 8 || v === null || v === undefined) return;
    if (typeof v === 'string') {
      for (const id of v.match(/\bagent-\d+\b/g) || []) ids.add(id);
      return;
    }
    if (typeof v !== 'object' || seen.has(v)) return;
    seen.add(v);
    for (const child of Object.values(v)) visit(child, depth + 1);
  }
  visit(value, 0);
  return [...ids];
}

function readAgentCallProofs(sessionId) {
  const main = listAgentWires(sessionId).find(a => a.agentId === MAIN_AGENT_ID);
  if (!main) return { complete: false, calls: [] };
  const tail = readTail(main.wire, 16 * 1024 * 1024);
  const text = tail.truncated ? readRange(main.wire, 0, main.size) : tail.text;
  const lines = text.split('\n');
  let complete = true;
  const calls = new Map();
  for (const line of lines) {
    if (!line) continue;
    let record;
    try { record = JSON.parse(line); } catch { complete = false; continue; }
    const event = record.event && typeof record.event === 'object' ? record.event : {};
    const callId = String(event.toolCallId || '');
    if (!callId) continue;
    if (event.type === 'tool.call' && (event.name === 'Agent' || event.name === 'AgentSwarm')) {
      const args = event.args && typeof event.args === 'object' ? event.args : {};
      calls.set(callId, {
        id: callId,
        time: lifecycleRecordTime(record),
        background: args.run_in_background === true,
        resume: typeof args.resume === 'string' ? args.resume : null,
        result: null,
      });
    } else if (event.type === 'tool.result' && calls.has(callId)) {
      const result = event.result && typeof event.result === 'object' ? event.result : {};
      calls.get(callId).result = {
        time: lifecycleRecordTime(record),
        isError: result.isError === true,
        agentIds: outputAgentIds(result.output),
      };
    }
  }
  return { complete, calls: [...calls.values()] };
}

function inspectSubagentTermination(sessionId) {
  const agents = listAgentWires(sessionId)
    .filter(a => a.agentId !== MAIN_AGENT_ID)
    .map(readAgentLifecycle);
  const byId = new Map(agents.map(a => [a.agentId, a]));
  const main = readAgentCallProofs(sessionId);
  let pending = false;
  let latestTerminalAt = agents.reduce((max, a) => Math.max(max, a.lastTerminal), 0);

  for (const call of main.calls) {
    if (!call.time) { pending = true; continue; }
    let terminalAt = 0;
    if (!call.result) {
      const resumed = call.resume ? byId.get(call.resume) : null;
      if (resumed && resumed.lastTerminal >= call.time) terminalAt = resumed.lastTerminal;
      else pending = true;
    } else if (call.result.isError) {
      terminalAt = call.result.time;
    } else if (call.background) {
      const ids = call.result.agentIds;
      const terminalTimes = ids.map(id => byId.get(id)?.lastTerminal || 0);
      if (ids.length && terminalTimes.every(time => time >= call.time)) {
        terminalAt = Math.max(call.result.time, ...terminalTimes);
      } else pending = true;
    } else {
      terminalAt = call.result.time;
    }
    if (!terminalAt) continue;
    latestTerminalAt = Math.max(latestTerminalAt, terminalAt);
    const ids = new Set([...(call.result?.agentIds || []), ...(call.resume ? [call.resume] : [])]);
    for (const id of ids) {
      const agent = byId.get(id);
      if (!agent || agent.parseError || agent.lastStart > terminalAt) continue;
      agent.lastTerminal = Math.max(agent.lastTerminal, terminalAt);
      agent.state = 'ended';
    }
  }

  return {
    agents,
    complete: main.complete,
    pending,
    latestTerminalAt,
    running: agents.filter(a => a.state === 'running'),
    unknown: agents.filter(a => a.state === 'unknown'),
  };
}

// 只有所有相关回合都有终止证据才回收；运行中、未完结调用和不可读证据继续 fail-closed。
export function reconcileSubagentMarkers(state, sessionId, now = Date.now()) {
  const sess = sessionId ? state.sessions[sessionId] : null;
  const markers = subagentMarkers(sess, now);
  if (!markers.length) return [];
  const latestStart = Math.max(...markers.map(m => m.started_at));
  const proof = inspectSubagentTermination(sessionId);
  const proven = proof.complete && !proof.pending && !proof.running.length && !proof.unknown.length
    && proof.latestTerminalAt >= latestStart;
  if (!proven) return [];
  const names = [...new Set(markers.map(m => m.agentId))];
  for (const name of names) delete sess.subagents[name];
  sess.subagent_last_seen = now;
  return names;
}

// 本会话是否还有子代理在跑：标记未被证据回收时保持阻断；无标记时只把未终止的新近 wire 算作活跃。
export function runningSubagents(sessionId, sess = null, now = Date.now()) {
  const markers = subagentMarkers(sess, now);
  if (markers.length) return markers;
  const out = [];
  for (const a of listAgentWires(sessionId)) {
    if (a.agentId === MAIN_AGENT_ID || now - a.mtime > SUBAGENT_WIRE_ACTIVE_MS) continue;
    const lifecycle = readAgentLifecycle(a);
    if (lifecycle.state === 'ended') continue;
    out.push({ agentId: a.agentId, started_at: a.mtime, source: 'wire' });
  }
  return out;
}

// count 兼容 AgentSwarm 同名并发：同一 agentName 起两次记 2，停一次减到 1，仍算运行中；
// agentName 唯一时 count 恒为 1，行为不变。
export function recordSubagentStart(state, sessionId, agentName) {
  const sess = sessionId ? state.sessions[sessionId] : null;
  if (!sess) return;
  if (!sess.subagents || typeof sess.subagents !== 'object' || Array.isArray(sess.subagents)) sess.subagents = {};
  const name = String(agentName || 'subagent').slice(0, 120);
  const prev = sess.subagents[name];
  const count = (prev && Number(prev.count) > 0 ? Number(prev.count) : 0) + 1;
  sess.subagents[name] = { started_at: Date.now(), count };
  sess.subagent_last_seen = Date.now();
}

export function recordSubagentStop(state, sessionId, agentName) {
  const sess = sessionId ? state.sessions[sessionId] : null;
  if (!sess) return;
  if (!sess.subagents || typeof sess.subagents !== 'object' || Array.isArray(sess.subagents)) sess.subagents = {};
  const name = String(agentName || 'subagent').slice(0, 120);
  const prev = sess.subagents[name];
  if (!prev) return;
  const count = (Number(prev.count) > 0 ? Number(prev.count) : 1) - 1;
  if (count > 0) sess.subagents[name] = { ...prev, count };
  else delete sess.subagents[name];
  sess.subagent_last_seen = Date.now();
}

export function readLatestSessionModel(sessionId, { maxBytes = 16 * 1024 * 1024, deadlineMs = 700 } = {}) {
  const file = findWireFile(sessionId);
  if (!file) return null;
  let size = 0;
  try { size = fs.statSync(file).size; } catch { return null; }
  const started = Date.now();
  let hi = size;
  let scanned = 0;
  while (hi > 0 && scanned < maxBytes && Date.now() - started < deadlineMs) {
    const chunk = Math.min(SCAN_CHUNK, hi);
    const lo = hi - chunk;
    const text = readRange(file, lo, Math.min(size, hi + SCAN_OVERLAP));
    const lines = String(text || '').split('\n');
    for (let i = lines.length - 1; i >= 0; i--) {
      const line = lines[i];
      if (!line || (!line.includes('"modelAlias"') && !line.includes('"usage.record"'))) continue;
      let e;
      try { e = JSON.parse(line); } catch { continue; }
      if (!e || !isMainAgentEvent(e)) continue;
      if (typeof e.modelAlias === 'string' && e.modelAlias.trim()) {
        return { model: e.modelAlias.trim(), source: 'modelAlias', time: Number(e.time) || null, file };
      }
      if (e.type === 'usage.record' && typeof e.model === 'string' && e.model.trim()) {
        return { model: e.model.trim(), source: 'usage.record', time: Number(e.time) || null, file };
      }
    }
    scanned += chunk;
    hi = lo;
  }
  return null;
}

// 从新区间（旧→新）取最新一条 token 事件与最后一个模型名。
//
// 事件阶梯（2.7.2 修正）：宿主实测的 token 事件有三种形态——
//   token_counting.measured       整场会话只写 1 条（真实样本 3303 行里恰好 1 条），
//   token_counting.turn_recorded  每回合末尾 1 条（真实样本 17 条），
//   usage.record                  每次模型调用 1 条（真实样本 428 条），四段用量求和即上下文量。
// 2.7.1 只认 measured，于是测量值冻结在开场那一条（75k），真实上下文涨到 870k（83%）也看不见，
// 提醒与 Stop 全都不触发。这里改成三种都认，取位置最新的一条。
const TOKEN_EVENT_TYPES = ['token_counting.measured', 'token_counting.turn_recorded', 'usage.record'];

// 把一条 wire 事件折算成上下文量；折算不出来返回 null。
// usage.record 无 tokens 字段，用 inputOther+output+inputCacheRead+inputCacheCreation 求和；
// 实测与 token_counting.measured.tokens 完全相等（14054+917+60160=75131），可直接当上下文量。
export function tokenAmountOf(e) {
  if (!e || typeof e !== 'object') return null;
  if (typeof e.tokens === 'number' && e.tokens > 0) {
    return { tokens: e.tokens, source: e.type === 'token_counting.turn_recorded' ? 'turn_recorded' : 'measured' };
  }
  if (e.type === 'usage.record' && e.usage && typeof e.usage === 'object') {
    let sum = 0;
    for (const k of ['inputOther', 'output', 'inputCacheRead', 'inputCacheCreation']) {
      const n = Number(e.usage[k]);
      if (Number.isFinite(n) && n > 0) sum += n;
    }
    if (sum > 0) return { tokens: sum, source: 'usage' };
  }
  return null;
}

// 子代理用量不属于主窗口上下文，带明确非 main agentId 的一律跳过。
function isMainAgentEvent(e) {
  const a = e && e.agentId;
  return !(typeof a === 'string' && a && a !== MAIN_AGENT_ID);
}

// 在一段 wire 文本里取「位置最新」的 token 事件：从尾部往前扫，命中第一条即定案；
// 同时记录 modelAlias（严格）与 usage.record 的 model（宽松）作为上限解析线索。
// 另记 acc.llmAt = 该段里最新的“LLM 确有推进”事件时间（usage.record / turn_recorded / turn.ended），
// 用于区分「会话空闲」与「会话在推进却拿不到测量」——后者才是采集链路失效。
const PROGRESS_EVENT_TYPES = [...TOKEN_EVENT_TYPES, 'turn.ended'];
function collectNewestToken(text, acc) {
  if (!text) return acc;
  const lines = text.split('\n');
  for (let i = lines.length - 1; i >= 0; i--) {
    const line = lines[i];
    if (!line || line.charCodeAt(0) !== 123 /* { */) continue;
    if (!acc.aliasStrict && line.includes('"modelAlias":"')) {
      try {
        const e = JSON.parse(line);
        if (e && typeof e.modelAlias === 'string' && e.modelAlias) acc.aliasStrict = e.modelAlias;
      } catch { /* 坏行/半行 */ }
    }
    let matched = false;
    for (const t of PROGRESS_EVENT_TYPES) { if (line.includes(t)) { matched = true; break; } }
    if (!matched) continue;
    let e;
    try { e = JSON.parse(line); } catch { continue; }
    if (!e || typeof e.type !== 'string' || !isMainAgentEvent(e)) continue;
    const evTime = Number(e.time) || 0;
    if (PROGRESS_EVENT_TYPES.includes(e.type) && evTime > (acc.llmAt || 0)) acc.llmAt = evTime;
    if (acc.hit || !TOKEN_EVENT_TYPES.includes(e.type)) continue;
    if (!acc.aliasLoose && typeof e.model === 'string' && e.model) acc.aliasLoose = e.model;
    const amount = tokenAmountOf(e);
    if (amount) acc.hit = { tokens: amount.tokens, time: evTime || null, source: amount.source };
  }
  return acc;
}

function scanForward(file, from, to) {
  const text = readRange(file, from, to);
  if (!text) return null;
  const acc = { hit: null, aliasStrict: null, aliasLoose: null, llmAt: 0 };
  collectNewestToken(text, acc);
  if (!acc.hit) return acc.llmAt ? { tokens: null, llmAt: acc.llmAt } : null;
  return {
    tokens: acc.hit.tokens, time: acc.hit.time, source: acc.hit.source,
    alias: acc.aliasStrict || acc.aliasLoose || null, llmAt: acc.llmAt,
  };
}

// 从尾部向前扫（新→旧），在 maxBytes / 时间预算内找最新一条 token 事件与 alias。
const SCAN_CHUNK = 512 * 1024;
const SCAN_OVERLAP = 8 * 1024;
function scanBackward(file, size, maxBytes = 16 * 1024 * 1024, deadlineMs = 700) {
  const started = Date.now();
  let hi = size;
  let scanned = 0;
  const acc = { hit: null, aliasStrict: null, aliasLoose: null, llmAt: 0 };
  let fd = null;
  try {
    fd = fs.openSync(file, 'r');
    while (hi > 0 && scanned < maxBytes && Date.now() - started < deadlineMs) {
      const chunk = Math.min(SCAN_CHUNK, hi);
      const lo = hi - chunk;
      const readHi = Math.min(size, hi + SCAN_OVERLAP);
      const len = readHi - lo;
      const buf = Buffer.alloc(len);
      const n = fs.readSync(fd, buf, 0, len, lo);
      collectNewestToken(buf.toString('utf8', 0, n), acc);
      if (acc.hit && (acc.aliasStrict || acc.aliasLoose)) break;
      scanned += chunk;
      hi = lo;
    }
  } finally {
    if (fd !== null) { try { fs.closeSync(fd); } catch { /* 忽略 */ } }
  }
  if (!acc.hit) return acc.llmAt ? { tokens: null, llmAt: acc.llmAt } : null;
  return {
    tokens: acc.hit.tokens, time: acc.hit.time, source: acc.hit.source,
    alias: acc.aliasStrict || acc.aliasLoose || null, llmAt: acc.llmAt,
  };
}

// wire 里最新一条带 time 的事件：判断“会话是否还在推进”，用于测量失效的报警决策。
const EVENT_PROBE_MAX = 128 * 1024;
function latestWireEvent(file, size) {
  let text;
  try { text = readRange(file, Math.max(0, size - EVENT_PROBE_MAX), size); } catch { return null; }
  if (!text) return null;
  const lines = text.split('\n');
  for (let i = lines.length - 1; i >= 0; i--) {
    const line = lines[i];
    if (!line || line.charCodeAt(0) !== 123) continue;
    try {
      const e = JSON.parse(line);
      const at = Number(e && e.time);
      if (e && typeof e.type === 'string' && Number.isFinite(at) && at > 0) return { at, type: e.type };
    } catch { /* 半行/坏行 */ }
  }
  return null;
}

const NEW_TAIL_MAX = 4 * 1024 * 1024;
const CACHE_OVERLAP = 8 * 1024;
const TAIL_PROBE_MAX = 256 * 1024;

// 测量会话上下文。
// sessionState 传入后使用/更新其中的 measure 缓存（由调用方在锁内写回）。
// 返回：tokens / limit / pct / limit_known / limit_source / model / measured_at / source /
//       stale / stale_ms / age_ms / fresh / wire_active / latest_event_at / 读取窗口 / 缓存命中与原因
// limit_known=false 时 pct=null，调用方不得按百分比告警。
// fresh=false（测量年龄超过 freshness_ms）时调用方不得把状态判成健康。
export function measureSession(sessionId, config = loadConfig(), sessionState = null) {
  const file = findWireFile(sessionId);
  if (!file) return null;

  let stat;
  try { stat = fs.statSync(file); } catch { return null; }
  const size = stat.size;
  const mtime = Number(stat.mtimeMs) || null;
  const now = Date.now();

  // 缓存必须绑定 session_id + wire 路径；路径变了、会话不符、文件被截断都重扫，禁止跨会话复用旧值。
  const raw = sessionState && sessionState.measure && typeof sessionState.measure === 'object'
    ? sessionState.measure : null;
  let cache = null;
  let cacheReason = null;
  if (raw) {
    if (raw.file !== file) cacheReason = 'wire-changed';
    else if (raw.session_id && raw.session_id !== sessionId) cacheReason = 'session-mismatch';
    else if (!Number.isFinite(Number(raw.size)) || size < Number(raw.size)) cacheReason = 'wire-truncated';
    else cache = raw;
  }

  let measured = null;
  const readWindows = [];
  let missReason = null;
  let llmAt = 0;   // 本段里最新的 LLM 推进事件时间（判断“在推进却没有测量”）

  function take(scan) {
    if (!scan) return null;
    if (Number(scan.llmAt) > llmAt) llmAt = Number(scan.llmAt);
    return scan.tokens ? scan : null;
  }

  if (cache) {
    const child = Math.max(0, Number(cache.size) || 0);
    const newBytes = size - child;
    if (newBytes <= NEW_TAIL_MAX) {
      // 增量：只读上次见过之后的新数据，并往前带一小段重叠，防止半行被跳过。
      const from = Math.max(0, child - CACHE_OVERLAP);
      readWindows.push([from, size]);
      measured = take(scanForward(file, from, size));
      if (!measured) missReason = 'no-new-token-event';
    } else {
      // 新数据超过 4MB：同时看“新数据头部 1MB”和“文件尾部 4MB”，
      // 避免把紧跟在测量之后、又被大工具输出推远的 token 事件漏掉。
      const headFrom = Math.max(0, child - CACHE_OVERLAP);
      const headTo = Math.min(size, child + 1024 * 1024);
      const tailFrom = Math.max(0, size - NEW_TAIL_MAX);
      readWindows.push([headFrom, headTo], [tailFrom, size]);
      const tail = take(scanForward(file, tailFrom, size));
      const head = take(scanForward(file, headFrom, headTo));
      measured = tail || head;
      if (!measured) missReason = 'delta-overflow';
    }
    if (!measured && cache.last_tokens) {
      // 增量没命中：先探尾，看是否已有比缓存更新的 token 事件（大增量头尾都没覆盖到的情形）。
      const probe = take(scanBackward(file, size, TAIL_PROBE_MAX, 150));
      if (probe && Number(probe.time || 0) > Number(cache.last_time || 0)) {
        readWindows.push([Math.max(0, size - TAIL_PROBE_MAX), size]);
        measured = probe;
      } else {
        measured = {
          tokens: cache.last_tokens, time: cache.last_time || null,
          alias: cache.last_alias || null, source: cache.last_source || null, fromCache: true,
        };
        missReason = missReason || 'no-new-token-event';
      }
    }
    if (measured && !measured.fromCache && cache.last_tokens) {
      // 重叠区会把上一次的事件再读一遍：只有时间戳更新才算新测量，否则沿用缓存并标记 fromCache。
      const notNewer = (measured.time && cache.last_time)
        ? Number(measured.time) <= Number(cache.last_time)
        : measured.tokens === cache.last_tokens;
      if (notNewer) {
        measured = {
          tokens: cache.last_tokens, time: cache.last_time || null,
          alias: cache.last_alias || null, source: cache.last_source || null, fromCache: true,
        };
        missReason = 'overlap-older-event';
      }
    }
  } else {
    readWindows.push([Math.max(0, size - NEW_TAIL_MAX), size]);
    measured = take(scanBackward(file, size));
    if (!measured) missReason = 'no-token-event';
  }

  if (!measured || !measured.tokens) return null;

  const tokens = measured.tokens;
  const alias = measured.alias || (cache && cache.last_alias) || null;

  let resolved;
  if (Number(config.model_limit) > 0) {
    resolved = resolveModelLimit(alias, config);
  } else if (alias && cache && cache.last_alias === alias && cache.last_limit_known && cache.last_limit) {
    resolved = { limit: cache.last_limit, source: cache.last_limit_source, known: true };
  } else {
    resolved = resolveModelLimit(alias, config);
  }

  const known = !!resolved.known;
  const pct = known ? Math.round((tokens / resolved.limit) * 1000) / 10 : null;
  const measuredAt = Number(measured.time) || (cache && Number(cache.last_time)) || null;
  const ageMs = measuredAt ? Math.max(0, now - measuredAt) : null;
  const fromCache = !!measured.fromCache;

  const freshWindow = Number(config.freshness_ms) > 0 ? Number(config.freshness_ms) : DEFAULT_CONFIG.freshness_ms;
  const fresh = ageMs != null && ageMs <= freshWindow;
  // stale 的含义是“这个数字不能当现值用”：要么复用了缓存、要么已超过新鲜时限。
  const stale = fromCache || !fresh;

  const latest = latestWireEvent(file, size);
  const activeWindow = Number(config.wire_active_ms) > 0 ? Number(config.wire_active_ms) : DEFAULT_CONFIG.wire_active_ms;
  const wireAt = Math.max(Number(mtime) || 0, Number(latest && latest.at) || 0);
  const wireActive = !!wireAt && (now - wireAt) <= activeWindow;

  // 会话是否“在推进却拿不到新测量”：wire 有新事件，且其中最新的 LLM 推进事件
  // （usage.record / turn_recorded / turn.ended）比我们的测量还新出整整一个新鲜度窗口。
  // 只是用户没说话、会话空闲时，两者时间接近或同为旧值，不会触发。
  const prevLlm = Number((measured && measured.llmAt) || 0) || Number(cache && cache.last_llm_at) || 0;
  const newestLlm = Math.max(llmAt || 0, prevLlm);
  const lagTolerance = freshWindow;
  const measurementBehind = ageMs != null && newestLlm > 0 && newestLlm > (measuredAt || 0) + lagTolerance;
  const sessionBusy = wireActive && measurementBehind;

  const source = measured.source || (cache && cache.last_source) || 'unknown';
  const reason = fromCache
    ? `沿用缓存测量（${missReason || 'no-new-token-event'}；年龄 ${Math.round((ageMs || 0) / 1000)}s；`
      + `${fresh ? '未超时限' : '已超 ' + Math.round(freshWindow / 1000) + 's 时限，不得判健康'}）`
    : `新事件 ${source}（时间 ${measuredAt ? new Date(measuredAt).toISOString() : '未知'}）`;

  return {
    tokens,
    limit: resolved.limit,
    pct,
    limit_known: known,
    limit_source: resolved.source,
    measured_at: measuredAt,
    model: alias,
    source,
    stale,
    from_cache: fromCache,
    stale_ms: stale ? Math.max(0, ageMs || 0) : 0,
    age_ms: ageMs,
    fresh,
    fresh_window_ms: freshWindow,
    latest_event_at: latest ? latest.at : null,
    latest_event_type: latest ? latest.type : null,
    latest_llm_at: newestLlm || null,
    measurement_behind: measurementBehind,
    session_busy: sessionBusy,
    wire_mtime: mtime,
    wire_size: size,
    wire_active: wireActive,
    read_windows: readWindows,
    delta_bytes: cache ? Math.max(0, size - (Number(cache.size) || 0)) : size,
    cache_hit: !!cache,
    cache_invalid_reason: cacheReason,
    miss_reason: missReason,
    reason,
    cache: {
      session_id: sessionId,
      file,
      size,
      last_tokens: tokens,
      last_time: measuredAt,
      last_alias: alias,
      last_source: source,
      last_limit: resolved.limit,
      last_limit_source: resolved.source,
      last_limit_known: known,
      last_llm_at: newestLlm || 0,
      updated_at: now,
    },
  };
}

// ---------- 目标身份：会话默认独立，接力显式继承 ----------

export function defaultGoalId(sessionId) {
  return `goal_${String(sessionId || '').trim()}`;
}

export function defaultGoalArchive(projectRoot, goalId) {
  const id = String(goalId || '').trim();
  if (!id) throw new Error('分配目标档案前必须有 goal_id。');
  const slug = id.normalize('NFKD')
    .replace(/[^A-Za-z0-9._-]+/g, '-')
    .replace(/^[-.]+|[-.]+$/g, '')
    .slice(0, 64) || 'goal';
  const digest = createHash('sha256').update(id, 'utf8').digest('hex').slice(0, 12);
  return path.join(path.resolve(projectRoot), PROJECT_META_DIR, 'goals', `${slug}-${digest}.md`);
}

export function newHandoffId() {
  return `h_${Date.now()}_${process.pid}_${randomUUID().slice(0, 8)}`;
}

export function goalForSession(state, sessionId) {
  const sess = state.sessions[sessionId] || null;
  const id = (sess && sess.goal_id) || defaultGoalId(sessionId);
  const stored = state.goals && state.goals[id] ? state.goals[id] : {};
  const root = stored.project_root || (sess && sess.cwd) || null;
  return {
    ...stored,
    id,
    title: (sess && sess.goal_title) || stored.title || null,
    objective: (sess && sess.goal_objective) || stored.objective || null,
    archive_path: (sess && sess.goal_archive) || stored.archive_path
      || (root ? defaultGoalArchive(root, id) : null),
  };
}

export function resolveGoalArchive(projectRoot, value, goalId = null) {
  const root = path.resolve(projectRoot);
  if (!value) return goalId ? defaultGoalArchive(root, goalId) : path.join(root, ARCHIVE_FILENAME);
  const resolved = path.isAbsolute(String(value)) ? path.resolve(String(value)) : path.resolve(root, String(value));
  const rel = path.relative(root, resolved);
  if (!rel || rel.startsWith('..') || path.isAbsolute(rel)) {
    throw new Error(`目标档案必须位于项目目录内且不能等于项目根：${resolved}`);
  }
  if (path.extname(resolved).toLowerCase() !== '.md') {
    throw new Error(`目标档案必须是 Markdown 文件：${resolved}`);
  }
  return resolved;
}

export function canMigrateGoalToNestedRoot(state, { id, projectRoot, sessionId, automatic = false }) {
  const goalId = String(id || '').trim();
  const prev = state.goals && state.goals[goalId];
  const sess = state.sessions && state.sessions[sessionId];
  if (!prev || !prev.project_root || !projectRoot || !sess) return false;
  const from = path.resolve(prev.project_root);
  const to = path.resolve(projectRoot);
  if (path.relative(from, to) === '' || !pathWithin(from, to)) return false;
  const hasProjectMarker = fs.existsSync(path.join(to, ARCHIVE_FILENAME))
    || fs.existsSync(path.join(to, RELAY_ENABLED_MARKER));
  if (!hasProjectMarker) return false;
  const bound = sess.goal_id === goalId || (!sess.goal_id && goalId === defaultGoalId(sessionId));
  if (!bound) return false;
  if (!automatic) return true;
  if (goalId !== defaultGoalId(sessionId)) return false;
  return !Object.entries(state.sessions || {}).some(([otherId, other]) => otherId !== sessionId
    && other && other.goal_id === goalId && other.status === 'active');
}

export function upsertGoal(state, { id, projectRoot, sessionId, title = null, objective = null, archivePath = null, allowNestedRootMigration = false }) {
  const goalId = String(id || '').trim();
  if (!goalId || goalId.length > 180 || /[\r\n]/.test(goalId)) throw new Error('goal_id 不能为空、换行或超过 180 字符。');
  if (!state.goals || typeof state.goals !== 'object') state.goals = {};
  const root = path.resolve(projectRoot);
  const prev = state.goals[goalId] || {};
  const normalizeRoot = p => {
    let v = path.resolve(p).replace(/[\\/]+/g, '/').replace(/\/$/, '');
    if (process.platform === 'win32') v = v.toLowerCase();
    return v;
  };
  if (prev.project_root && normalizeRoot(prev.project_root) !== normalizeRoot(root)) {
    const nestedMigration = allowNestedRootMigration
      && canMigrateGoalToNestedRoot(state, { id: goalId, projectRoot: root, sessionId });
    if (!nestedMigration) {
      throw new Error(`目标 ${goalId} 已属于另一个项目目录（${prev.project_root}），拒绝跨项目串接。`);
    }
  }
  const now = Date.now();
  const goal = state.goals[goalId] = {
    ...prev,
    id: goalId,
    project_root: root,
    title: String(title || prev.title || '').trim() || null,
    objective: String(objective || prev.objective || '').trim() || null,
    archive_path: resolveGoalArchive(root, archivePath || prev.archive_path || null, goalId),
    created_at: prev.created_at || now,
    updated_at: now,
    last_session_id: sessionId || prev.last_session_id || null,
    status: prev.status === 'closed' ? 'closed' : 'active',
  };
  if (sessionId && state.sessions[sessionId]) {
    const sess = state.sessions[sessionId];
    sess.goal_id = goalId;
    sess.goal_title = goal.title;
    sess.goal_objective = goal.objective;
    sess.goal_archive = goal.archive_path;
  }
  return goal;
}

// ---------- 会话注册与提醒状态 ----------

// 监视目标接管策略（多窗口不再互相抢占）：
// - 已交班（handed_off）/已结束（ended）的窗口不接管；但用户在旧窗口再次发消息即视为复活（恢复 active）；
// - 心跳（heartbeat）只续 last_seen，绝不抢监视目标；
// - 用户在某个窗口发消息（user-prompt-submit）时，该窗口接管；
// - 其余事件仅当当前目标不存在/已交班/超过 5 分钟无事件时才接管。
// cwd 可信度：只有磁盘 state.json（disk）或服务端 metadata（server）才写入 sess.cwd；
// 钩子事件里的 cwd 只作为 cwd_hint 存档，绝不当作项目目录。
export function registerSession(state, sessionId, cwd, channel = 'unknown', cwdSource = 'payload') {
  if (!sessionId) return state;
  const now = Date.now();
  let sess = state.sessions[sessionId];
  const isNew = !sess;
  if (!sess) {
    sess = state.sessions[sessionId] = {
      cwd: null,
      cwd_source: null,
      cwd_hint: null,
      first_seen: now,
      last_seen: now,
      status: 'active',
      alerts: DEFAULTS.alerts(),
      measure: null,
      id_announced: false,
      skip_until: 0,
      skip_reason: null,
      ended_at: null,
      subagents: {},
      subagent_last_seen: 0,
    };
  }
  sess.last_seen = now;

  if (cwd && (cwdSource === 'disk' || cwdSource === 'server')) {
    sess.cwd = cwd;
    sess.cwd_source = cwdSource;
  } else if (cwd && !sess.cwd_hint) {
    sess.cwd_hint = cwd;
  }

  if (channel === 'user-prompt-submit' && (sess.status === 'handed_off' || sess.status === 'ended')) {
    sess.status = 'active';
    sess.alerts = DEFAULTS.alerts();
    sess.id_announced = false;
    sess.skip_until = 0;
    sess.skip_reason = null;
    sess.ended_at = null;
  }

  const linked = [...state.handoffs].reverse().find(h => h && h.to === sessionId && h.goal_id);
  const goalId = sess.goal_id || (linked && linked.goal_id) || defaultGoalId(sessionId);
  const goalTitle = sess.goal_title || (linked && linked.goal_title) || null;
  const goalObjective = sess.goal_objective || (linked && linked.goal_objective) || null;
  const projectRoot = sess.cwd ? (findProjectRoot(sess.cwd) || sess.cwd) : null;
  const legacyArchive = !isNew && !sess.goal_id && !linked && projectRoot
    && fs.existsSync(path.join(projectRoot, ARCHIVE_FILENAME))
    ? path.join(projectRoot, ARCHIVE_FILENAME)
    : null;
  let goalArchive = sess.goal_archive || (linked && linked.goal_archive) || legacyArchive;
  const nestedMigration = canMigrateGoalToNestedRoot(state, { id: goalId, projectRoot, sessionId, automatic: true });
  if (nestedMigration && (!goalArchive || !pathWithin(projectRoot, goalArchive))) {
    const localArchive = path.join(projectRoot, ARCHIVE_FILENAME);
    goalArchive = fs.existsSync(localArchive) ? localArchive : defaultGoalArchive(projectRoot, goalId);
  }
  if (sess.cwd && (sess.cwd_source === 'disk' || sess.cwd_source === 'server')) {
    upsertGoal(state, {
      id: goalId,
      projectRoot,
      sessionId,
      title: goalTitle,
      objective: goalObjective,
      archivePath: goalArchive,
      allowNestedRootMigration: nestedMigration,
    });
  } else {
    sess.goal_id = goalId;
    sess.goal_title = goalTitle;
    sess.goal_objective = goalObjective;
    sess.goal_archive = goalArchive;
  }

  // 2.4：子代理生命周期不抢监视目标（后台子代理不该把 current 切到别的窗口）
  const passiveChannel = channel === 'heartbeat' || channel === 'subagent-start' || channel === 'subagent-stop';
  if (sess.status === 'active' && sessionId !== state.current && !passiveChannel) {
    const cur = state.current ? state.sessions[state.current] : null;
    const curGone = !cur || cur.status !== 'active' || now - (cur.last_seen || 0) > CURRENT_STALE_MS;
    if (curGone || channel === 'user-prompt-submit') state.current = sessionId;
  }
  return state;
}

export function getCurrentSession(state) {
  if (!state.current) return null;
  return state.sessions[state.current] ? { id: state.current, ...state.sessions[state.current] } : null;
}

// ---------- 新窗口启动（cli 模式；默认走下方 api 段静默建会话） ----------

const psQuote = s => "'" + String(s).replace(/'/g, "''") + "'";

export function findKimiExe() {
  const local = path.join(HOME, 'bin', 'kimi.exe');
  try { if (fs.statSync(local).isFile()) return local; } catch { /* 继续找 */ }
  // where.exe 在中文 Windows 输出 GBK；改用 PowerShell 并强制 UTF-8
  try {
    const ps = '[Console]::OutputEncoding=[Text.Encoding]::UTF8; '
      + '(Get-Command kimi -ErrorAction SilentlyContinue | Select-Object -First 1).Source';
    const r = spawnSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', ps], { encoding: 'utf8', timeout: 8000 });
    const found = (r.stdout || '').split(/\r?\n/).map(s => s.trim()).find(s => s && fs.existsSync(s));
    if (found) return found;
  } catch { /* 忽略 */ }
  return 'kimi';
}

// 【cli 模式 · TUI 环境 fallback】用 PowerShell Start-Process 起独立控制台窗口运行 kimi。
// 仅 Windows；其他平台明确失败，避免静默开错目录。
export function launchKimiWindow(cwd) {
  if (process.platform !== 'win32') {
    return { ok: false, error: 'cli 模式目前仅支持 Windows；请改用 launch="api" 或 launch="none"。', cwd };
  }
  if (!cwd || !path.isAbsolute(cwd)) {
    return { ok: false, error: `拒绝启动：项目目录不是绝对路径（${cwd || '空'}）`, cwd };
  }
  let isDir = false;
  try { isDir = fs.statSync(cwd).isDirectory(); } catch { /* 忽略 */ }
  if (!isDir) return { ok: false, error: `拒绝启动：项目目录不存在（${cwd}）`, cwd };

  const kimi = findKimiExe();
  const ps = 'Start-Process -FilePath cmd.exe '
    + `-ArgumentList '/k',${psQuote('"' + kimi + '"')} `
    + `-WorkingDirectory ${psQuote(cwd)}`;
  try {
    const r = spawnSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', ps], { encoding: 'utf8', timeout: 15000 });
    if (r.status === 0) {
      log('launchKimiWindow ok:', kimi, 'cwd=', cwd);
      return { ok: true, kimi, cwd };
    }
    const err = (r.stderr || '').trim() || (r.error && r.error.message) || `PowerShell 退出码 ${r.status}`;
    log('launchKimiWindow failed:', err);
    return { ok: false, error: err, kimi, cwd };
  } catch (err) {
    log('launchKimiWindow failed:', err.message);
    return { ok: false, error: err.message, kimi, cwd };
  }
}

// ---------- 本地 API：实例发现 / 鉴权 / 会话创建 ----------

// 只返回 120 秒内有心跳的实例，按新→旧排序；避免选中已崩溃实例的残留 JSON。
export function findServerInstances() {
  let names;
  try { names = fs.readdirSync(INSTANCES_DIR); } catch { return []; }
  const now = Date.now();
  const list = [];
  for (const n of names) {
    if (!n.endsWith('.json')) continue;
    const d = loadJson(path.join(INSTANCES_DIR, n), null);
    if (!d || !d.port) continue;
    const hb = Number(d.heartbeat_at) || 0;
    if (!hb || now - hb > 120000) continue;
    list.push({
      host: d.host || '127.0.0.1',
      port: Number(d.port) || 0,
      heartbeat_at: hb,
      server_id: d.server_id || null,
    });
  }
  list.sort((a, b) => b.heartbeat_at - a.heartbeat_at);
  return list;
}

export function findServerInstance() {
  return findServerInstances()[0] || null;
}

export function readServerToken() {
  try {
    const t = fs.readFileSync(TOKEN_FILE, 'utf8').trim();
    return t || null;
  } catch { return null; }
}

function apiHttp(instance, token, method, apiPath, body = null, timeoutMs = 6000) {
  return new Promise((resolve, reject) => {
    const payload = body == null ? null : Buffer.from(JSON.stringify(body), 'utf8');
    const req = http.request({
      host: instance.host,
      port: instance.port,
      method,
      path: apiPath,
      headers: payload
        ? { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json', 'Content-Length': payload.length }
        : { Authorization: `Bearer ${token}` },
    }, res => {
      const chunks = [];
      res.on('data', c => chunks.push(c));
      res.on('end', () => {
        const text = Buffer.concat(chunks).toString('utf8');
        let json = null;
        try { json = JSON.parse(text); } catch { /* 保留原文用于报错 */ }
        resolve({ status: res.statusCode, json, text });
      });
    });
    req.on('error', reject);
    req.setTimeout(timeoutMs, () => req.destroy(new Error(`请求超时（${timeoutMs}ms）：${method} ${apiPath}`)));
    if (payload) req.write(payload);
    req.end();
  });
}

// 调本地 API 并拆信封：{code,data} → data；code!==0 抛错（带 apiCode）。
// tryAll=true 时在多个实例间尝试（GET 安全；POST 请传 false，避免响应丢失后重复创建）。
export async function apiCall(method, apiPath, body = null, { timeoutMs = null, tryAll = true, instance = null } = {}) {
  const cfg = loadConfig();
  const timeout = timeoutMs == null ? cfg.api_timeout_ms : timeoutMs;
  const instances = instance ? [instance] : findServerInstances();
  if (!instances.length) {
    throw new Error('未发现运行中的 Kimi Code 本地服务（~/.kimi-code/server/instances 无新鲜心跳）。'
      + 'api 模式需要 Kimi Code 桌面客户端（或带本地服务的环境）在运行；'
      + '纯 TUI 环境请在 ~/.kimi-code/lighthouse/config.json 里设 "launch": "cli"。');
  }
  const token = readServerToken();
  if (!token) throw new Error(`缺少鉴权文件 ${TOKEN_FILE}，无法调用本地 API。`);

  let lastErr = null;
  for (const inst of instances) {
    try {
      const r = await apiHttp(inst, token, method, apiPath, body, timeout);
      const j = r.json;
      const status = Number(r.status) || 0;
      if (status < 200 || status >= 300) {
        const message = (j && (j.msg || j.message || j.error)) || (r.text || '').slice(0, 200) || `HTTP ${status}`;
        const err = new Error(`本地 API HTTP ${status}：${message}`);
        err.httpStatus = status;
        if (j && j.code != null) err.apiCode = j.code;
        if (tryAll && status === 404) { lastErr = err; continue; }
        throw err;
      }
      // 空 2xx 对 profile 等端点合法；prompt 端点还会自行要求明确接受证据。
      if (!(r.text || '').trim()) return null;
      if (!j || typeof j !== 'object' || Array.isArray(j)) {
        throw new Error(`本地 API 返回非 JSON 对象（HTTP ${r.status}）：${(r.text || '').slice(0, 200)}`);
      }
      if (j.code != null && j.code !== 0) {
        const err = new Error(`本地 API 错误 ${j.code}：${j.msg || '(无消息)'}`);
        err.apiCode = j.code;
        err.httpStatus = status;
        if (tryAll && (j.code === 404 || status === 404)) { lastErr = err; continue; }
        throw err;
      }
      if (j.data !== undefined && j.data !== null) return j.data;
      if (j.code === 0) return {};
      return j;
    } catch (err) {
      lastErr = err;
      if (!tryAll) throw err;
      if (err.apiCode != null && err.apiCode !== 404) throw err;
      if (err.httpStatus && err.httpStatus !== 404) throw err;
    }
  }
  throw lastErr || new Error('本地 API 调用失败');
}

export async function fetchSessionInfo(sessionId, opts = {}) {
  return apiCall('GET', `/api/v1/sessions/${encodeURIComponent(sessionId)}`, null, { tryAll: true, ...opts });
}

export function resolveEffectiveModel(sessionId, sessionInfo = null, sessionState = null) {
  const configured = sessionInfo && sessionInfo.agent_config && sessionInfo.agent_config.model;
  if (typeof configured === 'string' && configured.trim()) {
    return { model: configured.trim(), source: 'agent_config', warnings: [] };
  }
  const actual = readLatestSessionModel(sessionId);
  if (actual && actual.model) {
    return {
      model: actual.model,
      source: 'wire',
      evidence: { source: actual.source, time: actual.time },
      warnings: [`来源会话未暴露 agent_config.model；已按主 wire 最新模型证据 ${actual.model}（${actual.source}）建窗。`],
    };
  }
  return { model: null, source: 'unavailable', warnings: [] };
}

export async function preflightKimiSession({
  sessionId, sessionInfo = null, instance = null, sessionState = null,
}) {
  const pinned = instance || findServerInstance();
  if (!pinned) {
    return {
      ok: false, stage: 'preflight', outcome: 'not_created',
      error: '未发现运行中的 Kimi Code 本地服务（无新鲜实例心跳）；api 模式已拒绝启动。',
    };
  }
  let info = sessionInfo;
  try {
    if (!info) info = await fetchSessionInfo(sessionId, { instance: pinned, tryAll: false });
  } catch (err) {
    return { ok: false, stage: 'preflight', outcome: 'not_created', error: `读取会话信息失败：${err.message}` };
  }
  const effective = resolveEffectiveModel(sessionId, info, sessionState);
  if (!effective.model) {
    return {
      ok: false, stage: 'preflight', outcome: 'not_created',
      error: `旧会话 ${sessionId} 无法确定有效模型：agent_config.model 与 wire 实际模型均为空，拒绝裸跑新会话。`,
    };
  }
  return {
    ok: true, instance: pinned, sessionInfo: info,
    model: effective.model, model_source: effective.source, warnings: effective.warnings,
  };
}

// 服务端按 cwd 派生 workspace 时，优先发“原生格式”（Windows 反斜杠），
// 与 workspace root 完全一致；只有服务端明确拒绝原生格式时，才回退正斜杠。
export function normalizeCwdForApi(cwd) {
  if (typeof cwd !== 'string') return cwd;
  return process.platform === 'win32' ? cwd.replace(/\\/g, '/') : cwd;
}

// 创建接力会话（静默）：POST /sessions → 注册目标 → POST /profile → POST /prompts。
// 写请求结果不明时不盲目重试；新会话创建后立即登记，并把目标会话 ID 加进首条接力包。
export async function launchKimiSession({
  sessionId, cwd, handoffPrompt, sessionInfo = null, instance = null,
  onCreated = null, goalTitle = null, handoffId = null, preflight = null,
}) {
  const cfg = loadConfig();
  const prepared = preflight || await preflightKimiSession({ sessionId, sessionInfo, instance });
  if (!prepared.ok) return prepared;
  const pinned = prepared.instance;
  const info = prepared.sessionInfo;
  const model = prepared.model;

  const oldTitle = (info.title || '').trim();
  const oldBase = oldTitle.replace(/（接力 \d+）$/, '').trim();
  const requestedBase = String(goalTitle || '').trim().replace(/（接力 \d+）$/, '').trim();
  const m = oldTitle.match(/（接力 (\d+)）$/);
  const relayNo = m && (!requestedBase || requestedBase === oldBase) ? Number(m[1]) + 1 : 1;
  let base = requestedBase || oldBase;
  if (base.length > 36) base = base.slice(0, 36) + '…';
  if (!base) base = path.basename(cwd) || '未命名项目';
  const title = `${base}（接力 ${relayNo}）`;
  const warnings = [...(prepared.warnings || [])];

  let workspaceId = info.workspace_id || null;
  let wsNote = workspaceId ? '沿用旧会话 workspace' : '旧会话无 workspace，交服务端按 cwd 派生';
  if (workspaceId) {
    try {
      const list = await apiCall('GET', '/api/v1/workspaces', null, { instance: pinned, tryAll: false });
      const ids = new Set(((list && list.items) || []).map(w => w.id));
      if (!ids.has(workspaceId)) {
        wsNote = `旧 workspace ${workspaceId} 已不存在，改由服务端按 cwd 派生`;
        workspaceId = null;
      }
    } catch { /* 列表取不到就仍沿用，让创建请求本身兜底 */ }
  }

  const nativeCwd = path.resolve(cwd);
  const forwardCwd = normalizeCwdForApi(cwd);
  const cwdCandidates = forwardCwd === nativeCwd ? [nativeCwd] : [nativeCwd, forwardCwd];
  let cwdIndex = 0;
  const attempts = Math.max(1, Math.min(5, cfg.api_attempts)) + Math.max(0, cwdCandidates.length - 1);
  let currentId = null;
  let createdWs = null;
  let lastErr = null;
  let lastStage = 'preflight';
  let attempted = 0;

  for (let attempt = 1; attempt <= attempts; attempt++) {
    attempted = attempt;
    let stage = currentId ? 'profile' : 'create';
    try {
      if (!currentId) {
        stage = 'create';
        const body = { metadata: { cwd: cwdCandidates[cwdIndex] }, title };
        if (workspaceId) body.workspace_id = workspaceId;
        const created = await apiCall('POST', '/api/v1/sessions', body, { instance: pinned, tryAll: false });
        currentId = created && created.id;
        createdWs = (created && created.workspace_id) || null;
        if (!currentId) throw new Error(`创建会话响应缺少 id：${JSON.stringify(created).slice(0, 160)}`);
        if (onCreated) {
          stage = 'register';
          await onCreated({ sessionId: currentId, cwd, workspaceId: createdWs || workspaceId });
        }
      }

      stage = 'profile';
      const fullAgentConfig = { ...(info.agent_config || {}), model };
      try {
        await apiCall('POST', `/api/v1/sessions/${encodeURIComponent(currentId)}/profile`, { agent_config: fullAgentConfig }, { instance: pinned, tryAll: false });
      } catch (err) {
        const schemaMismatch = err.httpStatus === 400 || err.httpStatus === 422
          || err.apiCode === 400 || err.apiCode === 422
          || /agent_config|field|schema|不支持|字段/i.test(err.message || '');
        if (!schemaMismatch) throw err;
        await apiCall('POST', `/api/v1/sessions/${encodeURIComponent(currentId)}/profile`, { agent_config: { model } }, { instance: pinned, tryAll: false });
        warnings.push('完整 agent_config 被服务拒绝，已仅继承 model；权限模式等其他配置未确认继承。');
      }

      stage = 'prompt';
      const targetedPrompt = `${handoffPrompt}\n\n【本次交接投递凭证】\n目标会话ID（即本窗口 session_id）：${currentId}\n交接ID：${handoffId || '未分配'}\n本窗口必须沿用上方目标ID；如需查询，优先使用本窗口 session_id，避免同项目多窗口歧义。`;
      let pr = null;
      let promptErr = null;
      try {
        pr = await apiCall('POST', `/api/v1/sessions/${encodeURIComponent(currentId)}/prompts`, {
          content: [{ type: 'text', text: targetedPrompt }],
          model,
        }, { instance: pinned, tryAll: false });
        if (pr == null) throw new Error('prompts 返回空 2xx，没有接力包已接受的明确证据。');
      } catch (err) {
        promptErr = err;
        // 明确的 HTTP/API 拒绝不是“响应丢失”，不得再用状态查询洗成成功。
        if (err.httpStatus || err.apiCode != null) throw err;
        try {
          const st = await fetchSessionInfo(currentId, { instance: pinned, tryAll: false });
          const status = st && st.status;
          const last = st && (st.last_prompt || st.lastPrompt);
          const lastText = typeof last === 'string' ? last : (last ? JSON.stringify(last) : '');
          const exactPrompt = handoffId && lastText.includes(handoffId);
          if (status === 'running' || status === 'queued' || exactPrompt) {
            log('launchKimiSession prompt accepted after lost response:', currentId, status || 'exact handoff');
            pr = { status: status || 'running', recovered: true };
            promptErr = null;
          }
        } catch { /* 保持原错误 */ }
        if (promptErr) {
          promptErr.outcomeUnknown = true;
          throw promptErr;
        }
      }

      const status = pr && pr.status;
      if (status === 'failed' || status === 'error') {
        throw new Error(`prompts 返回失败状态：${JSON.stringify(pr).slice(0, 160)}`);
      }
      log('launchKimiSession ok:', currentId, title, 'model=', model, 'cwd=', cwd, '|', wsNote, '| recovered=', !!pr.recovered);
      return {
        ok: true,
        mode: 'api',
        session_id: currentId,
        title,
        workspace_id: createdWs || workspaceId,
        ws_note: wsNote,
        attempts: attempt,
        model,
        model_source: prepared.model_source,
        handoff_id: handoffId,
        final_prompt: targetedPrompt,
        warnings,
      };
    } catch (err) {
      lastErr = err;
      lastStage = stage;
      log(`launchKimiSession 第 ${attempt}/${attempts} 次失败（${stage}）：`, err.message);
      // 创建是否提交、prompt 是否已执行不明确时，重试会产生重复会话/重复生产，必须停下人工核实。
      if ((stage === 'create' && err.apiCode == null) || stage === 'prompt' || stage === 'register') break;
      const cwdMismatch = !currentId && (err.apiCode === 40001
        || /metadata\.cwd.*must equal workspace root/i.test(err.message || ''));
      let retryable = false;
      if (cwdMismatch && cwdIndex < cwdCandidates.length - 1) {
        cwdIndex += 1;
        createdWs = null;
        wsNote = `cwd 格式不被本地服务接受，回退为 ${cwdCandidates[cwdIndex].includes('\\') ? '原生反斜杠' : '正斜杠'}`;
        retryable = true;
      } else if (!currentId && err.apiCode === 40409 && workspaceId) {
        wsNote = '40409：workspace 派生失败，去掉 workspace_id 后重试';
        workspaceId = null;
        retryable = true;
      } else if (!currentId && workspaceId && (err.apiCode === 40410 || /workspace .* does not exist/i.test(err.message))) {
        wsNote = `workspace ${workspaceId} 无效，改由服务端按 cwd 派生`;
        workspaceId = null;
        retryable = true;
      } else if (stage === 'profile' && currentId) {
        retryable = true;
      }
      if (!retryable) break;
      if (attempt < attempts) await new Promise(resolve => setTimeout(resolve, 3000));
    }
  }
  const knownCreateRefusalCodes = new Set([400, 40001, 40409, 40410]);
  const explicitCreateRejection = !currentId && lastStage === 'create' && lastErr
    && ((lastErr.httpStatus >= 400 && lastErr.httpStatus < 500)
      || (lastErr.httpStatus == null && knownCreateRefusalCodes.has(Number(lastErr.apiCode))));
  return {
    ok: false,
    error: `接力启动在第 ${attempted} 次尝试后停止（fail-closed）：${lastErr && lastErr.message}`,
    partial_session_id: currentId,
    outcome: currentId ? 'needs_recovery' : (explicitCreateRejection ? 'not_created' : 'unknown'),
    warnings,
  };
}

// ---------- 剪贴板（跨平台） ----------

export function setClipboard(text, { clipCommand = 'clip.exe' } = {}) {
  try {
    if (process.platform === 'win32') {
      // clip.exe 接受 UTF-16LE；BOM 会成为剪贴板正文的 U+FEFF，不能写入。
      const buf = Buffer.from(text, 'utf16le');
      const r = spawnSync(clipCommand, [], { input: buf, timeout: 5000, windowsHide: true });
      if (r.status === 0) return true;
      log('setClipboard clip.exe failed: exit', r.status, (r.stderr || '').toString().trim());
      const ps = spawnSync('powershell.exe', [
        '-NoProfile', '-NonInteractive', '-STA', '-Command',
        '[Console]::InputEncoding=[Text.Encoding]::UTF8; $v=[Console]::In.ReadToEnd(); '
        + 'Add-Type -AssemblyName System.Windows.Forms; for($i=0;$i -lt 5;$i++){'
        + 'try{[System.Windows.Forms.Clipboard]::SetText($v); exit 0}catch{try{'
        + 'if([System.Windows.Forms.Clipboard]::GetText() -ceq $v){exit 0}}catch{} Start-Sleep -Milliseconds 100}} exit 1',
      ], { input: text, encoding: 'utf8', timeout: 8000, windowsHide: true });
      if (ps.status === 0) {
        log('setClipboard: PowerShell fallback succeeded');
        return true;
      }
      log('setClipboard PowerShell failed: exit', ps.status, (ps.stderr || '').toString().trim());
      return false;
    }
    if (process.platform === 'darwin') {
      const r = spawnSync('pbcopy', [], { input: text, encoding: 'utf8', timeout: 5000 });
      return r.status === 0;
    }
    for (const [cmd, args] of [['wl-copy', []], ['xclip', ['-selection', 'clipboard']]]) {
      try {
        const r = spawnSync(cmd, args, { input: text, encoding: 'utf8', timeout: 5000 });
        if (r.status === 0) return true;
      } catch { /* 试下一个 */ }
    }
    return false;
  } catch (err) {
    log('setClipboard failed:', err.message);
    return false;
  }
}

// ---------- 接力包：档案章节 / 能力清单 / 记录文件 ----------

export function ensureProjectMeta(cwd) {
  const meta = path.join(cwd, PROJECT_META_DIR);
  fs.mkdirSync(path.join(meta, 'relay'), { recursive: true });
  return meta;
}

export function findProjectRoot(cwd) {
  if (!cwd) return null;
  const start = path.resolve(cwd);
  let current = start;
  for (;;) {
    // 显式关闭仍可覆盖全局默认；旧项目的档案/enabled 只用于定位根目录。
    try { if (fs.statSync(path.join(current, RELAY_DISABLED_MARKER)).isFile()) return null; } catch { /* 忽略 */ }
    try { if (fs.statSync(path.join(current, ARCHIVE_FILENAME)).isFile()) return current; } catch { /* 忽略 */ }
    try { if (fs.statSync(path.join(current, RELAY_ENABLED_MARKER)).isFile()) return current; } catch { /* 忽略 */ }
    const parent = path.dirname(current);
    if (parent === current) return start;
    current = parent;
  }
}

export function pathWithin(parent, candidate) {
  const rel = path.relative(path.resolve(parent), path.resolve(candidate));
  return !rel || (rel !== '..' && !rel.startsWith(`..${path.sep}`) && !path.isAbsolute(rel));
}

export function projectExcluded(cwd, config = loadConfig()) {
  if (!cwd) return null;
  const target = path.resolve(cwd);
  return config.excluded_paths.find(p => pathWithin(p, target)) || null;
}

export function projectEnabled(cwd, config = loadConfig()) {
  return !!(cwd && findProjectRoot(cwd) && !projectExcluded(cwd, config));
}

export function readProjectArchive(cwd, archivePath = null) {
  const p = archivePath || path.join(findProjectRoot(cwd) || cwd, ARCHIVE_FILENAME);
  try { return { path: p, text: fs.readFileSync(p, 'utf8') }; } catch { return { path: p, text: null }; }
}

// ---- 体量测量（2.3.0）----
export function findBoardFile(cwd) {
  for (const rel of [path.join('00_项目状态', BOARD_FILENAME), BOARD_FILENAME]) {
    const p = path.join(cwd, rel);
    try { if (fs.statSync(p).isFile()) return p; } catch { /* 继续找 */ }
  }
  return null;
}

export function gradeSize(chars, budget) {
  if (chars <= budget.ok) return 'ok';
  if (chars <= budget.warn) return 'warn';
  return 'err';
}

function measureFile(p) {
  if (!p) return { path: null, exists: false, chars: 0, bytes: 0 };
  try {
    const t = fs.readFileSync(p, 'utf8');
    return { path: p, exists: true, chars: t.length, bytes: Buffer.byteLength(t, 'utf8') };
  } catch {
    return { path: p, exists: false, chars: 0, bytes: 0 };
  }
}

function sizeAdvice(m) {
  const tips = [];
  if (m.archive.grade !== 'ok') {
    tips.push(`接手必读 ${m.archive.chars} 字符（预算 ≤${m.archive.budget.ok}）：把「进度日志」较老的条目移入 ${HISTORY_LOG_FILENAME}，正文只留最近 5–6 条；`
      + '并删掉与看板重复的版本号/工作线（单一事实源）。');
  }
  if (m.board.grade !== 'ok') {
    tips.push(`进度看板 ${m.board.chars} 字符（预算 ≤${m.board.budget.ok}）：状态行不再复述技能/插件版本与工作线，改为"见接手必读"；`
      + '日志同样只留最近几条。');
  }
  if (m.relay.grade !== 'ok') {
    tips.push(`接力包 ${m.relay.chars} 字符（预算 ≤${m.relay.budget.ok}）：细节写进档案或单独的任务文件，交接词只留结论、路径、禁止事项。`);
  }
  return tips;
}

export function measureArchive(cwd, handoffPrompt = '', archivePath = null) {
  const archive = measureFile(archivePath || path.join(findProjectRoot(cwd) || cwd, ARCHIVE_FILENAME));
  const board = measureFile(findBoardFile(findProjectRoot(cwd) || cwd));
  const relayChars = String(handoffPrompt || '').length;
  const out = {
    archive: { ...archive, budget: SIZE_BUDGETS.archive, grade: gradeSize(archive.chars, SIZE_BUDGETS.archive) },
    board: { ...board, budget: SIZE_BUDGETS.board, grade: gradeSize(board.chars, SIZE_BUDGETS.board) },
    relay: { chars: relayChars, budget: SIZE_BUDGETS.relay, grade: gradeSize(relayChars, SIZE_BUDGETS.relay) },
    total_chars: archive.chars + board.chars + relayChars,
  };
  out.verdict = ['archive', 'board', 'relay'].some(k => out[k].grade === 'err') ? 'err'
    : (['archive', 'board', 'relay'].some(k => out[k].grade === 'warn') ? 'warn' : 'ok');
  out.advice = sizeAdvice(out);
  return out;
}

export function rotateHistoryLog(cwd, archiveText) {
  // 把「进度日志」里超出最近 N 条的部分移入历史日志文件（纯函数式：返回新文本与归档条目）。
  const MAX_LIVE_ENTRIES = 6;
  if (!archiveText) return { text: archiveText, archived: [] };
  const lines = archiveText.split(/\r?\n/);
  let start = -1, level = 0;
  for (let i = 0; i < lines.length; i++) {
    const m = lines[i].match(/^(#{1,6})\s+(.*)$/);
    if (m && m[2].includes('进度日志')) { start = i; level = m[1].length; break; }
  }
  if (start < 0) return { text: archiveText, archived: [] };
  let end = lines.length;
  for (let i = start + 1; i < lines.length; i++) {
    const m = lines[i].match(/^(#{1,6})\s+/);
    if (m && m[1].length <= level) { end = i; break; }
  }
  const body = lines.slice(start + 1, end);
  const isEntry = (ln) => /^[-*]\s+/.test(ln) && !/^\s{2,}/.test(ln);
  const idx = [];
  for (let i = 0; i < body.length; i++) if (isEntry(body[i])) idx.push(i);
  if (idx.length <= MAX_LIVE_ENTRIES) return { text: archiveText, archived: [] };
  const cutFrom = idx[MAX_LIVE_ENTRIES];
  const kept = body.slice(0, cutFrom);
  const moved = body.slice(cutFrom);
  const next = [...lines.slice(0, start + 1), ...kept, ...lines.slice(end)];
  return { text: next.join('\n'), archived: moved.filter(l => l.trim()) };
}

// 按标题关键词抽取一个 Markdown 章节（到下一个同级/更高级标题为止）。
export function extractSection(md, keywords) {
  if (!md) return '';
  const lines = md.split(/\r?\n/);
  let start = -1, level = 0;
  for (let i = 0; i < lines.length; i++) {
    const m = lines[i].match(/^(#{1,6})\s+(.*)$/);
    if (!m) continue;
    if (keywords.some(k => m[2].includes(k))) { start = i; level = m[1].length; break; }
  }
  if (start < 0) return '';
  const out = [];
  for (let i = start + 1; i < lines.length; i++) {
    const m = lines[i].match(/^(#{1,6})\s+/);
    if (m && m[1].length <= level) break;
    out.push(lines[i]);
  }
  return out.join('\n').trim();
}

export function isPlaceholder(text) {
  if (!text) return true;
  const t = text.trim();
  if (!t) return true;
  if (/(待填|待补|待确认|待用户确认|TBD|TODO|⚠)/i.test(t)) return true;
  return t.split(/\r?\n/).some(line => {
    const colon = line.search(/[：:]/);
    const value = (colon >= 0 ? line.slice(colon + 1) : line)
      .replace(/^\s*[-*]\s*/, '').replace(/[`*_]/g, '').trim();
    return /^(未确认|未知|暂无|待定|未填写)[。！!\s]*$/i.test(value);
  });
}

export function readRelayContext(cwd, archivePath = null) {
  const { path: p, text } = readProjectArchive(cwd, archivePath);
  const capabilities = extractSection(text, ['所需能力', '能力清单', '插件 / Skill', '插件/Skill', '插件、Skill', 'MCP 清单']);
  const userDirectives = extractSection(text, ['用户长期指令', '长期指令', '阶段目标', '暂停条件', '交付节奏']);
  const nextSteps = extractSection(text, ['下一步', '进度快照']);
  const pending = extractSection(text, ['等待用户拍板', '待拍板']);
  // 工作线 / 接管意图（2.2.0）：档案可常驻声明，交班参数优先覆盖。
  // 注意：抽出来的是整节文字，必须按行取枚举值，否则整段说明会被当成 work_line。
  const workLineSection = extractSection(text, ['当前工作线', '本轮工作线', '工作线']);
  const handoffIntentSection = extractSection(text, ['接管意图', '复工意图']);
  const workLine = pickLabeledEnum(
    workLineSection,
    ['本轮工作线', '当前工作线', '工作线'],
    ['production', 'toolchain', 'maintenance', 'research', 'mixed'],
  );
  const handoffIntent = pickLabeledEnum(
    handoffIntentSection || workLineSection,
    ['接管意图', '复工意图'],
    ['continue', 'await_user', 'await_decision', 'closed'],
  );
  return {
    archive_path: p,
    archive_exists: !!text,
    capabilities,
    user_directives: userDirectives,
    next_steps: nextSteps,
    pending_decisions: pending,
    work_line: workLine,
    handoff_intent: handoffIntent,
    capabilities_missing: isPlaceholder(capabilities),
    user_directives_missing: isPlaceholder(userDirectives),
  };
}

export function normalizeRelayList(value) {
  if (!value) return '';
  if (Array.isArray(value)) {
    return value
      .map(v => String(v == null ? '' : v).trim())
      .filter(Boolean)
      .map(v => (v.startsWith('-') || v.startsWith('*') ? v : `- ${v}`))
      .join('\n');
  }
  return String(value).trim();
}

// 组装强制接力包：工作线 + 所需能力 + 用户长期指令 + 上一窗口交接 + 新窗口确认模板。
export function buildRelayPackage({
  cwd, handoffPrompt, sessionId, capabilities, userDirectives, archive,
  workLine, handoffIntent, changedScope, nextAction, doNot, config = loadConfig(),
  goal = null, handoffId = null,
}) {
  const caps = normalizeRelayList(capabilities)
    || (archive && !archive.capabilities_missing ? archive.capabilities : '');
  const dirs = normalizeRelayList(userDirectives)
    || (archive && !archive.user_directives_missing ? archive.user_directives : '');
  const nextSteps = (archive && archive.next_steps) || '';
  const pending = (archive && archive.pending_decisions) || '';

  // ---- 工作线与接管意图（2.2.0）：参数优先，档案兜底，缺省=unknown→保守 ----
  const wlRaw = (workLine && String(workLine).trim())
    || (archive && archive.work_line ? String(archive.work_line).trim() : '');
  const hiRaw = (handoffIntent && String(handoffIntent).trim())
    || (archive && archive.handoff_intent ? String(archive.handoff_intent).trim() : '');
  const wl = normalizeEnum(wlRaw, WORK_LINES);
  const hi = normalizeEnum(hiRaw, HANDOFF_INTENTS);
  const intentKnown = hi.known;
  const mustAwaitUser = wl.value !== 'production' || hi.value !== 'continue';
  const doNotText = normalizeRelayList(doNot);

  const warnings = [];
  if (!caps) warnings.push('缺少「本项目所需能力（插件 / Skill / MCP）」');
  if (!dirs) warnings.push('缺少「用户长期指令与阶段目标（含暂停/交付条件）」');
  if (!wl.known) warnings.push('未声明「工作线」（work_line：production/toolchain/maintenance/research/mixed），新窗口将按 await_user 保守处理');
  if (!intentKnown) warnings.push('未声明「接管意图」（handoff_intent：continue/await_user/await_decision/closed），新窗口将按 await_user 保守处理');
  const missing = !caps || !dirs;                 // 阻断项：能力/指令（沿用旧口径）
  const workLineMissing = !wl.known || !intentKnown;  // 默认只警告；配置 relay_require_work_line 可升级为阻断

  const workLineLine = wl.known
    ? `工作线：${wl.value}（${WORK_LINES[wl.value]}）`
    : `工作线：⚠ ${wl.value}（${WORK_LINES.unknown}）`;
  const intentLine = intentKnown
    ? `接管意图：${hi.value}（${HANDOFF_INTENTS[hi.value]}）`
    : `接管意图：⚠ ${hi.value}（${HANDOFF_INTENTS.unknown}）`;

  const block = [
    '【灯塔接力包 · 自动附加 · 新窗口必须逐项确认】',
    `项目目录：${cwd}`,
    `来源会话：${sessionId}`,
    ...(handoffId ? [`交接ID：${handoffId}`] : []),
    ...(goal ? [
      `目标ID：${goal.id}`,
      `目标名称：${goal.title || '⚠ 未命名（以来源会话标题为准）'}`,
      `目标说明：${goal.objective || '⚠ 未单独声明；以用户最新指令与交接词为准'}`,
      `目标档案：${goal.archive_path || defaultGoalArchive(cwd, goal.id)}`,
      '目标规则：同一目标的后续窗口必须沿用目标ID；同项目其他目标不得读取/改写本目标档案，除非用户明确授权。',
    ] : []),
    `生成时间：${new Date().toISOString()}`,
    '',
    '〇、本轮工作线与接管意图（最高优先，先读这一节再做任何事）',
    workLineLine,
    intentLine,
    ...(changedScope ? [`上一窗口改动的对象：${String(changedScope).trim()}`] : ['上一窗口改动的对象：⚠ 未声明（先看「五、上一窗口交接」再判断）']),
    ...(nextAction ? [`新窗口第一动作：${String(nextAction).trim()}`] : []),
    ...(doNotText ? ['禁止事项：', doNotText] : []),
    '',
    '复工判定（硬规则，与下文冲突时以本节为准）：',
    `- ${mustAwaitUser ? '本包判定＝**不得自行开工项目生产**' : '本包判定＝可按交接词的「下一步」继续项目生产'}。`,
    '- 工作线不是 production，或接管意图是 await_user / await_decision / closed → 新窗口只允许：①验签 ②汇报上一窗口改了什么 ③问用户「还有没有其他需求」；**禁止**写正文、炼句、建库、派写手、按「档案下一步」顺推。',
    '- 只有「工作线＝production 且 接管意图＝continue」才允许按下一节「五、上一窗口交接」的下一步开工。',
    '- 接管意图与档案「三、档案中的下一步」冲突时，以接管意图为准（档案是长期事实源，不是本次指令）。',
    '- 缺工作线/接管意图 = 按 await_user 处理（只汇报、不开工）。',
    '',
    '一、本项目所需能力（插件 / Skill / MCP；灯塔插件本身强制加载，不列）',
    caps || '⚠ 未记录：请先向用户确认本项目需要哪些插件 / Skill / MCP，并补录到【灯塔协议】接手必读.md 的「本项目所需能力」一节。',
    '',
    '二、用户长期指令与阶段目标（含完成到什么程度暂停、交付节奏、禁止事项）',
    dirs || '⚠ 未记录：请先向用户确认阶段性目标、完成标准、暂停/交付条件、禁止事项，并补录到【灯塔协议】接手必读.md 的「用户长期指令与阶段目标」一节。',
    '',
    ...(nextSteps ? ['三、档案中的下一步（供核对；与「〇」冲突时以「〇」为准）', nextSteps, ''] : []),
    ...(pending ? ['四、等待用户拍板的事项', pending, ''] : []),
    '五、上一窗口交接（模型撰写）',
    handoffPrompt,
    '',
    '【新窗口开工前必须在回复里逐项确认】',
    '0. **复工判定（先做这一条）**：读「〇、本轮工作线与接管意图」。若工作线不是 production，或接管意图是 await_user / await_decision / closed —— 只允许 ①验签 ②汇报上一窗口改了什么 ③问用户「还有没有其他需求」，**禁止执行项目生产**。缺这两项＝按 await_user 处理。',
    '1. 所需能力核对：逐项列出上述插件 / Skill / MCP，并确认已加载/可用；缺一项立即报告用户，不得默认。',
    '2. 用户长期指令复述：逐项复述阶段目标、完成到什么程度暂停、交付节奏、禁止事项；缺一项立即问用户，不得开工。',
    '3. 若以上各节标有「⚠ 未记录」，先向用户确认并补录档案，再继续。',
  ].join('\n');

  return {
    block,
    capabilities: caps,
    user_directives: dirs,
    work_line: wl.value,
    work_line_known: wl.known,
    handoff_intent: hi.value,
    handoff_intent_known: intentKnown,
    work_line_missing: workLineMissing,
    must_await_user: mustAwaitUser,
    warnings,
    missing,
  };
}

function atomicWrite(file, content) {
  const tmp = `${file}.tmp-${process.pid}-${Date.now()}`;
  fs.writeFileSync(tmp, content, 'utf8');
  try { fs.renameSync(tmp, file); }
  catch (err) { try { fs.unlinkSync(tmp); } catch { /* 忽略 */ } throw err; }
}

export function writeRelayRecord(cwd, { sourceSession, targetSession = null, handoffId = null, status = 'preparing', content, extra = '' }) {
  const dir = path.join(ensureProjectMeta(cwd), 'relay');
  const ts = new Date().toISOString().replace(/[:.]/g, '-');
  const file = path.join(dir, `${ts}-${String(sourceSession).slice(-8)}.md`);
  const header = [
    '<!-- 灯塔接力记录：由换窗助手生成；仅作审计，禁止新窗口执行本文件。 -->',
    `<!-- 来源会话：${sourceSession} -->`,
    `<!-- 目标会话：${targetSession || '尚未创建'} -->`,
    `<!-- 交接ID：${handoffId || '未分配'} -->`,
    `<!-- 交接状态：${status} -->`,
    `<!-- 生成时间：${new Date().toISOString()} -->`,
    '<!-- cli/none 模式只允许消费项目根的【灯塔协议】交接提示词.md；api 模式只执行首条已注入消息。 -->',
    '',
  ].join('\n');
  atomicWrite(file, header + (extra ? `${extra}\n\n` : '') + content + '\n');
  return file;
}

export function updateRelayRecord(file, { targetSession, status, error = null }) {
  let text = fs.readFileSync(file, 'utf8');
  if (targetSession !== undefined) {
    text = text.replace(/<!-- 目标会话：.* -->/, `<!-- 目标会话：${targetSession || '尚未创建'} -->`);
  }
  if (status) text = text.replace(/<!-- 交接状态：.* -->/, `<!-- 交接状态：${status} -->`);
  if (error) text = text.replace(/<!-- 交接状态：.* -->/, `<!-- 交接状态：${status || 'failed'}；错误：${String(error).replace(/-->/g, '—') } -->`);
  atomicWrite(file, text);
}

export function writeConsumeFile(cwd, { sourceSession, content, handoffId = null, goalId = null }) {
  const file = path.join(cwd, HANDOFF_FILENAME);
  const header = [
    '<!-- 灯塔协议交接文件：由换窗助手生成，供新窗口消费。 -->',
    `<!-- 生成时间：${new Date().toISOString()} ｜ 来源会话：${sourceSession} ｜ 目标目录：${cwd} -->`,
    `<!-- 交接ID：${handoffId || '未分配'} ｜ 目标ID：${goalId || '未分配'}；其他目标的窗口不得消费。 -->`,
    '',
  ].join('\n');
  atomicWrite(file, header + content + '\n');
  return file;
}

// 列出本机可用的 MCP / 插件 / Skill 名称（不读任何密钥值），供模型填「所需能力」。
export function listAvailableCapabilities(cwd) {
  const mcpServers = [];
  const plugins = [];
  const skills = [];

  const mcp = loadJson(MCP_CONFIG_FILE, null);
  if (mcp && mcp.mcpServers && typeof mcp.mcpServers === 'object') {
    for (const name of Object.keys(mcp.mcpServers)) {
      if (/lighthouse/i.test(name)) continue;
      mcpServers.push({ name, source: 'mcp.json' });
    }
  }

  const listDirs = (base) => {
    try {
      return fs.readdirSync(base, { withFileTypes: true }).filter(e => e.isDirectory()).map(e => e.name);
    } catch { return []; }
  };
  for (const name of listDirs(MANAGED_PLUGINS_DIR)) {
    if (/^lighthouse$/i.test(name)) continue;
    plugins.push({ name, source: 'managed' });
  }
  for (const name of listDirs(PLUGINS_DIR)) {
    if (name === 'managed' || /^lighthouse$/i.test(name)) continue;
    plugins.push({ name, source: 'plugins' });
  }

  const addSkills = (base, source) => {
    for (const name of listDirs(base)) {
      try {
        if (fs.statSync(path.join(base, name, 'SKILL.md')).isFile()) skills.push({ name, source });
      } catch { /* 不是技能目录 */ }
    }
  };
  addSkills(USER_SKILLS_DIR, 'user');
  addSkills(AGENTS_SKILLS_DIR, 'agents');
  if (cwd) {
    addSkills(path.join(cwd, '.kimi', 'skills'), 'project');
    addSkills(path.join(cwd, '.agents', 'skills'), 'project');
  }
  for (const plugin of listDirs(MANAGED_PLUGINS_DIR)) {
    if (/^lighthouse$/i.test(plugin)) continue;
    addSkills(path.join(MANAGED_PLUGINS_DIR, plugin, 'skills'), `plugin:${plugin}`);
  }

  return { mcp_servers: mcpServers, plugins, skills };
}
