//! Pluggable admin media-management feature shared by the runnable example and
//! public API integration tests.
//!
//! Demonstrates `#[derive(BotCommands)]`, `#[derive(Scene)]`, `impl_scene!`,
//! scoped `Router::authorize` with typed `Grant<MediaAdmin>`, audit and typing
//! middleware, typed `CallbackCodec` revision guards, and fallthrough to sibling
//! plugins.

use relega::album::IncomingAlbum;
use relega::bot::{Change, Context, Plugin};
use relega::keyboard::{CallbackCodec, InlineKeyboard, inline_callback};
use relega::model::{CallbackQuery, Update};
use relega::router::{
    Access, Callback, CommandArgsError, FromContext, Grant, Next, Photo, Res, Router, State, Text,
    album, bot_commands, bot_commands_for, callback_codec, callback_prefix, exact, photo, private,
};
use relega::{BotCommands, Scene, impl_scene};

use super::support::{Admins, Audit, Chat, Failure, Services};

#[derive(BotCommands, Debug, PartialEq, Eq)]
#[command(crate = relega)]
enum AdminCommand {
    /// Start uploading media to an optional album name
    #[command(rest)]
    Media(Option<String>),
}

#[derive(BotCommands, Debug, PartialEq, Eq)]
#[command(crate = relega)]
enum CancelCommand {
    /// Cancel the active upload or confirmation
    Cancel,
}

#[derive(Scene, Debug, Default, PartialEq, Eq, Clone)]
#[scene(name = "admin_media")]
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
        message_id: i64,
        revision: i64,
        expires: i64,
    },
}

pub(crate) type Turn = Result<Change<Media>, Failure>;

fn clear_yes_codec() -> CallbackCodec<i64> {
    CallbackCodec::try_new(
        "clear",
        |rev| format!("yes:{rev}"),
        |s| s.strip_prefix("yes:")?.parse().ok(),
    )
    .expect("static clear yes codec")
}

fn clear_no_codec() -> CallbackCodec<i64> {
    CallbackCodec::try_new(
        "clear",
        |rev| format!("no:{rev}"),
        |s| s.strip_prefix("no:")?.parse().ok(),
    )
    .expect("static clear no codec")
}

fn decode_clear_yes(data: &str) -> Option<i64> {
    clear_yes_codec().unpack(data).ok()
}

// Conditions are checked outside in. Layers run only on a match.
// Cancellation (`/cancel` and the `No` button) stays available after media permissions
// are revoked. The outer `clear:` branch sits outside the protected group and dismisses
// stale or role-changed clicks with a neutral notification and no `Grant`.
pub(crate) fn admin_feature() -> impl Plugin<Media, Failure, Services> {
    let protected = impl_scene! {
        Media {
            Idle => {
                bot_commands_for::<AdminCommand>("demo_bot") => start_upload else ignore_command_args,
                exact("Remove all") => ask_clear,
            },
            Upload => {
                album => save_album,
                photo => save_photo,
            },
            ConfirmClear => {
                callback_codec(clear_yes_codec()) => confirm_clear,
            },
        }
    }
    .layer(typing)
    .authorize(media_access, no_rights)
    .on(callback_codec(clear_no_codec()), cancel_clear)
    .on_result(bot_commands::<CancelCommand>(), cancel, ignore_command_args)
    .layer(audit)
    .run_if(is_admin)
    .run_if(private);

    Router::new()
        .mount(protected)
        .on(callback_prefix("clear:"), stale_clear)
}

