//! §2 测量、增量缓存与 stale (selftest.mjs:363-395, HOST-EXISTING-008..013).

use lh_core::measure::{MeasureResult, measure_session};
use serde_json::{Value, json};

use crate::selftest::checks::common::{load_cfg, num_str, update_locked};
use crate::selftest::ctx::Ctx;
use crate::selftest::fixture::{SESSION_MEASURE, append_json_line};
use crate::selftest::support::now_ms;

fn measure_cache(ctx: &Ctx) -> Option<Value> {
    ctx.load_state()
        .sessions
        .get(SESSION_MEASURE)
        .and_then(|sess| sess.measure.as_ref())
        .map(|m| Value::Object(m.clone()))
}

fn store_cache(ctx: &Ctx, m: &MeasureResult) {
    let cache = match m.cache.to_value() {
        Value::Object(map) => map,
        _ => return,
    };
    update_locked(&ctx.paths, move |state| {
        if let Some(sess) = state.sessions.get_mut(SESSION_MEASURE) {
            sess.measure = Some(cache.clone());
        }
    });
}

fn detail(m: &Option<MeasureResult>, with_stale: bool) -> String {
    match m {
        Some(mm) if with_stale => format!("{} stale={}", num_str(mm.tokens), mm.stale),
        Some(mm) => num_str(mm.tokens),
        None => "null".to_string(),
    }
}

pub fn run(ctx: &mut Ctx) {
    let cfg = load_cfg(&ctx.paths);
    let cache = measure_cache(ctx);
    let m1 = measure_session(&ctx.paths, SESSION_MEASURE, &cfg, cache.as_ref(), now_ms());
    ctx.check_n(
        8,
        m1.as_ref().map(|m| m.tokens == 60000.0).unwrap_or(false),
        detail(&m1, false),
    );
    ctx.check_n(
        9,
        m1.as_ref().map(|m| m.pct == Some(60.0)).unwrap_or(false),
        m1.as_ref()
            .and_then(|m| m.pct)
            .map(num_str)
            .unwrap_or_else(|| "null".to_string()),
    );
    ctx.check_n(
        10,
        m1.as_ref().map(|m| m.limit_known).unwrap_or(false),
        m1.as_ref()
            .map(|m| format!("limit_known={}", m.limit_known))
            .unwrap_or_else(|| "null".to_string()),
    );

    let Some(m1) = &m1 else {
        ctx.check_n(11, false, "m1=null");
        ctx.check_n(12, false, "m1=null");
        ctx.check_n(13, false, "m1=null");
        return;
    };
    store_cache(ctx, m1);
    let _ = append_json_line(
        &ctx.main_wire,
        &json!({"type": "token_counting.measured", "tokens": 70000, "time": now_ms()}),
    );
    let st2_cache = measure_cache(ctx);
    let m2 = measure_session(
        &ctx.paths,
        SESSION_MEASURE,
        &cfg,
        st2_cache.as_ref(),
        now_ms(),
    );
    ctx.check_n(
        11,
        m2.as_ref()
            .map(|m| m.tokens == 70000.0 && !m.stale)
            .unwrap_or(false),
        detail(&m2, true),
    );

    let Some(m2) = &m2 else {
        ctx.check_n(12, false, "m2=null");
        ctx.check_n(13, false, "m2=null");
        return;
    };
    store_cache(ctx, m2);
    let _ = append_json_line(
        &ctx.main_wire,
        &json!({"type": "tool.result", "text": "x".repeat(1_200_000)}),
    );
    let st3_cache = measure_cache(ctx);
    let m3 = measure_session(
        &ctx.paths,
        SESSION_MEASURE,
        &cfg,
        st3_cache.as_ref(),
        now_ms(),
    );
    ctx.check_n(
        12,
        m3.as_ref()
            .map(|m| m.tokens == 70000.0 && m.stale)
            .unwrap_or(false),
        detail(&m3, true),
    );

    let Some(m3) = &m3 else {
        ctx.check_n(13, false, "m3=null");
        return;
    };
    store_cache(ctx, m3);
    let _ = append_json_line(
        &ctx.main_wire,
        &json!({"type": "tool.result", "text": "a".repeat(1_100_000)}),
    );
    let _ = append_json_line(
        &ctx.main_wire,
        &json!({"type": "token_counting.measured", "tokens": 80000, "time": now_ms()}),
    );
    let _ = append_json_line(
        &ctx.main_wire,
        &json!({"type": "tool.result", "text": "b".repeat(4_500_000)}),
    );
    let st4_cache = measure_cache(ctx);
    let m4 = measure_session(
        &ctx.paths,
        SESSION_MEASURE,
        &cfg,
        st4_cache.as_ref(),
        now_ms(),
    );
    ctx.check_n(
        13,
        m4.as_ref()
            .map(|m| m.tokens == 70000.0 && m.stale)
            .unwrap_or(false),
        detail(&m4, true),
    );
}
