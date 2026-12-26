//! Shared by the runnable example and the public API integration tests.

use relega::bot::{Change, Context, Plugin};
use relega::model::Message;
use relega::router::{
    Access, Command, FromContext, Grant, Next, Photo, Res, State, Text, command, command_for,
    exact, photo, private,
};
use relega::{Scene, impl_scene};

use super::support::{Admins, Audit, Chat, Failure, Services};

#[derive(Scene, Debug, Default, PartialEq, Eq, Clone)]
pub(crate) enum Media {
    #[default]
    Idle,
    Upload {
        album: String,
        collection_id: i64,
        owner: i64,
    },
    ConfirmClear {
        collection_id: i64,
        owner: i64,
        revision: i64,
        expires: i64,
    },
}

pub(crate) type Turn = Result<Change<Media>, Failure>;

// Conditions are checked outside in. Layers run only on a match.
// Cancellation stays available after the media permission is withdrawn.
pub(crate) fn admin_feature() -> impl Plugin<Media, Failure, Services> {
    impl_scene! {
        Media {
            Idle => {
                command_for("media", "demo_bot") => start_upload,
                exact("Remove all") => ask_clear,
            },
            Upload => { photo => save_photo },
            ConfirmClear => { command("confirm") => confirm_clear },
        }
    }
    .layer(typing)
    .authorize(media_access, no_rights)
    .on(command("cancel"), cancel)
    .layer(audit)
    .run_if(is_admin)
    .run_if(private)
}

fn is_admin(msg: &Message, Res(admins): Res<Admins>) -> bool {
    msg.from
        .as_ref()
        .is_some_and(|user| admins.0.contains(&user.id))
}

struct MediaAdmin {
    collection_id: i64,
}

enum Denial {
    Stale,
    Expired,
    MissingRight,
}

// Check the pending prompt locally before making a permission request. The
// extractor only borrows the session, even for an album with a long name.
struct Attempt(Result<Chat, Denial>);

impl FromContext<Media, Services> for Attempt {
    fn from_context(ctx: &Context<'_, Media, Services>, msg: &Message) -> Self {
        let chat = Chat::from_context(ctx, msg);
        if let Media::ConfirmClear {
            owner,
            revision,
            expires,
            ..
        } = ctx.session
        {
            let code = command("confirm")(msg).and_then(|cmd| cmd.args.parse::<i64>().ok());
            if chat.sender != *owner || code != Some(*revision) {
                return Self(Err(Denial::Stale));
            }
            if chat.date >= *expires {
                return Self(Err(Denial::Expired));
            }
        }
        if matches!(ctx.session, Media::Upload { owner, .. } if chat.sender != *owner) {
            return Self(Err(Denial::Stale));
        }
        Self(Ok(chat))
    }
}

async fn media_access(Attempt(attempt): Attempt) -> Result<Access<MediaAdmin, Denial>, Failure> {
    let chat = match attempt {
        Ok(chat) => chat,
        Err(reason) => return Ok(Access::Deny(reason)),
    };
    Ok(match chat.collection().await? {
        Some(collection_id) => Access::Allow(MediaAdmin { collection_id }),
        None => Access::Deny(Denial::MissingRight),
    })
}

async fn no_rights(reason: Denial, chat: Chat) -> Turn {
    let text = match reason {
        Denial::Stale => return chat.reply("Confirmation does not match").await,
        Denial::Expired => "Confirmation expired",
        Denial::MissingRight => "No media permissions",
    };
    chat.send(text).await?;
    Ok(Change::Set(Media::Idle))
}

async fn audit(Res(audit): Res<Audit>, next: impl Next<Media, Failure>) -> Turn {
    let outcome = next.run().await;
    audit.record(outcome.is_ok());
    outcome
}

pub(crate) async fn typing(chat: Chat, next: impl Next<Media, Failure>) -> Turn {
    let _indicator = chat.typing();
    next.run().await
}

