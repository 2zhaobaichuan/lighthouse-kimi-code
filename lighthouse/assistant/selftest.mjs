// 灯塔协议 · 自检脚本（2.8.0，含嵌套项目交班事故与既往关键路径回归）
// 默认在临时 KIMI_CODE_HOME 里造夹具并回归全部关键路径，不碰真实状态。
// 用法：
//   node assistant/selftest.mjs          # 临时环境全量回归
//   node assistant/selftest.mjs --real   # 只读检查真实环境（不写状态）
//   node assistant/selftest.mjs --keep   # 失败/通过都保留临时目录，便于排查

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { spawn, spawnSync } from 'node:child_process';
import http from 'node:http';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const PLUGIN = path.dirname(HERE);
const MCP = path.join(HERE, 'mcp-server.mjs');
const HOOK = path.join(PLUGIN, 'hooks', 'context-guard.mjs');
const LIB_URL = pathToFileURL(path.join(HERE, 'lib.mjs')).href;

const REAL_HOME = process.env.KIMI_CODE_HOME || path.join(os.homedir(), '.kimi-code');
const args = new Set(process.argv.slice(2));
const realMode = args.has('--real');
const keep = args.has('--keep');

let pass = 0;
let fail = 0;
const failures = [];

function check(name, cond, detail = '') {
  if (cond) {
    pass++;
    console.log(`  PASS  ${name}${detail ? `  (${detail})` : ''}`);
  } else {
    fail++;
    failures.push(name);
    console.log(`  FAIL  ${name}${detail ? `  (${detail})` : ''}`);
  }
}

function section(title) {
  console.log(`\n== ${title} ==`);
}

// ---------------------------------------------------------------- 真实环境只读
if (realMode) {
  process.env.KIMI_CODE_HOME = REAL_HOME;
  process.env.LIGHTHOUSE_READ_ONLY = '1';
  const lib = await import(`${LIB_URL}?real=${Date.now()}`);
  const cfg = lib.loadConfig();
  const state = lib.loadState();
  section('真实环境只读检查');
  check('KIMI_CODE_HOME 可读', fs.existsSync(REAL_HOME), REAL_HOME);
  check('config.toml 可读', fs.existsSync(path.join(REAL_HOME, 'config.toml')));
  console.log('  config =', JSON.stringify(cfg));
  console.log('  state  =', path.join(REAL_HOME, 'lighthouse', 'state.json'),
    `sessions=${Object.keys(state.sessions).length}`, `handoffs=${state.handoffs.length}`);
  const cur = lib.getCurrentSession(state);
  if (cur) {
    const cwd = lib.resolveSessionCwd(cur.id);
    const m = lib.measureSession(cur.id, cfg, cur);
    console.log('  current=', cur.id, 'cwd=', cwd || '(未知)', 'status=', cur.status);
    console.log('  measured=', m ? JSON.stringify({ tokens: m.tokens, pct: m.pct, limit: m.limit, known: m.limit_known, model: m.model }) : null);
    check('当前会话可测量', !!m, m ? `${m.tokens} tokens` : '无 token 事件');
    check('当前会话 cwd 可解析', !!cwd, cwd || '');
    if (cwd) {
      const goal = lib.goalForSession(state, cur.id);
      const relay = lib.readRelayContext(cwd, goal.archive_path);
      console.log('  relay  =', JSON.stringify({
        archive: relay.archive_exists,
        capabilities_missing: relay.capabilities_missing,
        user_directives_missing: relay.user_directives_missing,
      }));
    }
  } else {
    console.log('  current = (无)');
  }
  const instances = lib.findServerInstances();
  console.log('  fresh server instances =', instances.length);
  let logSize = 0;
  try { logSize = fs.statSync(lib.LOG_FILE).size; } catch { /* 忽略 */ }
  console.log('  monitor.log size =', logSize);
  console.log(`\n结果：PASS ${pass} / FAIL ${fail}`);
  process.exit(fail ? 1 : 0);
}

// ---------------------------------------------------------------- 临时环境夹具
const tmpHome = fs.mkdtempSync(path.join(os.tmpdir(), 'lighthouse-selftest-'));
process.env.KIMI_CODE_HOME = tmpHome;
process.env.LIGHTHOUSE_NO_CLIPBOARD = '1';

const lib = await import(`${LIB_URL}?temp=${Date.now()}`);

const project = path.join(tmpHome, 'project');
const emptyProject = path.join(tmpHome, 'empty-project');
const uniqueProject = path.join(tmpHome, 'unique-project');
const sessionId = 'session_selftest';
const measureSession = 'session_measure';
const hookSession = 'session_hook';
const noGateSession = 'session_nogate';
const secondSession = 'session_two';
const uniqueSession = 'session_unique';

function mkSession(id, cwd, tokens = 60000) {
  const dir = path.join(tmpHome, 'sessions', 'wd_test', id, 'agents', 'main');
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, 'wire.jsonl'),
    JSON.stringify({ type: 'llm.request', modelAlias: 'test/model' }) + '\n'
    + JSON.stringify({ type: 'token_counting.measured', tokens, time: Date.now() }) + '\n',
    'utf8');
  fs.writeFileSync(path.join(tmpHome, 'sessions', 'wd_test', id, 'state.json'),
    JSON.stringify({ id, cwd, createdAt: Date.now(), updatedAt: Date.now() }), 'utf8');
  return path.join(dir, 'wire.jsonl');
}

function buildFixture() {
  fs.mkdirSync(path.join(tmpHome, 'lighthouse'), { recursive: true });
  fs.mkdirSync(path.join(tmpHome, 'sessions', 'wd_test'), { recursive: true });
  fs.mkdirSync(path.join(tmpHome, 'skills', 'test-skill'), { recursive: true });
  fs.writeFileSync(path.join(tmpHome, 'skills', 'test-skill', 'SKILL.md'), '# test skill\n', 'utf8');
  fs.mkdirSync(path.join(tmpHome, 'plugins', 'managed', 'test-plugin', 'skills', 'test-skill2'), { recursive: true });
  fs.writeFileSync(path.join(tmpHome, 'plugins', 'managed', 'test-plugin', 'skills', 'test-skill2', 'SKILL.md'), '# test skill 2\n', 'utf8');
  fs.writeFileSync(path.join(tmpHome, 'mcp.json'), JSON.stringify({
    mcpServers: {
      'test-mcp': { command: 'x' },
      'lighthouse-assistant': { command: 'node' },
    },
  }, null, 2), 'utf8');
  fs.writeFileSync(path.join(tmpHome, 'config.toml'), [
    'default_model = "test/model"',
    '',
    '[models."test/model"]',
    'model = "test/model"',
    'max_context_size = 100_000',
    '',
  ].join('\n'), 'utf8');
  fs.writeFileSync(path.join(tmpHome, 'lighthouse', 'config.json'), JSON.stringify({ launch: 'none' }, null, 2), 'utf8');

  fs.mkdirSync(path.join(project, '.lighthouse'), { recursive: true });
  fs.writeFileSync(path.join(project, '.lighthouse', 'enabled'), '', 'utf8');
  fs.writeFileSync(path.join(project, '【灯塔协议】接手必读.md'), [
    '# 测试项目档案',
    '',
    '## 七 本项目所需能力（插件 / Skill / MCP）',
    '- Skill: test-skill（测试用）',
    '- MCP: test-mcp（测试用）',
    '',
    '## 八 用户长期指令与阶段目标',
    '- 第一阶段：完成 A 后暂停，等用户确认',
    '- 交付节奏：每卷写完暂停',
    '- 禁止事项：不要擅自改设定',
    '',
    '## 四 进度快照',
    '### 下一步',
    '- 完成 B',
    '',
    '### 等待用户拍板',
    '- 是否继续 C',
    '',
  ].join('\n'), 'utf8');

  fs.mkdirSync(emptyProject, { recursive: true });
  fs.mkdirSync(uniqueProject, { recursive: true });

  const wire = mkSession(sessionId, project, 60000);
  const measureWire = mkSession(measureSession, project, 60000);
  mkSession(hookSession, project, 60000);
  mkSession(noGateSession, emptyProject, 60000);
  mkSession(secondSession, emptyProject, 60000);
  mkSession(uniqueSession, uniqueProject, 60000);

  const now = Date.now();
  const sess = (cwd) => ({
    cwd: null,
    cwd_source: null,
    cwd_hint: 'C:\\Program Files\\Kimi Code',
    first_seen: now,
    last_seen: now,
    status: 'active',
    alerts: lib.emptyAlerts(),
    measure: null,
    id_announced: false,
    skip_until: 0,
    skip_reason: null,
  });
  fs.writeFileSync(path.join(tmpHome, 'lighthouse', 'state.json'), JSON.stringify({
    version: 1,
    current: sessionId,
    sessions: {
      [sessionId]: sess(project),
      [measureSession]: sess(project),
      [hookSession]: sess(project),
      [noGateSession]: sess(emptyProject),
      [secondSession]: sess(emptyProject),
      [uniqueSession]: sess(uniqueProject),
    },
    handoffs: [],
  }, null, 2), 'utf8');

  return measureWire;
}

const mainWire = buildFixture();
// 模拟 2.5 之前已存在、尚无目标身份的会话：首次注册时保留其既有根档案。
lib.updateState(s => { lib.registerSession(s, sessionId, project, 'session-start', 'disk'); });

function mcpRun(requests, extraEnv = {}) {
  const input = requests.map(r => JSON.stringify(r)).join('\n') + '\n';
  const r = spawnSync(process.execPath, [MCP], {
    input,
    encoding: 'utf8',
    timeout: 30000,
    env: { ...process.env, KIMI_CODE_HOME: tmpHome, LIGHTHOUSE_NO_CLIPBOARD: '1', ...extraEnv },
  });
  const map = {};
  for (const line of (r.stdout || '').trim().split('\n')) {
    if (!line) continue;
    try {
      const m = JSON.parse(line);
      if (m.id !== undefined) map[m.id] = m;
    } catch { /* 忽略非 JSON */ }
  }
  return { map, stdout: r.stdout || '', stderr: r.stderr || '', status: r.status };
}

function toolResult(resp) {
  if (!resp) return { isError: true, text: 'no response', json: null };
  const text = resp.result && resp.result.content && resp.result.content[0] && resp.result.content[0].text;
  let json = null;
  try { json = JSON.parse(text); } catch { /* 错误文本 */ }
  return { isError: !!(resp.result && resp.result.isError), text: text || '', json };
}

function runHook(channel, payload) {
  const r = spawnSync(process.execPath, [HOOK, channel], {
    input: JSON.stringify(payload),
    encoding: 'utf8',
    timeout: 20000,
    env: { ...process.env, KIMI_CODE_HOME: tmpHome, LIGHTHOUSE_NO_CLIPBOARD: '1' },
  });
  return { status: r.status, stdout: r.stdout || '', stderr: r.stderr || '' };
}

// 2.4：在会话 wire 里写一条真实的 tool.call，模拟 agent 发起工具调用。
// 交班/暂停类工具会从 wire 反查调用者；selftest 必须像真实运行一样先落这条记录。
const SWITCH_TOOL = 'mcp__plugin-lighthouse_lighthouse-assistant__request_wi_7e90185c';
const DEFER_TOOL = 'mcp__plugin-lighthouse_lighthouse-assistant__defer_handoff';
const ADOPT_TOOL = 'mcp__plugin-lighthouse_lighthouse-assistant__adopt_handoff';

function appendToolCall(sessionId, { agent = 'main', name, args, time = Date.now() }) {
  const dir = path.join(tmpHome, 'sessions', 'wd_test', sessionId, 'agents', agent);
  fs.mkdirSync(dir, { recursive: true });
  const record = {
    type: 'context.append_loop_event',
    agentId: agent,
    event: {
      type: 'tool.call',
      uuid: `uuid_${Math.random().toString(36).slice(2)}`,
      turnId: '0',
      step: 1,
      toolCallId: `tool_${Math.random().toString(36).slice(2)}`,
      name,
      args,
    },
    time,
  };
  fs.appendFileSync(path.join(dir, 'wire.jsonl'), JSON.stringify(record) + '\n', 'utf8');
}

function recordSwitchCall(sessionId, args, agent = 'main', time = Date.now()) {
  appendToolCall(sessionId, { agent, name: SWITCH_TOOL, args, time });
}

function recordDeferCall(sessionId, args, agent = 'main', time = Date.now()) {
  appendToolCall(sessionId, { agent, name: DEFER_TOOL, args, time });
}

function recordAdoptCall(sessionId, args, agent = 'main', time = Date.now()) {
  appendToolCall(sessionId, { agent, name: ADOPT_TOOL, args, time });
}

function appendWireRecord(sessionId, agent, record) {
  const dir = path.join(tmpHome, 'sessions', 'wd_test', sessionId, 'agents', agent);
  fs.mkdirSync(dir, { recursive: true });
  fs.appendFileSync(path.join(dir, 'wire.jsonl'), JSON.stringify(record) + '\n', 'utf8');
}

function writeAgentLifecycle(sessionId, agentId, start, terminal = null) {
  const records = [{ type: 'agent.turn.started', time: start }];
  if (terminal === 'completed') {
    records.push({ type: 'agent.turn.ended', outcome: 'done', time: start + 1000 });
    records.push({ type: 'turn.ended', reason: 'completed', agentId, time: start + 1001 });
  } else if (terminal === 'cancelled') {
    records.push({ type: 'turn.cancel', reason: 'user_cancelled', agentId, time: start + 1000 });
    records.push({ type: 'agent.turn.ended', outcome: 'aborted', time: start + 1001 });
    records.push({ type: 'turn.ended', reason: 'cancelled', agentId, time: start + 1002 });
  } else if (terminal === 'error') {
    records.push({ type: 'agent.turn.ended', outcome: 'error', time: start + 1000 });
    records.push({ type: 'turn.ended', reason: 'error', agentId, time: start + 1001 });
  }
  const dir = path.join(tmpHome, 'sessions', 'wd_test', sessionId, 'agents', agentId);
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, 'wire.jsonl'), records.map(r => JSON.stringify(r)).join('\n') + '\n', 'utf8');
}

function recordAgentCall(sessionId, {
  agentId, time = Date.now(), background = false, status = 'completed', withResult = true,
} = {}) {
  const toolCallId = `tool_${Math.random().toString(36).slice(2)}`;
  appendWireRecord(sessionId, 'main', {
    type: 'context.append_loop_event', agentId: 'main', time,
    event: {
      type: 'tool.call', toolCallId, name: 'Agent',
      args: { subagent_type: 'coder', run_in_background: background },
    },
  });
  if (withResult) {
    appendWireRecord(sessionId, 'main', {
      type: 'context.append_loop_event', agentId: 'main', time: time + 1002,
      event: {
        type: 'tool.result', toolCallId,
        result: {
          output: `agent_id=${agentId || 'agent-unknown'}\nstatus=${status}`,
          isError: ['cancelled', 'error', 'failed'].includes(status),
        },
      },
    });
  }
  return toolCallId;
}

function contextStatus(sessionId) {
  const run = mcpRun([
    { jsonrpc: '2.0', id: 220, method: 'tools/call', params: { name: 'get_context_status', arguments: { session_id: sessionId } } },
  ]);
  return toolResult(run.map[220]);
}

// ---------------------------------------------------------------- 1. 配置 / 模型上限
section('1. 配置与模型上限');
{
  const cfg = lib.loadConfig();
  check('threshold 默认 0.5', cfg.threshold === 0.5, String(cfg.threshold));
  check('model_limit 默认 null（自动）', cfg.model_limit === null, String(cfg.model_limit));
  check('launch=none 被接受', cfg.launch === 'none', cfg.launch);
  check('分档提醒步长默认 5 个百分点', cfg.reminder_step_pct === 5, String(cfg.reminder_step_pct));
  const r = lib.resolveModelLimit('test/model', cfg);
  check('alias 精确匹配 -> 100000', r.known && r.limit === 100000, JSON.stringify(r));
  const unknown = lib.resolveModelLimit('no/such-model', cfg);
  check('未知 alias 不猜上限', unknown.known === false && unknown.limit === null, JSON.stringify(unknown));
  const cfg2 = { ...cfg, threshold: 50 };
  const libCfg2 = (() => {
    fs.writeFileSync(path.join(tmpHome, 'lighthouse', 'config.json'), JSON.stringify({ launch: 'none', threshold: 50 }), 'utf8');
    const c = lib.loadConfig();
    fs.writeFileSync(path.join(tmpHome, 'lighthouse', 'config.json'), JSON.stringify({ launch: 'none' }), 'utf8');
    return c;
  })();
  check('threshold=50 自动归一为 0.5', libCfg2.threshold === 0.5, String(libCfg2.threshold));
  void cfg2;
}

// ---------------------------------------------------------------- 2. 测量 / 增量缓存 / stale
section('2. 测量、增量缓存与 stale');
{
  const cfg = lib.loadConfig();
  const st = lib.loadState();
  const m1 = lib.measureSession(measureSession, cfg, st.sessions[measureSession]);
  check('首次测量 60000 tokens', !!m1 && m1.tokens === 60000, m1 ? String(m1.tokens) : 'null');
  check('60000/100000 = 60%', !!m1 && m1.pct === 60, m1 ? String(m1.pct) : 'null');
  check('limit_known=true', !!m1 && m1.limit_known === true);

  if (m1) {
    lib.updateState(s => { s.sessions[measureSession].measure = m1.cache; });
    fs.appendFileSync(mainWire, JSON.stringify({ type: 'token_counting.measured', tokens: 70000, time: Date.now() }) + '\n', 'utf8');
    const st2 = lib.loadState();
    const m2 = lib.measureSession(measureSession, cfg, st2.sessions[measureSession]);
    check('增量读到新测量 70000', !!m2 && m2.tokens === 70000 && !m2.stale, m2 ? `${m2.tokens} stale=${m2.stale}` : 'null');

    lib.updateState(s => { s.sessions[measureSession].measure = m2.cache; });
    fs.appendFileSync(mainWire, JSON.stringify({ type: 'tool.result', text: 'x'.repeat(1_200_000) }) + '\n', 'utf8');
    const st3 = lib.loadState();
    const m3 = lib.measureSession(measureSession, cfg, st3.sessions[measureSession]);
    check('大工具输出后返回上次值 + stale', !!m3 && m3.tokens === 70000 && m3.stale === true,
      m3 ? `${m3.tokens} stale=${m3.stale}` : 'null');

    lib.updateState(s => { s.sessions[measureSession].measure = m3.cache; });
    fs.appendFileSync(mainWire, JSON.stringify({ type: 'tool.result', text: 'a'.repeat(1_100_000) }) + '\n'
      + JSON.stringify({ type: 'token_counting.measured', tokens: 80000, time: Date.now() }) + '\n'
      + JSON.stringify({ type: 'tool.result', text: 'b'.repeat(4_500_000) }) + '\n', 'utf8');
    const st4 = lib.loadState();
    const m4 = lib.measureSession(measureSession, cfg, st4.sessions[measureSession]);
    check('超大增量头尾未命中时仍返回缓存 stale', !!m4 && m4.tokens === 70000 && m4.stale === true,
      m4 ? `${m4.tokens} stale=${m4.stale}` : 'null');
  }
}

