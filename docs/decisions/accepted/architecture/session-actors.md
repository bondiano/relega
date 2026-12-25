# One Local Actor per Active Session Key

**Status — accepted and implemented for a single registry.** [All decisions](../../README.md) · [Bot program](static-bot.md) · [Polling admission](polling.md)

## Problem

Two participants in a group chat may be filling out independent forms or editing a single shared one. In the second case, B's reply depends on A's result. In the first, a slow load for A should not delay B when resources are free. Concurrent first messages and idle-owner eviction both risk spawning two handlers for the same session.

## Decision

In [Telega](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/bot.gleam#L843-L883), a process owns each session. In Relega, [`Registry`](../../../../crates/tokio/src/registry.rs) shares a concrete program across tasks. Each active key has one `Actor<S, M>` with a single FIFO consumer that awaits `receive` sequentially for every admitted event. `Registry::keyed` takes the program, initial state factory and a selector of type `Fn(&M) -> Option<K>`. The [WebSocket adapter](../../../../examples/webchat/README.md) uses a conversation address and a per-connection reply queue. Outside a registry, the same actor runs [without Tokio](../../../../examples/room/examples/device.rs).

For Telegram, `ChatActor<S>` aliases `Actor<S, Update>`. The existing `Registry::new` and `Registry::with_loader` constructors select Telegram updates by default.

### Who owns an update

The [selector function](../../../../crates/core/src/session.rs) has the shape `Fn(&Update) -> Option<K>`. One result determines both the queue and the session. `Registry` and [`conversation()`](../testing/conversation.md) accept the same function via `session_key`. Outgoing message recipients are chosen independently via `SendMessage::in_context`.

| Selector | Updates sharing a session |
| --- | --- |
| `by_chat_and_sender` (default) | One `(chat, sender)` pair. A private message `ChatSender(7, 7)` and an inline query `User(7)` have different owners |
| `by_chat` | All participants in a chat. A numeric chat ID also groups different business connections for the same chat |
| `by_user` | A real user across all accessible chats. Anonymous posts sent on behalf of a channel produce no key |
| Application function | For example, a `(chat, forum_topic)` pair. Stored in the registry; requires `Clone + Eq + Hash + Send + 'static` |

The default key has distinct variants for sender-as-chat, business connections, chats without a user, and polls. Callbacks use the user who pressed the button. Unknown update kinds are isolated by `update_id`. Empty or ambiguous updates yield no key. When multiple bots share storage, this key alone is not enough and must be namespaced by bot.

### Admission, processing, and shutdown

1. Under a short lock, `try_dispatch` finds an existing owner or inserts a new entry. The first turn occupies the actor itself; subsequent turns can enter the queue even while `with_loader` is running. Loading and handlers execute outside the lock.
2. On success, the caller receives a `Ticket<E>`. Awaiting it yields `Result<Outcome, TurnError<E>>`. Dropping the ticket leaves the admitted turn with its owner. `Rejected` returns the original update and the rejection reason. `session(&key)` reads a snapshot through the same queue and requires `S: Clone` only when called.
3. A permit from the global semaphore is held from admission until completion or cancellation. Handler errors and turn timeouts preserve the previous session. If loading fails, the first waiter receives the cause and queued waiters learn that the actor stopped. A panic terminates the owner; a subsequent update can spawn a new one.
4. On idle timeout, the actor checks that its queue is empty and verifies owner identity under the same lock used by admission. A late cleanup from an old owner never removes its successor. This mirrors the [PID check in ETS](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/internal/registry.gleam#L48-L60).
5. The first `shutdown(grace)` call closes intake and sets the drain deadline. A dedicated task owns the `JoinSet`. Cancelling one waiter does not abort draining, and concurrent callers observe the same result. Once the deadline expires, the driver aborts remaining tasks.

| Limit | Default | When exhausted |
| --- | --- | --- |
| `mailbox_capacity` | 32 queued turns beyond the active turn | `Full` for that key |
| `max_in_flight` | 100 admitted turns, including loading and queues | `Capacity` for the whole registry |
| `max_actors` | 10,000 owners, including idle ones | `ActorLimit` when opening a new session |
| `init_timeout` | 10 seconds | `InitTimeout` |
| `idle_timeout` | 30 minutes of inactivity | Evicts empty session. `None` disables the timer |
| `turn_timeout` | Disabled | When enabled, cancels the turn future |

## Alternatives considered

**One actor per numeric chat ID.** Convenient for a shared queue, but participants overwrite each other's forms. This remains available as an explicit `by_chat` setting. Using separate functions for the queue and the state would permit concurrent writes to the same session.

**One task per update with a per-key lock.** Waiting tasks pile up behind a stuck handler. A bounded queue returns an explicit rejection before starting work.

**[Kameo](https://docs.rs/kameo/latest/kameo/actor/trait.Spawn.html) or [Ractor](https://docs.rs/ractor/latest/ractor/registry/).** Full actor frameworks provide supervision and process registries. Here the program has fixed message and result types and ownership is scoped to one bot instance. `mpsc`, `oneshot`, a semaphore, and a `JoinSet` are sufficient, keeping actor messaging out of the plugin API.

**Periodically resetting the in-flight counter.** [Telega's polling loop](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/polling.gleam#L405-L446) includes an emergency reset. Elapsed time alone does not prove a turn finished. Binding permit release to the command's lifetime keeps accounting exact.

## Consequences

Both active owners and admitted work are bounded. A long turn holds its slot until it returns or is cancelled. Timeouts are cooperative; blocking code inside a handler delays cancellation.

`with_loader` loads state once per owner lifetime. There is no automatic persistence; local changes can be lost after eviction, a panic, or a crash. The single-owner guarantee holds only within one registry. [Race and shutdown tests](../../../../crates/tokio/tests/actors.rs) and [key selector tests](../../../../crates/tokio/tests/session_keys.rs) remain separate from the [multi-node model](../../proposed/architecture/distributed-chats.md).

The same ownership boundary applies to application events through [`Registry::keyed`](../../../../crates/tokio/README.md#application-events). A key selects the owner. It does not identify duplicate submissions. The [proposed messaging contract](../../../messaging.md#envelope) handles command identity separately.