async fn start_upload(
    Command { args }: Command,
    Grant(admin): Grant<MediaAdmin>,
    chat: Chat,
) -> Turn {
    if args.is_empty() {
        chat.send("Send a photo").await?;
    } else {
        chat.send(format!("Send a photo for album \"{args}\""))
            .await?;
    }
    Ok(Change::Set(Media::Upload {
        album: args,
        collection_id: admin.collection_id,
        owner: chat.sender,
    }))
}

async fn save_photo(
    photo: Photo,
    Grant(admin): Grant<MediaAdmin>,
    State(state): State<Media>,
    chat: Chat,
) -> Turn {
    let Media::Upload {
        album,
        collection_id,
        owner,
    } = state
    else {
        return Ok(Change::Pass);
    };
    if owner != chat.sender || collection_id != admin.collection_id {
        return chat.reply("Album access has changed").await;
    }
    chat.save(collection_id, &album, &photo.file_id);
    chat.send("Photo saved").await?;
    Ok(Change::Set(Media::Idle))
}

async fn ask_clear(_: Text, Grant(admin): Grant<MediaAdmin>, chat: Chat) -> Turn {
    let collection_id = admin.collection_id;
    let revision = chat.update_id;
    chat.send(format!(
        "Delete all media from collection #{collection_id}? /confirm {revision}"
    ))
    .await?;
    Ok(Change::Set(Media::ConfirmClear {
        collection_id,
        owner: chat.sender,
        revision,
        expires: chat.date.saturating_add(60),
    }))
}

async fn confirm_clear(
    _: Command,
    Grant(admin): Grant<MediaAdmin>,
    State(state): State<Media>,
    chat: Chat,
) -> Turn {
    let Media::ConfirmClear {
        collection_id,
        revision,
        ..
    } = state
    else {
        return Ok(Change::Pass);
    };
    if admin.collection_id == collection_id {
        chat.clear(collection_id, revision);
        chat.send("Collection cleared").await?;
    } else {
        chat.send("Confirmation expired").await?;
    }
    Ok(Change::Set(Media::Idle))
}

async fn cancel(_: Command, State(state): State<Media>, chat: Chat) -> Turn {
    if matches!(state, Media::Idle)
        || matches!(
            state,
            Media::Upload { owner, .. } | Media::ConfirmClear { owner, .. }
                if owner != chat.sender
        )
    {
        return Ok(Change::Pass);
    }
    chat.send("Cancelled").await?;
    Ok(Change::Set(Media::Idle))
}

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "button confirmation path is exercised by the tests/dsl P6 AC 5 integration suite"
    )
)]
pub(crate) mod button {
    use relega::bot::{Change, Context, Plugin};
    use relega::client::Execute;
    use relega::client::requests::{EditMessageReplyMarkup, SendMessage};
    use relega::keyboard::{CallbackCodec, InlineKeyboard, inline_callback};
    use relega::model::{CallbackQuery, MaybeInaccessibleMessage, Message};
    use relega::reply::{answer_alert_scoped, answer_callback_once, answer_toast_scoped};
    use relega::router::{command, command_for, exact, photo};
    use relega::update::{Initiator, UpdateView};

    use super::super::support::{Failure, Services, Typing};

    #[derive(Debug, Default, PartialEq, Eq, Clone)]
    pub(crate) enum AdminButtonMedia {
        #[default]
        Idle,
        Upload {
            album: String,
            collection_id: i64,
            owner: i64,
        },
        ConfirmClear {
            collection_id: i64,
            owner: i64,
            message_id: i64,
            revision: i64,
            expires: i64,
        },
    }

    type ButtonTurn = Result<Change<AdminButtonMedia>, Failure>;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum ClearAction {
        Confirm(i64),
        Cancel(i64),
    }

    fn serialize_clear_action(action: &ClearAction) -> String {
        match action {
            ClearAction::Confirm(rev) => format!("yes:{rev}"),
            ClearAction::Cancel(rev) => format!("no:{rev}"),
        }
    }