// ---------------------------------------------------------------- 3. 接力包 / 能力清单
section('3. 接力包与能力清单');
{
  const cfg = lib.loadConfig();
  const relay = lib.readRelayContext(project);
  check('档案存在', relay.archive_exists === true);
  check('所需能力已识别', relay.capabilities.includes('test-skill') && !relay.capabilities_missing, relay.capabilities.split('\n')[0]);
  check('用户长期指令已识别', relay.user_directives.includes('第一阶段') && !relay.user_directives_missing);
  check('下一步已识别', relay.next_steps.includes('完成 B'));
  check('尚无目标身份的旧会话保留既有根档案', lib.goalForSession(lib.loadState(), sessionId).archive_path
    === path.join(project, lib.ARCHIVE_FILENAME));

  const pkg = lib.buildRelayPackage({
    cwd: project, handoffPrompt: '继续 B', sessionId, archive: relay, config: cfg,
  });
  check('接力包包含能力清单', pkg.block.includes('test-skill') && pkg.block.includes('test-mcp'));
  check('接力包包含用户长期指令', pkg.block.includes('第一阶段') && pkg.block.includes('每卷写完暂停'));
  check('完整接力包无缺失警告', pkg.missing === false, pkg.warnings.join('；'));

  const empty = lib.readRelayContext(emptyProject);
  const pkg2 = lib.buildRelayPackage({
    cwd: emptyProject, handoffPrompt: '继续', sessionId: noGateSession, archive: empty, config: cfg,
  });
  check('空档案 -> 两项阻断缺失 + 工作线警告',
    pkg2.missing === true && pkg2.work_line_missing === true && pkg2.warnings.length === 4,
    pkg2.warnings.join('；'));

  // 工作线与复工闸（2.2.0）
  const pkgTool = lib.buildRelayPackage({
    cwd: project, handoffPrompt: '技能改完了，等用户下一步', sessionId, archive: relay, config: cfg,
    workLine: 'toolchain', handoffIntent: 'await_user',
    changedScope: '技能本体，项目文件零改动',
    nextAction: '向用户汇报技能改进情况，并问还有没有其他需求',
    doNot: ['不得执行小说项目生产', '不得按档案下一步顺推'],
  });
  check('工作线 toolchain 渲染', pkgTool.block.includes('工作线：toolchain'), pkgTool.block.slice(0, 300));
  check('await_user 判定为不得开工',
    pkgTool.must_await_user === true && pkgTool.block.includes('不得自行开工项目生产'));
  check('changed_scope/next_action/do_not 渲染',
    pkgTool.block.includes('项目文件零改动') && pkgTool.block.includes('还有没有其他需求')
    && pkgTool.block.includes('不得执行小说项目生产'));

  const pkgProd = lib.buildRelayPackage({
    cwd: project, handoffPrompt: '继续写第 5 章', sessionId, archive: relay, config: cfg,
    workLine: 'production', handoffIntent: 'continue',
  });
  check('production+continue 可开工', pkgProd.must_await_user === false
    && pkgProd.block.includes('可按交接词的「下一步」继续项目生产'));

  const pkgUnknown = lib.buildRelayPackage({
    cwd: project, handoffPrompt: '继续', sessionId, archive: relay, config: cfg,
  });
  check('缺工作线 -> 保守 await_user', pkgUnknown.work_line_missing === true
    && pkgUnknown.must_await_user === true && pkgUnknown.block.includes('未声明'));

  const avail = lib.listAvailableCapabilities(project);
  check('MCP 清单含 test-mcp 且排除灯塔', avail.mcp_servers.some(x => x.name === 'test-mcp')
    && !avail.mcp_servers.some(x => /lighthouse/i.test(x.name)), JSON.stringify(avail.mcp_servers));
  check('Skill 清单含用户技能与插件技能', avail.skills.some(x => x.name === 'test-skill')
    && avail.skills.some(x => x.name === 'test-skill2'), JSON.stringify(avail.skills.map(x => x.name)));
  check('插件清单含 test-plugin', avail.plugins.some(x => x.name === 'test-plugin'));
}

// ---------------------------------------------------------------- 4. MCP 工具
section('4. MCP 工具（含错误路径）');
{
  const args6 = {
    session_id: sessionId, handoff_prompt: '继续 B', work_line: 'toolchain', handoff_intent: 'await_user',
    changed_scope: '技能本体，项目文件零改动', next_action: '汇报并问用户还有没有其他需求',
    do_not: ['不得执行小说项目生产'], dry_run: true,
  };
  const args7 = { session_id: noGateSession, handoff_prompt: '继续', dry_run: true };
  const args8 = { session_id: noGateSession, handoff_prompt: '继续', allow_missing_context: true, dry_run: true };
  const args9 = { session_id: secondSession, minutes: 5, reason: 'selftest' };
  // 2.4：交班/暂停类写操作要求「主会话刚刚发起的同名 tool.call」作为来源凭据
  recordSwitchCall(sessionId, args6);
  recordSwitchCall(noGateSession, args7);
  recordSwitchCall(noGateSession, args8);
  recordDeferCall(secondSession, args9);

  const reqs = [
    { jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: '2024-11-05', capabilities: {}, clientInfo: { name: 'selftest', version: '1' } } },
    { jsonrpc: '2.0', id: 2, method: 'tools/list', params: {} },
    { jsonrpc: '2.0', id: 3, method: 'tools/call', params: { name: 'get_context_status', arguments: { session_id: sessionId } } },
    { jsonrpc: '2.0', id: 4, method: 'tools/call', params: { name: 'get_context_status', arguments: { session_id: 'session_missing' } } },
    { jsonrpc: '2.0', id: 5, method: 'tools/call', params: { name: 'get_relay_context', arguments: { session_id: sessionId } } },
    { jsonrpc: '2.0', id: 6, method: 'tools/call', params: { name: 'request_window_switch', arguments: args6 } },
    { jsonrpc: '2.0', id: 7, method: 'tools/call', params: { name: 'request_window_switch', arguments: args7 } },
    { jsonrpc: '2.0', id: 8, method: 'tools/call', params: { name: 'request_window_switch', arguments: args8 } },
    { jsonrpc: '2.0', id: 9, method: 'tools/call', params: { name: 'defer_handoff', arguments: args9 } },
  ];
  const { map, stderr, status } = mcpRun(reqs);
  check('MCP 进程正常退出', status === 0, `exit=${status} ${stderr.slice(0, 120)}`);

  const init = map[1] && map[1].result && map[1].result.serverInfo;
  // 版本断言对照磁盘上的 kimi.plugin.json，避免每次升版都要手改测试。
  const pluginVersion = JSON.parse(fs.readFileSync(path.join(PLUGIN, 'kimi.plugin.json'), 'utf8')).version;
  check(`initialize 返回插件版本 ${pluginVersion}`, !!init && init.version === pluginVersion, JSON.stringify(init));
  const tools = map[2] && map[2].result && map[2].result.tools;
  check('tools/list 含 6 个工具', Array.isArray(tools) && tools.length === 6, tools ? tools.map(t => t.name).join(',') : 'null');

  const r3 = toolResult(map[3]);
  check('get_context_status 测得 60%', !r3.isError && r3.json && r3.json.measured && r3.json.measured.pct === 60,
    r3.text.slice(0, 160));
  check('get_context_status 状态 unhealthy', r3.json && r3.json.status === 'unhealthy', r3.json && r3.json.status);
  check('get_context_status cwd 来自磁盘', r3.json && r3.json.cwd === project && r3.json.cwd_source === 'disk',
    r3.json ? `${r3.json.cwd} / ${r3.json.cwd_source}` : '');

  const r4 = toolResult(map[4]);
  check('不存在的 session_id 直接报错', r4.isError && /不存在/.test(r4.text), r4.text.slice(0, 160));

  const r5 = toolResult(map[5]);
  check('get_relay_context 返回能力/指令', !r5.isError && r5.json
    && r5.json.sections.capabilities.includes('test-skill')
    && r5.json.sections.user_directives.includes('第一阶段'), r5.text.slice(0, 160));

  const r6 = toolResult(map[6]);
  check('接力包齐全时 dry-run 成功', !r6.isError && r6.json && r6.json.dry_run === true, r6.text.slice(0, 160));
  check('dry-run 回显能力/指令', r6.json && r6.json.relay_package
    && /test-skill/.test(r6.json.relay_package.capabilities || '')
    && /第一阶段/.test(r6.json.relay_package.user_directives || ''));
  check('dry-run 回显工作线与接管意图', r6.json && r6.json.relay_package
    && r6.json.relay_package.work_line === 'toolchain'
    && r6.json.relay_package.handoff_intent === 'await_user'
    && r6.json.relay_package.must_await_user === true,
    JSON.stringify(r6.json && r6.json.relay_package));
  check('dry-run 预览含复工判定', !!r6.json && /复工判定/.test(r6.json.handoff_preview || '')
    && /toolchain/.test(r6.json.handoff_preview || ''));

  const r7 = toolResult(map[7]);
  check('缺两个章节时拒绝交班', r7.isError && /缺少/.test(r7.text), r7.text.slice(0, 200));

  const r8 = toolResult(map[8]);
  check('allow_missing_context 后放行并带警告', !r8.isError && r8.json
    && Array.isArray(r8.json.relay_package.warnings) && r8.json.relay_package.warnings.length >= 4
    && r8.json.relay_package.warnings.some(w => /所需能力/.test(w))
    && r8.json.relay_package.warnings.some(w => /用户长期指令/.test(w)),
    r8.text.slice(0, 160));

  const r9 = toolResult(map[9]);
  check('defer_handoff 写入 skip_until', !r9.isError && r9.json && !!r9.json.skip_until, r9.text.slice(0, 160));

  const st = lib.loadState();
  check('dry-run 不改交班状态', st.sessions[sessionId].status === 'active' && st.handoffs.length === 0,
    `status=${st.sessions[sessionId].status} handoffs=${st.handoffs.length}`);
  check('defer_handoff 状态已落盘', !!st.sessions[secondSession].skip_until);

  // ---- 2.4 子代理隔离：交班/暂停只接受主会话 ----
  const noProof = { session_id: uniqueSession, handoff_prompt: '没有来源凭据', dry_run: true };
  const noProofRun = mcpRun([
    { jsonrpc: '2.0', id: 31, method: 'tools/call', params: { name: 'request_window_switch', arguments: noProof } },
  ]);
  const r31 = toolResult(noProofRun.map[31]);
  check('查不到主会话来源时拒绝交班（fail-closed）',
    r31.isError && /无法从会话记录确认/.test(r31.text), r31.text.slice(0, 200));

  recordSwitchCall(uniqueSession, noProof, 'main', Date.now() - 20 * 60 * 1000);
  const staleRun = mcpRun([
    { jsonrpc: '2.0', id: 32, method: 'tools/call', params: { name: 'request_window_switch', arguments: noProof } },
  ]);
  const r32 = toolResult(staleRun.map[32]);
  check('过期的来源凭据不算数', r32.isError && /无法从会话记录确认/.test(r32.text), r32.text.slice(0, 200));

  recordSwitchCall(uniqueSession, noProof, 'agent-99');
  // 把子代理 wire 的 mtime 拨老 5 分钟，避开「子代理正在运行」分支，专测来源反查分支
  const subWire = path.join(tmpHome, 'sessions', 'wd_test', uniqueSession, 'agents', 'agent-99', 'wire.jsonl');
  const oldStamp = new Date(Date.now() - 5 * 60 * 1000);
  try { fs.utimesSync(subWire, oldStamp, oldStamp); } catch { /* 忽略 */ }
  const subRun = mcpRun([
    { jsonrpc: '2.0', id: 33, method: 'tools/call', params: { name: 'request_window_switch', arguments: noProof } },
  ]);
  const r33 = toolResult(subRun.map[33]);
  check('子代理发起的交班被拒绝（来源反查）',
    r33.isError && /来自子代理 agent-99/.test(r33.text), r33.text.slice(0, 220));

  const busyArgs = { session_id: noGateSession, handoff_prompt: '子代理运行中', dry_run: true };
  recordSwitchCall(noGateSession, busyArgs, 'main');
  lib.updateState(s => { s.sessions[noGateSession].subagents = { 'agent-77': { started_at: Date.now() } }; });
  const busyRun = mcpRun([
    { jsonrpc: '2.0', id: 34, method: 'tools/call', params: { name: 'request_window_switch', arguments: busyArgs } },
  ]);
  const r34 = toolResult(busyRun.map[34]);
  check('有子代理运行中时拒绝交班',
    r34.isError && /子代理正在运行/.test(r34.text), r34.text.slice(0, 220));

  const deferBusy = { session_id: noGateSession, minutes: 5, reason: 'subagent' };
  recordDeferCall(noGateSession, deferBusy, 'main');
  const deferBusyRun = mcpRun([
    { jsonrpc: '2.0', id: 36, method: 'tools/call', params: { name: 'defer_handoff', arguments: deferBusy } },
  ]);
  const r36 = toolResult(deferBusyRun.map[36]);
  check('有子代理运行中时拒绝暂停提醒',
    r36.isError && /子代理正在运行/.test(r36.text), r36.text.slice(0, 220));
  lib.updateState(s => { s.sessions[noGateSession].subagents = {}; });

  const okArgs = { session_id: sessionId, handoff_prompt: '主会话交班（selftest dry-run）', dry_run: true };
  recordSwitchCall(sessionId, okArgs, 'main');
  const okRun = mcpRun([
    { jsonrpc: '2.0', id: 35, method: 'tools/call', params: { name: 'request_window_switch', arguments: okArgs } },
  ]);
  const r35 = toolResult(okRun.map[35]);
  check('主会话凭据齐全时放行（dry-run）',
    !r35.isError && r35.json && r35.json.dry_run === true && r35.json.caller_agent === 'main',
    r35.text.slice(0, 220));
}

// ---------------------------------------------------------------- 5. 多窗口歧义 / 显式 id
section('5. 多窗口歧义与显式 id');
{
  const { map } = mcpRun([
    { jsonrpc: '2.0', id: 11, method: 'tools/call', params: { name: 'get_context_status', arguments: {} } },
    { jsonrpc: '2.0', id: 12, method: 'tools/call', params: { name: 'request_window_switch', arguments: { handoff_prompt: '继续' } } },
    { jsonrpc: '2.0', id: 13, method: 'tools/call', params: { name: 'get_context_status', arguments: { cwd: uniqueProject } } },
    { jsonrpc: '2.0', id: 14, method: 'tools/call', params: { name: 'get_context_status', arguments: { cwd: emptyProject } } },
  ]);
  const r11 = toolResult(map[11]);
  check('多活动窗口时标记 ambiguous', !r11.isError && r11.json && r11.json.ambiguous === true,
    r11.json ? String(r11.json.ambiguous) : r11.text.slice(0, 120));
  check('ambiguous 时候选列表非空', r11.json && Array.isArray(r11.json.candidates) && r11.json.candidates.length >= 2);
  check('多窗口歧义不返回选中目标', r11.json && r11.json.session_id === null
    && r11.json.status === 'ambiguous' && r11.json.measured === null);
  const r12 = toolResult(map[12]);
  check('未传 id 的交班被拒绝', r12.isError && /必须传 session_id/.test(r12.text), r12.text.slice(0, 200));

  const r13 = toolResult(map[13]);
  check('cwd 唯一时可按目录识别会话', !r13.isError && r13.json
    && r13.json.session_id === uniqueSession && r13.json.ambiguous === false,
    r13.json ? `${r13.json.session_id} ambiguous=${r13.json.ambiguous}` : r13.text.slice(0, 160));
  const r14 = toolResult(map[14]);
  check('cwd 对应多个会话时标记 ambiguous', !r14.isError && r14.json && r14.json.ambiguous === true,
    r14.json ? String(r14.json.ambiguous) : r14.text.slice(0, 160));
  check('同 cwd 歧义也不返回选中目标', r14.json && r14.json.session_id === null
    && r14.json.status === 'ambiguous' && r14.json.measured === null);
}

// ---------------------------------------------------------------- 6. launch=none 真实交班
section('6. launch=none 真实交班与消费文件');
{
  const realArgs = { session_id: sessionId, handoff_prompt: '继续 B（selftest 真实交班）' };
  recordSwitchCall(sessionId, realArgs);
  const { map } = mcpRun([
    { jsonrpc: '2.0', id: 21, method: 'tools/call', params: { name: 'request_window_switch', arguments: realArgs } },
  ]);
  const r21 = toolResult(map[21]);
  check('none 模式交班成功', !r21.isError && r21.json && r21.json.mode === 'none', r21.text.slice(0, 300));
  check('none 返回交接文件路径', r21.json && typeof r21.json.handoff_file === 'string'
    && r21.json.handoff_file.endsWith('【灯塔协议】交接提示词.md'), r21.json && r21.json.handoff_file);
  check('消费文件已写入', fs.existsSync(path.join(project, '【灯塔协议】交接提示词.md')));
  check('审计记录已写入', r21.json && r21.json.record_file && fs.existsSync(r21.json.record_file));

  const st = lib.loadState();
  check('会话已标记 handed_off', st.sessions[sessionId].status === 'handed_off', st.sessions[sessionId].status);
  check('交班记录有 method/to 字段', st.handoffs.length === 1
    && st.handoffs[0].method === 'none' && 'to' in st.handoffs[0], JSON.stringify(st.handoffs[0]));

  const secondArgs = {
    session_id: hookSession, handoff_prompt: '第二个交班',
    required_capabilities: '- Skill: test-skill', user_directives: '- 完成后暂停',
    work_line: 'toolchain', handoff_intent: 'await_user',
  };
  recordSwitchCall(hookSession, secondArgs);
  const { map: map2 } = mcpRun([
    { jsonrpc: '2.0', id: 22, method: 'tools/call', params: { name: 'request_window_switch', arguments: secondArgs } },
  ]);
  const r22 = toolResult(map2[22]);
  check('未消费文件会阻止下一次交班', r22.isError && /已存在未消费/.test(r22.text), r22.text.slice(0, 200));
  // 清理消费文件，后续钩子测试不受影响
  try { fs.unlinkSync(path.join(project, '【灯塔协议】交接提示词.md')); } catch { /* 忽略 */ }
}

