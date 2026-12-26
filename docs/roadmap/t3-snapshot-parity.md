# T3 Core Snapshot Parity Map (56 Telega Core Snapshots)

[Testing Roadmap](testing.md#t3) · [Parity with Telega](parity.md) · [Snapshot Suite](../../crates/testing/tests/t3_snapshots.rs)

Every one of the **56** core snapshots from Telega (`test/birdie_snapshots/*.accepted`) is mapped below to its verified Relega `insta` snapshot in [`crates/testing/tests/t3_snapshots.rs`](../../crates/testing/tests/t3_snapshots.rs).

> **Intentional Hardening Difference (`@<base36_rev>`):** Relega embeds a mandatory compact base36 render revision in every dialog callback payload (`dlg:<dialog>:<window>@<rev>:<action>[:<arg>]`, reserving 4 bytes `@zzz` at build time) to guarantee stale-click protection even across in-place `editMessageText` updates on the same `message_id` (`AC-D4.4`). Snapshots that record raw Telegram Bot API transcripts reflect `@<rev>` in `callback_data` and are marked **intentional difference**; pure frame, formatting, render, and graph snapshots match Telega directly and are marked **ported**.

| # | Telega Snapshot (`test/birdie_snapshots/`) | Relega Snapshot (`crates/testing/tests/snapshots/`) | Status | Notes |
| --- | --- | --- | --- | --- |
| 1 | `format_daily_report_html` | `t3_snapshots__format_daily_report_html` | ported | Identical HTML escaping & tags |
| 2 | `format_daily_report_markdown` | `t3_snapshots__format_daily_report_markdown` | ported | Identical legacy Markdown rendering |
| 3 | `format_daily_report_markdown_v2` | `t3_snapshots__format_daily_report_markdown_v2` | ported | Identical `MarkdownV2` escaping |
| 4 | `format_daily_report_entities` | `t3_snapshots__format_daily_report_entities` | ported | Exact UTF-16 half-open spans (including emoji surrogate pair) |
| 5 | `format_user_input_entities` | `t3_snapshots__format_user_input_entities` | ported | Escape-free plain text + exact entity range |
| 6 | `render_canonical_json_all_value_kinds` | `t3_snapshots__render_canonical_json_all_value_kinds` | ported | Recursively sorted keys, 2-space indent |
| 7 | `render_calls_transcript_mixed_calls` | `t3_snapshots__render_calls_transcript_mixed_calls` | ported | Token-free numbered methods + parameterless `getMe` |
| 8 | `render_keyboard_grid_all_button_kinds` | `t3_snapshots__render_keyboard_grid_all_button_kinds` | ported | All button payload kinds in ASCII grid |
| 9 | `graph_booking_dialog_dot` | `t3_snapshots__graph_booking_dialog_dot` | ported | Deterministic DOT with subdialog cluster & widget loop |
| 10 | `graph_booking_dialog_mermaid` | `t3_snapshots__graph_booking_dialog_mermaid` | ported | Deterministic Mermaid `flowchart LR` |
| 11 | `graph_checkout_flow_dot` | `t3_snapshots__graph_checkout_flow_dot` | ported | Purely declarative flow graph with `Opaque` step |
| 12 | `dialog_settings_menu_frame` | `t3_snapshots__dialog_settings_menu_frame` | ported | Pure window frame without Telegram |
| 13 | `dialog_settings_name_frame` | `t3_snapshots__dialog_settings_name_frame` | ported | Pure text-input window frame |
| 14 | `dialog_settings_confirm_frame` | `t3_snapshots__dialog_settings_confirm_frame` | ported | Pure confirm window frame |
| 15 | `dialog_gallery_photo_frame` | `t3_snapshots__dialog_gallery_photo_frame` | ported | Pure spoiler-photo media window frame |
| 16 | `dialog_widget_pager_middle_page` | `t3_snapshots__dialog_widget_pager_middle_page` | ported | Pure pager middle-page row |
| 17 | `dialog_widget_select_frame` | `t3_snapshots__dialog_widget_select_frame` | ported | Pure 2-column select grid |
| 18 | `dialog_widget_radio_default_frame` | `t3_snapshots__dialog_widget_radio_default_frame` | ported | Visual pre-selection with empty store |
| 19 | `dialog_widget_radio_picked_frame` | `t3_snapshots__dialog_widget_radio_picked_frame` | ported | Persisted radio selection |
| 20 | `dialog_widget_multiselect_below_min_frame` | `t3_snapshots__dialog_widget_multiselect_below_min_frame` | ported | `✓` confirmation hidden below `min` |
| 21 | `dialog_widget_multiselect_valid_frame` | `t3_snapshots__dialog_widget_multiselect_valid_frame` | ported | `✓` confirmation rendered when within `min..=max` |
| 22 | `dialog_widget_paged_select_page2_frame` | `t3_snapshots__dialog_widget_paged_select_page2_frame` | ported | Paged select page 2 + pager row |
| 23 | `dialog_engine_happy_path` | `t3_snapshots__dialog_engine_happy_path` | intentional difference | Mandatory `@<rev>` in `callback_data` (`AC-D4.4`) |
| 24 | `dialog_engine_stay_updates_lang` | `t3_snapshots__dialog_engine_stay_updates_lang` | intentional difference | Mandatory `@<rev>` increments on in-place `Stay` |
| 25 | `dialog_engine_back` | `t3_snapshots__dialog_engine_back` | intentional difference | Mandatory `@<rev>` in `callback_data` |
| 26 | `dialog_engine_back_empty_history_stays` | `t3_snapshots__dialog_engine_back_empty_history_stays` | intentional difference | Mandatory `@<rev>` in `callback_data` |
| 27 | `dialog_engine_cancel_removes_keyboard` | `t3_snapshots__dialog_engine_cancel_removes_keyboard` | intentional difference | Mandatory `@<rev>` + `editMessageReplyMarkup` cleanup |
| 28 | `dialog_engine_stale_button` | `t3_snapshots__dialog_engine_stale_button` | intentional difference | Rejects both wrong window & stale `@<rev>` with toast |
| 29 | `dialog_engine_stale_message_guard` | `t3_snapshots__dialog_engine_stale_message_guard` | intentional difference | Rejects clicks on older replaced `message_id` |
| 30 | `dialog_engine_orphan_stale_answer` | `t3_snapshots__dialog_engine_orphan_stale_answer` | intentional difference | Orphan callback handler answers closed dialog clicks |
| 31 | `dialog_engine_foreign_callback` | `t3_snapshots__dialog_engine_foreign_callback` | intentional difference | Foreign prefix passes through untouched |
| 32 | `dialog_engine_toast_skips_auto_answer` | `t3_snapshots__dialog_engine_toast_skips_auto_answer` | intentional difference | Single `answerCallbackQuery` claimed by `toast` |
| 33 | `dialog_engine_text_without_on_text` | `t3_snapshots__dialog_engine_text_without_on_text` | intentional difference | Unexpected text re-renders active window safely |
| 34 | `dialog_engine_text_to_media` | `t3_snapshots__dialog_engine_text_to_media` | intentional difference | Best-effort `deleteMessage` + `sendPhoto` + `@<rev>` |
| 35 | `dialog_engine_media_to_media_edit` | `t3_snapshots__dialog_engine_media_to_media_edit` | intentional difference | In-place `editMessageMedia` + `@<rev>` |
| 36 | `dialog_engine_media_to_text` | `t3_snapshots__dialog_engine_media_to_text` | intentional difference | Best-effort `deleteMessage` + `sendMessage` + `@<rev>` |
| 37 | `dialog_engine_persistence_resume` | `t3_snapshots__dialog_engine_persistence_resume` | intentional difference | Fresh `DialogDriver` resumes from shared `KvFlowStore` |
| 38 | `dialog_engine_bool_leftover_answered` | `t3_snapshots__dialog_engine_bool_leftover_answered` | intentional difference | Unmatched action in active dialog gets one `answerCallbackQuery` |
| 39 | `dialog_render_not_modified_noop` | `t3_snapshots__dialog_render_not_modified_noop` | ported | `"message is not modified"` treated as `RenderOutcome::NotModified` |
| 40 | `dialog_render_edit_not_found_fallback` | `t3_snapshots__dialog_render_edit_not_found_fallback` | ported | Single fallback `sendMessage` on `"not found"` |
| 41 | `dialog_render_media_edit_not_found_fallback` | `t3_snapshots__dialog_render_media_edit_not_found_fallback` | ported | Single fallback `sendPhoto` on media `"not found"` |
| 42 | `dialog_render_media_delete_fail_still_sends` | `t3_snapshots__dialog_render_media_delete_fail_still_sends` | ported | Failed `deleteMessage` still sends replacement media |
| 43 | `dialog_render_unexpected_400_keeps_waiting` | `t3_snapshots__dialog_render_unexpected_400_keeps_waiting` | ported | Unexpected 400 stops without resend loop & records live message |
| 44 | `dialog_show_mode_edit_live` | `t3_snapshots__dialog_show_mode_edit_live` | intentional difference | `EditLive` edits on user text + `@<rev>` |
| 45 | `dialog_show_mode_resend_on_user_message` | `t3_snapshots__dialog_show_mode_resend_on_user_message` | intentional difference | Resends on text, edits on callbacks + `@<rev>` |
| 46 | `dialog_show_mode_shown_action` | `t3_snapshots__dialog_show_mode_shown_action` | intentional difference | One-off `DialogAction::Shown` overrides dialog mode + `@<rev>` |
| 47 | `dialog_show_mode_window_override` | `t3_snapshots__dialog_show_mode_window_override` | intentional difference | Window `show_mode` overrides dialog mode + `@<rev>` |
| 48 | `dialog_bg_refresh` | `t3_snapshots__dialog_bg_refresh` | intentional difference | Background `refresh` reloads external data in place + `@<rev>` |
| 49 | `dialog_window_with_data_reload` | `t3_snapshots__dialog_window_with_data_reload` | intentional difference | `Window::with_data` reflects live DB mutation on next frame |
| 50 | `dialog_caller_start_and_return` | `t3_snapshots__dialog_caller_start_and_return` | intentional difference | Linked dialog records caller and refreshes it via `return_to_caller` |
| 51 | `dialog_sub_happy_path` | `t3_snapshots__dialog_sub_happy_path` | intentional difference | Subdialog shares live message & delivers typed result + `@<rev>` |
| 52 | `dialog_sub_back_boundary_cancels` | `t3_snapshots__dialog_sub_back_boundary_cancels` | intentional difference | `Back` at subdialog root cancels top level only + `@<rev>` |
| 53 | `dialog_sub_alert_from_on_sub_result` | `t3_snapshots__dialog_sub_alert_from_on_sub_result` | intentional difference | Modal `alert` from `on_sub_result` suppresses duplicate answer |
| 54 | `dialog_widget_engine_radio_pick` | `t3_snapshots__dialog_widget_engine_radio_pick` | intentional difference | Live `radio` press updates persisted store + `@<rev>` |
| 55 | `dialog_widget_engine_multiselect_done` | `t3_snapshots__dialog_widget_engine_multiselect_done` | intentional difference | Live `multiselect` toggle + `✓` navigation + `@<rev>` |
| 56 | `dialog_widget_engine_paged_select_next_and_pick` | `t3_snapshots__dialog_widget_engine_paged_select_next_and_pick` | intentional difference | Live `paged_select` paging + item pick + `@<rev>` |
