//! An application event and a borrowed payload, with no platform or executor.
use std::future::ready;
use std::pin::pin;
use std::task::{Context as TaskContext, Poll, Waker};

use relega_core::bot::{Actor, Bot, Change, Context, Outcome, Plugin, Program};
use relega_core::impl_scene;
use relega_core::router::{Access, FromContext, Grant, Routable, State};
use relega_core::scene::Scene;

enum Input {
    Set { value: String, allowed: bool },
    Expire,
}

impl Routable for Input {
    type Message = str;

    fn message(&self) -> Option<&str> {
        match self {
            Self::Set { value, .. } => Some(value),
            Self::Expire => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Counter {
    Active(u32),
    Expired,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Active,
    Expired,
}

impl Scene for Counter {
    type Stage = Stage;

    fn stage(&self) -> Stage {
        match self {
            Self::Active(_) => Stage::Active,
            Self::Expired => Stage::Expired,
        }
    }
}

struct Permission(bool);

impl FromContext<Counter, (), Input> for Permission {
    fn from_context(ctx: &Context<'_, Counter, (), Input>, _: &str) -> Self {
        Self(matches!(ctx.update, Input::Set { allowed: true, .. }))
    }
}

struct Write;

async fn add(
    amount: u32,
    _: Grant<Write>,
    State(counter): State<Counter>,
) -> Result<Change<Counter>, &'static str> {
    let Counter::Active(value) = counter else {
        panic!("expired counters must not run this handler");
    };
    let next = value.checked_add(amount).ok_or("overflow")?;
    Ok(Change::Set(Counter::Active(next)))
}

struct Expire;

impl Plugin<Counter, &'static str, (), Input> for Expire {
    fn handle(
        &self,
        ctx: Context<'_, Counter, (), Input>,
    ) -> impl Future<Output = Result<Change<Counter>, &'static str>> {
        ready(Ok(match ctx.update {
            Input::Expire => Change::Set(Counter::Expired),
            Input::Set { .. } => Change::Pass,
        }))
    }
}

fn program() -> impl Program<Counter, &'static str, (), Input> {
    let numbers = impl_scene! {
        Counter on Input {
            Active => { |s: &str| s.parse::<u32>().ok() => add },
        }
    }
    .run_if(|s: &str| !s.is_empty())
    .authorize(
        |Permission(allowed)| async move {
            Ok(if allowed {
                Access::Allow(Write)
            } else {
                Access::Deny(())
            })
        },
        |()| async { Ok(Change::Handled) },
    );
    Bot::new(()).plugin((numbers, Expire))
}

#[test]
fn application_events_share_routing_grants_and_commit_rules() {
    let app = program();
    let mut actor = Actor::new(Counter::Active(1));
    let mut send = |input| {
        let poll =
            pin!(actor.receive(&app, &input)).poll(&mut TaskContext::from_waker(Waker::noop()));
        let Poll::Ready(result) = poll else {
            panic!("local handlers never suspend");
        };
        (result, actor.session().clone())
    };
    let set = |s: &str, allowed| Input::Set {
        value: s.to_owned(),
        allowed,
    };
    assert_eq!(
        send(set("2", false)),
        (Ok(Outcome::Handled), Counter::Active(1))
    );
    assert_eq!(
        send(set("2", true)),
        (Ok(Outcome::Changed), Counter::Active(3))
    );
    assert_eq!(
        send(set("4294967295", true)),
        (Err("overflow"), Counter::Active(3))
    );
    assert_eq!(
        send(Input::Expire),
        (Ok(Outcome::Changed), Counter::Expired)
    );
    assert_eq!(
        send(set("2", true)),
        (Ok(Outcome::Unmatched), Counter::Expired)
    );
}

#[test]
fn impl_scene_supports_inline_name_wildcard_and_fallible_rules_without_telegram() {
    async fn apply_delta(delta: u32, State(state): State<Counter>) -> Result<Change<Counter>, ()> {
        match state {
            Counter::Active(n) => Ok(Change::Set(Counter::Active(n.saturating_add(delta)))),
            Counter::Expired => Ok(Change::Pass),
        }
    }

    async fn reject_bad(_: &'static str) -> Result<Change<Counter>, ()> {
        Ok(Change::Handled)
    }

    async fn reset((): ()) -> Result<Change<Counter>, ()> {
        Ok(Change::Set(Counter::Active(0)))
    }

    let parse_delta = |s: &str| {
        s.strip_prefix("add:")
            .map(|rest| rest.parse::<u32>().map_err(|_| "bad_number"))
    };

    let router = impl_scene! {
        Counter as "counter" on Input {
            Active => {
                parse_delta => apply_delta else reject_bad,
            },
            _ => {
                |s: &str| (s == "reset").then_some(()) => reset,
            },
        }
    };
    let app = Bot::new(()).plugin(router);
    let mut actor = Actor::new(Counter::Active(5));
    let mut send = |s: &str| {
        let input = Input::Set {
            value: s.to_owned(),
            allowed: true,
        };
        let poll =
            pin!(actor.receive(&app, &input)).poll(&mut TaskContext::from_waker(Waker::noop()));
        let Poll::Ready(result) = poll else {
            panic!("local handlers never suspend");
        };
        (result, actor.session().clone())
    };

    assert_eq!(send("add:3"), (Ok(Outcome::Changed), Counter::Active(8)));
    assert_eq!(send("add:nope"), (Ok(Outcome::Handled), Counter::Active(8)));
    assert_eq!(send("reset"), (Ok(Outcome::Changed), Counter::Active(0)));

    // Wildcard `_` still works when expired!
    let mut expired = Actor::new(Counter::Expired);
    let reset_input = Input::Set {
        value: "reset".to_owned(),
        allowed: true,
    };
    let poll =
        pin!(expired.receive(&app, &reset_input)).poll(&mut TaskContext::from_waker(Waker::noop()));
    assert_eq!(poll, Poll::Ready(Ok(Outcome::Changed)));
    assert_eq!(expired.session(), &Counter::Active(0));
}