// ---------------------------------------------------------------- 7. 钩子
section('7. 钩子：id 注入 / 提醒 / Stop / 压缩');
{
  // 全局默认：无档案、无 enabled 的全新项目也注入目标身份、提醒并拦截。
  const g1 = runHook('user-prompt-submit', { session_id: noGateSession, cwd: 'C:\\Program Files\\Kimi Code' });
  const noGateArchive = lib.defaultGoalArchive(emptyProject, lib.defaultGoalId(noGateSession));
  check('无标记全新项目也注入目标与专属档案', g1.stdout.includes(`本窗口 session_id=${noGateSession}`)
    && g1.stdout.includes('无需 init') && g1.stdout.includes(noGateArchive), g1.stdout.slice(0, 240));
  const g2 = runHook('stop', { session_id: noGateSession });
  check('无标记全新项目超阈值 Stop 也拦截', g2.status === 2, `exit=${g2.status}`);

  // 重置 hook 会话为 active，避免前面测试影响
  lib.updateState(s => {
    const x = s.sessions[hookSession];
    x.status = 'active';
    x.alerts = lib.emptyAlerts();
    x.id_announced = false;
    x.skip_until = 0;
    x.measure = null;
  });

  // SessionStart 应重置 id 下发标记（恢复旧会话时新模型也能拿到 id）
  lib.updateState(s => { s.sessions[hookSession].id_announced = true; });
  const h0 = runHook('session-start', { session_id: hookSession });
  check('SessionStart 重置 id 下发标记', lib.loadState().sessions[hookSession].id_announced === false);
  void h0;

  const h1 = runHook('user-prompt-submit', { session_id: hookSession, cwd: 'C:\\Program Files\\Kimi Code' });
  check('首条用户消息注入 session_id', h1.stdout.includes(`本窗口 session_id=${hookSession}`), h1.stdout.slice(0, 200));
  check('首条用户消息包含自动生效指令与档案路径', h1.stdout.includes('【灯塔自动生效】')
    && h1.stdout.includes('灯塔已亮：当前进度') && h1.stdout.includes(lib.ARCHIVE_FILENAME));
  check('首条用户消息发出 60% 提醒', h1.stdout.includes('内容已经太多（60%）') && h1.stdout.includes('request_window_switch'),
    h1.stdout.slice(0, 300));

  const st1 = lib.loadState();
  check('cwd 未被事件 cwd 污染', st1.sessions[hookSession].cwd === project
    && st1.sessions[hookSession].cwd_source === 'disk',
    `${st1.sessions[hookSession].cwd} / ${st1.sessions[hookSession].cwd_source}`);
  check('事件 cwd 只进 cwd_hint', st1.sessions[hookSession].cwd_hint.includes('Program Files'),
    st1.sessions[hookSession].cwd_hint || '');
  check('soft 提醒只发一次（已置位）', st1.sessions[hookSession].alerts.soft === true);

  const h2 = runHook('user-prompt-submit', { session_id: hookSession, cwd: 'C:\\Program Files\\Kimi Code' });
  check('第二次不再重复 soft 提醒', !h2.stdout.includes('内容已经太多（60%）'), h2.stdout.slice(0, 200));

  // defer 到期后应自动恢复提醒
  lib.updateState(s => {
    s.sessions[hookSession].skip_until = Date.now() - 1000;
    s.sessions[hookSession].alerts.soft = true;
  });
  const h2b = runHook('user-prompt-submit', { session_id: hookSession, cwd: 'C:\\Program Files\\Kimi Code' });
  check('defer 到期后恢复提醒', h2b.stdout.includes('内容已经太多（60%）'), h2b.stdout.slice(0, 200));
  check('defer 到期后 skip_until 清零', lib.loadState().sessions[hookSession].skip_until === 0);

  const h3 = runHook('stop', { session_id: hookSession });
  check('Stop 在超阈值时阻断（exit 2）', h3.status === 2, `exit=${h3.status}`);
  check('Stop 文案要求 defer_handoff', h3.stderr.includes('defer_handoff') && h3.stderr.includes('request_window_switch'),
    h3.stderr.slice(0, 240));

  const h4 = runHook('stop', { session_id: hookSession });
  check('enforce=once 时第二次 Stop 放行', h4.status === 0, `exit=${h4.status}`);

  // enforce=every-turn：每回合拦，20 秒内不重复
  const cfgPath = path.join(tmpHome, 'lighthouse', 'config.json');
  fs.writeFileSync(cfgPath, JSON.stringify({ launch: 'none', enforce: 'every-turn' }, null, 2), 'utf8');
  lib.updateState(s => {
    s.sessions[hookSession].alerts.last_stop_block_at = 0;
    s.sessions[hookSession].alerts.stop = false;
  });
  const e1 = runHook('stop', { session_id: hookSession });
  const e2 = runHook('stop', { session_id: hookSession });
  lib.updateState(s => { s.sessions[hookSession].alerts.last_stop_block_at = Date.now() - 30000; });
  const e3 = runHook('stop', { session_id: hookSession });
  check('enforce=every-turn 首回合拦截', e1.status === 2, `exit=${e1.status}`);
  check('enforce=every-turn 20 秒内不重复拦', e2.status === 0, `exit=${e2.status}`);
  check('enforce=every-turn 20 秒后再次拦', e3.status === 2, `exit=${e3.status}`);
  fs.writeFileSync(cfgPath, JSON.stringify({ launch: 'none' }, null, 2), 'utf8');
  lib.updateState(s => { s.sessions[hookSession].alerts = lib.emptyAlerts(); });

  const h5 = runHook('post-compact', { session_id: hookSession, estimatedTokenCount: 5000 });
  const st5 = lib.loadState();
  check('PostCompact 重置提醒与测量缓存', st5.sessions[hookSession].alerts.soft === false
    && st5.sessions[hookSession].alerts.stop === false
    && st5.sessions[hookSession].measure === null
    && st5.sessions[hookSession].tokens_after === 5000,
    JSON.stringify(st5.sessions[hookSession].alerts));
  void h5;

  const h6 = runHook('pre-compact', { session_id: hookSession, tokenCount: 60000 });
  const st6 = lib.loadState();
  check('PreCompact 记录 pending 并重置提醒', st6.sessions[hookSession].compaction_pending === true
    && st6.sessions[hookSession].alerts.soft === false, String(st6.sessions[hookSession].compaction_pending));
  void h6;

  const h7 = runHook('session-end', { session_id: hookSession, reason: 'exit' });
  const st7 = lib.loadState();
  check('SessionEnd 标记 ended', st7.sessions[hookSession].status === 'ended', st7.sessions[hookSession].status);
  void h7;

  // 用户又在已结束窗口说话 -> 复活
  const h8 = runHook('user-prompt-submit', { session_id: hookSession, cwd: 'C:\\Program Files\\Kimi Code' });
  const st8 = lib.loadState();
  check('用户再发消息会复活 ended 会话', st8.sessions[hookSession].status === 'active'
    && st8.sessions[hookSession].alerts.soft === true, st8.sessions[hookSession].status);
  check('复活后重新注入 id', h8.stdout.includes(`本窗口 session_id=${hookSession}`), h8.stdout.slice(0, 160));

  // ---- 2.4 子代理隔离：子代理回合不提醒、不拦截 ----
  lib.updateState(s => {
    s.sessions[hookSession].alerts = lib.emptyAlerts();
    s.sessions[hookSession].id_announced = false;
  });
  // 同名并发（AgentSwarm 常见）：起两次计 2，停一次仍算运行中
  runHook('subagent-start', { session_id: hookSession, agentName: 'agent-99' });
  runHook('subagent-start', { session_id: hookSession, agentName: 'agent-99' });
  const stDup = lib.loadState();
  check('同名子代理并发计数=2',
    stDup.sessions[hookSession].subagents['agent-99']
    && stDup.sessions[hookSession].subagents['agent-99'].count === 2,
    JSON.stringify(stDup.sessions[hookSession].subagents));
  runHook('subagent-stop', { session_id: hookSession, agentName: 'agent-99' });
  const stDup1 = lib.loadState();
  check('同名子代理停一个仍算运行中',
    stDup1.sessions[hookSession].subagents['agent-99']
    && stDup1.sessions[hookSession].subagents['agent-99'].count === 1,
    JSON.stringify(stDup1.sessions[hookSession].subagents));
  runHook('subagent-stop', { session_id: hookSession, agentName: 'agent-99' });
  const stDup0 = lib.loadState();
  check('同名子代理全部停止后清除', !stDup0.sessions[hookSession].subagents['agent-99'],
    JSON.stringify(stDup0.sessions[hookSession].subagents));

  const sa1 = runHook('subagent-start', { session_id: hookSession, agentName: 'agent-99' });
  const stSa1 = lib.loadState();
  check('SubagentStart 记录运行标记', !!stSa1.sessions[hookSession].subagents['agent-99'],
    JSON.stringify(stSa1.sessions[hookSession].subagents));
  const sa2 = runHook('stop', { session_id: hookSession });
  check('子代理运行中 Stop 不拦截', sa2.status === 0, `exit=${sa2.status}`);
  const sa3 = runHook('user-prompt-submit', { session_id: hookSession, cwd: 'C:\\Program Files\\Kimi Code' });
  check('子代理运行中主窗口仍收到 id 提醒',
    sa3.stdout.includes(`本窗口 session_id=${hookSession}`), sa3.stdout.slice(0, 160));
  const sa4 = runHook('subagent-stop', { session_id: hookSession, agentName: 'agent-99' });
  const stSa4 = lib.loadState();
  check('SubagentStop 清除运行标记', !stSa4.sessions[hookSession].subagents['agent-99'],
    JSON.stringify(stSa4.sessions[hookSession].subagents));
  const sa5 = runHook('stop', { session_id: hookSession });
  check('子代理结束后 Stop 恢复拦截', sa5.status === 2, `exit=${sa5.status}`);
  void sa1; void sa4;

  section('2.4b 子代理终止证据与残留回收');
  const completedSession = 'session_recovery_completed';
  mkSession(completedSession, project);
  let terminalAt = Date.now();
  runHook('subagent-start', { session_id: completedSession, agentName: 'coder' });
  writeAgentLifecycle(completedSession, 'agent-0', terminalAt, 'completed');
  recordAgentCall(completedSession, { agentId: 'agent-0', time: terminalAt });
  let recovery = contextStatus(completedSession);
  check('completed 终止证据清除运行显示', recovery.json && recovery.json.subagents_running.length === 0,
    JSON.stringify(recovery.json && recovery.json.subagents_running));
  check('completed 终止证据回收状态标记', !lib.loadState().sessions[completedSession].subagents.coder);
  const recoveredArgs = {
    session_id: completedSession, handoff_prompt: '回收后允许主会话交班', dry_run: true,
    required_capabilities: '- 测试能力', user_directives: '- 测试指令',
    work_line: 'toolchain', handoff_intent: 'await_user',
  };
  recordSwitchCall(completedSession, recoveredArgs);
  const recoveredSwitch = mcpRun([
    { jsonrpc: '2.0', id: 222, method: 'tools/call', params: { name: 'request_window_switch', arguments: recoveredArgs } },
  ]);
  const recoveredResult = toolResult(recoveredSwitch.map[222]);
  check('回收后主会话 dry-run 交班恢复', !recoveredResult.isError && recoveredResult.json?.ok === true,
    recoveredResult.text.slice(0, 180));

  const cancelledSession = 'session_recovery_cancelled';
  mkSession(cancelledSession, project);
  terminalAt = Date.now();
  runHook('subagent-start', { session_id: cancelledSession, agentName: 'coder' });
  writeAgentLifecycle(cancelledSession, 'agent-0', terminalAt, 'cancelled');
  recordAgentCall(cancelledSession, { agentId: 'agent-0', time: terminalAt, status: 'cancelled' });
  recovery = contextStatus(cancelledSession);
  check('cancelled 终止证据清除运行显示', recovery.json && recovery.json.subagents_running.length === 0,
    JSON.stringify(recovery.json && recovery.json.subagents_running));
  check('cancelled 终止证据回收状态标记', !lib.loadState().sessions[cancelledSession].subagents.coder);

  const errorSession = 'session_recovery_error';
  mkSession(errorSession, project);
  terminalAt = Date.now();
  runHook('subagent-start', { session_id: errorSession, agentName: 'coder' });
  writeAgentLifecycle(errorSession, 'agent-0', terminalAt, 'error');
  recordAgentCall(errorSession, { agentId: 'agent-0', time: terminalAt, status: 'error' });
  recovery = contextStatus(errorSession);
  check('异常退出终止证据清除运行显示', recovery.json && recovery.json.subagents_running.length === 0,
    JSON.stringify(recovery.json && recovery.json.subagents_running));
  check('异常退出终止证据回收状态标记', !lib.loadState().sessions[errorSession].subagents.coder);

  const residualSession = 'session_recovery_residual';
  mkSession(residualSession, project);
  terminalAt = Date.now();
  runHook('subagent-start', { session_id: residualSession, agentName: 'coder' });
  runHook('subagent-start', { session_id: residualSession, agentName: 'coder' });
  writeAgentLifecycle(residualSession, 'agent-0', terminalAt, 'cancelled');
  writeAgentLifecycle(residualSession, 'agent-1', terminalAt + 10, 'completed');
  recordAgentCall(residualSession, { agentId: 'agent-0', time: terminalAt, status: 'cancelled' });
  recordAgentCall(residualSession, { agentId: 'agent-1', time: terminalAt + 10 });
  runHook('subagent-stop', { session_id: residualSession, agentName: 'coder' });
  check('同名缺失 Stop 的残留计数被安全回收', !lib.loadState().sessions[residualSession].subagents.coder,
    JSON.stringify(lib.loadState().sessions[residualSession].subagents));
  recovery = contextStatus(residualSession);
  check('残留回收后状态查询不再显示 coder', recovery.json && recovery.json.subagents_running.length === 0,
    JSON.stringify(recovery.json && recovery.json.subagents_running));

  const runningSession = 'session_recovery_running';
  mkSession(runningSession, project);
  terminalAt = Date.now();
  runHook('subagent-start', { session_id: runningSession, agentName: 'coder' });
  writeAgentLifecycle(runningSession, 'agent-0', terminalAt);
  recordAgentCall(runningSession, { agentId: 'agent-0', time: terminalAt, background: true, status: 'running' });
  recovery = contextStatus(runningSession);
  check('后台真实运行不被启动回执误回收', recovery.json && recovery.json.subagents_running.length > 0,
    JSON.stringify(recovery.json && recovery.json.subagents_running));
  check('真实运行中的状态标记保留', !!lib.loadState().sessions[runningSession].subagents.coder);
  const runningArgs = { session_id: runningSession, handoff_prompt: '真实运行必须拒绝', dry_run: true };
  recordSwitchCall(runningSession, runningArgs);
  const runningSwitch = mcpRun([
    { jsonrpc: '2.0', id: 221, method: 'tools/call', params: { name: 'request_window_switch', arguments: runningArgs } },
  ]);
  check('真实运行中仍拒绝主会话交班', toolResult(runningSwitch.map[221]).isError
    && /子代理正在运行/.test(toolResult(runningSwitch.map[221]).text), toolResult(runningSwitch.map[221]).text.slice(0, 180));

  const backgroundDoneSession = 'session_recovery_background_done';
  mkSession(backgroundDoneSession, project);
  terminalAt = Date.now();
  runHook('subagent-start', { session_id: backgroundDoneSession, agentName: 'coder' });
  writeAgentLifecycle(backgroundDoneSession, 'agent-0', terminalAt, 'completed');
  recordAgentCall(backgroundDoneSession, { agentId: 'agent-0', time: terminalAt, background: true });
  recovery = contextStatus(backgroundDoneSession);
  check('后台 completed 可凭 wire 终止证据回收', recovery.json && recovery.json.subagents_running.length === 0,
    JSON.stringify(recovery.json && recovery.json.subagents_running));
  check('后台完成后不保留过期计数', !lib.loadState().sessions[backgroundDoneSession].subagents.coder);

  const pendingSession = 'session_recovery_pending';
  mkSession(pendingSession, project);
  runHook('subagent-start', { session_id: pendingSession, agentName: 'coder' });
  recordAgentCall(pendingSession, { agentId: 'agent-missing', withResult: false });
  recovery = contextStatus(pendingSession);
  check('无 wire 且无终止回执时保持阻断', recovery.json && recovery.json.subagents_running.length > 0
    && !!lib.loadState().sessions[pendingSession].subagents.coder,
    JSON.stringify(recovery.json && recovery.json.subagents_running));

  const mixedSession = 'session_recovery_mixed';
  mkSession(mixedSession, project);
  terminalAt = Date.now();
  runHook('subagent-start', { session_id: mixedSession, agentName: 'coder' });
  runHook('subagent-start', { session_id: mixedSession, agentName: 'coder' });
  writeAgentLifecycle(mixedSession, 'agent-0', terminalAt, 'completed');
  writeAgentLifecycle(mixedSession, 'agent-1', terminalAt + 10);
  recordAgentCall(mixedSession, { agentId: 'agent-0', time: terminalAt });
  recordAgentCall(mixedSession, { agentId: 'agent-1', time: terminalAt + 10, withResult: false });
  recovery = contextStatus(mixedSession);
  check('同名并发一个结束一个运行时仍阻断', recovery.json && recovery.json.subagents_running.length > 0,
    JSON.stringify(recovery.json && recovery.json.subagents_running));
  check('部分结束不清空其他运行标记', lib.loadState().sessions[mixedSession].subagents.coder?.count === 2,
    JSON.stringify(lib.loadState().sessions[mixedSession].subagents));

  const malformedSession = 'session_recovery_malformed';
  mkSession(malformedSession, project);
  terminalAt = Date.now();
  runHook('subagent-start', { session_id: malformedSession, agentName: 'coder' });
  writeAgentLifecycle(malformedSession, 'agent-0', terminalAt, 'completed');
  recordAgentCall(malformedSession, { agentId: 'agent-0', time: terminalAt });
  fs.appendFileSync(path.join(tmpHome, 'sessions', 'wd_test', malformedSession, 'agents', 'agent-0', 'wire.jsonl'), '{"type":', 'utf8');
  recovery = contextStatus(malformedSession);
  check('损坏或不完整 wire 证据 fail-closed', recovery.json && recovery.json.subagents_running.length > 0
    && !!lib.loadState().sessions[malformedSession].subagents.coder,
    JSON.stringify(recovery.json && recovery.json.subagents_running));

  const identitySession = 'session_recovery_identity';
  mkSession(identitySession, project);
  runHook('subagent-start', { session_id: identitySession, agentName: 'coder', agentId: 'agent-42' });
  const identityMarkers = lib.loadState().sessions[identitySession].subagents;
  check('同时提供时优先记录真实 agentId', !!identityMarkers['agent-42'] && !identityMarkers.coder,
    JSON.stringify(identityMarkers));
  runHook('subagent-stop', { session_id: identitySession, agentName: 'coder', agentId: 'agent-42' });
  check('真实 agentId 的 Start/Stop 正常配对清理', !lib.loadState().sessions[identitySession].subagents['agent-42']);

  const recentEndedSession = 'session_recovery_recent_ended';
  mkSession(recentEndedSession, project);
  writeAgentLifecycle(recentEndedSession, 'agent-0', Date.now(), 'completed');
  check('刚完成的 wire 不再占用两分钟活跃窗口', lib.runningSubagents(recentEndedSession, null).length === 0,
    JSON.stringify(lib.runningSubagents(recentEndedSession, null)));

  // 2.7：短句通知 + 每 5 个百分点分档提醒；同档不重复。
  const stepSession = 'session_step';
  const stepWire = mkSession(stepSession, project, 50000);
  const appendPct = (wire, pct) => fs.appendFileSync(wire,
    JSON.stringify({ type: 'token_counting.measured', tokens: pct * 1000, time: Date.now() }) + '\n', 'utf8');
  const step1 = runHook('user-prompt-submit', { session_id: stepSession });
  check('50% 首档发出短句编号通知', step1.stdout.includes('【必须换窗，不要继续当前任务】')
    && step1.stdout.includes('1. 保存正在修改的文件') && step1.stdout.includes('5. 看到 ok:true'),
    step1.stdout.slice(0, 240));
  check('通知包含明确工具与叫停出口', step1.stdout.includes('get_relay_context')
    && step1.stdout.includes('request_window_switch') && step1.stdout.includes('defer_handoff'));
  check('通知不使用暴怒或指责类措辞', !/暴怒|指责/.test(step1.stdout));
  const step2 = runHook('user-prompt-submit', { session_id: stepSession });
  check('同档 50% 不重复提醒', !step2.stdout.includes('【必须换窗'));
  appendPct(stepWire, 54);
  const step3 = runHook('user-prompt-submit', { session_id: stepSession });
  check('54% 尚未跨档，不重复提醒', !step3.stdout.includes('【必须换窗'));
  appendPct(stepWire, 55);
  const step4 = runHook('user-prompt-submit', { session_id: stepSession });
  check('55% 进入新档位再次提醒', step4.stdout.includes('【必须换窗，不要继续当前任务】'));
  const step5 = runHook('user-prompt-submit', { session_id: stepSession });
  check('同档 55% 仍不重复提醒', !step5.stdout.includes('【必须换窗'));
  appendPct(stepWire, 60);
  const step6 = runHook('user-prompt-submit', { session_id: stepSession });
  const stepState = lib.loadState().sessions[stepSession];
  check('60% 再跨档并记录提醒次数', step6.stdout.includes('【必须换窗')
    && stepState.alerts.soft_band === 2 && stepState.alerts.soft_count === 3
    && stepState.alerts.last_soft_pct === 60, JSON.stringify(stepState.alerts));
  lib.updateState(s => { s.sessions[stepSession].skip_until = Date.now() + 600000; });
  const stepDeferred = runHook('user-prompt-submit', { session_id: stepSession });
  check('用户叫停期间不发送分档提醒', !stepDeferred.stdout.includes('【必须换窗'));
  lib.updateState(s => { s.sessions[stepSession].skip_until = 0; });

  // once 只在首档拦截一次；进入 +5% 新档后按持续拦截处理（20 秒防刷屏）。
  const stopStepSession = 'session_stop_step';
  const stopStepWire = mkSession(stopStepSession, project, 50000);
  runHook('user-prompt-submit', { session_id: stopStepSession });
  const stopInitial = runHook('stop', { session_id: stopStepSession });
  const stopSame = runHook('stop', { session_id: stopStepSession });
  check('once 首档仍只拦截一次', stopInitial.status === 2 && stopSame.status === 0,
    `first=${stopInitial.status} second=${stopSame.status}`);
  appendPct(stopStepWire, 55);
  runHook('user-prompt-submit', { session_id: stopStepSession });
  const stopEscalated = runHook('stop', { session_id: stopStepSession });
  const stopThrottled = runHook('stop', { session_id: stopStepSession });
  check('进入 +5% 档位后 once 升级为持续拦截', stopEscalated.status === 2, `exit=${stopEscalated.status}`);
  check('持续拦截仍有 20 秒防刷屏间隔', stopThrottled.status === 0, `exit=${stopThrottled.status}`);
  lib.updateState(s => { s.sessions[stopStepSession].alerts.last_stop_block_at = Date.now() - 30000; });
  const stopAgain = runHook('stop', { session_id: stopStepSession });
  check('升级后间隔结束会再次拦截', stopAgain.status === 2 && stopAgain.stderr.includes('【必须换窗，不能直接结束】'),
    `exit=${stopAgain.status}`);
}

