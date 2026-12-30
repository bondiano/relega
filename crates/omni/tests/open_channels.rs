//! Integration tests for open [`ChannelId`], unified [`ChannelUserId`], extensible
//! [`ChannelOptions`] (`ChannelOptionExt`), [`ChannelCapabilities`] graceful degradation
//! (Slack, `WhatsApp`, Matrix, custom channels), and [`OmniChannelAdapter`] registration.

use std::future::{Future, ready};
use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;
use relega_omni::{
    ChannelCapabilities, ChannelId, ChannelOptionExt, ChannelOptions, ChannelPeer, ChannelUserId,
    FormCapability, OmniActor, OmniButton, OmniButtonStyle, OmniChannelAdapter, OmniCtx, OmniEvent,
    OmniFuture, OmniKey, OmniPushSink, OmniReply, OmniRichText, OmniRuntime, OmniScreen,
    PushTarget, StreamingCapability,
};
use relega_storage::MemoryStore;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct CustomMatrixOptions {
    html_fallback: bool,
    thread_root: Option<String>,
}

impl ChannelOptionExt for CustomMatrixOptions {
    fn channel_id() -> ChannelId {
        ChannelId::MATRIX
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct EchoState {
    turns: u32,
    channels: Vec<ChannelId>,
}

struct EchoActor;

impl OmniActor for EchoActor {
    type State = EchoState;
    type Deps = ();

    fn deps(&self) -> Arc<Self::Deps> {
        Arc::new(())
    }

    fn handle(
        &self,
        state: &mut Self::State,
        ctx: &OmniCtx<Self::Deps>,
        event: OmniEvent,
    ) -> impl Future<Output = ()> + Send {
        state.turns += 1;
        let ch = ctx.channel();
        if !state.channels.contains(&ch) {
            state.channels.push(ch);
        }
        if let OmniEvent::Text { text } = event {
            ctx.reply(format!("echo:{text}"));
        }
        ready(())
    }
}

type DeliveredLog = Arc<Mutex<Vec<(ChannelPeer, Vec<OmniReply>)>>>;

struct CustomTestAdapter {
    channel: ChannelId,
    caps: ChannelCapabilities,
    delivered: DeliveredLog,
}

impl OmniPushSink for CustomTestAdapter {
    fn deliver_push<'a>(
        &'a self,
        peer: &'a ChannelPeer,
        replies: &'a [OmniReply],
    ) -> OmniFuture<'a, Result<(), String>> {
        Box::pin(async move {
            self.delivered
                .lock()
                .expect("lock")
                .push((peer.clone(), replies.to_vec()));
            Ok(())
        })
    }
}

impl OmniChannelAdapter for CustomTestAdapter {
    fn channel_id(&self) -> ChannelId {
        self.channel.clone()
    }

    fn capabilities(&self) -> ChannelCapabilities {
        self.caps.clone()
    }
}

#[test]
fn channel_id_validation_normalization_and_serde_roundtrip() {
    assert_eq!(ChannelId::TELEGRAM.as_str(), "telegram");
    assert_eq!(ChannelId::SLACK.as_str(), "slack");
    assert_eq!(ChannelId::WHATSAPP.as_str(), "whatsapp");
    assert_eq!(ChannelId::MATRIX.as_str(), "matrix");

    let custom = ChannelId::try_new("  Signal_Bridge-1  ").expect("valid custom channel");
    assert_eq!(custom.as_str(), "signal_bridge-1");
    assert!(ChannelId::try_new("").is_err());
    assert!(ChannelId::try_new("bad channel!").is_err());

    let encoded = serde_json::to_string(&custom).expect("serialize");
    assert_eq!(encoded, "\"signal_bridge-1\"");
    let decoded: ChannelId = serde_json::from_str(&encoded).expect("deserialize");
    assert_eq!(decoded, custom);

    let uid = ChannelUserId::slack("U012AB3CD");
    assert_eq!(uid.canonical_id(), "slack:U012AB3CD");
    assert_eq!(ChannelUserId::telegram(42).as_telegram_id(), Some(42));
    assert_eq!(ChannelUserId::discord(99).as_discord_id(), Some(99));
    assert_eq!(ChannelUserId::slack("U1").as_telegram_id(), None);
}

#[test]
fn channel_options_ext_roundtrip_preserves_third_party_options() {
    let opts = ChannelOptions::new().with_ext::<CustomMatrixOptions>(|m| {
        m.html_fallback = true;
        m.thread_root = Some(String::from("$event123"));
    });
    let json = serde_json::to_string(&opts).expect("serialize");
    let parsed: ChannelOptions = serde_json::from_str(&json).expect("deserialize");
    let decoded: CustomMatrixOptions = parsed.ext();
    assert!(decoded.html_fallback);
    assert_eq!(decoded.thread_root.as_deref(), Some("$event123"));
}

