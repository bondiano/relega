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
            Active => { |s| s.parse::<u32>().ok() => add },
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
