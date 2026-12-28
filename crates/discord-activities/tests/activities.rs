//! Unit tests for Discord Embedded Apps (Activities): `OAuth2` PKCE, entry points, and frame context.

use pretty_assertions::assert_eq;
use relega_discord_activities::{
    ActivityContextError, ActivityPlatform, EmbeddedAppContext, EntryPointHandler, OAuth2Error,
    OAuth2Grant, OAuth2TokenExchange, OAuth2TokenResponse, PrimaryEntryPointCommand,
    build_authorize_url, launch_activity_response_json, pkce_s256_challenge,
    verify_embedded_origin,
};
use relega_discord_types::{ApplicationId, ChannelId, GuildId};

#[test]
fn pkce_s256_matches_rfc_7636_test_vector_and_builds_form() {
    // RFC 7636 Appendix B official test vector!
    let pkce = pkce_s256_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk")
        .expect("RFC 7636 test vector");
    assert_eq!(
        pkce.challenge(),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
    assert!(!format!("{pkce:?}").contains("dBjftJeZ4CVP"));

    assert_eq!(
        pkce_s256_challenge("too-short"),
        Err(OAuth2Error::InvalidPkceVerifier)
    );

    let url = build_authorize_url(
        ApplicationId::new(12345),
        "https://app.example.com/cb",
        &["identify", "guilds"],
        Some("csrf_1"),
        Some(&pkce),
    );
    assert!(url.contains("client_id=12345"));
    assert!(url.contains("code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"));
    assert!(url.contains("code_challenge_method=S256"));

    let ex = OAuth2TokenExchange::new(
        ApplicationId::new(12345),
        "super_secret",
        OAuth2Grant::AuthorizationCode {
            code: String::from("auth_code_1"),
            redirect_uri: None,
            code_verifier: Some(pkce.verifier().to_owned()),
        },
    )
    .expect("valid exchange");
    assert!(!format!("{ex:?}").contains("super_secret"));
    let form = ex.to_form_urlencoded();
    assert!(form.contains("grant_type=authorization_code"));
    assert!(form.contains("code=auth_code_1"));
    assert!(form.contains("code_verifier=dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"));

    let tok: OAuth2TokenResponse = serde_json::from_str(
        r#"{"access_token":"tok_abc","token_type":"Bearer","expires_in":604800,"refresh_token":"ref_xyz","scope":"identify"}"#,
    )
    .expect("parse token");
    assert!(!format!("{tok:?}").contains("tok_abc"));
    assert!(!format!("{tok:?}").contains("ref_xyz"));
}

#[test]
fn primary_entry_point_launch_response_and_embedded_context_work() {
    let cmd = PrimaryEntryPointCommand::new(
        "play",
        "Launch Multiplayer Activity",
        EntryPointHandler::AppHandler,
    )
    .localize_name("ru", "играть");
    let json = cmd.to_command_json();
    assert_eq!(json["type"], 4);
    assert_eq!(json["handler"], 1);
    assert_eq!(json["name_localizations"]["ru"], "играть");

    assert_eq!(launch_activity_response_json()["type"], 12);

    let ctx = EmbeddedAppContext::from_query_str(
        "?frame_id=f1&instance_id=inst9&platform=mobile&guild_id=100&channel_id=200&custom_id=room%20A",
    )
    .expect("parse context");
    assert_eq!(ctx.frame_id, "f1");
    assert_eq!(ctx.instance_id, "inst9");
    assert_eq!(ctx.platform, ActivityPlatform::Mobile);
    assert_eq!(ctx.guild_id, Some(GuildId::new(100)));
    assert_eq!(ctx.channel_id, Some(ChannelId::new(200)));
    assert_eq!(ctx.custom_id.as_deref(), Some("room A"));

    verify_embedded_origin(ApplicationId::new(99999), "https://99999.discordsays.com")
        .expect("valid origin");
    assert!(matches!(
        verify_embedded_origin(ApplicationId::new(99999), "https://evil.example.com"),
        Err(ActivityContextError::OriginMismatch { .. })
    ));
}