// ---------------------------------------------------------------- 8. 锁并发
section('8. 状态锁并发（2 进程 × 50 次）');
{
  const childFile = path.join(tmpHome, 'lock-child.mjs');
  fs.writeFileSync(childFile, [
    `import * as lib from ${JSON.stringify(LIB_URL)};`,
    'let bad = 0;',
    'for (let i = 0; i < 50; i++) {',
    '  const r = lib.updateState(s => { s.test_counter = (s.test_counter || 0) + 1; return s.test_counter; });',
    '  if (r === null) bad++;',
    '}',
    'process.exit(bad ? 2 : 0);',
    '',
  ].join('\n'), 'utf8');

  const runChild = () => new Promise(resolve => {
    const p = spawn(process.execPath, [childFile], {
      env: { ...process.env, KIMI_CODE_HOME: tmpHome },
      stdio: 'pipe',
    });
    let err = '';
    p.stderr.on('data', d => { err += d; });
    p.on('exit', code => resolve({ code, err }));
  });

  const [a, b] = await Promise.all([runChild(), runChild()]);
  const counter = lib.loadState().test_counter || 0;
  check('两个子进程均无锁超时', a.code === 0 && b.code === 0, `a=${a.code} b=${b.code} ${a.err}${b.err}`);
  check('100 次更新无丢失（counter=100）', counter === 100, String(counter));
}

