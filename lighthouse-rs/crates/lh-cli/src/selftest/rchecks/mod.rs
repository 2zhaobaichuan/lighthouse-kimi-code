//! L09 R-ledger checks (28 checks: R03/R04/R06/R07/R08/R09/R11/R12/R13/R14/MIG).
//! Every module is guarded by `catch_unwind`; a panic becomes FAIL outcomes for the
//! section's IDs instead of escaping as a non-completed check.

pub mod common;
pub mod mig;
pub mod r03;
pub mod r04;
pub mod r06;
pub mod r07;
pub mod r08;
pub mod r09;
pub mod r11;
pub mod r12;
pub mod r13;
pub mod r14;

use std::panic::AssertUnwindSafe;

use crate::selftest::ctx::Ctx;
use crate::selftest::harness::CheckOutcome;

const R03_IDS: &[&str] = &["R03-P1", "R03-N1", "R03-N2", "R03-N3", "R03-N4"];
const R04_IDS: &[&str] = &["R04-P1", "R04-N1"];
const R06_IDS: &[&str] = &["R06-P1", "R06-N1", "R06-N2"];
const R07_IDS: &[&str] = &["R07-P1", "R07-N1"];
const R08_IDS: &[&str] = &["R08-P1", "R08-N1"];
const R09_IDS: &[&str] = &["R09-P1", "R09-N1"];
const R11_IDS: &[&str] = &["R11-P1", "R11-N1", "R11-N2"];
const R12_IDS: &[&str] = &["R12-P1", "R12-N1"];
const R13_IDS: &[&str] = &["R13-P1", "R13-N1"];
const R14_IDS: &[&str] = &["R14-P1", "R14-N1"];
const MIG_IDS: &[&str] = &["MIG-P1", "MIG-N1", "MIG-P2"];

fn panic_text(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "panic".to_string()
    }
}

fn run_guarded(ctx: &mut Ctx, ids: &[&str], run: fn(&mut Ctx)) {
    let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| run(ctx)));
    if let Err(payload) = outcome {
        let message = panic_text(payload);
        let detail: String = format!("panic: {message}").chars().take(180).collect();
        for id in ids {
            if !ctx.results.iter().any(|r| r.id == *id) {
                ctx.results.push(CheckOutcome {
                    id: (*id).to_string(),
                    ok: false,
                    detail: detail.clone(),
                });
            }
        }
    }
}

pub fn run_all(ctx: &mut Ctx) {
    run_guarded(ctx, R03_IDS, r03::run);
    run_guarded(ctx, R04_IDS, r04::run);
    run_guarded(ctx, R06_IDS, r06::run);
    run_guarded(ctx, R07_IDS, r07::run);
    run_guarded(ctx, R08_IDS, r08::run);
    run_guarded(ctx, R09_IDS, r09::run);
    run_guarded(ctx, R11_IDS, r11::run);
    run_guarded(ctx, R12_IDS, r12::run);
    run_guarded(ctx, R13_IDS, r13::run);
    run_guarded(ctx, R14_IDS, r14::run);
    run_guarded(ctx, MIG_IDS, mig::run);
}
