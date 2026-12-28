//! Discord Embedded App (Activities) `OAuth2` PKCE token exchange, `PRIMARY_ENTRY_POINT`
//! command registration, `LAUNCH_ACTIVITY` (`type: 12`) interaction responses, and frame
//! origin/context verification.

pub mod context;
pub mod entry_point;
pub mod oauth;

pub use context::{
    ActivityContextError, ActivityPlatform, EmbeddedAppContext, verify_embedded_origin,
};
pub use entry_point::{
    EntryPointHandler, PrimaryEntryPointCommand, launch_activity_response,
    launch_activity_response_json,
};
pub use oauth::{
    DISCORD_OAUTH2_AUTHORIZE_URL, DISCORD_OAUTH2_TOKEN_URL, OAuth2Error, OAuth2Grant,
    OAuth2TokenExchange, OAuth2TokenResponse, PkceChallenge, build_authorize_url,
    pkce_s256_challenge,
};