// ---------------------------------------------------------------- 9. api 启动路径（假服务）
section('9. api 启动路径（假服务）');
{
  const instancesDir = path.join(tmpHome, 'server', 'instances');
  fs.mkdirSync(instancesDir, { recursive: true });
  fs.writeFileSync(path.join(tmpHome, 'server.token'), 'test-token', 'utf8');

  const calls = [];
  let failWorkspaceOnce = true;
  const server = http.createServer((req, res) => {
    let body = '';
    req.on('data', c => { body += c; });
    req.on('end', () => {
      let parsed = null;
      try { parsed = body ? JSON.parse(body) : null; } catch { /* 忽略 */ }
      calls.push({ method: req.method, url: req.url, body: parsed, auth: req.headers.authorization });
      const send = (data) => {
        res.writeHead(200, { 'content-type': 'application/json' });
        res.end(JSON.stringify({ code: 0, data }));
      };
      const fail = (code, msg) => {
        res.writeHead(200, { 'content-type': 'application/json' });
        res.end(JSON.stringify({ code, msg }));
      };
      if (req.method === 'GET' && req.url === '/api/v1/workspaces') return send({ items: [{ id: 'ws_good' }] });
      if (req.method === 'GET' && req.url.startsWith('/api/v1/sessions/')) {
        return send({
          id: sessionId, title: '测试会话',
          agent_config: { model: 'test/model', permission_mode: 'auto' },
          workspace_id: 'ws_good', metadata: { cwd: project }, last_prompt: '接力测试',
        });
      }
      if (req.method === 'POST' && req.url === '/api/v1/sessions') {
        if (parsed && parsed.workspace_id && failWorkspaceOnce) {
          failWorkspaceOnce = false;
          return fail(40409, 'workspace root sample-workspace does not exist');
        }
        return send({ id: 'session_relay_test', workspace_id: 'ws_good' });
      }
      if (req.method === 'POST' && /^\/api\/v1\/sessions\/[^/]+\/profile$/.test(req.url)) return send({});
      if (req.method === 'POST' && /^\/api\/v1\/sessions\/[^/]+\/prompts$/.test(req.url)) return send({ status: 'queued' });
      return fail(404, 'not found');
    });
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const port = server.address().port;
  fs.writeFileSync(path.join(instancesDir, 'fake.json'),
    JSON.stringify({ host: '127.0.0.1', port, heartbeat_at: Date.now(), server_id: 'fake' }), 'utf8');

  const info = {
    id: sessionId, title: '测试会话',
    agent_config: { model: 'test/model', permission_mode: 'auto' },
    workspace_id: 'ws_good', metadata: { cwd: project },
  };
  const r = await lib.launchKimiSession({ sessionId, cwd: project, handoffPrompt: '接力测试', sessionInfo: info });
  check('api 启动成功', r.ok === true && r.session_id === 'session_relay_test', JSON.stringify(r));
  check('标题接力计数', r.ok && r.title === '测试会话（接力 1）', r.title || '');

  const creates = calls.filter(c => c.method === 'POST' && c.url === '/api/v1/sessions');
  check('40409 后去掉 workspace_id 重试', creates.length === 2
    && !!creates[0].body.workspace_id && !creates[1].body.workspace_id,
    JSON.stringify(creates.map(c => c.body)));
  const profile = calls.find(c => /\/profile$/.test(c.url));
  check('profile 继承完整 agent_config', !!profile
    && profile.body.agent_config.permission_mode === 'auto'
    && profile.body.agent_config.model === 'test/model', JSON.stringify(profile && profile.body));
  const prompt = calls.find(c => /\/prompts$/.test(c.url));
  check('prompt 携带交接正文与目标会话投递凭证', !!prompt
    && prompt.body.content[0].text.startsWith('接力测试')
    && prompt.body.content[0].text.includes('目标会话ID（即本窗口 session_id）：session_relay_test'));
  const createCwd = creates[1] && creates[1].body.metadata.cwd;
  check('create 使用原生 cwd（与 workspace root 同格式）', !!createCwd && createCwd === project, createCwd);
  check('鉴权头正确', calls.every(c => c.auth === 'Bearer test-token'), calls[0] && calls[0].auth);

  await new Promise(resolve => server.close(resolve));
  try { fs.unlinkSync(path.join(instancesDir, 'fake.json')); } catch { /* 忽略 */ }
}

// ---------------------------------------------------------------- 10. 日志轮转 / 备份
section('10. 日志轮转与状态备份');
{
  const logFile = path.join(tmpHome, 'lighthouse', 'monitor.log');
  fs.writeFileSync(logFile, 'x'.repeat(3 * 1024 * 1024), 'utf8');
  lib.log('rotation-test');
  let rotated = false;
  try { rotated = fs.statSync(`${logFile}.1`).size >= 2 * 1024 * 1024; } catch { /* 忽略 */ }
  check('超过 2MB 自动轮转到 monitor.log.1', rotated);
  check('state.json.bak 已生成', fs.existsSync(path.join(tmpHome, 'lighthouse', 'state.json.bak')));
}

// ---------------------------------------------------------------- 11. 体量闸（2.3.0）
section('11. 体量闸（2.3.0）');
{
  const sizeProject = path.join(tmpHome, 'size-project');
  fs.mkdirSync(path.join(sizeProject, '00_项目状态'), { recursive: true });
  const archivePath = path.join(sizeProject, lib.ARCHIVE_FILENAME);
  const boardPath = path.join(sizeProject, '00_项目状态', lib.BOARD_FILENAME);

  // 小档案：ok
  fs.writeFileSync(archivePath, '# 档案\n\n## 七 所需能力\n- Skill: x\n\n## 八 用户长期指令\n- 目标：y\n', 'utf8');
  fs.writeFileSync(boardPath, '# 看板\n一小段。\n', 'utf8');
  const small = lib.measureArchive(sizeProject);
  check('体量：小档案三档均 ok', small.verdict === 'ok'
    && small.archive.grade === 'ok' && small.board.grade === 'ok' && small.relay.grade === 'ok');

  // 看板越线：warn
  fs.writeFileSync(boardPath, 'x'.repeat(lib.SIZE_BUDGETS.board.ok + 10), 'utf8');
  const warnBoard = lib.measureArchive(sizeProject);
  check('体量：看板超 ok 判 warn', warnBoard.board.grade === 'warn' && warnBoard.verdict === 'warn');

  // 档案越上限：err
  fs.writeFileSync(archivePath, 'x'.repeat(lib.SIZE_BUDGETS.archive.warn + 10), 'utf8');
  const errAll = lib.measureArchive(sizeProject, 'y'.repeat(10));
  check('体量：档案超上限判 err', errAll.archive.grade === 'err' && errAll.verdict === 'err');
  check('体量：err 时给出瘦身建议', errAll.advice.length > 0 && errAll.advice.some(a => a.includes('历史日志')));

  // 接力包越线
  const relayWarn = lib.measureArchive(sizeProject, 'z'.repeat(lib.SIZE_BUDGETS.relay.ok + 1));
  check('体量：接力包超 ok 判 warn', relayWarn.relay.grade === 'warn');

  // 日志轮转：只留最近 6 条，其余归档
  const logDoc = [
    '# 档案', '', '## 七 进度日志（新在上）', '',
    ...Array.from({ length: 9 }, (_, i) => `- 2026-10-${String(18 - i).padStart(2, '0')} 第 ${i + 1} 条日志`),
    '', '## 八 结尾', '', '尾部内容',
  ].join('\n');
  const rot = lib.rotateHistoryLog(sizeProject, logDoc);
  const keptEntries = rot.text.split('\n').filter(l => /^- 2026-10-/.test(l));
  check('体量：日志轮转只留最近 6 条', keptEntries.length === 6);
  check('体量：轮转把老日志交出来', rot.archived.length === 3);
  check('体量：轮转保留后续章节', rot.text.includes('## 八 结尾') && rot.text.includes('尾部内容'));

  const noRot = lib.rotateHistoryLog(sizeProject, '# 档案\n\n## 进度日志\n- 只有一条\n');
  check('体量：日志不足 6 条不轮转', noRot.archived.length === 0 && noRot.text.includes('只有一条'));
}

// ---------------------------------------------------------------- 12. 生效与门禁负样本
section('12. 生效、模板与门禁负样本');
{
  const missingIntent = lib.buildRelayPackage({
    cwd: project, handoffPrompt: '继续', sessionId, archive: lib.readRelayContext(project),
    workLine: 'production', config: lib.loadConfig(),
  });
  check('production 但缺接管意图必须等待用户', missingIntent.must_await_user === true
    && missingIntent.handoff_intent_known === false);

  const templateProject = path.join(tmpHome, 'template-project');
  fs.mkdirSync(templateProject, { recursive: true });
  fs.copyFileSync(path.join(PLUGIN, 'assets', '接手必读模板.md'), path.join(templateProject, lib.ARCHIVE_FILENAME));
  const templateRelay = lib.readRelayContext(templateProject);
  const templatePkg = lib.buildRelayPackage({
    cwd: templateProject, handoffPrompt: '继续', sessionId: 'session_template',
    archive: templateRelay, config: lib.loadConfig(),
  });
  check('原样模板不识别为 production+continue', !templateRelay.work_line && !templateRelay.handoff_intent
    && templatePkg.must_await_user === true, JSON.stringify({ work_line: templateRelay.work_line, intent: templateRelay.handoff_intent }));
  check('原样模板的能力与用户指令仍判缺失', templateRelay.capabilities_missing === true
    && templateRelay.user_directives_missing === true && templatePkg.missing === true);
  check('长章节中的待确认标记仍判缺失', lib.isPlaceholder(`- 已填内容\n${'x'.repeat(300)}\n- ⚠ 待确认`) === true);

  const nested = path.join(project, 'nested', 'work');
  fs.mkdirSync(nested, { recursive: true });
  check('项目子目录向上识别启用根', lib.findProjectRoot(nested) === project && lib.projectEnabled(nested));
  check('无档案无 enabled 的全新项目默认生效', lib.findProjectRoot(emptyProject) === emptyProject
    && lib.projectEnabled(emptyProject));

  const cfgPath = path.join(tmpHome, 'lighthouse', 'config.json');
  const cfgBefore = fs.readFileSync(cfgPath, 'utf8');
  fs.writeFileSync(cfgPath, '{ broken', 'utf8');
  let configFailed = false;
  try { lib.loadConfig(); } catch (err) { configFailed = /配置不可读/.test(err.message); }
  fs.writeFileSync(cfgPath, cfgBefore, 'utf8');
  check('配置损坏时 fail-closed 而非恢复 api 默认值', configFailed);

  const statePath = path.join(tmpHome, 'lighthouse', 'state.json');
  const stateBefore = fs.readFileSync(statePath, 'utf8');
  const backupBefore = fs.existsSync(`${statePath}.bak`) ? fs.readFileSync(`${statePath}.bak`, 'utf8') : null;
  fs.writeFileSync(`${statePath}.bak`, stateBefore, 'utf8');
  fs.writeFileSync(statePath, '{ broken', 'utf8');
  const recovered = lib.loadState();
  check('状态损坏时从有效备份恢复而不是清空', !!recovered.sessions[sessionId]);
  fs.writeFileSync(statePath, stateBefore, 'utf8');
  if (backupBefore === null) fs.rmSync(`${statePath}.bak`, { force: true });
  else fs.writeFileSync(`${statePath}.bak`, backupBefore, 'utf8');

  const old = new Date(Date.now() - 20000);
  fs.writeFileSync(lib.LOCK_FILE, JSON.stringify({ pid: process.pid, owner: 'someone-else' }), 'utf8');
  fs.utimesSync(lib.LOCK_FILE, old, old);
  const stolen = lib.acquireStateLock(80);
  check('存活进程的旧锁不得被抢', stolen === null && fs.existsSync(lib.LOCK_FILE));
  lib.releaseStateLock('not-the-owner');
  check('非持有者不得删除锁', fs.existsSync(lib.LOCK_FILE));
  fs.rmSync(lib.LOCK_FILE, { force: true });
  fs.writeFileSync(lib.LOCK_FILE, JSON.stringify({ pid: 99999999, owner: 'dead' }), 'utf8');
  fs.utimesSync(lib.LOCK_FILE, old, old);
  const owned = lib.acquireStateLock(200);
  check('崩溃进程的旧锁可恢复', !!owned);
  lib.releaseStateLock(owned);
  check('持有者可正常释放自己的锁', !fs.existsSync(lib.LOCK_FILE));

  fs.writeFileSync(cfgPath, JSON.stringify({ launch: 'none', relay_require_context: false, relay_require_work_line: true }), 'utf8');
  const gateArgs = { session_id: uniqueSession, handoff_prompt: '工作线门禁', dry_run: true, allow_missing_context: true };
  recordSwitchCall(uniqueSession, gateArgs);
  const gateRun = mcpRun([{ jsonrpc: '2.0', id: 1201, method: 'tools/call', params: { name: 'request_window_switch', arguments: gateArgs } }]);
  const gateResult = toolResult(gateRun.map[1201]);
  check('工作线强制闸独立于 context 开关和豁免参数', gateResult.isError && /relay_require_work_line/.test(gateResult.text), gateResult.text.slice(0, 200));
  fs.writeFileSync(cfgPath, cfgBefore, 'utf8');

  const proofArgs = { session_id: uniqueSession, handoff_prompt: '凭据隔离', dry_run: true, allow_missing_context: true };
  recordSwitchCall(uniqueSession, proofArgs);
  const realProofArgs = { ...proofArgs };
  delete realProofArgs.dry_run;
  const proofRun = mcpRun([{ jsonrpc: '2.0', id: 1202, method: 'tools/call', params: { name: 'request_window_switch', arguments: realProofArgs } }]);
  const proofResult = toolResult(proofRun.map[1202]);
  check('dry-run 凭据不得授权真实交班', proofResult.isError && /无法从会话记录确认/.test(proofResult.text), proofResult.text.slice(0, 180));

  const globalArgs = {
    session_id: noGateSession, handoff_prompt: '无标记项目真实交班',
    required_capabilities: '- Skill: test-skill', user_directives: '- 完成后暂停',
    work_line: 'production', handoff_intent: 'continue', allow_missing_context: true,
  };
  recordSwitchCall(noGateSession, globalArgs);
  const globalRun = mcpRun([{ jsonrpc: '2.0', id: 1203, method: 'tools/call', params: { name: 'request_window_switch', arguments: globalArgs } }]);
  const globalResult = toolResult(globalRun.map[1203]);
  check('无档案无 enabled 的项目可直接真实交班', !globalResult.isError && globalResult.json
    && globalResult.json.goal.archive_path === lib.defaultGoalArchive(emptyProject, lib.defaultGoalId(noGateSession)),
    globalResult.text.slice(0, 220));
  check('无标记项目交班时才创建 .lighthouse 审计目录', fs.existsSync(path.join(emptyProject, '.lighthouse', 'relay')));

  const disabledProject = path.join(tmpHome, 'disabled-project');
  const disabledNested = path.join(disabledProject, 'nested');
  const disabledSession = 'session_disabled';
  fs.mkdirSync(path.join(disabledProject, '.lighthouse'), { recursive: true });
  fs.mkdirSync(disabledNested, { recursive: true });
  fs.writeFileSync(path.join(disabledProject, '.lighthouse', 'disabled'), '', 'utf8');
  mkSession(disabledSession, disabledNested, 60000);
  check('disabled 标记覆盖全局默认并继承到子目录', !lib.projectEnabled(disabledProject)
    && !lib.projectEnabled(disabledNested) && lib.findProjectRoot(disabledNested) === null);
  const disabledHook = runHook('user-prompt-submit', { session_id: disabledSession });
  check('disabled 项目不注入自动生效指令', disabledHook.stdout.trim() === '', disabledHook.stdout.slice(0, 120));
  const disabledStop = runHook('stop', { session_id: disabledSession });
  check('disabled 项目 Stop 不拦截', disabledStop.status === 0, `exit=${disabledStop.status}`);
  const disabledArgs = {
    session_id: disabledSession, handoff_prompt: '显式停用项目交班',
    required_capabilities: '- Skill: test-skill', user_directives: '- 完成后暂停',
    work_line: 'production', handoff_intent: 'continue', allow_missing_context: true,
  };
  recordSwitchCall(disabledSession, disabledArgs);
  const disabledRun = mcpRun([{ jsonrpc: '2.0', id: 1204, method: 'tools/call', params: { name: 'request_window_switch', arguments: disabledArgs } }]);
  const disabledResult = toolResult(disabledRun.map[1204]);
  check('disabled 项目真实交班被拒绝', disabledResult.isError && /明确排除/.test(disabledResult.text), disabledResult.text.slice(0, 180));
  check('disabled 项目不产生交接文件或审计记录', !fs.existsSync(path.join(disabledProject, '.lighthouse', 'relay'))
    && !fs.existsSync(path.join(disabledProject, lib.HANDOFF_FILENAME)));

  const excludedProject = path.join(tmpHome, 'excluded-project');
  const excludedSession = 'session_excluded';
  fs.mkdirSync(excludedProject, { recursive: true });
  mkSession(excludedSession, excludedProject, 60000);
  fs.writeFileSync(cfgPath, JSON.stringify({ launch: 'none', excluded_paths: [excludedProject] }), 'utf8');
  check('excluded_paths 明确排除目录及其子目录', !lib.projectEnabled(excludedProject)
    && lib.projectExcluded(excludedProject) === excludedProject && lib.projectEnabled(project));
  const excludedHook = runHook('user-prompt-submit', { session_id: excludedSession });
  check('排除目录不注入自动生效指令', excludedHook.stdout.trim() === '', excludedHook.stdout.slice(0, 120));
  fs.writeFileSync(cfgPath, JSON.stringify({ launch: 'none', excluded_paths: ['relative/path'] }), 'utf8');
  let invalidExcludedPath = false;
  try { lib.loadConfig(); } catch (err) { invalidExcludedPath = /excluded_paths/.test(err.message); }
  check('excluded_paths 相对路径不会被静默忽略', invalidExcludedPath);
  fs.writeFileSync(cfgPath, cfgBefore, 'utf8');
}

// ---------------------------------------------------------------- 13. 同项目多目标与档案隔离
section('13. 同项目多目标、目标识别与档案隔离');
{
  const goalSessionA = 'session_goal_a';
  const goalSessionB = 'session_goal_b';
  mkSession(goalSessionA, project, 1000);
  mkSession(goalSessionB, project, 1000);
  runHook('user-prompt-submit', { session_id: goalSessionA });
  runHook('user-prompt-submit', { session_id: goalSessionB });
  const defaultArchiveA = lib.defaultGoalArchive(project, lib.defaultGoalId(goalSessionA));
  const defaultArchiveB = lib.defaultGoalArchive(project, lib.defaultGoalId(goalSessionB));
  const defaultState = lib.loadState();
  check('同项目两个新会话默认获得不同目标档案', defaultState.sessions[goalSessionA].goal_archive === defaultArchiveA
    && defaultState.sessions[goalSessionB].goal_archive === defaultArchiveB
    && defaultArchiveA !== defaultArchiveB, `${defaultArchiveA} / ${defaultArchiveB}`);
  check('默认目标档案不指向共享根档案', defaultArchiveA !== path.join(project, lib.ARCHIVE_FILENAME)
    && defaultArchiveB !== path.join(project, lib.ARCHIVE_FILENAME));
  const goalRun = mcpRun([
    { jsonrpc: '2.0', id: 1301, method: 'tools/call', params: { name: 'get_context_status', arguments: { goal_id: lib.defaultGoalId(goalSessionB) } } },
    { jsonrpc: '2.0', id: 1302, method: 'tools/call', params: { name: 'get_context_status', arguments: { cwd: project } } },
    { jsonrpc: '2.0', id: 1303, method: 'tools/call', params: { name: 'get_relay_context', arguments: { session_id: goalSessionA } } },
    { jsonrpc: '2.0', id: 1304, method: 'tools/call', params: { name: 'get_relay_context', arguments: { session_id: goalSessionB } } },
    { jsonrpc: '2.0', id: 1305, method: 'tools/call', params: { name: 'get_relay_context', arguments: { cwd: project } } },
  ]);
  const goalBStatus = toolResult(goalRun.map[1301]);
  const sameCwd = toolResult(goalRun.map[1302]);
  const defaultReadA = toolResult(goalRun.map[1303]);
  const defaultReadB = toolResult(goalRun.map[1304]);
  const guessedRead = toolResult(goalRun.map[1305]);
  check('同项目会话可用默认 goal_id 精确识别', !goalBStatus.isError && goalBStatus.json
    && goalBStatus.json.session_id === goalSessionB && goalBStatus.json.goal.id === lib.defaultGoalId(goalSessionB), goalBStatus.text.slice(0, 180));
  check('同项目 cwd 查询只给候选不擅自选中', sameCwd.json && sameCwd.json.session_id === null
    && sameCwd.json.candidates.some(c => c.goal_id === lib.defaultGoalId(goalSessionA))
    && sameCwd.json.candidates.some(c => c.goal_id === lib.defaultGoalId(goalSessionB)));
  check('两个默认目标各自读取独立档案', !defaultReadA.isError && !defaultReadB.isError
    && defaultReadA.json.archive_path === defaultArchiveA && defaultReadB.json.archive_path === defaultArchiveB);
  check('仅凭同项目 cwd 读取档案会拒绝猜测', guessedRead.isError && /不会仅凭 cwd|无法安全判断/.test(guessedRead.text),
    guessedRead.text.slice(0, 180));

  const writeGoalArchive = (name, marker) => {
    const file = path.join(project, '.lighthouse', 'goals', `${name}.md`);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, [
      `# ${marker}`, '',
      '## 七 本项目所需能力', '- Skill: test-skill', '',
      '## 八 用户长期指令与阶段目标', `- ${marker} 完成后暂停`, '',
    ].join('\n'), 'utf8');
    return file;
  };
  const archiveA = writeGoalArchive('goal-a', '目标甲');
  const archiveB = writeGoalArchive('goal-b', '目标乙');
  const makeGoalArgs = (session, id, title, archive, marker) => ({
    session_id: session, handoff_prompt: `${marker} 交接`,
    goal_id: id, goal_title: title, goal_objective: `只完成${marker}`,
    goal_archive: archive, required_capabilities: '- Skill: test-skill',
    user_directives: `- ${marker} 完成后暂停`, work_line: 'toolchain', handoff_intent: 'await_user',
  });
  const argsA = makeGoalArgs(goalSessionA, 'goal_A', '目标甲', archiveA, '目标甲');
  recordSwitchCall(goalSessionA, argsA);
  const runA = mcpRun([{ jsonrpc: '2.0', id: 1310, method: 'tools/call', params: { name: 'request_window_switch', arguments: argsA } }]);
  const resultA = toolResult(runA.map[1310]);
  check('目标甲真实交班成功并携带目标身份', !resultA.isError && resultA.json
    && resultA.json.goal.id === 'goal_A' && resultA.json.goal.archive_path === archiveA
    && resultA.json.handoff_id, resultA.text.slice(0, 220));
  const consumeA = path.join(project, lib.HANDOFF_FILENAME);
  check('消费文件绑定交接ID与目标ID', fs.existsSync(consumeA)
    && fs.readFileSync(consumeA, 'utf8').includes('目标ID：goal_A'));
  fs.rmSync(consumeA, { force: true });

  const argsB = makeGoalArgs(goalSessionB, 'goal_B', '目标乙', archiveB, '目标乙');
  recordSwitchCall(goalSessionB, argsB);
  const runB = mcpRun([{ jsonrpc: '2.0', id: 1311, method: 'tools/call', params: { name: 'request_window_switch', arguments: argsB } }]);
  const resultB = toolResult(runB.map[1311]);
  check('目标乙真实交班成功且不复用甲身份', !resultB.isError && resultB.json
    && resultB.json.goal.id === 'goal_B' && resultB.json.goal.archive_path === archiveB
    && resultB.json.handoff_id !== resultA.json.handoff_id, resultB.text.slice(0, 220));
  fs.rmSync(consumeA, { force: true });

  const relayRead = mcpRun([
    { jsonrpc: '2.0', id: 1312, method: 'tools/call', params: { name: 'get_relay_context', arguments: { goal_id: 'goal_A' } } },
    { jsonrpc: '2.0', id: 1313, method: 'tools/call', params: { name: 'get_relay_context', arguments: { goal_id: 'goal_B' } } },
    { jsonrpc: '2.0', id: 1314, method: 'tools/call', params: { name: 'get_monitor_state', arguments: {} } },
  ]);
  const readA = toolResult(relayRead.map[1312]);
  const readB = toolResult(relayRead.map[1313]);
  const monitor = toolResult(relayRead.map[1314]);
  check('goal_A 读取自己的档案', !readA.isError && readA.json && readA.json.archive_path === archiveA
    && readA.json.sections.user_directives.includes('目标甲'), readA.text.slice(0, 180));
  check('goal_B 读取自己的档案', !readB.isError && readB.json && readB.json.archive_path === archiveB
    && readB.json.sections.user_directives.includes('目标乙'), readB.text.slice(0, 180));
  check('监视状态列出两个独立目标', monitor.json && ['goal_A', 'goal_B'].every(id => monitor.json.goals.some(g => g.id === id)));
  const goalState = lib.loadState();
  check('来源会话与交接记录均保留目标绑定', goalState.sessions[goalSessionA].goal_id === 'goal_A'
    && goalState.sessions[goalSessionB].goal_id === 'goal_B'
    && goalState.handoffs.some(h => h.goal_id === 'goal_A') && goalState.handoffs.some(h => h.goal_id === 'goal_B'));

  const goalSessionC = 'session_goal_c';
  mkSession(goalSessionC, project, 1000);
  runHook('user-prompt-submit', { session_id: goalSessionC });
  const switchExistingArgs = {
    session_id: goalSessionC, handoff_prompt: '汇合到既有目标甲', goal_id: 'goal_A',
    required_capabilities: '- Skill: test-skill', user_directives: '- 目标甲完成后暂停',
    work_line: 'toolchain', handoff_intent: 'await_user', dry_run: true,
  };
  recordSwitchCall(goalSessionC, switchExistingArgs);
  const switchExistingRun = mcpRun([{ jsonrpc: '2.0', id: 1320, method: 'tools/call', params: { name: 'request_window_switch', arguments: switchExistingArgs } }]);
  const switchExisting = toolResult(switchExistingRun.map[1320]);
  check('显式汇合既有目标时使用该目标而非当前会话档案', !switchExisting.isError && switchExisting.json
    && switchExisting.json.goal.archive_path === archiveA && switchExisting.json.goal.title === '目标甲',
    switchExisting.text.slice(0, 200));

  const switchNewArgs = {
    session_id: goalSessionC, handoff_prompt: '切换到全新目标丙', goal_id: 'goal_C_new',
    required_capabilities: '- Skill: test-skill', user_directives: '- 目标丙完成后暂停',
    work_line: 'production', handoff_intent: 'continue', dry_run: true,
  };
  recordSwitchCall(goalSessionC, switchNewArgs);
  const switchNewRun = mcpRun([{ jsonrpc: '2.0', id: 1321, method: 'tools/call', params: { name: 'request_window_switch', arguments: switchNewArgs } }]);
  const switchNew = toolResult(switchNewRun.map[1321]);
  check('显式新建目标不会继承当前会话或共享根档案', !switchNew.isError && switchNew.json
    && switchNew.json.goal.archive_path === lib.defaultGoalArchive(project, 'goal_C_new')
    && switchNew.json.goal.archive_path !== defaultArchiveA, switchNew.text.slice(0, 200));
  check('目标档案 slug 相似时也由哈希防碰撞', lib.defaultGoalArchive(project, 'goal/a')
    !== lib.defaultGoalArchive(project, 'goal:a'));

  let crossProject = false;
  try {
    lib.upsertGoal(goalState, { id: 'goal_A', projectRoot: emptyProject, sessionId: goalSessionA });
  } catch (err) { crossProject = /另一个项目|跨项目/.test(err.message); }
  check('目标禁止跨项目串接', crossProject);
  let escaped = false;
  try { lib.resolveGoalArchive(project, '../outside.md'); } catch { escaped = true; }
  check('目标档案禁止逃出项目目录', escaped);
}

// ---------------------------------------------------------------- 14. API 真实性与目标预注册
section('14. API 异常、断连防重放与目标预注册');
{
  const instancesDir = path.join(tmpHome, 'server', 'instances');
  fs.mkdirSync(instancesDir, { recursive: true });
  fs.writeFileSync(path.join(tmpHome, 'server.token'), 'test-token', 'utf8');
  const cfgPath = path.join(tmpHome, 'lighthouse', 'config.json');
  const cfgBefore = fs.readFileSync(cfgPath, 'utf8');
  fs.writeFileSync(cfgPath, JSON.stringify({ launch: 'none', api_attempts: 1 }), 'utf8');

  let mode = 'ok';
  let profile400Pending = false;
  let createdCount = 0;
  let promptCount = 0;
  let profileCount = 0;
  const profileBodies = [];
  let lastPrompt = '';
  const server = http.createServer((req, res) => {
    let body = '';
    req.on('data', c => { body += c; });
    req.on('end', () => {
      let parsed = null;
      try { parsed = body ? JSON.parse(body) : null; } catch { /* 忽略 */ }
      const send = (data) => {
        res.writeHead(200, { 'content-type': 'application/json' });
        res.end(JSON.stringify({ code: 0, data }));
      };
      if (req.method === 'GET' && req.url === '/api/v1/workspaces') return send({ items: [{ id: 'ws_good' }] });
      if (req.method === 'GET' && req.url.startsWith('/api/v1/sessions/')) {
        return send({
          id: 'session_api_source', title: 'API源会话', agent_config: { model: 'test/model', permission_mode: 'auto' },
          workspace_id: 'ws_good', metadata: { cwd: project }, status: 'idle', last_prompt: lastPrompt,
        });
      }
      if (req.method === 'POST' && req.url === '/api/v1/sessions') {
        createdCount++;
        if (mode === 'drop-create') return req.socket.destroy();
        return send({ id: 'session_api_target', workspace_id: 'ws_good' });
      }
      if (req.method === 'POST' && /\/profile$/.test(req.url)) {
        profileCount++;
        profileBodies.push(parsed && parsed.agent_config);
        if (mode === 'profile-500') {
          res.writeHead(500, { 'content-type': 'application/json' });
          return res.end(JSON.stringify({ error: 'profile failed' }));
        }
        if (mode === 'profile-400-once' && profile400Pending) {
          profile400Pending = false;
          res.writeHead(400, { 'content-type': 'application/json' });
          return res.end(JSON.stringify({ error: 'unknown agent_config field' }));
        }
        return send({});
      }
      if (req.method === 'POST' && /\/prompts$/.test(req.url)) {
        promptCount++;
        lastPrompt = parsed && parsed.content && parsed.content[0] ? parsed.content[0].text : '';
        if (mode === 'http-500-prompt') {
          res.writeHead(500, { 'content-type': 'application/json' });
          return res.end(JSON.stringify({ error: 'prompt failed' }));
        }
        if (mode === 'empty-prompt') {
          lastPrompt = '';
          res.writeHead(204);
          return res.end();
        }
        if (mode === 'drop-prompt-unknown') {
          lastPrompt = 'unrelated';
          return req.socket.destroy();
        }
        if (mode === 'drop-prompt-recover') return req.socket.destroy();
        return send({ status: 'queued' });
      }
      res.writeHead(404, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ error: 'not found' }));
    });
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  fs.writeFileSync(path.join(instancesDir, 'fake-negative.json'), JSON.stringify({
    host: '127.0.0.1', port: server.address().port, heartbeat_at: Date.now(), server_id: 'fake-negative',
  }), 'utf8');

  const info = {
    id: 'session_api_source', title: 'API源会话', agent_config: { model: 'test/model', permission_mode: 'auto' },
    workspace_id: 'ws_good', metadata: { cwd: project },
  };
  const launchWith = async (nextMode, handoffId) => {
    mode = nextMode;
    profile400Pending = nextMode === 'profile-400-once';
    return lib.launchKimiSession({
      sessionId: 'session_api_source', cwd: project, handoffPrompt: '异常测试', sessionInfo: info, handoffId,
    });
  };

  let before = createdCount;
  let r = await launchWith('drop-create', 'h_drop_create');
  check('create 响应丢失时不重复创建', !r.ok && r.outcome === 'unknown' && createdCount - before === 1, JSON.stringify(r));
  r = await launchWith('http-500-prompt', 'h_http_500');
  check('prompt HTTP 500 不会被当成成功', !r.ok && r.outcome === 'needs_recovery' && /HTTP 500/.test(r.error), r.error || '');
  r = await launchWith('empty-prompt', 'h_empty_prompt');
  check('prompt 空 204 不会被当成已接受', !r.ok && /空 2xx/.test(r.error), r.error || '');
  before = profileBodies.length;
  r = await launchWith('profile-500', 'h_profile_500');
  check('profile 500 不静默降级为仅 model', !r.ok
    && profileBodies.slice(before).every(c => c && c.permission_mode === 'auto')
    && !r.warnings.some(w => w.includes('仅继承')), r.error || '');
  r = await launchWith('profile-400-once', 'h_profile_400');
  check('profile 明确字段错误才降级且给警告', r.ok && r.warnings.some(w => w.includes('仅继承 model')), JSON.stringify(r.warnings));
  before = promptCount;
  r = await launchWith('drop-prompt-unknown', 'h_drop_unknown');
  check('prompt 结果不明时不重复投递', !r.ok && promptCount - before === 1 && r.outcome === 'needs_recovery', JSON.stringify(r));
  before = promptCount;
  r = await launchWith('drop-prompt-recover', 'h_drop_recover');
  check('断连后按交接ID核实可避免重复投递', r.ok && promptCount - before === 1, JSON.stringify(r));

  const runMcpAsync = requests => new Promise(resolve => {
    const child = spawn(process.execPath, [MCP], {
      env: { ...process.env, KIMI_CODE_HOME: tmpHome, LIGHTHOUSE_NO_CLIPBOARD: '1' }, stdio: ['pipe', 'pipe', 'pipe'],
    });
    let stdout = '';
    let stderr = '';
    child.stdout.on('data', d => { stdout += d; });
    child.stderr.on('data', d => { stderr += d; });
    child.on('close', status => {
      const map = {};
      for (const line of stdout.trim().split('\n')) {
        if (!line) continue;
        try { const m = JSON.parse(line); if (m.id !== undefined) map[m.id] = m; } catch { /* 忽略 */ }
      }
      resolve({ map, stdout, stderr, status });
    });
    child.stdin.end(requests.map(x => JSON.stringify(x)).join('\n') + '\n');
  });

  mkSession('session_api_source', project, 1000);
  runHook('user-prompt-submit', { session_id: 'session_api_source' });
  fs.writeFileSync(cfgPath, JSON.stringify({ launch: 'api', api_attempts: 1 }), 'utf8');
  const apiGoalArgs = {
    session_id: 'session_api_source', handoff_prompt: 'API 目标接力',
    goal_id: 'goal_API', goal_title: 'API目标', goal_objective: '验证目标预注册',
    required_capabilities: '- Skill: test-skill', user_directives: '- 验证后暂停',
    work_line: 'production', handoff_intent: 'continue',
  };
  recordSwitchCall('session_api_source', apiGoalArgs);
  mode = 'ok';
  const apiRun = await runMcpAsync([{ jsonrpc: '2.0', id: 1401, method: 'tools/call', params: { name: 'request_window_switch', arguments: apiGoalArgs } }]);
  const apiResult = toolResult(apiRun.map[1401]);
  check('API 交接成功并返回目标身份', !apiResult.isError && apiResult.json
    && apiResult.json.new_session.id === 'session_api_target' && apiResult.json.goal.id === 'goal_API', apiResult.text.slice(0, 240));
  const apiState = lib.loadState();
  check('create 后已注册目标会话及目标ID', !!apiState.sessions.session_api_target
    && apiState.sessions.session_api_target.goal_id === 'goal_API'
    && apiState.sessions.session_api_target.activation_status === 'delivered'
    && apiState.goals.goal_API.last_session_id === 'session_api_target');
  check('API 新目标与接力会话继承同一独立档案', !!apiResult.json
    && apiResult.json.goal.archive_path === lib.defaultGoalArchive(project, 'goal_API')
    && apiState.sessions.session_api_target.goal_archive === apiResult.json.goal.archive_path
    && apiState.goals.goal_API.archive_path === apiResult.json.goal.archive_path);
  check('审计记录准确标记 delivered 与目标会话', !!apiResult.json && fs.existsSync(apiResult.json.record_file)
    && fs.readFileSync(apiResult.json.record_file, 'utf8').includes('交接状态：delivered')
    && fs.readFileSync(apiResult.json.record_file, 'utf8').includes('目标会话：session_api_target'));
  check('实际 prompt 含本窗口 session_id 与交接ID', lastPrompt.includes('目标会话ID（即本窗口 session_id）：session_api_target')
    && lastPrompt.includes(`交接ID：${apiResult.json.handoff_id}`));
  const targetQuery = mcpRun([{ jsonrpc: '2.0', id: 1402, method: 'tools/call', params: { name: 'get_context_status', arguments: { goal_id: 'goal_API' } } }]);
  const targetStatus = toolResult(targetQuery.map[1402]);
  check('无钩子/无 wire 时仍能按 goal_id 找到新会话', !targetStatus.isError && targetStatus.json
    && targetStatus.json.session_id === 'session_api_target' && targetStatus.json.status === 'unknown', targetStatus.text.slice(0, 180));

  fs.writeFileSync(cfgPath, cfgBefore, 'utf8');
  await new Promise(resolve => server.close(resolve));
  fs.rmSync(path.join(instancesDir, 'fake-negative.json'), { force: true });
}

// ---------------------------------------------------------------- 15. --real 文件系统只读
section('15. 真实环境检查的文件系统只读性');
{
  const emptyRealHome = path.join(tmpHome, 'empty-real-home-must-not-be-created');
  const r = spawnSync(process.execPath, [path.join(HERE, 'selftest.mjs'), '--real'], {
    encoding: 'utf8', timeout: 20000,
    env: { ...process.env, KIMI_CODE_HOME: emptyRealHome },
  });
  check('--real 在空 HOME 下也不创建目录/状态文件', !fs.existsSync(emptyRealHome),
    `exit=${r.status} exists=${fs.existsSync(emptyRealHome)}`);
}

// ---------------------------------------------------------------- 16. 测量失效不得冒充健康（2.7.2）
section('16. 测量过期/失效不得判健康');
{
  const cfg0 = lib.loadConfig();
  const freshMs = cfg0.freshness_ms;
  const OLD = Date.now() - freshMs - 60_000;   // 明确超过新鲜度窗口的“旧测量”

  // 造独立会话：wire 里先只有一条很旧的 measured，随后可追加新的 LLM 推进事件。
  const staleSession = 'session_stale_measure';
  const staleWireDir = path.join(tmpHome, 'sessions', 'wd_test', staleSession, 'agents', 'main');
  fs.mkdirSync(staleWireDir, { recursive: true });
  const staleWire = path.join(staleWireDir, 'wire.jsonl');
  fs.writeFileSync(path.join(tmpHome, 'sessions', 'wd_test', staleSession, 'state.json'),
    JSON.stringify({ id: staleSession, cwd: project, createdAt: OLD, updatedAt: OLD }), 'utf8');
  fs.writeFileSync(staleWire,
    JSON.stringify({ type: 'llm.request', modelAlias: 'test/model' }) + '\n'
    + JSON.stringify({ type: 'token_counting.measured', tokens: 10000, time: OLD }) + '\n',
    'utf8');
  lib.updateState(s => {
    lib.registerSession(s, staleSession, project, 'session-start', 'disk');
    s.sessions[staleSession].measure = null;
  });

  // (a) 旧 measured、wire 无新 LLM 推进 → 不得健康（即使 pct 只有 10%）
  const mA = lib.measureSession(staleSession, cfg0, lib.loadState().sessions[staleSession]);
  check('(a) 旧测量被识别为不新鲜', !!mA && mA.fresh === false && mA.stale === true,
    mA ? `fresh=${mA.fresh} stale=${mA.stale} age=${mA.age_ms}` : 'null');
  check('(a) 旧的 10% 不构成健康', !!mA && mA.pct === 10 && mA.fresh === false,
    mA ? `pct=${mA.pct} fresh=${mA.fresh}` : 'null');
  check('(a) 会话仅空闲时不报“在推进却失效”', !!mA && mA.session_busy === false,
    mA ? `busy=${mA.session_busy} wire_active=${mA.wire_active}` : 'null');

  const gateA = spawnSync(process.execPath, [MCP], {
    input: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/call',
      params: { name: 'get_context_status', arguments: { session_id: staleSession } } }) + '\n',
    encoding: 'utf8', timeout: 30000,
    env: { ...process.env, KIMI_CODE_HOME: tmpHome, LIGHTHOUSE_NO_CLIPBOARD: '1' },
  });
  const respA = (gateA.stdout || '').trim().split('\n')
    .map(l => { try { return JSON.parse(l); } catch { return null; } }).filter(Boolean)
    .find(m => m.id === 1);
  const jsonA = toolResult(respA).json || {};
  check('(a) get_context_status 不返回 healthy=true', jsonA.healthy !== true,
    `status=${jsonA.status} healthy=${jsonA.healthy}`);
  check('(a) 过期状态标记为 stale*', typeof jsonA.status === 'string' && jsonA.status.startsWith('stale'),
    `status=${jsonA.status}`);
  check('(a) 提示不再自称“上下文健康”', !/上下文健康/.test(jsonA.hint || ''),
    (jsonA.hint || '').slice(0, 60));
  check('(a) 返回诊断：测量年龄/来源/原因', !!(jsonA.measurement && jsonA.measurement.age_ms != null
    && jsonA.measurement.source && jsonA.measurement.reason),
    JSON.stringify(jsonA.measurement && {
      age: jsonA.measurement.age_ms, src: jsonA.measurement.source, reason: jsonA.measurement.reason }));

  // (b) wire 有新的 LLM 推进却没有新测量 → 不得沿用旧百分比当健康
  fs.appendFileSync(staleWire,
    JSON.stringify({ type: 'turn.prompt', agentId: 'main', turnId: 1, time: Date.now() }) + '\n'
    + JSON.stringify({ type: 'context.append_loop_event', agentId: 'main', time: Date.now() }) + '\n',
    'utf8');
  const mB = lib.measureSession(staleSession, cfg0, lib.loadState().sessions[staleSession]);
  check('(b) 新增事件未带来新测量时明确标记测量不可得', !!mB && typeof mB.miss_reason === 'string' && !!mB.miss_reason,
    mB ? String(mB.miss_reason) : 'null');
  check('(b) 该情形标记为复用缓存 from_cache', !!mB && mB.from_cache === true, mB ? String(mB.from_cache) : 'null');
  check('(b) 仍不得 fresh', !!mB && mB.fresh === false, mB ? String(mB.fresh) : 'null');

  // (c) 新鲜测量恢复 → 状态与提醒正常恢复
  fs.appendFileSync(staleWire,
    JSON.stringify({ type: 'token_counting.turn_recorded', agentId: 'main', turnId: 1, tokens: 40000, time: Date.now() }) + '\n',
    'utf8');
  const mC = lib.measureSession(staleSession, cfg0, lib.loadState().sessions[staleSession]);
  check('(c) 新测量恢复 fresh 且取到新值', !!mC && mC.fresh === true && mC.tokens === 40000 && mC.stale === false,
    mC ? `fresh=${mC.fresh} tokens=${mC.tokens} stale=${mC.stale} src=${mC.source}` : 'null');
  check('(c) 来源标明 turn_recorded', !!mC && mC.source === 'turn_recorded', mC ? String(mC.source) : 'null');
  const gateC = spawnSync(process.execPath, [MCP], {
    input: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/call',
      params: { name: 'get_context_status', arguments: { session_id: staleSession } } }) + '\n',
    encoding: 'utf8', timeout: 30000,
    env: { ...process.env, KIMI_CODE_HOME: tmpHome, LIGHTHOUSE_NO_CLIPBOARD: '1' },
  });
  const jsonC = toolResult((gateC.stdout || '').trim().split('\n')
    .map(l => { try { return JSON.parse(l); } catch { return null; } }).filter(Boolean).find(m => m.id === 1)).json || {};
  check('(c) 恢复后 status=healthy 且 healthy=true', jsonC.status === 'healthy' && jsonC.healthy === true,
    `status=${jsonC.status} healthy=${jsonC.healthy} pct=${jsonC.measured && jsonC.measured.pct}`);

  // (d) 两会话交替读取不得串用缓存
  const cfgD = lib.loadConfig();
  const sA = lib.loadState().sessions[measureSession];
  const mA1 = lib.measureSession(measureSession, cfgD, sA);
  const mB1 = lib.measureSession(staleSession, cfgD, lib.loadState().sessions[staleSession]);
  const mA2 = lib.measureSession(measureSession, cfgD, sA);
  check('(d) 交替读取各自取到本会话值', !!mA1 && !!mB1 && !!mA2
    && mA1.tokens !== mB1.tokens && mA1.tokens === mA2.tokens,
    `A=${mA1 && mA1.tokens} B=${mB1 && mB1.tokens} A2=${mA2 && mA2.tokens}`);
  check('(d) 缓存带 session_id 绑定', !!mA1 && mA1.cache && mA1.cache.session_id === measureSession,
    mA1 && mA1.cache ? String(mA1.cache.session_id) : 'null');
  const foreignCache = { ...mA1.cache, session_id: 'session_someone_else' };
  const stX = lib.loadState();
  stX.sessions[staleSession].measure = { ...foreignCache, file: path.join(staleWireDir, 'wire.jsonl') };
  const mCross = lib.measureSession(staleSession, cfgD, stX.sessions[staleSession]);
  check('(d) 跨会话复用旧缓存被识别并作废', !!mCross && mCross.cache_invalid_reason === 'session-mismatch',
    mCross ? String(mCross.cache_invalid_reason) : 'null');

  // (e) 模型上限未知时不得伪造百分比；测量失效也要能提醒
  const unknownSession = 'session_unknown_limit_stale';
  const uDir = path.join(tmpHome, 'sessions', 'wd_test', unknownSession, 'agents', 'main');
  fs.mkdirSync(uDir, { recursive: true });
  fs.writeFileSync(path.join(tmpHome, 'sessions', 'wd_test', unknownSession, 'state.json'),
    JSON.stringify({ id: unknownSession, cwd: project, createdAt: OLD, updatedAt: OLD }), 'utf8');
  fs.writeFileSync(path.join(uDir, 'wire.jsonl'),
    JSON.stringify({ type: 'token_counting.measured', agentId: 'main', tokens: 90000, time: OLD }) + '\n'
    + JSON.stringify({ type: 'usage.record', agentId: 'main', model: 'no/such-model',
      usage: { inputOther: 5000, output: 100, inputCacheRead: 0, inputCacheCreation: 0 }, time: Date.now() }) + '\n',
    'utf8');
  lib.updateState(s => {
    lib.registerSession(s, unknownSession, project, 'session-start', 'disk');
    s.sessions[unknownSession].measure = null;
  });
  const mE = lib.measureSession(unknownSession, cfgD, lib.loadState().sessions[unknownSession]);
  check('(e) 未知上限不伪造 pct', !!mE && mE.limit_known === false && mE.pct === null,
    mE ? `limit_known=${mE.limit_known} pct=${mE.pct} model=${mE.model}` : 'null');
  check('(e) usage.record 也能取到测量值', !!mE && mE.tokens === 5100 && mE.source === 'usage',
    mE ? `tokens=${mE.tokens} src=${mE.source}` : 'null');

  // (f) 钩子：旧测量 + 会话在推进 → 主动提醒；闲置 → 不骚扰
  const hookStale = 'session_hook_stale';
  const hsDir = path.join(tmpHome, 'sessions', 'wd_test', hookStale, 'agents', 'main');
  fs.mkdirSync(hsDir, { recursive: true });
  fs.writeFileSync(path.join(tmpHome, 'sessions', 'wd_test', hookStale, 'state.json'),
    JSON.stringify({ id: hookStale, cwd: project, createdAt: OLD, updatedAt: Date.now() }), 'utf8');
  const hsWire = path.join(hsDir, 'wire.jsonl');
  fs.writeFileSync(hsWire,
    JSON.stringify({ type: 'token_counting.measured', agentId: 'main', tokens: 20000, time: OLD }) + '\n'
    + JSON.stringify({ type: 'turn.recorded', agentId: 'main', turnId: 1, time: Date.now() }) + '\n',
    'utf8');
  lib.updateState(s => {
    lib.registerSession(s, hookStale, project, 'session-start', 'disk');
    s.sessions[hookStale].measure = null;
    s.sessions[hookStale].id_announced = true;
  });

  // 让“会话在推进”成立：用本地 config 覆盖时限，并把旧测量继续往前推
  fs.writeFileSync(path.join(tmpHome, 'lighthouse', 'config.json'),
    JSON.stringify({ launch: 'none', stale_remind_ms: 1000, stale_block_ms: 2000, wire_active_ms: 600000 }), 'utf8');
  // 关键：追加的是「推进事件」而不是「测量事件」——turn.ended 说明会话在走，
  // 但没有带来新测量，因此测量必须继续被判为失效。
  fs.writeFileSync(hsWire,
    JSON.stringify({ type: 'token_counting.measured', agentId: 'main', tokens: 20000, time: OLD }) + '\n'
    + JSON.stringify({ type: 'turn.ended', agentId: 'main', turnId: 1, time: Date.now() }) + '\n',
    'utf8');
  const hsRun = runHook('user-prompt-submit', { session_id: hookStale, cwd: project });
  check('(f) 测量失效且会话在推进 → 主动提醒收拢交班', /上下文测量失效/.test(hsRun.stdout || ''),
    (hsRun.stdout || '').replace(/\n/g, ' | ').slice(0, 120));

  const hsStop = runHook('stop', { session_id: hookStale, cwd: project });
  check('(f) 失效超过拦截时限 → Stop 在安全点被阻止', hsStop.status === 2,
    `exit=${hsStop.status} err=${(hsStop.stderr || '').replace(/\n/g, ' ').slice(0, 80)}`);

  // (g) 闲置会话（无新 LLM 推进）不因过期而骚扰
  const idleSession = 'session_idle_stale';
  const iDir = path.join(tmpHome, 'sessions', 'wd_test', idleSession, 'agents', 'main');
  fs.mkdirSync(iDir, { recursive: true });
  fs.writeFileSync(path.join(tmpHome, 'sessions', 'wd_test', idleSession, 'state.json'),
    JSON.stringify({ id: idleSession, cwd: project, createdAt: OLD, updatedAt: OLD }), 'utf8');
  const iWire = path.join(iDir, 'wire.jsonl');
  fs.writeFileSync(iWire,
    JSON.stringify({ type: 'token_counting.measured', agentId: 'main', tokens: 20000, time: OLD }) + '\n',
    'utf8');
  // mtime 也回拨到很久以前，模拟真正闲置
  const oldDate = new Date(OLD);
  fs.utimesSync(iWire, oldDate, oldDate);
  lib.updateState(s => {
    lib.registerSession(s, idleSession, project, 'session-start', 'disk');
    s.sessions[idleSession].measure = null;
    s.sessions[idleSession].id_announced = true;
  });
  const idleRun = runHook('user-prompt-submit', { session_id: idleSession, cwd: project });
  check('(g) 闲置会话的过期测量不主动骚扰', !/上下文测量失效/.test(idleRun.stdout || ''),
    (idleRun.stdout || '').replace(/\n/g, ' | ').slice(0, 100) || '(无输出)');
  const idleStop = runHook('stop', { session_id: idleSession, cwd: project });
  check('(g) 闲置会话不因过期被 Stop 拦截', idleStop.status === 0, `exit=${idleStop.status}`);

  // 还原配置，避免影响后续用例
  fs.writeFileSync(path.join(tmpHome, 'lighthouse', 'config.json'),
    JSON.stringify({ launch: 'none' }, null, 2), 'utf8');
}

