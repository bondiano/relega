//! Release-mode benchmark runners (`cargo relega bench [internal|scenarios|cluster|dispatch|all]`).

use miette::Result;

use crate::{BenchSuite, cargo};

pub(super) fn run(suite: Option<BenchSuite>) -> Result<()> {
    match suite.unwrap_or(BenchSuite::Cluster) {
        BenchSuite::Internal => run_internal(),
        BenchSuite::Scenarios => run_scenarios(),
        BenchSuite::Cluster => run_cluster(),
        BenchSuite::Dispatch => run_dispatch(),
        BenchSuite::All => {
            run_internal()?;
            run_scenarios()?;
            run_dispatch()?;
            run_cluster()
        }
    }
}

fn run_internal() -> Result<()> {
    cargo(&[
        "run",
        "--locked",
        "--release",
        "-p",
        "relega-bench",
        "--bin",
        "relega-bench",
        "--",
        "internal",
    ])
}

fn run_scenarios() -> Result<()> {
    cargo(&[
        "run",
        "--locked",
        "--release",
        "-p",
        "relega-bench",
        "--bin",
        "relega-bench",
        "--",
        "scenarios",
    ])
}

fn run_dispatch() -> Result<()> {
    cargo(&[
        "test",
        "--locked",
        "--release",
        "-p",
        "relega",
        "--test",
        "dispatch_cost",
        "--",
        "--ignored",
        "--nocapture",
    ])
}

fn run_cluster() -> Result<()> {
    cargo(&[
        "test",
        "--locked",
        "--release",
        "-p",
        "relega-cluster-net",
        "--test",
        "real_cluster_bench",
        "--",
        "--ignored",
        "--nocapture",
    ])?;
    cargo(&[
        "test",
        "--locked",
        "--release",
        "-p",
        "relega-cluster-store",
        "--test",
        "cluster_store_bench",
        "--",
        "--ignored",
        "--nocapture",
    ])?;
    cargo(&[
        "test",
        "--locked",
        "--release",
        "-p",
        "relega-cluster-net",
        "--test",
        "cluster_bench",
        "--",
        "--ignored",
        "--nocapture",
    ])
}
