//! High-level validated prompt windows ([`PromptWindow`]) and linear form wizards
//! ([`FormDialog`]) compiling cleanly into standard [`Dialog`] instances.

use std::future::Future;
use std::marker::PhantomData;
use std::sync::Arc;
use std::time::Duration;

use relega_core::format::StyledText;
use relega_core::translate::Translator;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::dialog::types::{
    DialogAction, DialogBuildError, DialogButton, DialogCtx, Labels, RenderCtx, RenderedWindow,
    ShowMode, WindowId,
};
use crate::dialog::{Dialog, DialogBuilder, Window};
use crate::step::FlowStep;

type PromptRenderFn<State> = Arc<dyn Fn(&State, &RenderCtx<'_>) -> String + Send + Sync>;
type PromptValidateFn<State> =
    Arc<dyn Fn(State, String) -> Result<State, (State, String)> + Send + Sync>;
type FieldTextFn<State> =
    Arc<dyn Fn(State, String, Option<&str>) -> DialogAction<State> + Send + Sync>;
type PromptMarker<A, D, E> = PhantomData<fn() -> (A, D, E)>;

enum PromptNext {
    Stay,
    Goto(String),
    Done,
}

/// Declarative builder for a validated text-input window with automatic localized
/// validation error banners and optional built-in `Back` button.
///
/// Converts directly into a [`Window`] via `Into<Window<State, A, D, E>>`.
pub struct PromptWindow<State, A, D, E> {
    id: String,
    render_prompt: PromptRenderFn<State>,
    back_key: Option<String>,
    handle_text: Option<PromptValidateFn<State>>,
    next: PromptNext,
    show_mode: Option<ShowMode>,
    marker: PromptMarker<A, D, E>,
}

impl<State, A, D, E> PromptWindow<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    /// Create a prompt window rendering translation key `prompt_key` (plus any validation error).
    #[must_use]
    pub fn new(id: impl WindowId, prompt_key: impl Into<String>) -> Self {
        let key = prompt_key.into();
        Self::with_prompt(id, move |_, rctx| rctx.prompt_text(&key))
    }

    /// Create a prompt window with a custom pure prompt renderer (for example with interpolation args).
    #[must_use]
    pub fn with_prompt<F>(id: impl WindowId, render_prompt: F) -> Self
    where
        F: Fn(&State, &RenderCtx<'_>) -> String + Send + Sync + 'static,
    {
        Self {
            id: id.into_window_wire_name(),
            render_prompt: Arc::new(render_prompt),
            back_key: None,
            handle_text: None,
            next: PromptNext::Stay,
            show_mode: None,
            marker: PhantomData,
        }
    }

    /// Append a built-in [`DialogButton::back`] button localized via `label_key`.
    #[must_use]
    pub fn with_back(mut self, label_key: impl Into<String>) -> Self {
        self.back_key = Some(label_key.into());
        self
    }

    /// Override this window's [`ShowMode`].
    #[must_use]
    pub const fn show_mode(mut self, mode: ShowMode) -> Self {
        self.show_mode = Some(mode);
        self
    }

    /// Parse/validate incoming text with `parse`; on `Some(val)` call `apply(&mut state, val)`,
    /// and on `None` re-render with localized `error_key` via [`DialogAction::reject`].
    #[must_use]
    pub fn validate<T, P, Ap>(mut self, parse: P, error_key: impl Into<String>, apply: Ap) -> Self
    where
        P: Fn(&str) -> Option<T> + Send + Sync + 'static,
        Ap: Fn(&mut State, T) + Send + Sync + 'static,
    {
        let err_key = error_key.into();
        self.handle_text = Some(Arc::new(move |mut st, text| match (parse)(&text) {
            Some(val) => {
                (apply)(&mut st, val);
                Ok(st)
            }
            None => Err((st, err_key.clone())),
        }));
        self
    }

    /// Advance to `window_id` when validation succeeds.
    #[must_use]
    pub fn next(mut self, window_id: impl WindowId) -> Self {
        self.next = PromptNext::Goto(window_id.into_window_wire_name());
        self
    }

    /// Complete the dialog or subdialog when validation succeeds.
    #[must_use]
    pub fn finish(mut self) -> Self {
        self.next = PromptNext::Done;
        self
    }

    /// Materialize this prompt into a [`Window`].
    #[must_use]
    pub fn build(self) -> Window<State, A, D, E> {
        let render_prompt = self.render_prompt;
        let back_key = self.back_key;
        let mut window = Window::view(self.id, move |st: &State, rctx: &RenderCtx<'_>| {
            let text = (render_prompt)(st, rctx);
            let buttons = match &back_key {
                Some(key) => vec![vec![DialogButton::back(rctx.t(key))]],
                None => Vec::new(),
            };
            RenderedWindow::new(StyledText::plain(text), buttons)
        });
        if let Some(mode) = self.show_mode {
            window = window.show_mode(mode);
        }
        let next = self.next;
        if let Some(handle) = self.handle_text {
            window = window.on_text_sync(move |st, text| match (handle)(st, text) {
                Ok(updated) => match &next {
                    PromptNext::Goto(target) => DialogAction::goto(target.as_str(), updated),
                    PromptNext::Done => DialogAction::done(updated),
                    PromptNext::Stay => DialogAction::stay(updated),
                },
                Err((st, err_key)) => DialogAction::reject(st, err_key),
            });
        }
        window
    }
}

