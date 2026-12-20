// 灯塔协议 · 上下文守卫钩子（2.8.0）
// 2.8.0：目标注册异常单独报告，不再跳过上下文测量、提醒与 Stop。
// 2.7.2：测量过期不得当健康——失效超宽限主动提醒，再超时限在 Stop 拦截；闲置会话不骚扰。
// 2.7.1：Start/Stop/心跳与状态查询按终止证据回收残留；真实运行继续隔离与阻断。
// 2.7：短句编号通知；每 +5 个百分点跨档提醒；新档位起持续 Stop；用户可 defer。
// 2.6：面板开启即全局生效；首条消息下发当前目标的独立档案；disabled/excluded_paths 可关闭。
// 挂在 UserPromptSubmit / Stop / PostToolUse / SessionHeartbeat / SessionStart / SessionEnd /
//      PreCompact / PostCompact / SubagentStart / SubagentStop 上。
// 设计原则：fail-open（任何异常都放行，绝不妨碍用户工作）；状态写入统一走 lib.updateState 的锁。
//
// 2.4 关键变化（子代理隔离）：
// - SubagentStart/Stop 维护「子代理运行标记」；子代理回合的 Stop 不再拦截、不再发换窗提醒
//   （2026-10-22 事故：回读子代理被 Stop 提醒逼着交班，并顺手改了接手必读）。
// - 子代理运行期间，PreCompact/PostCompact/PostToolUse/未知通道一律跳过；用户消息（只来自主会话）
//   与 heartbeat 照常处理。
//
// 2.1 关键变化：
// - 首个用户消息注入本窗口 session_id，模型永远知道该传哪个 id（多窗口不再靠猜）
// - PostToolUse 不再测量（只注册/续 last_seen），heartbeat 每 60 秒测量一次
// - PreCompact/PostCompact 重置提醒，压缩后可重新武装；上下文回落后自动重置
// - 模型上限未知时不按百分比告警，只发一次「请设置 model_limit」提醒
// - Stop 支持 enforce=once|every-turn；用户叫停必须调用 defer_handoff（不能只写一句话）

import * as lib from '../assistant/lib.mjs';

const channel = process.argv[2] || 'unknown';

function readStdin() {
  return new Promise(resolve => {
    let data = '';
    let done = false;
    const finish = () => { if (done) return; done = true; resolve(data); };
    process.stdin.on('data', c => { data += c; });
    process.stdin.on('end', finish);
    process.stdin.on('error', finish);
    setTimeout(finish, 10000).unref();
  });
}

// 兼容顶层字段与 inputData/input_data 嵌套（不同客户端版本可能不同）
function field(payload, names) {
  const sources = [payload, payload.input_data, payload.inputData].filter(Boolean);
  for (const src of sources) {
    for (const n of names) {
      if (src[n] !== undefined && src[n] !== null) return src[n];
    }
  }
  return undefined;
}

function sidOf(p) {
  const v = field(p, ['session_id', 'sessionId']);
  return v == null ? null : String(v).trim() || null;
}

function agentNameOf(p) {
  const v = field(p, ['agentId', 'agent_id', 'agentName', 'agent_name']);
  return v == null ? null : String(v).trim() || null;
}

function idLine(sessionId, cwd) {
  return `【灯塔】本窗口 session_id=${sessionId}${cwd ? `；项目目录=${cwd}` : ''}。`
    + '调用 get_context_status / request_window_switch / adopt_handoff / defer_handoff 时请带上这个 session_id，避免多窗口串扰。';
}

