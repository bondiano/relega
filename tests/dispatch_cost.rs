//! Reproducible size and latency probe. No network, runtime or JSON in the measured loop.
//! `cargo test --release --locked -p relega --test dispatch_cost -- --ignored --nocapture`

use std::convert::Infallible;
use std::future::ready;
use std::hint::black_box;
use std::mem::size_of_val;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context as TaskContext, Poll, Waker};
use std::time::Instant;

use relega::bot::{Bot, Change, Context, Plugin, Program, Provides};
use relega::telegram::model::Update;
use relega::telegram::router::{Command, Next, Res, Router, State, command};
use relega_testing::factory::Factory;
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

#[derive(Clone, Default)]
struct Metrics(Arc<AtomicUsize>);

#[derive(Clone, Default)]
struct Deps {
    metrics: Metrics,
}

impl Provides<Metrics> for Deps {
    fn provide(&self) -> &Metrics {
        &self.metrics
    }
}

async fn count_layer(
    Res(metrics): Res<Metrics>,
    next: impl Next<u64, Infallible>,
) -> Result<Change<u64>, Infallible> {
    metrics.0.fetch_add(1, Ordering::Relaxed);
    next.run().await
}

async fn cmd_handler(
    Command { args }: Command,
    State(count): State<u64>,
    Res(metrics): Res<Metrics>,
) -> Result<Change<u64>, Infallible> {
    metrics.0.fetch_add(args.len(), Ordering::Relaxed);
    Ok(Change::Set(count.wrapping_add(1)))
}

fn route_plugin(name: &'static str) -> impl Plugin<u64, Infallible, Deps> {
    Router::new()
        .on(command(name), cmd_handler)
        .layer(count_layer)
}

const NAMES: [&str; 32] = [
    "c01", "c02", "c03", "c04", "c05", "c06", "c07", "c08", "c09", "c10", "c11", "c12", "c13",
    "c14", "c15", "c16", "c17", "c18", "c19", "c20", "c21", "c22", "c23", "c24", "c25", "c26",
    "c27", "c28", "c29", "c30", "c31", "c32",
];

fn eight_routed(
    p: impl Program<u64, Infallible, Deps>,
    offset: usize,
) -> impl Program<u64, Infallible, Deps> {
    p.plugin(route_plugin(NAMES[offset]))
        .plugin(route_plugin(NAMES[offset + 1]))
        .plugin(route_plugin(NAMES[offset + 2]))
        .plugin(route_plugin(NAMES[offset + 3]))
        .plugin(route_plugin(NAMES[offset + 4]))
        .plugin(route_plugin(NAMES[offset + 5]))
        .plugin(route_plugin(NAMES[offset + 6]))
        .plugin(route_plugin(NAMES[offset + 7]))
}

fn routed_group(offset: usize) -> impl Plugin<u64, Infallible, Deps> {
    (
        route_plugin(NAMES[offset]),
        route_plugin(NAMES[offset + 1]),
        route_plugin(NAMES[offset + 2]),
        route_plugin(NAMES[offset + 3]),
        route_plugin(NAMES[offset + 4]),
        route_plugin(NAMES[offset + 5]),
        route_plugin(NAMES[offset + 6]),
        route_plugin(NAMES[offset + 7]),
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

fn measure_routed(count: usize, program: &impl Program<u64, Infallible, Deps>) {
    const RUNS: u32 = 50_000;
    let mut task = TaskContext::from_waker(Waker::noop());
    let factory = Factory::default();
    let cases = [
        (
            "first",
            factory.command(1, format!("{} hi", NAMES[0])),
            Change::Set(1),
        ),
        (
            "last",
            factory.command(2, format!("{} hi", NAMES[count - 1])),
            Change::Set(1),
        ),
        ("miss", factory.command(3, "unknown hi"), Change::Pass),
    ];
    for (case, update, expected) in cases {
        let bytes = size_of_val(&program.dispatch(&0, &update));
        let mut dispatch = || {
            let future = black_box(program).dispatch(&0, black_box(&update));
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
fn routed_dispatch_behaves_identically_for_single_and_grouped() {
    let mut task = TaskContext::from_waker(Waker::noop());
    let factory = Factory::default();
    let single = eight_routed(Bot::new(Deps::default()), 0);
    let grouped = Bot::new(Deps::default()).plugin(routed_group(0));
    for (cmd, expected) in [
        ("c01 ok", Change::Set(1)),
        ("c08 ok", Change::Set(1)),
        ("c99 ok", Change::Pass),
    ] {
        let update = factory.command(1, cmd);
        let a = pin!(single.dispatch(&0, &update)).poll(&mut task);
        let b = pin!(grouped.dispatch(&0, &update)).poll(&mut task);
        assert_eq!(a, Poll::Ready(Ok(expected.clone())));
        assert_eq!(b, Poll::Ready(Ok(expected)));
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

#[test]
#[ignore = "manual release-mode probe, without a timing threshold"]
fn routed_pipeline_cost() {
    println!("routed single registrations (command + State + Res + layer)");
    measure_routed(8, &eight_routed(Bot::new(Deps::default()), 0));
    measure_routed(
        32,
        &eight_routed(
            eight_routed(
                eight_routed(eight_routed(Bot::new(Deps::default()), 0), 8),
                16,
            ),
            24,
        ),
    );
    println!("routed tuple groups (command + State + Res + layer)");
    measure_routed(8, &Bot::new(Deps::default()).plugin(routed_group(0)));
    measure_routed(
        32,
        &Bot::new(Deps::default()).plugin((
            routed_group(0),
            routed_group(8),
            routed_group(16),
            routed_group(24),
        )),
    );
}