    fn deserialize_clear_action(raw: &str) -> Option<ClearAction> {
        let (kind, rev) = raw.split_once(':')?;
        let revision = rev.parse::<i64>().ok()?;
        match kind {
            "yes" => Some(ClearAction::Confirm(revision)),
            "no" => Some(ClearAction::Cancel(revision)),
            _ => None,
        }
    }

    fn clear_codec() -> CallbackCodec<ClearAction> {
        CallbackCodec::try_new("clear", serialize_clear_action, deserialize_clear_action)
            .expect("valid static clear callback codec")
    }

    struct AdminButtonPlugin {
        codec: CallbackCodec<ClearAction>,
    }

    pub(crate) fn admin_button_feature() -> impl Plugin<AdminButtonMedia, Failure, Services> {
        AdminButtonPlugin {
            codec: clear_codec(),
        }
    }

    fn is_private_update(view: &UpdateView<'_>) -> bool {
        if let Some(msg) = view.message() {
            return msg.chat.kind == "private";
        }
        if let Some(query) = view.callback_query() {
            return match query.message.as_deref() {
                Some(MaybeInaccessibleMessage::Message(msg)) => msg.chat.kind == "private",
                Some(MaybeInaccessibleMessage::Inaccessible(msg)) => msg.chat.kind == "private",
                _ => false,
            };
        }
        false
    }

    fn callback_date(query: &CallbackQuery) -> i64 {
        match query.message.as_deref() {
            Some(MaybeInaccessibleMessage::Message(msg)) => msg.date,
            Some(MaybeInaccessibleMessage::Inaccessible(msg)) => msg.date,
            _ => 0,
        }
    }

    fn lookup_collection(deps: &Services, sender: i64) -> Result<Option<i64>, Failure> {
        deps.api.record("rights");
        match sender {
            1 => Ok(*deps.collection.lock().expect("rights")),
            4 => Err(Failure::RightsUnavailable),
            _ => Ok(None),
        }
    }

    async fn answer_stale(
        ctx: &Context<'_, AdminButtonMedia, Services>,
        query_id: &str,
    ) -> ButtonTurn {
        let scope = ctx.scope();
        answer_toast_scoped(
            &ctx.deps.api,
            &scope,
            query_id,
            "Confirmation does not match",
        )
        .await?;
        let _ = answer_callback_once(&ctx.deps.api, &scope, query_id).await?;
        Ok(Change::Handled)
    }