function activationMessage(sessionId, cwd, sess) {
  const root = lib.findProjectRoot(cwd) || cwd;
  const goalId = (sess && sess.goal_id) || lib.defaultGoalId(sessionId);
  const archive = (sess && sess.goal_archive) || lib.defaultGoalArchive(root, goalId);
  return [
    idLine(sessionId, cwd),
    `【灯塔自动生效】插件已全局启用，无需 init 或 enabled 标记。当前目标ID=${goalId}；目标档案=${archive}。立即读取该档案并完成验签；若档案不存在，按当前任务创建此目标档案，不得改读项目根或其他目标档案。本回合第一段必须以“灯塔已亮：当前进度＝…，下一步＝…。验签：…”开头。`,
    '若首条用户消息含【灯塔接力包】：先读其中的目标ID、目标档案、工作线与接管意图；本窗口 session_id 以接力包末尾的投递凭证或本行为准。不要用同项目其他目标的档案代替。',
  ].join('\n');
}

function handoffInstructions(sessionId, cwd, sess) {
  if (sess && sess.registration_error) {
    return [
      '按顺序执行：',
      '1. 保存正在修改的文件。',
      '2. 目标身份未确认：不得写入任何目标档案，不得改读其他目标，也不得直接交班。',
      `3. 用 get_context_status(session_id="${sessionId}") 核对现实，并先修复注册错误。`,
      '4. 身份恢复后重新测量；若仍超阈值，再按正常流程交班。',
    ].join('\n');
  }
  const root = lib.findProjectRoot(cwd) || cwd;
  const goalId = (sess && sess.goal_id) || lib.defaultGoalId(sessionId);
  const archive = (sess && sess.goal_archive) || lib.defaultGoalArchive(root, goalId);
  return [
    '按顺序执行：',
    '1. 保存正在修改的文件。',
    `2. 把当前进度写入本目标的进度档案：${archive}`,
    `3. 调用 get_relay_context(session_id="${sessionId}")。`,
    `4. 按返回内容调用 request_window_switch，带上 handoff_prompt 和 session_id="${sessionId}"。`,
    '5. 看到 ok:true 后，停止本窗口工作。',
    '不要只回复“收到”，不要跳过步骤或开始新的任务。',
    `只有用户明确说“不换窗”时，才调用 defer_handoff(session_id="${sessionId}")。`,
  ].join('\n');
}

function softReminder(m, sessionId, cwd, sess) {
  return [
    '【必须换窗，不要继续当前任务】',
    `这个窗口的内容已经太多（${m.pct}%），需要换到新窗口继续。`,
    handoffInstructions(sessionId, cwd, sess),
  ].join('\n');
}

function unknownLimitMessage(m, cfg, sessionId) {
  return [
    `【灯塔换窗助手】无法确认本窗口模型的上限（modelAlias=${m.model || '未知'}），已测 tokens=${m.tokens}。`,
    '为避免误报，本次不按百分比告警。请二选一：',
    '① 在 ~/.kimi-code/lighthouse/config.json 设置 "model_limit": <数字>；',
    '② 检查 ~/.kimi-code/config.toml 是否包含该模型的 max_context_size。',
    `本窗口会话ID：${sessionId}`,
  ].join('\n');
}

function staleMeasureMessage(m, cfg, sessionId, cwd, sess) {
  const age = m && m.age_ms != null ? `${Math.round(m.age_ms / 1000)}s` : '未知';
  const last = m && m.measured_at ? new Date(m.measured_at).toISOString() : '未知';
  return [
    '【上下文测量失效，建议收拢并交班】',
    `这个窗口的测量已经 ${age} 没有更新（上次测量 ${last}，tokens=${m ? m.tokens : '?'}`
    + `${m && m.pct != null ? `，约 ${m.pct}%（过期值，不可当健康）` : ''}）。`,
    '会话仍在推进却没有新测量，说明插件拿不到当前上下文量，不能继续当作“还很空”来跑。',
    handoffInstructions(sessionId, cwd, sess),
  ].join('\n');
}

function stopBlockMessage(m, sessionId, cwd, sess) {
  return [
    '【必须换窗，不能直接结束】',
    `这个窗口的内容已经太多（${m.pct}%），本次结束已被阻止。`,
    handoffInstructions(sessionId, cwd, sess),
  ].join('\n');
}

