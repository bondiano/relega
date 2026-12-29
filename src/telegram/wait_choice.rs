//! Telegram choice prompt builder pairing inline keyboard delivery with [`relega_core::wait::wait_choice`].

use ::core::future::{Future, Ready};
use ::core::marker::PhantomData;
use ::core::pin::Pin;
use ::core::time::Duration;
use alloc::boxed::Box;
use alloc::string::String;

use relega_core::bot::{Change, Context};
use relega_core::wait::{ChoiceSelection, ChoiceSpec, MissCallback, WaitCallback, wait_choice};
use relega_telegram_client::Execute;
use relega_telegram_client::requests::{AnswerCallbackQuery, ReplyMarkup, SendMessage};
use relega_telegram_types::model::{Message, Update};

/// Builder sending an inline-keyboard choice message and arming a [`wait_choice`]
/// continuation that answers the callback query and passes the mapped domain value
/// to the completion callback.
///
/// If sending the prompt fails, no wait is armed.
#[must_use]
pub struct ChoicePrompt<T, M = ()> {
    spec: ChoiceSpec<T>,
    text: String,
    columns: usize,
    timeout: Option<Duration>,
    miss: Option<M>,
}

impl<T> ChoicePrompt<T, ()> {
    /// Create a choice prompt with `spec` and message `text`.
    pub fn new(spec: ChoiceSpec<T>, text: impl Into<String>) -> Self {
        Self {
            spec,
            text: text.into(),
            columns: 1,
            timeout: None,
            miss: None,
        }
    }
}

impl<T, M> ChoicePrompt<T, M> {
    /// Set inline keyboard column count (clamped to at least 1).
    pub const fn columns(mut self, columns: usize) -> Self {
        self.columns = columns;
        self
    }

    /// Set a relative timeout for the armed wait.
    pub const fn timeout(mut self, delay: Duration) -> Self {
        self.timeout = Some(delay);
        self
    }

    /// Attach an optional miss-policy handler for unexpected regular input.
    pub fn on_miss<NextMiss>(self, handler: NextMiss) -> ChoicePrompt<T, NextMiss> {
        ChoicePrompt {
            spec: self.spec,
            text: self.text,
            columns: self.columns,
            timeout: self.timeout,
            miss: Some(handler),
        }
    }
}

impl<T: Clone + Send + Sync + 'static> ChoicePrompt<T, ()> {
    /// Send the keyboard prompt and arm the choice wait without a miss handler.
    ///
    /// # Errors
    /// Returns any Bot API or transport error from `sendMessage` without arming a wait.
    pub async fn send_and_wait<S, E, D, A, C, GetApi>(
        self,
        ctx: &Context<'_, S, D, Update>,
        source_message: &Message,
        get_api: GetApi,
        on_select: C,
    ) -> Result<Message, <A as Execute<SendMessage>>::Error>
    where
        S: Send + Sync + 'static,
        E: Send + 'static,
        D: Sync + 'static,
        A: Execute<SendMessage> + Execute<AnswerCallbackQuery> + Sync + 'static,
        GetApi: Fn(&D) -> &A + Send + Sync + 'static,
        C: for<'a> WaitCallback<'a, T, S, E, D, Update> + Send + 'static,
    {
        #[allow(clippy::type_complexity)]
        let prompt: ChoicePrompt<
            T,
            fn(Context<'_, S, D, Update>) -> Ready<Result<Change<S>, E>>,
        > = ChoicePrompt {
            spec: self.spec,
            text: self.text,
            columns: self.columns,
            timeout: self.timeout,
            miss: None,
        };
        prompt
            .send_and_wait_with_miss(ctx, source_message, get_api, on_select)
            .await
    }
}

impl<T: Clone + Send + Sync + 'static, M> ChoicePrompt<T, M> {
    /// Send the keyboard prompt and arm the choice wait (with any configured miss handler).
    ///
    /// Answers the callback query automatically before invoking `on_select` with
    /// the typed domain value.
    ///
    /// # Errors
    /// Returns any Bot API or transport error from `sendMessage` without arming a wait.
    pub async fn send_and_wait_with_miss<S, E, D, A, C, GetApi>(
        self,
        ctx: &Context<'_, S, D, Update>,
        source_message: &Message,
        get_api: GetApi,
        on_select: C,
    ) -> Result<Message, <A as Execute<SendMessage>>::Error>
    where
        S: Send + Sync + 'static,
        E: Send + 'static,
        D: Sync + 'static,
        A: Execute<SendMessage> + Execute<AnswerCallbackQuery> + Sync + 'static,
        GetApi: Fn(&D) -> &A + Send + Sync + 'static,
        C: for<'a> WaitCallback<'a, T, S, E, D, Update> + Send + 'static,
        M: for<'a> MissCallback<'a, S, E, D, Update> + Send + Sync + 'static,
    {
        let keyboard = self.spec.inline_keyboard_columns(self.columns);
        let request = SendMessage::in_context(source_message, self.text)
            .reply_markup(ReplyMarkup::InlineKeyboardMarkup(keyboard));
        let sent = (get_api)(ctx.deps).execute(request).await?;

        let mut plan = wait_choice(self.spec).then(AnswerAndSelect {
            get_api,
            on_select,
            marker: PhantomData::<fn() -> A>,
        });
        if let Some(delay) = self.timeout {
            plan = plan.timeout(delay);
        }
        if let Some(miss) = self.miss {
            plan = plan.on_miss(miss);
        }
        ctx.wait().arm(plan);
        Ok(sent)
    }
}

struct AnswerAndSelect<GetApi, C, A> {
    get_api: GetApi,
    on_select: C,
    marker: PhantomData<fn() -> A>,
}

impl<'a, S, E, D, A, T, GetApi, C> WaitCallback<'a, ChoiceSelection<T>, S, E, D, Update>
    for AnswerAndSelect<GetApi, C, A>
where
    S: Send + Sync + 'static,
    E: Send + 'static,
    D: Sync + 'static,
    A: Execute<AnswerCallbackQuery> + Sync + 'static,
    T: Send + 'static,
    GetApi: Fn(&D) -> &A + Send + Sync + 'static,
    C: WaitCallback<'a, T, S, E, D, Update> + Send + 'static,
{
    type Fut = Pin<Box<dyn Future<Output = Result<Change<S>, E>> + Send + 'a>>;

    fn call(self, selection: ChoiceSelection<T>, ctx: Context<'a, S, D, Update>) -> Self::Fut {
        Box::pin(async move {
            let _ = (self.get_api)(ctx.deps)
                .execute(AnswerCallbackQuery::new(selection.callback_query_id))
                .await;
            self.on_select.call(selection.value, ctx).await
        })
    }
}