    async fn handle_clear_callback(
        codec: &CallbackCodec<ClearAction>,
        ctx: &Context<'_, AdminButtonMedia, Services>,
        view: &UpdateView<'_>,
        query: &CallbackQuery,
        data: &str,
        sender: i64,
    ) -> ButtonTurn {
        let Ok(action) = codec.unpack(data) else {
            return answer_stale(ctx, &query.id).await;
        };
        let clicked_mid = view.message_binding().map(|b| b.message_id);
        let AdminButtonMedia::ConfirmClear {
            collection_id,
            owner,
            message_id,
            revision,
            expires,
        } = ctx.session
        else {
            return answer_stale(ctx, &query.id).await;
        };
        let scope = ctx.scope();
        match action {
            ClearAction::Cancel(rev) => {
                if sender != *owner || clicked_mid != Some(*message_id) || rev != *revision {
                    return answer_stale(ctx, &query.id).await;
                }
                answer_toast_scoped(&ctx.deps.api, &scope, &query.id, "Cancelled").await?;
                let _ = answer_callback_once(&ctx.deps.api, &scope, &query.id).await?;
                if let Some(edit_target) = view.edit_target() {
                    ctx.deps
                        .api
                        .execute(EditMessageReplyMarkup::for_target(&edit_target))
                        .await?;
                }
                Ok(Change::Set(AdminButtonMedia::Idle))
            }
            ClearAction::Confirm(rev) => {
                if sender != *owner || clicked_mid != Some(*message_id) || rev != *revision {
                    return answer_stale(ctx, &query.id).await;
                }
                if callback_date(query) >= *expires {
                    answer_toast_scoped(&ctx.deps.api, &scope, &query.id, "Confirmation expired")
                        .await?;
                    let _ = answer_callback_once(&ctx.deps.api, &scope, &query.id).await?;
                    return Ok(Change::Set(AdminButtonMedia::Idle));
                }
                let Some(live_collection) = lookup_collection(ctx.deps, sender)? else {
                    answer_alert_scoped(&ctx.deps.api, &scope, &query.id, "No media permissions")
                        .await?;
                    let _ = answer_callback_once(&ctx.deps.api, &scope, &query.id).await?;
                    return Ok(Change::Set(AdminButtonMedia::Idle));
                };
                let _indicator = Typing::start(ctx.deps.api.clone());
                if live_collection != *collection_id {
                    answer_toast_scoped(&ctx.deps.api, &scope, &query.id, "Confirmation expired")
                        .await?;
                    let _ = answer_callback_once(&ctx.deps.api, &scope, &query.id).await?;
                    return Ok(Change::Set(AdminButtonMedia::Idle));
                }
                ctx.deps
                    .api
                    .record(format!("clear:{live_collection}:{revision}"));
                answer_toast_scoped(&ctx.deps.api, &scope, &query.id, "Collection cleared").await?;
                let _ = answer_callback_once(&ctx.deps.api, &scope, &query.id).await?;
                if let Some(edit_target) = view.edit_target() {
                    ctx.deps
                        .api
                        .execute(EditMessageReplyMarkup::for_target(&edit_target))
                        .await?;
                }
                Ok(Change::Set(AdminButtonMedia::Idle))
            }
        }
    }

    async fn handle_idle_message(
        codec: &CallbackCodec<ClearAction>,
        ctx: &Context<'_, AdminButtonMedia, Services>,
        msg: &Message,
        sender: i64,
    ) -> ButtonTurn {
        if let Some(cmd) = command_for("media", "demo_bot")(msg) {
            let Some(collection_id) = lookup_collection(ctx.deps, sender)? else {
                ctx.deps
                    .api
                    .execute(SendMessage::in_context(msg, "No media permissions"))
                    .await?;
                return Ok(Change::Set(AdminButtonMedia::Idle));
            };
            let _indicator = Typing::start(ctx.deps.api.clone());
            let prompt = if cmd.args.is_empty() {
                String::from("Send a photo")
            } else {
                format!("Send a photo for album \"{}\"", cmd.args)
            };
            ctx.deps
                .api
                .execute(SendMessage::in_context(msg, prompt))
                .await?;
            return Ok(Change::Set(AdminButtonMedia::Upload {
                album: cmd.args,
                collection_id,
                owner: sender,
            }));
        }
        if exact("Remove all")(msg).is_some() {
            let Some(collection_id) = lookup_collection(ctx.deps, sender)? else {
                ctx.deps
                    .api
                    .execute(SendMessage::in_context(msg, "No media permissions"))
                    .await?;
                return Ok(Change::Set(AdminButtonMedia::Idle));
            };
            let _indicator = Typing::start(ctx.deps.api.clone());
            let revision = ctx.update.update_id;
            let kb = InlineKeyboard::row([
                inline_callback("Yes", codec, &ClearAction::Confirm(revision))
                    .expect("valid yes callback"),
                inline_callback("No", codec, &ClearAction::Cancel(revision))
                    .expect("valid no callback"),
            ])
            .to_markup();
            let sent = ctx
                .deps
                .api
                .execute(
                    SendMessage::in_context(
                        msg,
                        format!("Delete all media from collection #{collection_id}?"),
                    )
                    .keyboard(kb),
                )
                .await?;
            return Ok(Change::Set(AdminButtonMedia::ConfirmClear {
                collection_id,
                owner: sender,
                message_id: sent.message_id,
                revision,
                expires: msg.date.saturating_add(60),
            }));
        }
        Ok(Change::Pass)
    }

