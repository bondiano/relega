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
    match state {
        Media::Idle => return Ok(Change::Pass),
        Media::Upload { owner, .. } | Media::ConfirmClear { owner, .. } if owner != chat.sender => {
            return Ok(Change::Pass);
        }
        _ => {}
    }
    chat.send("Cancelled").await?;
    Ok(Change::Set(Media::Idle))
}
