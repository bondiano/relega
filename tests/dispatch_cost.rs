//! Reproducible size and latency probe. No network, runtime or JSON in the measured loop.
//! `cargo test --release --locked -p relega --test dispatch_cost -- --ignored --nocapture`

use std::convert::Infallible;
use std::future::ready;
use std::hint::black_box;
use std::mem::size_of_val;
use std::pin::pin;
use std::task::{Context as TaskContext, Poll, Waker};
use std::time::Instant;

use relega::bot::{Bot, Change, Context, Plugin, Program};
use relega::model::Update;
use serde_json::json;

struct IsId(i64);

impl Plugin<(), Infallible, ()> for IsId {
    fn handle(
        &self,
        ctx: Context<'_, (), ()>,
    ) -> impl Future<Output = Result<Change<()>, Infallible>> + Send {
        ready(Ok(if self.0 == ctx.update.update_id {
            Change::Handled
        } else {
            Change::Pass
        }))
    }
}

fn eight(p: impl Program<(), Infallible, ()>, base: i64) -> impl Program<(), Infallible, ()> {
    p.plugin(IsId(base))
        .plugin(IsId(base + 1))
        .plugin(IsId(base + 2))
        .plugin(IsId(base + 3))
        .plugin(IsId(base + 4))
        .plugin(IsId(base + 5))
        .plugin(IsId(base + 6))
        .plugin(IsId(base + 7))
}

fn group(base: i64) -> impl Plugin<(), Infallible, ()> {
    (
        IsId(base),
        IsId(base + 1),
        IsId(base + 2),
        IsId(base + 3),
        IsId(base + 4),
        IsId(base + 5),
        IsId(base + 6),
        IsId(base + 7),
    )
}

fn measure(count: i64, program: &impl Program<(), Infallible, ()>) {
    const RUNS: u32 = 200_000;
    let mut task = TaskContext::from_waker(Waker::noop());
    for (case, id, expected) in [
        ("first", 1, Change::Handled),
        ("last", count, Change::Handled),
        ("miss", 0, Change::Pass),
    ] {
        let update: Update = serde_json::from_value(json!({"update_id": id})).expect("fixture");
        let bytes = size_of_val(&program.dispatch(&(), &update));
        let mut dispatch = || {
            let future = black_box(program).dispatch(&(), black_box(&update));
            black_box(pin!(future).poll(&mut task))
        };
        assert_eq!(dispatch(), Poll::Ready(Ok(expected)));
        let mut samples = [0.0; 9];
        for sample in &mut samples {
            let start = Instant::now();
            for _ in 0..RUNS {
                let _ = dispatch();
            }
            *sample = start.elapsed().as_secs_f64() * 1e9 / f64::from(RUNS);
        }
        samples.sort_by(f64::total_cmp);
        println!("{count:2}  {case:5}  {bytes:5} B  {:7.2} ns", samples[4]);
    }
}

#[test]
#[ignore = "manual release-mode probe, without a timing threshold"]
fn plugin_chain_cost() {
    println!("single registrations");
    measure(1, &Bot::new(()).plugin(IsId(1)));
    measure(8, &eight(Bot::new(()), 1));
    measure(32, &eight(eight(eight(eight(Bot::new(()), 1), 9), 17), 25));
    println!("tuple groups");
    measure(8, &Bot::new(()).plugin(group(1)));
    measure(
        32,
        &Bot::new(()).plugin((group(1), group(9), group(17), group(25))),
    );
}