impl<State, A, D, E> From<PromptWindow<State, A, D, E>> for Window<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    fn from(prompt: PromptWindow<State, A, D, E>) -> Self {
        prompt.build()
    }
}

struct FormField<State> {
    id: String,
    render_prompt: PromptRenderFn<State>,
    handle_text: FieldTextFn<State>,
}

struct ConfirmSpec<State, A, D, E> {
    id: String,
    window: Window<State, A, D, E>,
}

/// Declarative linear form wizard builder compiling into a standard [`Dialog`].
///
/// Chains text-input fields automatically (`field_1 -> field_2 -> ... -> confirm | done`),
/// wires localized `Back` navigation and persisted validation error banners, and eliminates
/// per-step `Window` / `Box::pin` / `error_key` boilerplate.
pub struct FormDialog<State, A, D, E> {
    builder: DialogBuilder<State, A, D, E>,
    fields: Vec<FormField<State>>,
    confirm: Option<ConfirmSpec<State, A, D, E>>,
    back_key: Option<String>,
    back_on_first: bool,
}

impl<State, A, D, E> FormDialog<State, A, D, E>
where
    State: Serialize + DeserializeOwned + Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
{
    /// Start building a linear form dialog with identifier `id` and `initial_state` factory.
    pub fn new<Init>(id: impl Into<String>, initial_state: Init) -> Self
    where
        Init: Fn(&DialogCtx<A, D>) -> State + Send + Sync + 'static,
    {
        Self {
            builder: Dialog::builder(id, initial_state),
            fields: Vec::new(),
            confirm: None,
            back_key: None,
            back_on_first: false,
        }
    }

    /// Require that every variant of `Step: FlowStep` is declared by this form.
    #[must_use]
    pub fn steps<Step: FlowStep>(mut self) -> Self {
        self.builder = self.builder.steps::<Step>();
        self
    }

    /// Attach a [`Translator`] directly to this form dialog.
    #[must_use]
    pub fn i18n(mut self, translator: impl Translator + 'static) -> Self {
        self.builder = self.builder.i18n(translator);
        self
    }

    /// Project a [`Translator`] from `DialogCtx::deps` with zero per-turn allocation.
    #[must_use]
    pub fn i18n_from_deps<T, F>(mut self, project: F) -> Self
    where
        T: Translator + 'static,
        F: for<'a> Fn(&'a D) -> &'a T + Send + Sync + 'static,
    {
        self.builder = self.builder.i18n_from_deps(project);
        self
    }

    /// Override localized [`Labels`].
    #[must_use]
    pub fn labels<F>(mut self, factory: F) -> Self
    where
        F: Fn(&DialogCtx<A, D>) -> Labels + Send + Sync + 'static,
    {
        self.builder = self.builder.labels(factory);
        self
    }

    /// Set the form TTL in milliseconds.
    #[must_use]
    pub fn ttl_ms(mut self, ttl_ms: u64) -> Self {
        self.builder = self.builder.ttl_ms(ttl_ms);
        self
    }

    /// Set the form TTL as a [`Duration`].
    #[must_use]
    pub fn ttl(mut self, ttl: Duration) -> Self {
        self.builder = self.builder.ttl(ttl);
        self
    }

    /// Set the dialog-level default [`ShowMode`].
    #[must_use]
    pub fn show_mode(mut self, mode: ShowMode) -> Self {
        self.builder = self.builder.show_mode(mode);
        self
    }

    /// Translation key (or literal text) used for automatic `Back` buttons on steps after the first.
    #[must_use]
    pub fn back_key(mut self, key: impl Into<String>) -> Self {
        self.back_key = Some(key.into());
        self
    }

    /// Also render the `Back` button on the very first step (useful for embedded subdialogs where
    /// `Back` on the first window cleanly cancels back to the parent dialog).
    #[must_use]
    pub const fn with_back_on_first(mut self) -> Self {
        self.back_on_first = true;
        self
    }

    /// Append a validated text field rendered from translation key `prompt_key`.
    #[must_use]
    pub fn field<T, P, Ap>(
        self,
        id: impl WindowId,
        prompt_key: impl Into<String>,
        parse: P,
        error_key: impl Into<String>,
        apply: Ap,
    ) -> Self
    where
        P: Fn(&str) -> Option<T> + Send + Sync + 'static,
        Ap: Fn(&mut State, T) + Send + Sync + 'static,
    {
        let key = prompt_key.into();
        self.field_with(
            id,
            move |_, rctx| rctx.prompt_text(&key),
            parse,
            error_key,
            apply,
        )
    }

    /// Append a validated text field with a custom pure prompt renderer (for interpolated prompts).
    #[must_use]
    pub fn field_with<T, R, P, Ap>(
        mut self,
        id: impl WindowId,
        render_prompt: R,
        parse: P,
        error_key: impl Into<String>,
        apply: Ap,
    ) -> Self
    where
        R: Fn(&State, &RenderCtx<'_>) -> String + Send + Sync + 'static,
        P: Fn(&str) -> Option<T> + Send + Sync + 'static,
        Ap: Fn(&mut State, T) + Send + Sync + 'static,
    {
        let err_key = error_key.into();
        self.fields.push(FormField {
            id: id.into_window_wire_name(),
            render_prompt: Arc::new(render_prompt),
            handle_text: Arc::new(move |mut st, text, next_id| match (parse)(&text) {
                Some(val) => {
                    (apply)(&mut st, val);
                    match next_id {
                        Some(target) => DialogAction::goto(target, st),
                        None => DialogAction::done(st),
                    }
                }
                None => DialogAction::reject(st, err_key.clone()),
            }),
        });
        self
    }

    /// Append a final confirmation window with a custom `render(&State, &RenderCtx)` and
    /// async confirm click handler `on_confirm(State, DialogCtx<A, D>) -> Future`.
    #[must_use]
    pub fn confirm_window<R, H, Fut>(
        mut self,
        id: impl WindowId,
        confirm_action_id: impl Into<String>,
        render: R,
        on_confirm: H,
    ) -> Self
    where
        A: Clone,
        D: Clone,
        R: Fn(&State, &RenderCtx<'_>) -> RenderedWindow + Send + Sync + 'static,
        H: Fn(State, DialogCtx<A, D>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<DialogAction<State>, E>> + Send + 'static,
    {
        let win_id = id.into_window_wire_name();
        let window = Window::view(win_id.as_str(), render).on_click(confirm_action_id, on_confirm);
        self.confirm = Some(ConfirmSpec { id: win_id, window });
        self
    }

    /// Set the async completion hook invoked once when the form finishes (`Done`).
    #[must_use]
    pub fn on_done_async<H, Fut>(mut self, handler: H) -> Self
    where
        A: Clone,
        D: Clone,
        H: Fn(State, DialogCtx<A, D>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), E>> + Send + 'static,
    {
        self.builder = self.builder.on_done_async(handler);
        self
    }

    /// Compile all fields and the optional confirmation step into a validated [`Dialog`].
    pub fn build(mut self) -> Result<Dialog<State, A, D, E>, DialogBuildError> {
        let confirm_id = self.confirm.as_ref().map(|c| c.id.clone());
        let initial_id = self
            .fields
            .first()
            .map(|f| f.id.clone())
            .or_else(|| confirm_id.clone());

        let next_ids: Vec<Option<String>> = (0..self.fields.len())
            .map(|idx| {
                self.fields
                    .get(idx + 1)
                    .map(|f| f.id.clone())
                    .or_else(|| confirm_id.clone())
            })
            .collect();

        for ((idx, field), next_id) in self.fields.into_iter().enumerate().zip(next_ids) {
            let show_back = self.back_key.is_some() && (idx > 0 || self.back_on_first);
            let back_key = show_back.then(|| self.back_key.clone()).flatten();
            let render_prompt = field.render_prompt;
            let handle_text = field.handle_text;
            let win = Window::view(field.id, move |st: &State, rctx: &RenderCtx<'_>| {
                let text = (render_prompt)(st, rctx);
                let buttons = match &back_key {
                    Some(key) => vec![vec![DialogButton::back(rctx.t(key))]],
                    None => Vec::new(),
                };
                RenderedWindow::new(StyledText::plain(text), buttons)
            })
            .on_text_sync(move |st, text| (handle_text)(st, text, next_id.as_deref()));
            self.builder = self.builder.window(win);
        }

        if let Some(confirm) = self.confirm {
            self.builder = self.builder.window(confirm.window);
        }
        if let Some(initial) = initial_id {
            self.builder = self.builder.initial(initial);
        }
        self.builder.build()
    }
}