fn is_admin(update: &Update, Res(admins): Res<Admins>) -> bool {
    let user_id = update
        .message
        .as_deref()
        .and_then(|msg| msg.from.as_deref())
        .or_else(|| update.callback_query.as_deref().map(|cb| &cb.from))
        .map(|user| user.id);
    user_id.is_some_and(|id| admins.0.contains(&id))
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
    fn from_context(ctx: &Context<'_, Media, Services>, update: &Update) -> Self {
        let chat = Chat::from_context(ctx, update);
        if let Media::ConfirmClear {
            owner,
            message_id,
            revision,
            expires,
            ..
        } = ctx.session
        {
            let rev = update
                .callback_query
                .as_deref()
                .and_then(|cb| cb.data.as_deref())
                .and_then(decode_clear_yes);
            if chat.sender != *owner
                || chat.callback_message_id != Some(*message_id)
                || rev != Some(*revision)
            {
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
    match reason {
        Denial::Stale => {
            chat.answer_toast("Confirmation does not match").await?;
            Ok(Change::Handled)
        }
        Denial::Expired => {
            chat.answer_toast("Confirmation expired").await?;
            Ok(Change::Set(Media::Idle))
        }
        Denial::MissingRight => {
            chat.answer_alert("No media permissions").await?;
            Ok(Change::Set(Media::Idle))
        }
    }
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

async fn ignore_command_args(_: CommandArgsError) -> Turn {
    Ok(Change::Pass)
}

async fn start_upload(
    AdminCommand::Media(album): AdminCommand,
    admin: Grant<MediaAdmin>,
    chat: Chat,
) -> Turn {
    let album = album.unwrap_or_default();
    if album.is_empty() {
        chat.send("Send a photo").await?;
    } else {
        chat.send(format!("Send a photo for album \"{album}\""))
            .await?;
    }
    Ok(Change::Set(Media::Upload {
        album,
        collection_id: admin.collection_id,
        owner: chat.sender,
    }))
}

async fn save_album(
    incoming: IncomingAlbum,
    admin: Grant<MediaAdmin>,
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
    let mut saved = 0_usize;
    for part in &incoming.messages {
        if let Some(best) = part.photo.as_deref().and_then(|sizes| sizes.last()) {
            chat.save(collection_id, &album, &best.file_id);
            saved += 1;
        }
    }
    chat.send(format!("Album saved ({saved} photos)")).await?;
    Ok(Change::Set(Media::Idle))
}

async fn save_photo(
    photo: Photo,
    admin: Grant<MediaAdmin>,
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

async fn ask_clear(_: Text, admin: Grant<MediaAdmin>, chat: Chat) -> Turn {
    let collection_id = admin.collection_id;
    let revision = chat.update_id;
    let yes_button =
        inline_callback("Yes", &clear_yes_codec(), &revision).map_err(|_| Failure::SendFailed)?;
    let no_button =
        inline_callback("No", &clear_no_codec(), &revision).map_err(|_| Failure::SendFailed)?;
    let keyboard = InlineKeyboard::row([yes_button, no_button]).to_markup();
    let sent = chat
        .send_with_keyboard(
            format!("Delete all media from collection #{collection_id}?"),
            keyboard,
        )
        .await?;
    Ok(Change::Set(Media::ConfirmClear {
        collection_id,
        owner: chat.sender,
        message_id: sent.message_id,
        revision,
        expires: chat.date.saturating_add(60),
    }))
}

async fn confirm_clear(
    _: Callback<i64>,
    admin: Grant<MediaAdmin>,
    State(state): State<Media>,
    chat: Chat,
) -> Turn {
    let Media::ConfirmClear {
        collection_id,
        message_id,
        revision,
        ..
    } = state
    else {
        return Ok(Change::Pass);
    };
    if admin.collection_id == collection_id {
        chat.clear(collection_id, revision);
        chat.answer_toast("Collection cleared").await?;
        chat.clear_markup(message_id).await?;
    } else {
        chat.answer_toast("Confirmation expired").await?;
    }
    Ok(Change::Set(Media::Idle))
}

async fn cancel_clear(cb: Callback<i64>, State(state): State<Media>, chat: Chat) -> Turn {
    let rev = cb.data;
    let Media::ConfirmClear {
        owner,
        message_id,
        revision,
        ..
    } = state
    else {
        chat.answer_toast("Confirmation does not match").await?;
        return Ok(Change::Handled);
    };
    if owner != chat.sender || chat.callback_message_id != Some(message_id) || rev != revision {
        chat.answer_toast("Confirmation does not match").await?;
        return Ok(Change::Handled);
    }
    chat.answer_toast("Cancelled").await?;
    chat.clear_markup(message_id).await?;
    Ok(Change::Set(Media::Idle))
}

async fn cancel(
    CancelCommand::Cancel: CancelCommand,
    State(state): State<Media>,
    chat: Chat,
) -> Turn {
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

async fn stale_clear(_: CallbackQuery, chat: Chat) -> Turn {
    chat.answer_toast("Confirmation does not match").await?;
    Ok(Change::Handled)
}