#[test]
fn screen_degrades_gracefully_for_whatsapp_and_matrix_capabilities() {
    let screen =
        OmniScreen::new("Approve deploy", OmniRichText::plain("Deploy v0.3.0?")).row(vec![
            OmniButton::primary("approve", "Approve"),
            OmniButton::styled(OmniButtonStyle::Secondary, "edit", "Edit Args"),
            OmniButton::styled(OmniButtonStyle::Danger, "reject", "Reject"),
            OmniButton::styled(OmniButtonStyle::Secondary, "details", "Show Diff"),
            OmniButton::link("https://example.org/run/1", "Open Trace"),
        ]);

    // WhatsApp caps interactive buttons at 3 and forbids edit-in-place.
    let wa = screen.adapt_to_capabilities(&ChannelCapabilities::whatsapp());
    assert!(!wa.edit_in_place);
    let wa_buttons: usize = wa.rows.iter().map(Vec::len).sum();
    assert_eq!(wa_buttons, 3);
    let wa_text = wa.body.to_plain_text();
    assert!(wa_text.contains("Show Diff"), "{wa_text}");
    assert!(wa_text.contains("Open Trace"), "{wa_text}");

    // Matrix has 0 native buttons: all 5 move into numbered text fallback.
    let mx = screen.adapt_to_capabilities(&ChannelCapabilities::matrix());
    assert!(mx.rows.is_empty());
    assert!(mx.edit_in_place);
    let mx_text = mx.body.to_plain_text();
    assert!(mx_text.contains("1. Approve (`approve`)"), "{mx_text}");
    assert!(mx_text.contains("4. Show Diff (`details`)"), "{mx_text}");
    assert!(mx_text.contains("Open Trace"), "{mx_text}");

    // Slack preserves all 5 buttons in 1 row and supports native modals + edit streaming.
    let slack_caps = ChannelCapabilities::slack();
    assert_eq!(slack_caps.streaming, StreamingCapability::EditInPlace);
    assert_eq!(slack_caps.forms, FormCapability::NativeModal);
    let sl = screen.adapt_to_capabilities(&slack_caps);
    assert_eq!(sl.rows.len(), 1);
    assert_eq!(sl.rows[0].len(), 5);
}

#[tokio::test]
async fn custom_adapter_registers_capabilities_links_with_telegram_and_receives_push() {
    let store = MemoryStore::default();
    let rt = OmniRuntime::new(EchoActor, store);
    let custom_id = ChannelId::try_new("pagerduty_chat").expect("valid");
    let delivered = Arc::new(Mutex::new(Vec::new()));
    let adapter = Arc::new(CustomTestAdapter {
        channel: custom_id.clone(),
        caps: ChannelCapabilities {
            streaming: StreamingCapability::EditInPlace,
            max_buttons_per_message: 2,
            max_buttons_per_row: 2,
            supports_edit: true,
            ..ChannelCapabilities::minimal_text()
        },
        delivered: Arc::clone(&delivered),
    });
    rt.register_adapter(adapter);

    let caps = rt.capabilities_for(&custom_id);
    assert_eq!(caps.streaming, StreamingCapability::EditInPlace);
    assert_eq!(caps.max_buttons_per_message, 2);

    // Turn on custom channel, start `/link`, complete on Telegram, then push back to custom channel.
    let custom_peer = ChannelPeer::custom(custom_id.clone(), "inc-42", "oncall-7");
    let r1 = rt
        .dispatch(custom_peer.clone(), OmniEvent::from_text("ping"), None)
        .await
        .expect("custom turn");
    assert_eq!(r1.state.turns, 1);

    let link_res = rt
        .dispatch(custom_peer.clone(), OmniEvent::from_text("/link"), None)
        .await
        .expect("begin link");
    let code = match &link_res.replies[0] {
        OmniReply::Text { text, .. } => text
            .to_plain_text()
            .split_whitespace()
            .find(|t| t.starts_with("RLG-"))
            .expect("link code")
            .to_owned(),
        other => panic!("unexpected reply: {other:?}"),
    };

    let tg_peer = ChannelPeer::telegram(500, 999);
    let linked = rt
        .dispatch(tg_peer, OmniEvent::from_text(format!("/link {code}")), None)
        .await
        .expect("complete link");
    assert!(matches!(linked.key, OmniKey::LinkedAccount(_)));

    let pushed = rt
        .push(
            linked.key,
            PushTarget::Specific {
                channel: custom_id.clone(),
            },
            vec![OmniReply::Text {
                text: OmniRichText::plain("Incident resolved"),
                options: ChannelOptions::new(),
            }],
        )
        .await
        .expect("push to custom adapter");
    assert_eq!(pushed.len(), 1);
    assert_eq!(pushed[0].channel(), custom_id);
    assert_eq!(delivered.lock().expect("lock").len(), 1);
}