// ---------------------------------------------------------------- 17. 嵌套项目事故：项目根、剪贴板与人工接力
section('17. 嵌套项目事故：嵌套项目根、真实回执与人工接力');
{
  const parent = path.join(tmpHome, 'nested-parent');
  const parentArchive = path.join(parent, lib.ARCHIVE_FILENAME);
  const archiveText = (marker) => [
    `# ${marker}`, '',
    '## 七 本项目所需能力', '- Skill: test-skill', '',
    '## 八 用户长期指令与阶段目标', `- ${marker} 完成后暂停`, '',
    '## 四 进度快照', '### 下一步', `- 继续${marker}`, '',
  ].join('\n');
  fs.mkdirSync(parent, { recursive: true });
  fs.writeFileSync(parentArchive, archiveText('父项目'), 'utf8');

  const child = path.join(parent, '项目目录', '子项目');
  const nestedSession = 'session_nested_root';
  fs.mkdirSync(child, { recursive: true });
  mkSession(nestedSession, child, 60000);
  lib.updateState(s => { lib.registerSession(s, nestedSession, child, 'session-start', 'disk'); });
  check('子项目尚无档案时沿用父项目根', lib.loadState().goals[lib.defaultGoalId(nestedSession)].project_root === parent);
  const childArchive = path.join(child, lib.ARCHIVE_FILENAME);
  fs.writeFileSync(childArchive, archiveText('子项目'), 'utf8');
  let migrationError = '';
  try {
    lib.updateState(s => { lib.registerSession(s, nestedSession, child, 'heartbeat', 'disk'); });
  } catch (err) { migrationError = err.message; }
  const migrated = lib.loadState().goals[lib.defaultGoalId(nestedSession)];
  check('后出现子项目档案时默认目标自动迁移且不抛错', !migrationError && migrated.project_root === child
    && migrated.archive_path === childArchive, migrationError || JSON.stringify(migrated));

  const sharedChild = path.join(parent, '项目目录', 'shared-child');
  const sharedA = 'session_shared_root_a';
  const sharedB = 'session_shared_root_b';
  fs.mkdirSync(sharedChild, { recursive: true });
  mkSession(sharedA, sharedChild, 1000);
  mkSession(sharedB, sharedChild, 1000);
  lib.updateState(s => { lib.registerSession(s, sharedA, sharedChild, 'session-start', 'disk'); });
  fs.writeFileSync(path.join(sharedChild, lib.ARCHIVE_FILENAME), archiveText('共享目标子项目'), 'utf8');
  lib.updateState(s => {
    lib.registerSession(s, sharedB, sharedChild, 'session-start', 'disk');
    lib.upsertGoal(s, {
      id: lib.defaultGoalId(sharedA), projectRoot: parent, sessionId: sharedB,
      archivePath: lib.defaultGoalArchive(parent, lib.defaultGoalId(sharedA)),
    });
  });
  check('其他活动会话共享目标时禁止自动迁移', !lib.canMigrateGoalToNestedRoot(lib.loadState(), {
    id: lib.defaultGoalId(sharedA), projectRoot: sharedChild, sessionId: sharedA, automatic: true,
  }));

  const plainParent = path.join(tmpHome, 'plain-parent');
  const plainChild = path.join(plainParent, 'ordinary-subdir');
  const plainSession = 'session_plain_descendant';
  fs.mkdirSync(plainChild, { recursive: true });
  mkSession(plainSession, plainChild, 1000);
  lib.updateState(s => {
    lib.registerSession(s, plainSession, plainChild, 'session-start', 'disk');
    const id = lib.defaultGoalId(plainSession);
    s.goals[id].project_root = plainParent;
    s.goals[id].archive_path = lib.defaultGoalArchive(plainParent, id);
    s.sessions[plainSession].goal_archive = s.goals[id].archive_path;
  });
  check('普通无标记后代目录不得自动迁移项目根', !lib.canMigrateGoalToNestedRoot(lib.loadState(), {
    id: lib.defaultGoalId(plainSession), projectRoot: plainChild, sessionId: plainSession, automatic: true,
  }));

  const relayChild = path.join(parent, '项目目录', 'relay-child');
  const relaySession = 'session_nested_relay_read';
  fs.mkdirSync(relayChild, { recursive: true });
  mkSession(relaySession, relayChild, 1000);
  lib.updateState(s => { lib.registerSession(s, relaySession, relayChild, 'session-start', 'disk'); });
  const relayArchive = path.join(relayChild, lib.ARCHIVE_FILENAME);
  fs.writeFileSync(relayArchive, archiveText('直接读档迁移'), 'utf8');
  const relayReadRun = mcpRun([{ jsonrpc: '2.0', id: 1701, method: 'tools/call', params: { name: 'get_relay_context', arguments: { session_id: relaySession } } }]);
  const relayReadResult = toolResult(relayReadRun.map[1701]);
  check('get_relay_context 自动收敛旧父根而非误报跨项目', !relayReadResult.isError
    && relayReadResult.json?.project_root === relayChild && relayReadResult.json?.archive_path === relayArchive,
  relayReadResult.text.slice(0, 220));

  const requestChild = path.join(parent, '项目目录', 'request-child');
  const requestSession = 'session_nested_request';
  fs.mkdirSync(requestChild, { recursive: true });
  mkSession(requestSession, requestChild, 1000);
  lib.updateState(s => { lib.registerSession(s, requestSession, requestChild, 'session-start', 'disk'); });
  fs.writeFileSync(path.join(requestChild, lib.ARCHIVE_FILENAME), archiveText('显式子项目根'), 'utf8');
  const explicitArchive = path.join(requestChild, 'explicit-goal.md');
  fs.writeFileSync(explicitArchive, archiveText('显式子项目档案'), 'utf8');
  const nestedArgs = {
    session_id: requestSession, handoff_prompt: '显式迁移到子项目', goal_archive: explicitArchive,
    required_capabilities: '- Skill: test-skill', user_directives: '- 验证后暂停',
    work_line: 'toolchain', handoff_intent: 'await_user', dry_run: true,
  };
  recordSwitchCall(requestSession, nestedArgs);
  const nestedRun = mcpRun([{ jsonrpc: '2.0', id: 1702, method: 'tools/call', params: { name: 'request_window_switch', arguments: nestedArgs } }]);
  const nestedResult = toolResult(nestedRun.map[1702]);
  check('显式项目内档案允许当前目标从父根迁入子根', !nestedResult.isError
    && nestedResult.json?.goal?.project_root === requestChild && nestedResult.json?.goal?.archive_path === explicitArchive,
  nestedResult.text.slice(0, 220));
  check('嵌套根迁移 dry-run 不改正式目标状态', lib.loadState().goals[lib.defaultGoalId(requestSession)].project_root === parent);
  const relativeArgs = { ...nestedArgs, handoff_prompt: '相对路径显式迁移', goal_archive: 'explicit-goal.md' };
  recordSwitchCall(requestSession, relativeArgs);
  const relativeRun = mcpRun([{ jsonrpc: '2.0', id: 1707, method: 'tools/call', params: { name: 'request_window_switch', arguments: relativeArgs } }]);
  const relativeResult = toolResult(relativeRun.map[1707]);
  check('显式嵌套迁移支持相对 goal_archive', !relativeResult.isError
    && relativeResult.json?.goal?.archive_path === explicitArchive, relativeResult.text.slice(0, 200));

  const conflictChild = path.join(parent, '项目目录', 'conflict-child');
  const conflictSession = 'session_hook_goal_conflict';
  fs.mkdirSync(conflictChild, { recursive: true });
  mkSession(conflictSession, conflictChild, 60000);
  lib.updateState(s => {
    lib.registerSession(s, conflictSession, conflictChild, 'session-start', 'disk');
    const sess = s.sessions[conflictSession];
    sess.goal_id = 'goal_unrelated_conflict';
    sess.goal_archive = parentArchive;
    s.goals.goal_unrelated_conflict = {
      id: 'goal_unrelated_conflict', project_root: parent, archive_path: parentArchive,
      created_at: Date.now(), updated_at: Date.now(), status: 'active',
    };
  });
  fs.writeFileSync(path.join(conflictChild, lib.ARCHIVE_FILENAME), archiveText('冲突子项目'), 'utf8');
  const conflictStop = runHook('stop', { session_id: conflictSession });
  check('目标注册冲突不得让超阈值 Stop 失效', conflictStop.status === 2,
    `exit=${conflictStop.status} err=${conflictStop.stderr.slice(0, 140)}`);
  check('冲突夹具确实产生注册异常且 Stop 可见异常', !!lib.loadState().sessions[conflictSession].registration_error
    && /目标注册异常/.test(conflictStop.stderr), conflictStop.stderr.slice(0, 220));
  runHook('subagent-start', { session_id: conflictSession, agentId: 'agent-conflict' });
  check('注册冲突下 SubagentStart 仍记录运行标记', !!lib.loadState().sessions[conflictSession].subagents['agent-conflict']);
  runHook('subagent-stop', { session_id: conflictSession, agentId: 'agent-conflict' });
  check('注册冲突下 SubagentStop 仍清除运行标记', !lib.loadState().sessions[conflictSession].subagents['agent-conflict']);
  lib.updateState(s => { s.sessions[conflictSession].status = 'handed_off'; });
  const reviveHandedOff = runHook('user-prompt-submit', { session_id: conflictSession });
  check('注册冲突不阻止 handed_off 旧窗口复活与提醒', lib.loadState().sessions[conflictSession].status === 'active'
    && /目标注册异常/.test(reviveHandedOff.stdout));
  lib.updateState(s => { s.sessions[conflictSession].status = 'ended'; });
  runHook('user-prompt-submit', { session_id: conflictSession });
  check('注册冲突不阻止 ended 旧窗口复活', lib.loadState().sessions[conflictSession].status === 'active');

  const modelSwitch = 'session_model_switch';
  mkSession(modelSwitch, child, 1000);
  runHook('user-prompt-submit', { session_id: modelSwitch });
  const modelState = lib.loadState();
  const modelMeasure = lib.measureSession(modelSwitch, lib.loadConfig(), modelState.sessions[modelSwitch]);
  lib.updateState(s => { s.sessions[modelSwitch].measure = modelMeasure.cache; });
  appendWireRecord(modelSwitch, 'main', { type: 'profile.bind', modelAlias: 'test/model-b', time: Date.now() });
  const switched = lib.resolveEffectiveModel(modelSwitch, { agent_config: null }, lib.loadState().sessions[modelSwitch]);
  check('已有模型缓存后改选 B 且无新 token 时仍取最新 B', switched.model === 'test/model-b', JSON.stringify(switched));
  appendWireRecord(modelSwitch, 'main', {
    type: 'usage.record', model: 'test/model-c', usage: { inputOther: 1 }, time: Date.now() + 1,
  });
  const newestModel = lib.resolveEffectiveModel(modelSwitch, { agent_config: null });
  check('profile.bind 与 usage.model 不同时按事件位置取最新', newestModel.model === 'test/model-c', JSON.stringify(newestModel));

  const clipboardSession = 'session_clipboard_truth';
  mkSession(clipboardSession, child, 1000);
  runHook('user-prompt-submit', { session_id: clipboardSession });
  const clipboardArgs = {
    session_id: clipboardSession, handoff_prompt: '剪贴板真实回执', dry_run: true,
    required_capabilities: '- Skill: test-skill', user_directives: '- 验证后暂停',
    work_line: 'toolchain', handoff_intent: 'await_user',
  };
  recordSwitchCall(clipboardSession, clipboardArgs);
  const clipboardRun = mcpRun([{ jsonrpc: '2.0', id: 1703, method: 'tools/call', params: { name: 'request_window_switch', arguments: clipboardArgs } }]);
  const clipboardResult = toolResult(clipboardRun.map[1703]);
  check('剪贴板不可用时回执不得声称已复制', !clipboardResult.isError
    && clipboardResult.json?.clipboard_set === false
    && !clipboardResult.json?.next_steps?.some(x => /已放入剪贴板|已复制到剪贴板/.test(x))
    && clipboardResult.json?.next_steps?.some(x => /未写入剪贴板/.test(x)),
  clipboardResult.text.slice(0, 240));

  const manualHandoffId = 'h_manual_verified';
  const manualArchive = path.join(child, '.lighthouse', 'goals', 'manual-goal.md');
  fs.mkdirSync(path.dirname(manualArchive), { recursive: true });
  fs.writeFileSync(manualArchive, archiveText('人工接力目标'), 'utf8');
  lib.updateState(s => {
    s.handoffs.push({
      id: manualHandoffId, from: clipboardSession, to: null, cwd: child, project_root: child,
      goal_id: 'goal_manual_verified', goal_title: '人工接力目标', goal_objective: '验证人工接力绑定',
      goal_archive: manualArchive, at: Date.now(), method: 'api', status: 'failed',
      error: '旧会话未配置模型（agent_config.model 为空），拒绝裸跑新会话；创建前失败',
    });
  });
  const manualTarget = 'session_manual_target';
  mkSession(manualTarget, child, 1000);
  runHook('user-prompt-submit', { session_id: manualTarget });
  const adoptArgs = { session_id: manualTarget, handoff_id: manualHandoffId, goal_id: 'goal_manual_verified' };
  recordAdoptCall(manualTarget, adoptArgs);
  const adoptRun = mcpRun([{ jsonrpc: '2.0', id: 1704, method: 'tools/call', params: { name: 'adopt_handoff', arguments: adoptArgs } }]);
  const adoptResult = toolResult(adoptRun.map[1704]);
  const adoptedState = lib.loadState();
  check('人工新窗口可凭真实交接ID继承既有目标', !adoptResult.isError
    && adoptedState.sessions[manualTarget].goal_id === 'goal_manual_verified'
    && adoptedState.sessions[manualTarget].goal_archive === manualArchive
    && adoptedState.handoffs.find(h => h.id === manualHandoffId)?.to === manualTarget,
  adoptResult.text.slice(0, 240));
  check('人工接管后来源窗口收拢且审计降级可见', adoptResult.json?.source_status === 'handed_off'
    && adoptResult.json?.record_updated === false && adoptResult.json?.warnings?.length > 0,
  JSON.stringify(adoptResult.json?.warnings));

  const forgedTarget = 'session_manual_forged';
  mkSession(forgedTarget, child, 1000);
  runHook('user-prompt-submit', { session_id: forgedTarget });
  const forgedArgs = { session_id: forgedTarget, handoff_id: 'h_not_in_state', goal_id: 'goal_manual_verified' };
  recordAdoptCall(forgedTarget, forgedArgs);
  const forgedRun = mcpRun([{ jsonrpc: '2.0', id: 1705, method: 'tools/call', params: { name: 'adopt_handoff', arguments: forgedArgs } }]);
  const forgedResult = toolResult(forgedRun.map[1705]);
  check('伪造交接ID不能绑定或继承目标', forgedResult.isError
    && lib.loadState().sessions[forgedTarget].goal_id === lib.defaultGoalId(forgedTarget), forgedResult.text.slice(0, 180));

  const adoptRaceTarget = 'session_adopt_race_target';
  mkSession(adoptRaceTarget, child, 1000);
  runHook('user-prompt-submit', { session_id: adoptRaceTarget });
  const adoptRaceIds = ['h_adopt_race_1', 'h_adopt_race_2'];
  lib.updateState(s => {
    adoptRaceIds.forEach((id, index) => s.handoffs.push({
      id, from: index === 0 ? clipboardSession : nestedSession, to: null, cwd: child, project_root: child,
      goal_id: `goal_adopt_race_${index + 1}`, goal_title: `并发人工目标${index + 1}`,
      goal_objective: '验证并发绑定', goal_archive: lib.defaultGoalArchive(child, `goal_adopt_race_${index + 1}`),
      at: Date.now(), method: 'api', status: 'failed', launch_outcome: 'not_created',
    }));
  });
  const adoptRaceArgs = adoptRaceIds.map(handoff_id => ({ session_id: adoptRaceTarget, handoff_id }));
  adoptRaceArgs.forEach(args => recordAdoptCall(adoptRaceTarget, args));
  const adoptAsync = (id, args) => new Promise(resolve => {
    const childProcess = spawn(process.execPath, [MCP], {
      env: { ...process.env, KIMI_CODE_HOME: tmpHome, LIGHTHOUSE_NO_CLIPBOARD: '1' }, stdio: ['pipe', 'pipe', 'pipe'],
    });
    let stdout = '';
    childProcess.stdout.on('data', d => { stdout += d; });
    childProcess.on('close', () => {
      const response = stdout.trim().split('\n').filter(Boolean).map(line => {
        try { return JSON.parse(line); } catch { return null; }
      }).find(x => x && x.id === id);
      resolve(toolResult(response));
    });
    childProcess.stdin.end(JSON.stringify({ jsonrpc: '2.0', id, method: 'tools/call', params: { name: 'adopt_handoff', arguments: args } }) + '\n');
  });
  const adoptRaceResults = await Promise.all([
    adoptAsync(1708, adoptRaceArgs[0]), adoptAsync(1709, adoptRaceArgs[1]),
  ]);
  const adoptRaceState = lib.loadState();
  check('两个交接并发争用同一人工窗口时仅一个成功', adoptRaceResults.filter(r => !r.isError).length === 1
    && adoptRaceResults.filter(r => r.isError).length === 1
    && adoptRaceState.handoffs.filter(h => h.to === adoptRaceTarget).length === 1,
  adoptRaceResults.map(r => r.text.slice(0, 100)).join(' | '));

  const substantiveTarget = 'session_adopt_substantive';
  mkSession(substantiveTarget, child, 1000);
  runHook('user-prompt-submit', { session_id: substantiveTarget });
  const substantiveArchive = lib.goalForSession(lib.loadState(), substantiveTarget).archive_path;
  fs.mkdirSync(path.dirname(substantiveArchive), { recursive: true });
  fs.writeFileSync(substantiveArchive, '# 当前窗口已有独立工作\n', 'utf8');
  lib.updateState(s => s.handoffs.push({
    id: 'h_adopt_substantive', from: nestedSession, to: null, cwd: child, project_root: child,
    goal_id: 'goal_adopt_substantive', goal_title: '不得覆盖现有工作', goal_objective: '验证实质档案保护',
    goal_archive: lib.defaultGoalArchive(child, 'goal_adopt_substantive'), at: Date.now(),
    method: 'api', status: 'failed', launch_outcome: 'not_created',
  }));
  const substantiveArgs = { session_id: substantiveTarget, handoff_id: 'h_adopt_substantive' };
  recordAdoptCall(substantiveTarget, substantiveArgs);
  const substantiveRun = mcpRun([{ jsonrpc: '2.0', id: 1710, method: 'tools/call', params: { name: 'adopt_handoff', arguments: substantiveArgs } }]);
  const substantiveResult = toolResult(substantiveRun.map[1710]);
  check('人工绑定不得覆盖已有实质默认目标档案', substantiveResult.isError && /实质档案/.test(substantiveResult.text)
    && lib.loadState().sessions[substantiveTarget].goal_id === lib.defaultGoalId(substantiveTarget),
  substantiveResult.text.slice(0, 200));

  const unreadableTarget = 'session_adopt_unreadable_archive';
  mkSession(unreadableTarget, child, 1000);
  runHook('user-prompt-submit', { session_id: unreadableTarget });
  const unreadableArchive = lib.goalForSession(lib.loadState(), unreadableTarget).archive_path;
  fs.mkdirSync(unreadableArchive, { recursive: true });
  lib.updateState(s => s.handoffs.push({
    id: 'h_adopt_unreadable', from: nestedSession, to: null, cwd: child, project_root: child,
    goal_id: 'goal_adopt_unreadable', goal_title: '读取异常不得当作不存在', goal_objective: '验证 fail-closed',
    goal_archive: lib.defaultGoalArchive(child, 'goal_adopt_unreadable'), at: Date.now(),
    method: 'api', status: 'failed', launch_outcome: 'not_created',
  }));
  const unreadableArgs = { session_id: unreadableTarget, handoff_id: 'h_adopt_unreadable' };
  recordAdoptCall(unreadableTarget, unreadableArgs);
  const unreadableRun = mcpRun([{ jsonrpc: '2.0', id: 1711, method: 'tools/call', params: { name: 'adopt_handoff', arguments: unreadableArgs } }]);
  const unreadableResult = toolResult(unreadableRun.map[1711]);
  check('默认目标档案读取异常时拒绝绑定而非当作不存在', unreadableResult.isError
    && /无法读取/.test(unreadableResult.text)
    && lib.loadState().sessions[unreadableTarget].goal_id === lib.defaultGoalId(unreadableTarget),
  unreadableResult.text.slice(0, 200));

  const raceSession = 'session_caller_race';
  const raceArgs = {
    session_id: raceSession, handoff_prompt: '主会话凭据延迟落盘', dry_run: true,
    required_capabilities: '- Skill: test-skill', user_directives: '- 验证后暂停',
    work_line: 'toolchain', handoff_intent: 'await_user',
  };
  mkSession(raceSession, child, 1000);
  runHook('user-prompt-submit', { session_id: raceSession });
  const raceRun = new Promise(resolve => {
    const childProcess = spawn(process.execPath, [MCP], {
      env: { ...process.env, KIMI_CODE_HOME: tmpHome, LIGHTHOUSE_NO_CLIPBOARD: '1' }, stdio: ['pipe', 'pipe', 'pipe'],
    });
    let stdout = '';
    childProcess.stdout.on('data', d => { stdout += d; });
    childProcess.on('close', status => {
      const response = stdout.trim().split('\n').filter(Boolean).map(line => {
        try { return JSON.parse(line); } catch { return null; }
      }).find(x => x && x.id === 1706);
      resolve({ response, status });
    });
    childProcess.stdin.end(JSON.stringify({ jsonrpc: '2.0', id: 1706, method: 'tools/call', params: { name: 'request_window_switch', arguments: raceArgs } }) + '\n');
    setTimeout(() => recordSwitchCall(raceSession, raceArgs), 150);
  });
  const raced = await raceRun;
  const raceResult = toolResult(raced.response);
  check('主会话凭据短暂延迟落盘时有界等待后放行', !raceResult.isError && raceResult.json?.caller_agent === 'main',
    raceResult.text.slice(0, 220));
}

