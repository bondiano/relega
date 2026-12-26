//! Release-mode post-`R6` load experiment & isolation benchmark runner (`cargo relega bench`).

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
        "post_r6_bench",
        "--",
        "--ignored",
        "--nocapture",
    ])
}
