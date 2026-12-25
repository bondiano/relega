//! Exercise the public registry with application events in both feature configurations.

use std::{convert::Infallible, future::ready, time::Duration};

use relega_core::bot::{Bot, Change, Context, Outcome, Plugin, Program};
use relega_tokio::{Registry, RejectReason};

// Neither Clone nor Debug is required to enqueue an event or report a rejection.
struct Append {
    stream: Option<u16>,
    value: &'static str,
}

struct Record;

impl Plugin<String, Infallible, (), Append> for Record {
    fn handle(
        &self,
        ctx: Context<'_, String, (), Append>,
    ) -> impl Future<Output = Result<Change<String>, Infallible>> {
        ready(Ok(Change::Set(format!(
            "{}{}",
            ctx.session, ctx.update.value
        ))))
    }
}

fn append(stream: u16, value: &'static str) -> Append {
    Append {
        stream: Some(stream),
        value,
    }
}

#[tokio::test]
async fn per_key_fifo_preserves_rejected_events_and_isolates_other_keys() {
    let actors = Registry::keyed(
        Bot::new(()).plugin(Record),
        String::new,
        |event: &Append| event.stream,
    )
    .mailbox_capacity(1)
    .start()
    .expect("registry");
    let missing = actors
        .try_dispatch(Append {
            stream: None,
            value: "private input",
        })
        .expect_err("missing key");
    assert_eq!(missing.reason, RejectReason::NoKey);
    assert_eq!(format!("{missing:?}"), "no session key for this update");
    assert!(actors.is_empty());

    // No yield on this current-thread runtime until after admission. The first
    // event occupies the owner, the second fills its sole waiting slot.
    let first = actors.try_dispatch(append(1, "a")).expect("first");
    let second = actors.try_dispatch(append(1, "b")).expect("second");
    let full = actors.try_dispatch(append(1, "c")).expect_err("full");
    assert_eq!(full.reason, RejectReason::Full);
    let sibling = actors.try_dispatch(append(2, "x")).expect("sibling");
    assert_eq!(second.await.expect("second"), Outcome::Changed);
    first.await.expect("first");
    sibling.await.expect("sibling");
    actors
        .try_dispatch(*full.update)
        .expect("resubmit original event")
        .await
        .expect("retry");
    assert_eq!(
        actors.session(&1).await.expect("read").as_deref(),
        Some("abc")
    );
    assert_eq!(
        actors.session(&2).await.expect("read").as_deref(),
        Some("x")
    );
    assert!(actors.shutdown(Duration::from_secs(1)).await);
    assert_eq!(
        actors
            .try_dispatch(append(1, "d"))
            .expect_err("closed")
            .reason,
        RejectReason::Closed
    );
}

#[tokio::test]
async fn loader_uses_the_same_key_as_the_queue() {
    let actors = Registry::keyed_with_loader(
        Bot::new(()).plugin(Record),
        |key: u16| async move { Ok(key.to_string()) },
        |event: &Append| event.stream,
    )
    .start()
    .expect("registry");
    for event in [append(12, "a"), append(12, "b")] {
        actors
            .try_dispatch(event)
            .expect("admit")
            .await
            .expect("turn");
    }
    assert_eq!(
        actors.session(&12).await.expect("read").as_deref(),
        Some("12ab")
    );
    assert!(actors.shutdown(Duration::from_secs(1)).await);
}
