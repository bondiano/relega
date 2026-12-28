//! End-to-end wire serialization and protocol metadata tests for `relega-discord-types`.

use pretty_assertions::assert_eq;
use relega_discord_types::components::{
    ActionRowChild, ComponentTreeError, ContainerChild, MessageComponent, ModalComponent,
    ModalLabelChild, SectionAccessory, action_row, button, container, is_valid_command_name,
    is_valid_custom_id, modal, modal_label, modal_text_input, section, separator, text_display,
    validate_v2_tree,
};
use relega_discord_types::gateway::{GatewayHello, GatewayPayload};
use relega_discord_types::models::{
    ButtonStyleTypes, MessageComponentSeparatorSpacingSize, MessageCreateRequest,
    MessageEditRequestPartial, TextInputStyleTypes,
};
use relega_discord_types::voice::{
    DavePrepareTransition, VoiceEncryptionMode, VoiceGatewayPayload,
};
use relega_discord_types::webhook_events::WebhookEventPayload;
use relega_discord_types::{
    ApplicationWebhookEventKind, DISCORD_API_VERSION, DISPATCH_EVENT_COUNT, GATEWAY_VERSION,
    GatewayCloseCode, GatewayDispatchKind, GatewayIntents, GatewayOpcode, MessageFlags,
    OPERATION_COUNT, Patch, Permissions, SCHEMA_COUNT, VOICE_GATEWAY_VERSION, VoiceCloseCode,
    VoiceOpcode, is_idempotent, operation_meta,
};

#[test]
fn spec_metadata_counts_and_versions_match_v10() {
    assert_eq!(DISCORD_API_VERSION, "10");
    assert_eq!(GATEWAY_VERSION, 10);
    assert_eq!(VOICE_GATEWAY_VERSION, 8);
    assert_eq!(OPERATION_COUNT, 250);
    assert_eq!(SCHEMA_COUNT, 552);
    assert_eq!(DISPATCH_EVENT_COUNT, 79);

    assert!(is_idempotent("get_bot_gateway"));
    assert!(is_idempotent("delete_message"));
    assert!(!is_idempotent("create_message"));
    assert_eq!(
        operation_meta("create_message")
            .expect("create_message meta")
            .path_template,
        "/channels/{channel_id}/messages"
    );
}

#[test]
fn permissions_intents_and_message_flags_wire_round_trip() {
    let perms = Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES | Permissions::PIN_MESSAGES;
    assert_eq!(
        serde_json::to_string(&perms).expect("ser perms"),
        format!("\"{}\"", perms.bits())
    );
    assert_eq!(
        serde_json::from_str::<Permissions>(&format!("\"{}\"", perms.bits())).expect("de str"),
        perms
    );
    assert_eq!(
        serde_json::from_str::<Permissions>(&perms.bits().to_string()).expect("de int"),
        perms
    );
    assert!(Permissions::ADMINISTRATOR.satisfies(Permissions::BAN_MEMBERS));
    assert!(!perms.satisfies(Permissions::BAN_MEMBERS));

    let intents = GatewayIntents::GUILDS | GatewayIntents::GUILD_MESSAGES;
    assert!(!intents.has_privileged());
    let privileged = intents | GatewayIntents::MESSAGE_CONTENT;
    assert!(privileged.has_privileged());
    assert_eq!(
        privileged.privileged_subset(),
        GatewayIntents::MESSAGE_CONTENT
    );

    let flags = MessageFlags::EPHEMERAL | MessageFlags::IS_COMPONENTS_V2;
    assert!(flags.contains(MessageFlags::IS_COMPONENTS_V2));
    assert_eq!(flags.bits(), (1 << 6) | (1 << 15));
}

