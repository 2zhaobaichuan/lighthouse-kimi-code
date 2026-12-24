//! The 18 selftest sections (plus 2.4b), executed in ledger order on the shared fixture.

pub mod common;
pub mod s01;
pub mod s02;
pub mod s03;
pub mod s04;
pub mod s05;
pub mod s06;
pub mod s07;
pub mod s07b;
pub mod s08;
pub mod s09;
pub mod s10;
pub mod s11;
pub mod s12;
pub mod s13;
pub mod s14;
pub mod s15;
pub mod s16;
pub mod s17;
pub mod s18;

use crate::selftest::ctx::Ctx;

pub fn run_all(ctx: &mut Ctx) {
    s01::run(ctx);
    s02::run(ctx);
    s03::run(ctx);
    s04::run(ctx);
    s05::run(ctx);
    s06::run(ctx);
    s07::run(ctx);
    s07b::run(ctx);
    s08::run(ctx);
    s09::run(ctx);
    s10::run(ctx);
    s11::run(ctx);
    s12::run(ctx);
    s13::run(ctx);
    s14::run(ctx);
    s15::run(ctx);
    s16::run(ctx);
    s17::run(ctx);
    s18::run(ctx);
    crate::selftest::rchecks::run_all(ctx);
}