    async fn handle_upload_photo(
        ctx: &Context<'_, AdminButtonMedia, Services>,
        msg: &Message,
        sender: i64,
        album: &str,
        collection_id: i64,
        owner: i64,
    ) -> ButtonTurn {
        let Some(uploaded) = photo(msg) else {
            return Ok(Change::Pass);
        };
        if owner != sender {
            ctx.deps
                .api
                .execute(SendMessage::in_context(msg, "Confirmation does not match"))
                .await?;
            return Ok(Change::Handled);
        }
        let Some(live_collection) = lookup_collection(ctx.deps, sender)? else {
            ctx.deps
                .api
                .execute(SendMessage::in_context(msg, "No media permissions"))
                .await?;
            return Ok(Change::Set(AdminButtonMedia::Idle));
        };
        let _indicator = Typing::start(ctx.deps.api.clone());
        if live_collection != collection_id {
            ctx.deps
                .api
                .execute(SendMessage::in_context(msg, "Album access has changed"))
                .await?;
            return Ok(Change::Handled);
        }
        ctx.deps
            .api
            .record(format!("save:{collection_id}:{album}:{}", uploaded.file_id));
        ctx.deps
            .api
            .execute(SendMessage::in_context(msg, "Photo saved"))
            .await?;
        Ok(Change::Set(AdminButtonMedia::Idle))
    }

    async fn handle_message(
        codec: &CallbackCodec<ClearAction>,
        ctx: &Context<'_, AdminButtonMedia, Services>,
        msg: &Message,
        sender: i64,
    ) -> ButtonTurn {
        if command("cancel")(msg).is_some() {
            match ctx.session {
                AdminButtonMedia::Idle => return Ok(Change::Pass),
                AdminButtonMedia::Upload { owner, .. }
                | AdminButtonMedia::ConfirmClear { owner, .. }
                    if *owner != sender =>
                {
                    return Ok(Change::Pass);
                }
                _ => {
                    ctx.deps
                        .api
                        .execute(SendMessage::in_context(msg, "Cancelled"))
                        .await?;
                    return Ok(Change::Set(AdminButtonMedia::Idle));
                }
            }
        }

        match ctx.session {
            AdminButtonMedia::Idle => handle_idle_message(codec, ctx, msg, sender).await,
            AdminButtonMedia::Upload {
                album,
                collection_id,
                owner,
            } => handle_upload_photo(ctx, msg, sender, album, *collection_id, *owner).await,
            AdminButtonMedia::ConfirmClear { .. } => Ok(Change::Pass),
        }
    }

    impl Plugin<AdminButtonMedia, Failure, Services> for AdminButtonPlugin {
        async fn handle(&self, ctx: Context<'_, AdminButtonMedia, Services>) -> ButtonTurn {
            let Ok(view) = UpdateView::parse(ctx.update) else {
                return Ok(Change::Pass);
            };
            if !is_private_update(&view) {
                return Ok(Change::Pass);
            }
            let Some(sender) = view.initiator().and_then(Initiator::user_id) else {
                return Ok(Change::Pass);
            };
            if !ctx.deps.admins.0.contains(&sender) {
                return Ok(Change::Pass);
            }

            let outcome = if let Some(query) = view.callback_query() {
                let Some(data) = query.data.as_deref() else {
                    return Ok(Change::Pass);
                };
                if !self.codec.matches_prefix(data) {
                    return Ok(Change::Pass);
                }
                handle_clear_callback(&self.codec, &ctx, &view, query, data, sender).await
            } else if let Some(msg) = view.message() {
                handle_message(&self.codec, &ctx, msg, sender).await
            } else {
                return Ok(Change::Pass);
            };

            if !matches!(outcome, Ok(Change::Pass)) {
                ctx.deps.audit.record(outcome.is_ok());
            }
            outcome
        }
    }
}
