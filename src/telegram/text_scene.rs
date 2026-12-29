//! Small adapter between the standalone client and the runtime-independent scene DSL.

use alloc::string::String;

use relega_core::bot::{Change, Context, Plugin};
use relega_core::metadata::PluginMeta;
use relega_core::scene::Transition;
use relega_telegram_client::{Execute, requests::SendMessage};
use relega_telegram_types::update_info::UpdateKind;

/// Match ordinary text messages and send one plain-text response per claimed turn.
///
/// Use this when the client is the entire dependency record. For an application
/// with more services, see [`text_scene_with`]. A missing message or text passes
/// to the next plugin. Input is passed verbatim.
///
/// ```
/// use relega::{Scene, impl_scene};
/// use relega::bot::{Bot, Program};
/// use relega::scene::Transition::Go;
/// use relega::telegram::client::{Execute, requests::SendMessage};
/// use relega::telegram::text_scene;
///
/// #[derive(Scene)]
/// enum Greeting { Idle, Sent }
///
/// impl_scene! {
///     Greeting on &str => &'static str {
///         Idle => { "/start" => Go(Greeting::Sent, "Hello!") },
///     }
/// }
///
/// fn app<A>(api: A) -> impl Program<Greeting, A::Error, A>
/// where
///     A: Execute<SendMessage> + Send,
///     A::Error: Send,
/// {
///     Bot::new(api).plugin(text_scene(Greeting::step))
/// }
/// ```
pub fn text_scene<S, A, R>(
    step: impl Fn(&S, &str) -> Transition<S, R> + Send + Sync,
) -> impl Plugin<S, A::Error, A>
where
    S: Send + Sync,
    A: Execute<SendMessage>,
    R: Into<String> + Send,
{
    text_scene_with(|api| api, step)
}

/// Like [`text_scene`], with a projection from application services to a client.
///
/// For example, `text_scene_with(|services: &Services| &services.api, Form::step)`
/// keeps database connections and other shared services available to other plugins.
pub fn text_scene_with<S, D, A, R>(
    client: impl Fn(&D) -> &A + Send + Sync,
    step: impl Fn(&S, &str) -> Transition<S, R> + Send + Sync,
) -> impl Plugin<S, A::Error, D>
where
    S: Send + Sync,
    D: Sync,
    A: Execute<SendMessage>,
    R: Into<String> + Send,
{
    TextScene { client, step }
}

struct TextScene<C, F> {
    client: C,
    step: F,
}

impl<S, D, A, R, C, F> Plugin<S, A::Error, D> for TextScene<C, F>
where
    S: Send + Sync,
    D: Sync,
    A: Execute<SendMessage>,
    R: Into<String> + Send,
    C: Fn(&D) -> &A + Send + Sync,
    F: Fn(&S, &str) -> Transition<S, R> + Send + Sync,
{
    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kind(UpdateKind::Message)
    }

    async fn handle(&self, ctx: Context<'_, S, D>) -> Result<Change<S>, A::Error> {
        let Some(msg) = ctx.update.message.as_deref() else {
            return Ok(Change::Pass);
        };
        let Some(text) = msg.text.as_deref() else {
            return Ok(Change::Pass);
        };
        (self.step)(ctx.session, text)
            .apply(|reply| async move {
                (self.client)(ctx.deps)
                    .execute(SendMessage::in_context(msg, reply))
                    .await?;
                Ok(())
            })
            .await
    }
}