#[test]
fn components_v2_and_modals_v2_round_trip_and_validate() {
    let tree = vec![MessageComponent::Container(container(
        vec![
            ContainerChild::Section(section(
                vec![text_display("## Order #42")],
                SectionAccessory::Button(button(
                    ButtonStyleTypes::Primary,
                    "order:confirm@1",
                    "Confirm",
                )),
            )),
            ContainerChild::Separator(separator(true, MessageComponentSeparatorSpacingSize::Small)),
            ContainerChild::ActionRow(action_row(vec![ActionRowChild::Button(button(
                ButtonStyleTypes::Danger,
                "order:cancel@1",
                "Cancel",
            ))])),
        ],
        Some(0x58_65F2),
    ))];

    let count = validate_v2_tree(&tree).expect("valid v2 tree");
    assert_eq!(count, 7);

    let msg = MessageCreateRequest {
        flags: Some(i64::from(MessageFlags::IS_COMPONENTS_V2.bits())),
        components: Some(tree),
        ..Default::default()
    };
    let wire = serde_json::to_value(&msg).expect("serialize v2 message");
    assert_eq!(wire["flags"], 1 << 15);
    assert_eq!(wire["components"][0]["type"], 17);
    assert_eq!(wire["components"][0]["components"][0]["type"], 9);
    assert_eq!(
        wire["components"][0]["components"][0]["accessory"]["type"],
        2
    );

    let round_trip: MessageCreateRequest =
        serde_json::from_value(wire).expect("deserialize v2 message");
    assert_eq!(round_trip, msg);

    // Modals V2 with Label wrapping TextInput
    let m = modal(
        "feedback:submit@1",
        "Feedback",
        vec![ModalComponent::Label(modal_label(
            "What happened?",
            Some(String::from("Be specific")),
            ModalLabelChild::TextInput(modal_text_input(
                "details",
                TextInputStyleTypes::Paragraph,
                true,
            )),
        ))],
    );
    let modal_wire = serde_json::to_value(&m).expect("ser modal");
    assert_eq!(modal_wire["type"], 9);
    assert_eq!(modal_wire["data"]["components"][0]["type"], 18);
    assert_eq!(modal_wire["data"]["components"][0]["component"]["type"], 4);

    // Validation catches > 100 char custom_id
    let bad = vec![MessageComponent::ActionRow(action_row(vec![
        ActionRowChild::Button(button(
            ButtonStyleTypes::Primary,
            "a".repeat(101),
            "Too long",
        )),
    ]))];
    assert_eq!(
        validate_v2_tree(&bad),
        Err(ComponentTreeError::InvalidCustomIdLen(101))
    );
    assert!(is_valid_command_name("deploy-staging_1"));
    assert!(!is_valid_command_name("BadName"));
    assert!(is_valid_custom_id("ok:1"));
    assert!(!is_valid_custom_id(""));
}

#[test]
fn patch_three_state_edit_message_semantics() {
    let edit = MessageEditRequestPartial {
        content: Patch::Clear,
        ..Default::default()
    };
    let wire = serde_json::to_value(&edit).expect("ser patch");
    assert_eq!(wire, serde_json::json!({ "content": null }));
    let decoded: MessageEditRequestPartial = serde_json::from_value(wire).expect("de patch");
    assert_eq!(decoded.content, Patch::Clear);
    assert_eq!(decoded.flags, Patch::Unchanged);
}

#[test]
fn gateway_voice_dave_and_webhook_events_round_trip() {
    let hello_env: GatewayPayload =
        serde_json::from_str(r#"{"op":10,"d":{"heartbeat_interval":41250},"s":null,"t":null}"#)
            .expect("parse hello");
    assert_eq!(hello_env.opcode(), GatewayOpcode::Hello);
    let hello: GatewayHello =
        serde_json::from_value(hello_env.d.expect("hello data")).expect("parse hello body");
    assert_eq!(hello.heartbeat_interval, 41_250);
    assert!(GatewayCloseCode::UnknownError.can_resume());
    assert!(!GatewayCloseCode::AuthenticationFailed.should_reconnect());
    assert_eq!(
        GatewayDispatchKind::from_wire_name("INTERACTION_CREATE"),
        GatewayDispatchKind::InteractionCreate
    );

    let dave_prep = VoiceGatewayPayload {
        op: VoiceOpcode::DavePrepareTransition.as_u8(),
        d: Some(
            serde_json::to_value(DavePrepareTransition {
                protocol_version: 1,
                transition_id: 7,
            })
            .expect("ser dave prep"),
        ),
        seq: Some(42),
    };
    let v_json = serde_json::to_value(&dave_prep).expect("ser voice payload");
    assert_eq!(v_json["op"], 21);
    assert_eq!(v_json["d"]["protocol_version"], 1);
    assert_eq!(v_json["seq"], 42);
    assert_eq!(
        VoiceEncryptionMode::AeadXChaCha20Poly1305RtpSize.as_str(),
        "aead_xchacha20_poly1305_rtpsize"
    );
    assert_eq!(VoiceOpcode::from_u8(21), VoiceOpcode::DavePrepareTransition);
    assert_eq!(
        VoiceOpcode::from_u8(31),
        VoiceOpcode::DaveMlsInvalidCommitWelcome
    );
    assert_eq!(VoiceCloseCode::from_u16(4017), VoiceCloseCode::DaveRequired);
    assert!(!VoiceCloseCode::DaveRequired.should_reconnect());

    let wh: WebhookEventPayload = serde_json::from_str(
        r#"{"version":1,"application_id":"123","type":1,"event":{"type":"APPLICATION_AUTHORIZED","timestamp":"2026-01-01T00:00:00Z","data":{}}}"#,
    )
    .expect("parse webhook event");
    assert!(!wh.is_ping());
    assert_eq!(
        wh.event.expect("event").kind(),
        ApplicationWebhookEventKind::ApplicationAuthorized
    );
}