// ---------------------------------------------------------------- 18. 嵌套项目事故：API 有效模型、预检与完整回滚
section('18. API 有效模型、dry-run 预检与失败身份回滚');
{
  const instancesDir = path.join(tmpHome, 'server', 'instances');
  fs.mkdirSync(instancesDir, { recursive: true });
  fs.writeFileSync(path.join(tmpHome, 'server.token'), 'test-token', 'utf8');
  const cfgPath = path.join(tmpHome, 'lighthouse', 'config.json');
  const cfgBefore = fs.readFileSync(cfgPath, 'utf8');
  fs.writeFileSync(cfgPath, JSON.stringify({ launch: 'api', api_attempts: 1 }), 'utf8');
  let mode = 'ok';
  let modeSource = null;
  let createdCount = 0;
  const profileBodies = [];
  const server = http.createServer((req, res) => {
    let body = '';
    req.on('data', c => { body += c; });
    req.on('end', () => {
      let parsed = null;
      try { parsed = body ? JSON.parse(body) : null; } catch { /* 忽略 */ }
      const send = (data) => {
        res.writeHead(200, { 'content-type': 'application/json' });
        res.end(JSON.stringify({ code: 0, data }));
      };
      if (req.method === 'GET' && req.url === '/api/v1/workspaces') return send({ items: [{ id: 'ws_good' }] });
      if (req.method === 'GET' && req.url.startsWith('/api/v1/sessions/')) {
        const id = decodeURIComponent(req.url.split('/').pop());
        const hasConfig = id === 'session_api_create_reject';
        return send({
          id, title: '嵌套项目事故回归', agent_config: hasConfig ? { model: 'test/model', permission_mode: 'auto' } : null,
          workspace_id: 'ws_good', cwd: project, status: 'idle', last_prompt: '',
        });
      }
      if (req.method === 'POST' && req.url === '/api/v1/sessions') {
        createdCount++;
        if (mode === 'drop-create') return req.socket.destroy();
        if (mode === 'double-fail' && parsed?.title?.includes('H1双失败')) {
          const poll = () => {
            const h2 = lib.loadState().handoffs.find(h => h.goal_id === 'goal_H2_double_failure');
            if (h2?.status === 'launching') {
              res.writeHead(400, { 'content-type': 'application/json' });
              res.end(JSON.stringify({ code: 400, msg: 'H1 fails first' }));
            } else setTimeout(poll, 20);
          };
          poll();
          return;
        }
        if (mode === 'double-fail' && parsed?.title?.includes('H2双失败')) {
          const poll = () => {
            const h1 = lib.loadState().handoffs.find(h => h.goal_id === 'goal_H1_double_failure');
            if (h1?.status === 'failed') {
              res.writeHead(400, { 'content-type': 'application/json' });
              res.end(JSON.stringify({ code: 400, msg: 'H2 fails second' }));
            } else setTimeout(poll, 20);
          };
          poll();
          return;
        }
        if (mode === 'cross-handoff' && parsed?.title?.includes('H1慢失败')) {
          const started = Date.now();
          const poll = () => {
            const h2 = lib.loadState().handoffs.find(h => h.goal_id === 'goal_H2_success');
            if (h2?.status === 'launched' && h2.to) {
              res.writeHead(400, { 'content-type': 'application/json' });
              res.end(JSON.stringify({ code: 400, msg: 'H1 delayed rejection after H2 success' }));
            } else if (Date.now() - started > 8000) {
              res.writeHead(500, { 'content-type': 'application/json' });
              res.end(JSON.stringify({ error: 'H2 did not complete' }));
            } else setTimeout(poll, 20);
          };
          poll();
          return;
        }
        if (mode === 'create-reject-delete-audit') {
          const relayDir = path.join(project, '.lighthouse', 'relay');
          for (const name of fs.readdirSync(relayDir)) {
            const file = path.join(relayDir, name);
            if (fs.readFileSync(file, 'utf8').includes('审计删除仍回滚')) fs.rmSync(file, { force: true });
          }
        }
        if (mode === 'create-reject-revive') runHook('user-prompt-submit', { session_id: modeSource });
        if (mode === 'create-reject-concurrent') {
          lib.updateState(s => {
            const id = s.sessions[modeSource].goal_id;
            s.goals[id].title = '并发更新标题';
            s.sessions[modeSource].goal_title = '并发更新标题';
          });
        }
        if (mode === 'create-remove-handoff') {
          lib.updateState(s => {
            s.handoffs = s.handoffs.filter(h => !(h.from === modeSource && h.status === 'launching'));
          });
        }
        if (['create-reject', 'create-reject-delete-audit', 'create-reject-revive', 'create-reject-concurrent'].includes(mode)) {
          res.writeHead(400, { 'content-type': 'application/json' });
          return res.end(JSON.stringify({ code: 400, msg: 'explicit create rejection' }));
        }
        if (mode === 'create-500-business') {
          res.writeHead(500, { 'content-type': 'application/json' });
          return res.end(JSON.stringify({ code: 500, msg: 'server outcome unknown' }));
        }
        if (mode === 'create-200-business') {
          res.writeHead(200, { 'content-type': 'application/json' });
          return res.end(JSON.stringify({ code: 49999, msg: 'business outcome unknown' }));
        }
        return send({ id: `session_api_regression_target_${createdCount}`, workspace_id: 'ws_good' });
      }
      if (req.method === 'POST' && /\/profile$/.test(req.url)) {
        profileBodies.push(parsed && parsed.agent_config);
        if (mode === 'profile-reject') {
          res.writeHead(500, { 'content-type': 'application/json' });
          return res.end(JSON.stringify({ error: 'profile rejected after create' }));
        }
        return send({});
      }
      if (req.method === 'POST' && /\/prompts$/.test(req.url)) {
        if (mode === 'drop-prompt') return req.socket.destroy();
        return send({ status: 'queued' });
      }
      res.writeHead(404, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ error: 'not found' }));
    });
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  fs.writeFileSync(path.join(instancesDir, 'dogwang-regression.json'), JSON.stringify({
    host: '127.0.0.1', port: server.address().port, heartbeat_at: Date.now(), server_id: 'dogwang-regression',
  }), 'utf8');

  const runAsync = (id, args) => new Promise(resolve => {
    const childProcess = spawn(process.execPath, [MCP], {
      env: { ...process.env, KIMI_CODE_HOME: tmpHome, LIGHTHOUSE_NO_CLIPBOARD: '1' }, stdio: ['pipe', 'pipe', 'pipe'],
    });
    let stdout = '';
    childProcess.stdout.on('data', d => { stdout += d; });
    childProcess.on('close', () => {
      const response = stdout.trim().split('\n').filter(Boolean).map(line => {
        try { return JSON.parse(line); } catch { return null; }
      }).find(x => x && x.id === id);
      resolve(toolResult(response));
    });
    childProcess.stdin.end(JSON.stringify({ jsonrpc: '2.0', id, method: 'tools/call', params: { name: 'request_window_switch', arguments: args } }) + '\n');
  });
  const apiArgs = (session, marker, extra = {}) => ({
    session_id: session, handoff_prompt: marker,
    required_capabilities: '- Skill: test-skill', user_directives: '- 验证后暂停',
    work_line: 'toolchain', handoff_intent: 'await_user', ...extra,
  });

  const wireSource = 'session_api_wire_model';
  mkSession(wireSource, project, 1000);
  runHook('user-prompt-submit', { session_id: wireSource });
  const wireDryArgs = apiArgs(wireSource, 'wire 有效模型 dry-run', { dry_run: true });
  recordSwitchCall(wireSource, wireDryArgs);
  let beforeCreate = createdCount;
  const wireDry = await runAsync(1801, wireDryArgs);
  check('agent_config 缺失时 dry-run 从 wire 核验实际模型且不建窗', !wireDry.isError
    && wireDry.json?.preflight?.model_source === 'wire' && createdCount === beforeCreate, wireDry.text.slice(0, 240));

  const wireLaunchArgs = apiArgs(wireSource, 'wire 有效模型正式交班');
  recordSwitchCall(wireSource, wireLaunchArgs);
  const wireLaunch = await runAsync(1802, wireLaunchArgs);
  check('agent_config 缺失不再阻断已知实际模型的 API 交班', !wireLaunch.isError
    && wireLaunch.json?.new_session?.id && profileBodies.some(c => c?.model === 'test/model'), wireLaunch.text.slice(0, 240));

  const noModelSource = 'session_api_no_model';
  mkSession(noModelSource, project, 1000);
  const noModelWire = path.join(tmpHome, 'sessions', 'wd_test', noModelSource, 'agents', 'main', 'wire.jsonl');
  fs.writeFileSync(noModelWire, JSON.stringify({ type: 'token_counting.measured', tokens: 1000, time: Date.now() }) + '\n', 'utf8');
  runHook('user-prompt-submit', { session_id: noModelSource });
  const noModelArgs = apiArgs(noModelSource, '完全无模型时预检拒绝', { dry_run: true });
  recordSwitchCall(noModelSource, noModelArgs);
  const handoffsBeforeNoModel = lib.loadState().handoffs.length;
  const noModel = await runAsync(1803, noModelArgs);
  check('wire 也无模型时 dry-run 明确拒绝而非假绿灯', noModel.isError && /有效模型/.test(noModel.text)
    && lib.loadState().handoffs.length === handoffsBeforeNoModel, noModel.text.slice(0, 220));
  const noModelFormalArgs = apiArgs(noModelSource, '无有效模型正式失败需人工记录');
  recordSwitchCall(noModelSource, noModelFormalArgs);
  const noModelFormal = await runAsync(1806, noModelFormalArgs);
  const noModelState = lib.loadState();
  const noModelRecord = noModelState.handoffs.find(h => h.from === noModelSource && h.status === 'failed');
  check('正式预检失败留下 not_created 审计且不改来源目标', noModelFormal.isError && !!noModelRecord
    && noModelRecord.launch_outcome === 'not_created' && fs.existsSync(noModelRecord.record_file)
    && noModelState.sessions[noModelSource].goal_id === lib.defaultGoalId(noModelSource)
    && noModelFormal.text.includes(`交接ID：${noModelRecord.id}`), noModelFormal.text.slice(0, 240));
  const preflightTarget = 'session_preflight_manual_target';
  mkSession(preflightTarget, project, 1000);
  runHook('user-prompt-submit', { session_id: preflightTarget });
  const preflightAdoptArgs = { session_id: preflightTarget, handoff_id: noModelRecord.id, goal_id: noModelRecord.goal_id };
  recordAdoptCall(preflightTarget, preflightAdoptArgs);
  const preflightAdoptRun = mcpRun([{ jsonrpc: '2.0', id: 1807, method: 'tools/call', params: { name: 'adopt_handoff', arguments: preflightAdoptArgs } }]);
  const preflightAdopt = toolResult(preflightAdoptRun.map[1807]);
  check('新版正式预检失败记录可直接用于人工目标绑定', !preflightAdopt.isError
    && preflightAdopt.json?.goal?.id === noModelRecord.goal_id
    && preflightAdopt.json?.record_updated === true, preflightAdopt.text.slice(0, 220));

  const rejectSource = 'session_api_create_reject';
  mkSession(rejectSource, project, 1000);
  runHook('user-prompt-submit', { session_id: rejectSource });
  const beforeReject = lib.loadState().sessions[rejectSource];
  const originalGoal = {
    goal_id: beforeReject.goal_id, goal_title: beforeReject.goal_title,
    goal_objective: beforeReject.goal_objective, goal_archive: beforeReject.goal_archive,
  };
  const rejectArgs = apiArgs(rejectSource, '创建前明确失败完整回滚', {
    goal_id: 'goal_create_reject', goal_title: '失败不得改绑来源目标', goal_objective: '验证回滚',
  });
  recordSwitchCall(rejectSource, rejectArgs);
  mode = 'create-reject';
  const rejected = await runAsync(1804, rejectArgs);
  const afterReject = lib.loadState();
  const rejectedSource = afterReject.sessions[rejectSource];
  check('创建前失败后恢复来源会话全部目标字段', rejected.isError
    && rejectedSource.status === 'active'
    && rejectedSource.goal_id === originalGoal.goal_id
    && rejectedSource.goal_title === originalGoal.goal_title
    && rejectedSource.goal_objective === originalGoal.goal_objective
    && rejectedSource.goal_archive === originalGoal.goal_archive
    && !afterReject.goals.goal_create_reject, rejected.text.slice(0, 240));
  const rejectedRecord = afterReject.handoffs.find(h => h.from === rejectSource && h.goal_id === 'goal_create_reject');
  check('明确创建拒绝记录为 not_created 而非结果不明', rejectedRecord?.status === 'failed'
    && rejectedRecord?.launch_outcome === 'not_created', JSON.stringify(rejectedRecord));

  const partialSource = 'session_api_create_reject';
  const partialArgs = apiArgs(partialSource, '创建后失败保留目标注册', {
    goal_id: 'goal_partial_created', goal_title: '部分创建目标', goal_objective: '验证恢复边界',
  });
  recordSwitchCall(partialSource, partialArgs);
  mode = 'profile-reject';
  const partialResult = await runAsync(1805, partialArgs);
  const partialState = lib.loadState();
  const partialRecord = partialState.handoffs.find(h => h.from === partialSource && h.goal_id === 'goal_partial_created');
  const partialTarget = partialRecord?.to;
  check('创建后失败仍恢复来源目标且保留目标会话注册', partialResult.isError
    && partialState.sessions[partialSource].goal_id === originalGoal.goal_id
    && partialState.sessions[partialSource].status === 'active'
    && !!partialTarget && partialState.sessions[partialTarget]?.goal_id === 'goal_partial_created'
    && partialState.goals.goal_partial_created?.last_session_id === partialTarget,
  partialResult.text.slice(0, 240));
  check('创建后失败明确标记 needs_recovery', partialRecord?.status === 'failed'
    && partialRecord?.launch_outcome === 'needs_recovery', JSON.stringify(partialRecord));

  for (const [testMode, marker] of [['create-500-business', 'HTTP500业务错误'], ['create-200-business', 'HTTP200业务错误']]) {
    const source = `session_${testMode}`;
    mkSession(source, project, 1000);
    runHook('user-prompt-submit', { session_id: source });
    const goalId = `goal_${testMode}`;
    const args = apiArgs(source, marker, { goal_id: goalId });
    recordSwitchCall(source, args);
    mode = testMode;
    modeSource = source;
    const result = await runAsync(1810, args);
    const record = lib.loadState().handoffs.find(h => h.from === source && h.goal_id === goalId);
    check(`${marker} 不得误标 not_created`, result.isError && record?.launch_outcome === 'unknown'
      && !record.to && !!lib.loadState().sessions[source], result.text.slice(0, 200));
  }

  const auditSource = 'session_audit_delete_rollback';
  mkSession(auditSource, project, 1000);
  runHook('user-prompt-submit', { session_id: auditSource });
  const auditOriginalGoal = lib.loadState().sessions[auditSource].goal_id;
  const auditArgs = apiArgs(auditSource, '审计删除仍回滚', { goal_id: 'goal_audit_delete_rollback' });
  recordSwitchCall(auditSource, auditArgs);
  mode = 'create-reject-delete-audit';
  modeSource = auditSource;
  const auditFailure = await runAsync(1811, auditArgs);
  const auditState = lib.loadState();
  check('审计记录删除不得阻断来源身份回滚', auditFailure.isError
    && auditState.sessions[auditSource].status === 'active'
    && auditState.sessions[auditSource].goal_id === auditOriginalGoal
    && !auditState.goals.goal_audit_delete_rollback, auditFailure.text.slice(0, 220));

  const reviveSource = 'session_revive_during_create';
  mkSession(reviveSource, project, 1000);
  runHook('user-prompt-submit', { session_id: reviveSource });
  const reviveOriginalGoal = lib.loadState().sessions[reviveSource].goal_id;
  const reviveArgs = apiArgs(reviveSource, '创建期间旧窗复活后失败', { goal_id: 'goal_revive_during_create' });
  recordSwitchCall(reviveSource, reviveArgs);
  mode = 'create-reject-revive';
  modeSource = reviveSource;
  const reviveFailure = await runAsync(1812, reviveArgs);
  check('旧窗在创建期间复活后失败仍恢复目标字段', reviveFailure.isError
    && lib.loadState().sessions[reviveSource].status === 'active'
    && lib.loadState().sessions[reviveSource].goal_id === reviveOriginalGoal
    && !lib.loadState().goals.goal_revive_during_create, reviveFailure.text.slice(0, 220));

  const concurrentSource = 'session_concurrent_goal_update';
  mkSession(concurrentSource, project, 1000);
  runHook('user-prompt-submit', { session_id: concurrentSource });
  const concurrentGoalId = lib.loadState().sessions[concurrentSource].goal_id;
  const concurrentArgs = apiArgs(concurrentSource, '并发目标更新不得被晚到失败覆盖');
  recordSwitchCall(concurrentSource, concurrentArgs);
  mode = 'create-reject-concurrent';
  modeSource = concurrentSource;
  const concurrentFailure = await runAsync(1813, concurrentArgs);
  check('晚到失败回滚不得覆盖并发目标更新', concurrentFailure.isError
    && lib.loadState().goals[concurrentGoalId].title === '并发更新标题'
    && lib.loadState().sessions[concurrentSource].goal_title === '并发更新标题', concurrentFailure.text.slice(0, 220));

  const removedSource = 'session_oncreated_record_missing';
  mkSession(removedSource, project, 1000);
  runHook('user-prompt-submit', { session_id: removedSource });
  const removedOriginalGoal = lib.loadState().sessions[removedSource].goal_id;
  const removedArgs = apiArgs(removedSource, '创建后交接记录缺失', { goal_id: 'goal_oncreated_missing' });
  recordSwitchCall(removedSource, removedArgs);
  mode = 'create-remove-handoff';
  modeSource = removedSource;
  const removedResult = await runAsync(1814, removedArgs);
  const removedState = lib.loadState();
  check('创建后注册证据缺失时如实报告且仍恢复来源', removedResult.isError
    && /registration_preserved=false/.test(removedResult.text)
    && removedState.sessions[removedSource].goal_id === removedOriginalGoal
    && !Object.values(removedState.sessions).some(s => s.goal_id === 'goal_oncreated_missing'),
  removedResult.text.slice(0, 240));

  for (const disconnectMode of ['drop-create', 'drop-prompt']) {
    const source = `session_mcp_${disconnectMode}`;
    const goalId = `goal_mcp_${disconnectMode}`;
    mkSession(source, project, 1000);
    runHook('user-prompt-submit', { session_id: source });
    const original = lib.loadState().sessions[source].goal_id;
    const args = apiArgs(source, `完整MCP ${disconnectMode}`, { goal_id: goalId });
    recordSwitchCall(source, args);
    mode = disconnectMode;
    modeSource = source;
    const result = await runAsync(1820, args);
    const stateAfter = lib.loadState();
    const record = stateAfter.handoffs.find(h => h.from === source && h.goal_id === goalId);
    if (disconnectMode === 'drop-create') {
      check('完整 MCP create 断连后来源恢复且记录 unknown', result.isError
        && record?.launch_outcome === 'unknown' && !record.to
        && stateAfter.sessions[source].status === 'active'
        && stateAfter.sessions[source].goal_id === original && !stateAfter.goals[goalId],
      JSON.stringify(record));
    } else {
      check('完整 MCP prompt 断连后来源恢复且目标注册保留', result.isError
        && record?.launch_outcome === 'needs_recovery' && !!record.to
        && stateAfter.sessions[source].status === 'active'
        && stateAfter.sessions[source].goal_id === original
        && stateAfter.sessions[record.to]?.goal_id === goalId
        && stateAfter.goals[goalId]?.last_session_id === record.to,
      JSON.stringify(record));
    }
  }

  const crossSource = 'session_cross_handoff_race';
  mkSession(crossSource, project, 1000);
  runHook('user-prompt-submit', { session_id: crossSource });
  const h1Args = apiArgs(crossSource, 'H1 较旧交接迟到失败', {
    goal_id: 'goal_H1_slow_failure', goal_title: 'H1慢失败',
  });
  recordSwitchCall(crossSource, h1Args);
  mode = 'cross-handoff';
  modeSource = crossSource;
  const h1Promise = runAsync(1901, h1Args);
  const waitStart = Date.now();
  while (!lib.loadState().handoffs.some(h => h.goal_id === 'goal_H1_slow_failure' && h.status === 'launching')) {
    if (Date.now() - waitStart > 5000) throw new Error('H1 未进入 launching');
    await new Promise(resolve => setTimeout(resolve, 20));
  }
  runHook('user-prompt-submit', { session_id: crossSource });
  const h2Args = apiArgs(crossSource, 'H2 较新交接先成功', {
    goal_id: 'goal_H2_success', goal_title: 'H2快成功',
  });
  recordSwitchCall(crossSource, h2Args);
  const h2Promise = runAsync(1902, h2Args);
  const [h1Result, h2Result] = await Promise.all([h1Promise, h2Promise]);
  const crossState = lib.loadState();
  const h1Record = crossState.handoffs.find(h => h.goal_id === 'goal_H1_slow_failure');
  const h2Record = crossState.handoffs.find(h => h.goal_id === 'goal_H2_success');
  check('H2 较新成功交接收拢来源后 H1 迟到失败不得复活旧窗', h1Result.isError && !h2Result.isError
    && h1Record?.status === 'failed' && h2Record?.status === 'launched' && !!h2Record.to
    && crossState.sessions[crossSource].status === 'handed_off'
    && crossState.sessions[crossSource].handoff_owner === h2Record.id,
  `H1=${h1Result.text.slice(0, 120)} H2=${h2Result.text.slice(0, 120)}`);
  check('H1 迟到回滚不影响 H2 目标与目标会话注册', !!h2Record?.to
    && crossState.sessions[h2Record.to]?.goal_id === 'goal_H2_success'
    && crossState.goals.goal_H2_success?.last_session_id === h2Record.to
    && crossState.sessions[crossSource].goal_id === 'goal_H2_success', JSON.stringify(h2Record));

  const doubleSource = 'session_double_failure_order';
  mkSession(doubleSource, project, 1000);
  runHook('user-prompt-submit', { session_id: doubleSource });
  const doubleOriginal = lib.loadState().sessions[doubleSource].goal_id;
  const doubleH1Args = apiArgs(doubleSource, '双失败 H1 先回滚', {
    goal_id: 'goal_H1_double_failure', goal_title: 'H1双失败',
  });
  recordSwitchCall(doubleSource, doubleH1Args);
  mode = 'double-fail';
  modeSource = doubleSource;
  const doubleH1Promise = runAsync(1903, doubleH1Args);
  const doubleWait = Date.now();
  while (!lib.loadState().handoffs.some(h => h.goal_id === 'goal_H1_double_failure' && h.status === 'launching')) {
    if (Date.now() - doubleWait > 5000) throw new Error('双失败 H1 未进入 launching');
    await new Promise(resolve => setTimeout(resolve, 20));
  }
  runHook('user-prompt-submit', { session_id: doubleSource });
  const doubleH2Args = apiArgs(doubleSource, '双失败 H2 后回滚', {
    goal_id: 'goal_H2_double_failure', goal_title: 'H2双失败',
  });
  recordSwitchCall(doubleSource, doubleH2Args);
  const doubleH2Promise = runAsync(1904, doubleH2Args);
  const [doubleH1, doubleH2] = await Promise.all([doubleH1Promise, doubleH2Promise]);
  const doubleState = lib.loadState();
  const doubleSourceAfter = doubleState.sessions[doubleSource];
  check('双失败反向回滚恢复最初目标而非失败 H1 快照', doubleH1.isError && doubleH2.isError
    && doubleSourceAfter.status === 'active' && doubleSourceAfter.goal_id === doubleOriginal
    && !doubleSourceAfter.handoff_owner
    && doubleSourceAfter.goal_id !== 'goal_H1_double_failure'
    && doubleSourceAfter.goal_id !== 'goal_H2_double_failure',
  JSON.stringify(doubleSourceAfter));
  check('双失败后 G1/G2 新目标注册均清理且交接保留失败审计', !doubleState.goals.goal_H1_double_failure
    && !doubleState.goals.goal_H2_double_failure
    && doubleState.handoffs.find(h => h.goal_id === 'goal_H1_double_failure')?.status === 'failed'
    && doubleState.handoffs.find(h => h.goal_id === 'goal_H2_double_failure')?.status === 'failed',
  JSON.stringify(doubleState.handoffs.filter(h => h.from === doubleSource)));

  fs.writeFileSync(cfgPath, cfgBefore, 'utf8');
  await new Promise(resolve => server.close(resolve));
  fs.rmSync(path.join(instancesDir, 'dogwang-regression.json'), { force: true });
}

// ---------------------------------------------------------------- 汇总
console.log(`\n结果：PASS ${pass} / FAIL ${fail}`);
if (fail) {
  console.log('失败项：');
  for (const f of failures) console.log(`  - ${f}`);
  console.log(`临时目录保留：${tmpHome}`);
  process.exit(1);
}
if (keep) {
  console.log(`临时目录保留（--keep）：${tmpHome}`);
} else {
  try { fs.rmSync(tmpHome, { recursive: true, force: true }); } catch { /* 忽略 */ }
  console.log('临时目录已清理。');
}
process.exit(0);
