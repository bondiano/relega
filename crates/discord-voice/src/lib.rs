//! Pure-Rust Discord Voice Gateway v8 FSM, AEAD RTP transport encryption, DAVE E2EE
//! protocol bridge, and pure-Rust Lavalink v4 client (zero C/FFI).

pub mod dave;
#[cfg(feature = "mls")]
pub mod dave_mls;
pub mod fsm;
#[cfg(feature = "lavalink")]
pub mod lavalink;
pub mod udp;

pub use dave::{
    DAVE_MAGIC_MARKER, DAVE_PROTOCOL_VERSION_1, DaveBinaryFrame, DaveError, DaveMediaCipher,
    DaveSession, DaveSupplementalFooter, StaticKeyDaveSession,
};
#[cfg(feature = "mls")]
pub use dave_mls::{DaveCrypto, DaveOpenMlsProvider, OpenMlsDaveSession};
pub use fsm::{
    SpeakingFlags, VoiceCloseAction, VoiceCommand, VoiceError, VoiceEvent, VoiceGatewayConfig,
    VoiceGatewayFsm, VoicePhase, VoiceTransportMode,
};
#[cfg(feature = "lavalink")]
pub use lavalink::{
    LavalinkClient, LavalinkConfig, LavalinkError, LavalinkEvent, LavalinkMessage,
    LavalinkPlayerState, LavalinkPlayerUpdate, LavalinkTrack, LavalinkTrackInfo,
    LavalinkTrackUpdate, LavalinkVoiceState, LoadResult, TrackEndReason,
};
pub use udp::{
    OPUS_FRAME_SAMPLES, OPUS_SILENCE_FRAME, RTP_HEADER_LEN, RtpPacket, UdpDiscoveryError,
    UdpTransportCipher, VoiceTransportError, decode_ip_discovery_response,
    encode_ip_discovery_request,
};
