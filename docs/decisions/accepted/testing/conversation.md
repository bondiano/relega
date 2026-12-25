# Conversation Tests the Same Program and the Same Session Key

**Status — accepted and implemented.** [All decisions](../../README.md) · [Testing DSL examples](../../../../crates/testing/README.md)

## Problem

In a group chat, one admin uploads a photo while another is denied access. A test can falsely pass if it reuses the first reply or stores state under a different key than the live bot. Checking permissions and transitions should not require a bot token, a network server, or timer waits.

## Decision

In [Telega](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/testing/conversation.gleam), a test scripts a conversation and asserts on the outgoing call queue. [`conversation()`](../../../../crates/testing/src/conversation.rs) preserves the `send → expect → run` chain. Each step feeds a real `Update` through `ChatActor::receive` into the same static [program](../architecture/static-bot.md).

```rust
conversation()
    .in_chat(-7, "supergroup")
    .as_user(1).send("A").expect_reply_in(-7, "A")
    .as_user(2).send("B").expect_reply_in(-7, "B")
    .run(app, || ());
```

`run` creates a fresh `Client<Mock>` and call log; `run_with` takes an existing program and application log. Mocking a single request requires only `Execute<R>`. In synchronous scenarios, all futures resolve immediately; `try_run_with(...).await` supports real async waiting.

Before each turn, the harness snapshots the log position. After the turn, it checks the outcome, the committed session, and only the new API calls in send order. The report preserves full history. Assertion failures include the turn number, `update_id`, and caller location. An update that cannot produce a session key fails before invoking the program.

Tests and the registry use the [same key selectors](../architecture/session-actors.md). `report.session_by_key(&key)` returns the state of the exact owner; `report.session(chat, user)` keeps convenient lookup for the default setup. The [user 7 regression test](../../../../crates/testing/tests/conversation.rs) verifies separate counters for a private message and an inline query, followed by a shared counter under `by_user`.

## Alternatives considered

**A separate route interpreter for tests.** Faster to prototype early scenarios, but duplicates route matching, authorization, and state transition logic. The [admin conversation test](../../../../tests/dsl/conversation.rs) runs through the real plugins and middleware.

**A single global reply list for all expectations.** Loses the link between input and outgoing calls; A's reply could wrongly satisfy B's expectation.

**Starting Tokio and HTTP for every conversation.** Useful for testing I/O and races, but adds friction to ordinary transition tests. Concurrency is covered by [barrier-based admission tests](../../../../crates/tokio/tests/admission.rs), and wire behavior by the [same echo bot over HTTP](../../../../crates/tokio/tests/poll_http.rs).

## Consequences

Scenarios are deterministic, and sessions need neither `Clone` nor serialization. A reply assertion observes an attempted request in the mock log. Check the handler outcome and session separately. The [WebSocket tests](../../../../examples/webchat/src/tests.rs) exercise actual socket routing. The [T2 harness plan](../../../roadmap/testing.md#t2) covers scheduling, disk recovery and independent receiver observations. Side effects spawned in the background without awaiting can fall outside the checked turn.