function staleStopBlockMessage(m, sessionId, cwd, sess) {
  const age = m && m.age_ms != null ? `${Math.round(m.age_ms / 1000)}s` : '未知';
  return [
    '【上下文测量持续失效，不能直接结束】',
    `这个窗口的测量已经 ${age} 没有更新（上次 tokens=${m ? m.tokens : '?'}，`
    + (m && m.pct != null ? `约 ${m.pct}% 是过期值` : '无百分比')
    + '），而会话仍在推进。继续跑等于在没有仪表的情况下加长窗口。',
    handoffInstructions(sessionId, cwd, sess),
  ].join('\n');
}

async function main() {
  const raw = await readStdin();
  let payload = {};
  try { payload = JSON.parse(raw || '{}'); } catch { payload = {}; }

  const sessionId = sidOf(payload);
  if (!sessionId) {
    lib.log('guard: missing session_id', channel);
    return;
  }

  // 2.4 子代理生命周期：只维护运行标记，不测量、不提醒、不拦截、不抢监视目标
  if (channel === 'subagent-start' || channel === 'subagent-stop') {
    const agentName = agentNameOf(payload);
    const diskCwd = lib.resolveSessionCwd(sessionId);
    let registrationError = null;
    const recovered = lib.updateState(s => {
      try {
        lib.registerSession(s, sessionId, diskCwd, channel, diskCwd ? 'disk' : 'payload');
      } catch (err) {
        registrationError = err && err.message ? err.message : String(err);
      }
      if (channel === 'subagent-start') {
        const stale = lib.reconcileSubagentMarkers(s, sessionId);
        lib.recordSubagentStart(s, sessionId, agentName);
        return stale;
      }
      lib.recordSubagentStop(s, sessionId, agentName);
      return lib.reconcileSubagentMarkers(s, sessionId);
    }, { required: false });
    if (Array.isArray(recovered) && recovered.length) {
      lib.log('subagent-recovered', sessionId, recovered.join(','));
    }
    if (registrationError) lib.log('guard-registration-error:', channel, sessionId, registrationError);
    lib.log(channel, sessionId, agentName || '');
    return;
  }

  const payloadCwdRaw = field(payload, ['cwd']);
  const payloadCwd = payloadCwdRaw == null ? null : String(payloadCwdRaw).trim() || null;

  const cfg = lib.loadConfig();
  const diskCwd = lib.resolveSessionCwd(sessionId);
  // 插件面板开启即全局生效；仅最近的 disabled 标记或 excluded_paths 可关闭。
  const projectOn = !!(diskCwd && lib.projectEnabled(diskCwd, cfg));
  // 显式停用/排除目录不做 wire 测量和周期状态写入。
  if (!projectOn && ['heartbeat', 'post-tool-use', 'stop', 'pre-compact', 'post-compact'].includes(channel)) return;
  let snap = lib.loadState();
  let sess0 = snap.sessions[sessionId] || null;
  if (sess0 && lib.subagentMarkers(sess0).length
      && ['user-prompt-submit', 'heartbeat', 'stop', 'session-start', 'session-end'].includes(channel)) {
    const recovered = lib.updateState(s => lib.reconcileSubagentMarkers(s, sessionId), { required: false });
    if (Array.isArray(recovered) && recovered.length) {
      lib.log('subagent-recovered', sessionId, recovered.join(','));
      snap = lib.loadState();
      sess0 = snap.sessions[sessionId] || null;
    }
  }

  // 2.4：有子代理在跑时，除「用户消息 / 心跳 / 会话起止」外的通道都归属不明，
  // 一律不测量、不提醒、不拦截。Stop 是重点：子代理的 Stop 绝不能被当成主窗口超阈值。
  const subagentsRunning = lib.runningSubagents(sessionId, sess0);
  if (subagentsRunning.length
      && channel !== 'user-prompt-submit'
      && channel !== 'heartbeat'
      && channel !== 'session-start'
      && channel !== 'session-end') {
    lib.log('skip', channel, sessionId, 'subagent running:', subagentsRunning.map(s => s.agentId).join(','));
    return;
  }

  // PostToolUse 节流：已有会话且 10 秒内刚写过，直接跳过（心跳会兜底续 last_seen）
  if (channel === 'post-tool-use' && sess0 && Date.now() - (snap.last_persist || 0) < 10000) return;

  // 只有启用项目的这三个通道需要实时测量；其余用事件自带字段或只注册
  const needMeasure = projectOn && (channel === 'user-prompt-submit' || channel === 'stop' || channel === 'heartbeat');
  const m = needMeasure ? lib.measureSession(sessionId, cfg, sess0) : null;

  let registrationError = null;
  let logRegistrationError = false;
  const result = lib.updateState(s => {
    try {
      lib.registerSession(s, sessionId, diskCwd, channel, diskCwd ? 'disk' : 'payload');
    } catch (err) {
      registrationError = err && err.message ? err.message : String(err);
    }
    const sess = s.sessions[sessionId];
    if (!sess) return null;
    if (registrationError) {
      const previousError = sess.registration_error || null;
      const previousLogAt = Number(sess.registration_error_logged_at) || 0;
      logRegistrationError = previousError !== registrationError || Date.now() - previousLogAt > 600000;
      sess.registration_error = registrationError;
      if (logRegistrationError) sess.registration_error_logged_at = Date.now();
    } else {
      delete sess.registration_error;
      delete sess.registration_error_logged_at;
    }
    // 事件 cwd 只作为线索存档，绝不当项目目录
    if (payloadCwd && !sess.cwd_hint) sess.cwd_hint = payloadCwd;
    if (channel === 'user-prompt-submit' && ['pending', 'delivered'].includes(sess.activation_status)) {
      sess.activation_status = 'prompt_seen';
      sess.first_prompt_seen_at = Date.now();
    }

    // defer 到期：恢复提醒
    if (sess.skip_until && Date.now() >= sess.skip_until) {
      sess.skip_until = 0;
      sess.skip_reason = null;
      sess.alerts = lib.emptyAlerts();
    }

    if (m && m.cache) sess.measure = m.cache;

    // 上下文回落/压缩后自动重置提醒（回温后能再次提醒）。
    // 过期测量不得用来重置或压低提醒：只有 fresh 的百分比才允许参与判定。
    if (m && m.pct != null && m.fresh) {
      const prev = sess.alerts.last_pct;
      if ((prev != null && m.pct < prev - 15) || m.pct < cfg.threshold * 100 * 0.8) {
        sess.alerts.soft = false;
        sess.alerts.stop = false;
        sess.alerts.soft_band = null;
      }
      sess.alerts.last_pct = m.pct;
      if (m.limit_known) sess.alerts.unknown_limit = false;
      sess.alerts.last_measure_source = m.source || null;
    }

    const out = { announce: false, soft: false, unknown: false, block: false, staleRemind: false, logLine: null };

    if (channel === 'user-prompt-submit' && projectOn && !sess.id_announced) {
      sess.id_announced = true;
      out.announce = true;
    }
    // 每次会话启动（含恢复旧会话）都重新下发一次 id：新模型可能没见过上一模型记住的 id
    if (channel === 'session-start') {
      sess.id_announced = false;
      sess.subagents = {};
      sess.subagent_last_seen = 0;
    }

    const over = !!(m && m.fresh && m.limit_known && m.pct != null && m.pct >= cfg.threshold * 100);
    const band = over
      ? Math.max(0, Math.floor((m.pct - cfg.threshold * 100) / cfg.reminder_step_pct))
      : null;
    const previousSoftBand = Number.isFinite(sess.alerts.soft_band) ? sess.alerts.soft_band : 0;
    const active = sess.status === 'active';
    const canPrompt = active && !sess.skip_until && projectOn;

    // 测量失效：会话仍在推进（wire 有比测量更新的 LLM 事件）却拿不到新测量。
    // 宽限期后主动提醒；更长时间仍在推进则在 Stop 安全点拦截。
    // 会话只是空闲（用户离开、没有新 LLM 推进）不报警，避免误伤。
    const measureAge = m && m.age_ms != null ? m.age_ms : null;
    const measureStale = !!(m && !m.fresh && m.session_busy && measureAge != null);
    const staleWarn = measureStale && measureAge >= cfg.stale_remind_ms;
    const staleBlock = measureStale && measureAge >= cfg.stale_block_ms;
    if (channel === 'user-prompt-submit' && canPrompt && staleWarn) {
      const lastAt = Number(sess.alerts.measure_invalid_at) || 0;
      if (Date.now() - lastAt >= cfg.stale_remind_interval_ms) {
        sess.alerts.measure_invalid_at = Date.now();
        sess.alerts.measure_invalid_count = (sess.alerts.measure_invalid_count || 0) + 1;
        out.staleRemind = true;
        out.logLine = `stale-measure-reminder ${sessionId} age=${Math.round(measureAge / 1000)}s `
          + `source=${m.source || 'unknown'} tokens=${m.tokens} count=${sess.alerts.measure_invalid_count}`;
      }
    }

    if (channel === 'user-prompt-submit' && canPrompt && over
        && (!sess.alerts.soft || band > previousSoftBand)) {
      sess.alerts.soft = true;
      sess.alerts.soft_band = band;
      sess.alerts.last_soft_pct = m.pct;
      sess.alerts.soft_count = (sess.alerts.soft_count || 0) + 1;
      if (band > previousSoftBand) sess.alerts.stop = false;
      out.soft = true;
      out.logLine = `soft-reminder ${sessionId} ${m.pct}% band=${band} count=${sess.alerts.soft_count}`;
    }
    if (channel === 'user-prompt-submit' && canPrompt && m && !m.limit_known
        && m.tokens >= cfg.unknown_limit_warn_tokens && !sess.alerts.unknown_limit) {
      sess.alerts.unknown_limit = true;
      out.unknown = true;
    }
    if (channel === 'stop' && canPrompt && over) {
      const persistent = cfg.enforce === 'every-turn' || band >= 1;
      if (persistent) {
        if (Date.now() - (sess.alerts.last_stop_block_at || 0) > 20000) {
          out.block = true;
          sess.alerts.last_stop_block_at = Date.now();
          sess.alerts.stop_blocks = (sess.alerts.stop_blocks || 0) + 1;
          out.logLine = `stop-block ${sessionId} ${m.pct}% band=${band} count=${sess.alerts.stop_blocks}`;
        }
      } else if (!sess.alerts.stop) {
        out.block = true;
        sess.alerts.stop = true;
        sess.alerts.stop_blocks = (sess.alerts.stop_blocks || 0) + 1;
        out.logLine = `stop-block ${sessionId} ${m.pct}% band=${band} count=${sess.alerts.stop_blocks}`;
      }
    }
    // 测量失效 + 会话仍在推进 + 超过拦截时限：在 Stop 安全点拦截，不允许继续硬扛。
    if (channel === 'stop' && canPrompt && staleBlock && !out.block) {
      if (Date.now() - (sess.alerts.last_stop_block_at || 0) > 20000) {
        out.block = true;
        sess.alerts.last_stop_block_at = Date.now();
        sess.alerts.measure_blocks = (sess.alerts.measure_blocks || 0) + 1;
        out.logLine = `stop-block-stale ${sessionId} age=${Math.round(measureAge / 1000)}s `
          + `count=${sess.alerts.measure_blocks}`;
      }
    }

    if (channel === 'pre-compact') {
      sess.pre_compact_at = Date.now();
      const tc = Number(field(payload, ['tokenCount', 'token_count']));
      sess.pre_compact_tokens = Number.isFinite(tc) ? tc : (m ? m.tokens : null);
      sess.compaction_pending = true;
      // 压缩前把提醒重新武装：压缩后若仍高，下一次 prompt/Stop 会再次提醒
      sess.alerts.soft = false;
      sess.alerts.stop = false;
    }
    if (channel === 'post-compact') {
      sess.last_compaction_at = Date.now();
      const after = Number(field(payload, ['estimatedTokenCount', 'estimated_token_count']));
      sess.tokens_after = Number.isFinite(after) ? after : null;
      sess.compaction_pending = false;
      sess.measure = null;          // 旧缓存作废，下次重新测
      sess.alerts = lib.emptyAlerts();
    }
    if (channel === 'session-end') {
      sess.ended_at = Date.now();
      if (sess.status !== 'handed_off') sess.status = 'ended';
      if (s.current === sessionId) s.current = null;
      sess.subagents = {};
      sess.subagent_last_seen = 0;
    }

    // 心跳日志：只在百分比变化 ≥1 或 10 分钟未记时写一行，避免 2MB/3天 的噪声
    if (channel === 'heartbeat' && m && projectOn) {
      const last = sess.log_last;
      const pct = m.pct == null ? null : m.pct;
      const changed = !last
        || (last.pct == null) !== (pct == null)
        || (last.pct != null && pct != null && Math.abs(pct - last.pct) >= 1);
      if (changed || Date.now() - ((last && last.at) || 0) > 600000) {
        sess.log_last = { pct, at: Date.now() };
        out.logLine = `heartbeat ${sessionId} ${pct == null ? 'unknown' : pct + '%'}`
          + (m.limit_known ? '' : ` (limit unknown: ${m.model || 'no alias'})`)
          + (m.stale ? ' (stale)' : '');
      }
    }

    s.last_persist = Date.now();
    return {
      out,
      sess: { ...sess },
      cwd: diskCwd || (sess.cwd_source === 'disk' ? sess.cwd : null),
    };
  }, { required: false });

  if (!result) return;
  const { out, sess, cwd } = result;
  if (out.logLine) lib.log(out.logLine);
  if (registrationError && logRegistrationError) lib.log('guard-registration-error:', sessionId, registrationError);

  if (channel === 'user-prompt-submit') {
    const lines = [];
    if (registrationError) lines.push(`【灯塔目标注册异常】${registrationError}\n目标身份需修复，但上下文测量与提醒仍继续；不要因本错误停用 Stop 或改读其他目标档案。`);
    if (out.announce && !registrationError) lines.push(activationMessage(sessionId, cwd, sess));
    if (out.unknown) lines.push(unknownLimitMessage(m, cfg, sessionId));
    if (out.soft) lines.push(softReminder(m, sessionId, cwd, sess));
    if (out.staleRemind) lines.push(staleMeasureMessage(m, cfg, sessionId, cwd, sess));
    if (lines.length) console.log(lines.join('\n'));
    return;
  }

  if (channel === 'stop') {
    if (out.block) {
      const msg = m && !m.fresh && sess.alerts.measure_blocks
        ? staleStopBlockMessage(m, sessionId, cwd, sess)
        : stopBlockMessage(m, sessionId, cwd, sess);
      console.error(msg + (registrationError ? `\n【灯塔目标注册异常】${registrationError}\n目标身份仍需修复；本次 Stop 未被该异常跳过。` : ''));
      process.exitCode = 2;
    }
    return;
  }

  if (channel === 'pre-compact') {
    lib.log('pre-compact', sessionId, 'tokens=', sess.pre_compact_tokens == null ? '?' : sess.pre_compact_tokens);
    return;
  }
  if (channel === 'post-compact') {
    lib.log('post-compact', sessionId, 'tokens_after=', sess.tokens_after == null ? '?' : sess.tokens_after);
    return;
  }
  if (channel === 'session-start') {
    lib.log('session-start', sessionId, cwd || '');
    return;
  }
  if (channel === 'session-end') {
    lib.log('session-end', sessionId);
    return;
  }
  // post-tool-use / heartbeat / 未知通道：不输出
}

main()
  .catch(err => { try { lib.log('guard error:', err && err.message ? err.message : String(err)); } catch { /* 忽略 */ } })
  .finally(() => { try { process.stdin.destroy(); } catch { /* 忽略 */ } });
