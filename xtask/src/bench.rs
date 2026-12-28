//! Release-mode cluster actor load, auto-migration, and isolation benchmark runner (`cargo relega bench`).

use miette::Result;

use crate::cargo;

pub(super) fn run() -> Result<()> {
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
