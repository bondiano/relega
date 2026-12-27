//! Compact declarative `dialog!` macro expanding directly onto the typed
//! [`crate::dialog::Dialog`] builder without hidden allocations or proc macros.

/// Build a validated [`crate::dialog::Dialog`] using a compact declarative syntax.
///
/// Expands directly onto a single chained [`crate::dialog::Dialog::builder`],
/// [`crate::dialog::Window`], and [`crate::dialog::PromptWindow`] expression so full
/// bidirectional type inference, `#[derive(FlowStep)]` exhaustiveness checks, and
/// build-time callback budget checks run identically to the builder API.
///
/// # Supported clauses
///
/// Header (in order):
/// - `id: <expr>,`
/// - `steps: <FlowStepType>,` *(optional; checks every variant has a window at `build`)*
/// - `initial: <window_id_expr>,`
/// - `state: <init_closure>,`
///
/// Body (any order):
/// - `ttl_ms: <u64_expr>,` / `ttl: <Duration_expr>,`
/// - `show_mode: <ShowMode_expr>,`
/// - `i18n: <translator_expr>,` / `i18n_from_deps: <project_closure>,`
/// - `labels: <labels_closure>,`
/// - `prompt <window_id> => { key: <expr>, validate: <parse_fn>, error: <err_key>, apply: <apply_fn>, next: <next_id> [or finish: true], [back: <key>,] [show_mode: <mode>,] }`
/// - `window <window_id> => { render: <render_fn>, ... }` (or `load_sync: <fn>, render: <fn>,` or `load: <fn>, render: <fn>,` plus optional `show_mode`, `widgets: [...]`, `on_click "id" => <fn>`, `on_click_arg "id" => <fn>`, `on_click_sync "id" => <fn>`, `on_action: <fn>`, `on_action_sync: <fn>`, `on_text: <fn>`, `on_text_sync: <fn>`, `on_message: <fn>`)
/// - `subdialog <sub_expr> => <init_closure>,`
/// - `on_sub_result <window_id>, <sub_expr> => sync <handler>,`
/// - `on_sub_result <window_id>, <sub_expr> => <async_handler>,`
/// - `on_done: <async_handler>,`
#[macro_export]
macro_rules! dialog {
    (
        id: $id:expr,
        steps: $step_ty:ty,
        initial: $initial:expr,
        state: $init_state:expr,
        $($rest:tt)*
    ) => {
        $crate::__dialog_body!(
            $crate::dialog::Dialog::typed::<$step_ty, _>($id, $initial, $init_state);
            $($rest)*
        )
    };
    (
        id: $id:expr,
        initial: $initial:expr,
        state: $init_state:expr,
        $($rest:tt)*
    ) => {
        $crate::__dialog_body!(
            $crate::dialog::Dialog::builder($id, $init_state).initial($initial);
            $($rest)*
        )
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __dialog_body {
    ($acc:expr;) => {
        $acc.build()
    };
    ($acc:expr; ttl_ms: $ttl:expr, $($rest:tt)*) => {
        $crate::__dialog_body!($acc.ttl_ms($ttl); $($rest)*)
    };
    ($acc:expr; ttl: $ttl:expr, $($rest:tt)*) => {
        $crate::__dialog_body!($acc.ttl($ttl); $($rest)*)
    };
    ($acc:expr; show_mode: $mode:expr, $($rest:tt)*) => {
        $crate::__dialog_body!($acc.show_mode($mode); $($rest)*)
    };
    ($acc:expr; i18n: $tr:expr, $($rest:tt)*) => {
        $crate::__dialog_body!($acc.i18n($tr); $($rest)*)
    };
    ($acc:expr; i18n_from_deps: $proj:expr, $($rest:tt)*) => {
        $crate::__dialog_body!($acc.i18n_from_deps($proj); $($rest)*)
    };
    ($acc:expr; labels: $labels:expr, $($rest:tt)*) => {
        $crate::__dialog_body!($acc.labels($labels); $($rest)*)
    };
    ($acc:expr; prompt $wid:expr => { $($pbody:tt)* } $(,)? $($rest:tt)*) => {
        $crate::__dialog_body!(
            $acc.window($crate::__dialog_prompt!($wid; $($pbody)*));
            $($rest)*
        )
    };
    ($acc:expr; window $wid:expr => { $($wbody:tt)* } $(,)? $($rest:tt)*) => {
        $crate::__dialog_body!(
            $acc.window($crate::__dialog_window!($wid; $($wbody)*));
            $($rest)*
        )
    };
    ($acc:expr; subdialog $sub:expr => $init:expr, $($rest:tt)*) => {
        $crate::__dialog_body!($acc.subdialog($sub, $init); $($rest)*)
    };
    ($acc:expr; on_sub_result $wid:expr, $sub:expr => sync $handler:expr, $($rest:tt)*) => {
        $crate::__dialog_body!($acc.on_sub_result_sync($wid, $sub, $handler); $($rest)*)
    };
    ($acc:expr; on_sub_result $wid:expr, $sub:expr => $handler:expr, $($rest:tt)*) => {
        $crate::__dialog_body!($acc.on_sub_result_async($wid, $sub, $handler); $($rest)*)
    };
    ($acc:expr; on_done: $handler:expr $(, $($rest:tt)*)?) => {
        $crate::__dialog_body!($acc.on_done_async($handler); $($($rest)*)?)
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __dialog_prompt {
    ($wid:expr; key: $key:expr, $($rest:tt)*) => {
        $crate::__dialog_prompt_rest!($crate::dialog::Window::prompt($wid, $key); $($rest)*)
    };
    ($wid:expr; prompt_with: $render:expr, $($rest:tt)*) => {
        $crate::__dialog_prompt_rest!($crate::dialog::Window::prompt_with($wid, $render); $($rest)*)
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __dialog_prompt_rest {
    ($acc:expr;) => {
        $acc.build()
    };
    ($acc:expr; back: $key:expr $(, $($rest:tt)*)?) => {
        $crate::__dialog_prompt_rest!($acc.with_back($key); $($($rest)*)?)
    };
    ($acc:expr; show_mode: $mode:expr $(, $($rest:tt)*)?) => {
        $crate::__dialog_prompt_rest!($acc.show_mode($mode); $($($rest)*)?)
    };
    ($acc:expr; validate: $parse:expr, error: $err:expr, apply: $apply:expr $(, $($rest:tt)*)?) => {
        $crate::__dialog_prompt_rest!($acc.validate($parse, $err, $apply); $($($rest)*)?)
    };
    ($acc:expr; next: $next:expr $(, $($rest:tt)*)?) => {
        $crate::__dialog_prompt_rest!($acc.next($next); $($($rest)*)?)
    };
    ($acc:expr; finish: true $(, $($rest:tt)*)?) => {
        $crate::__dialog_prompt_rest!($acc.finish(); $($($rest)*)?)
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __dialog_window {
    ($wid:expr; load_sync: $load:expr, render: $render:expr $(, $($rest:tt)*)?) => {
        $crate::__dialog_window_rest!(
            $crate::dialog::Window::derived($wid, $load, $render);
            $($($rest)*)?
        )
    };
    ($wid:expr; load: $load:expr, render: $render:expr $(, $($rest:tt)*)?) => {
        $crate::__dialog_window_rest!(
            $crate::dialog::Window::loaded($wid, $load, $render);
            $($($rest)*)?
        )
    };
    ($wid:expr; render: $render:expr $(, $($rest:tt)*)?) => {
        $crate::__dialog_window_rest!(
            $crate::dialog::Window::view($wid, $render);
            $($($rest)*)?
        )
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __dialog_window_rest {
    ($acc:expr;) => {
        $acc
    };
    ($acc:expr; show_mode: $mode:expr $(, $($rest:tt)*)?) => {
        $crate::__dialog_window_rest!($acc.show_mode($mode); $($($rest)*)?)
    };
    ($acc:expr; widgets: [ $($widget:expr),* $(,)? ] $(, $($rest:tt)*)?) => {
        $crate::__dialog_window_rest!($acc $(.widget($widget))*; $($($rest)*)?)
    };
    ($acc:expr; on_click $act:literal => $handler:expr $(, $($rest:tt)*)?) => {
        $crate::__dialog_window_rest!($acc.on_click($act, $handler); $($($rest)*)?)
    };
    ($acc:expr; on_click_arg $act:literal => $handler:expr $(, $($rest:tt)*)?) => {
        $crate::__dialog_window_rest!($acc.on_click_arg($act, $handler); $($($rest)*)?)
    };
    ($acc:expr; on_click_sync $act:literal => $handler:expr $(, $($rest:tt)*)?) => {
        $crate::__dialog_window_rest!($acc.on_click_sync($act, $handler); $($($rest)*)?)
    };
    ($acc:expr; on_action: $handler:expr $(, $($rest:tt)*)?) => {
        $crate::__dialog_window_rest!($acc.on_action_async($handler); $($($rest)*)?)
    };
    ($acc:expr; on_action_sync: $handler:expr $(, $($rest:tt)*)?) => {
        $crate::__dialog_window_rest!($acc.on_action_sync($handler); $($($rest)*)?)
    };
    ($acc:expr; on_text: $handler:expr $(, $($rest:tt)*)?) => {
        $crate::__dialog_window_rest!($acc.on_text_async($handler); $($($rest)*)?)
    };
    ($acc:expr; on_text_sync: $handler:expr $(, $($rest:tt)*)?) => {
        $crate::__dialog_window_rest!($acc.on_text_sync($handler); $($($rest)*)?)
    };
    ($acc:expr; on_message: $handler:expr $(, $($rest:tt)*)?) => {
        $crate::__dialog_window_rest!($acc.on_message_async($handler); $($($rest)*)?)
    };
}
