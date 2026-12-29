//! End-to-end pure-Rust MIT/Apache-2.0 DAVE v1 MLS handshake and E2EE Opus media tests
//! using `OpenMlsDaveSession` (`feature = "mls"`).

#![cfg(feature = "mls")]

use openmls::prelude::tls_codec::{DeserializeBytes as _, Serialize as _, VLBytes};
use openmls::prelude::{
    BasicCredential, Ciphersuite, ExternalProposal, ExternalSender, GroupEpoch, GroupId,
    KeyPackageIn, MlsMessageIn, ProtocolVersion, SenderExtensionIndex,
};
use openmls_basic_credential::SignatureKeyPair;
use openmls_traits::OpenMlsProvider as _;
use relega_discord_types::{ChannelId, GuildId, UserId};
use relega_discord_voice::{
    DAVE_PROTOCOL_VERSION_1, DaveError, DaveOpenMlsProvider, DaveSession as _, OPUS_SILENCE_FRAME,
    OpenMlsDaveSession, VoiceGatewayConfig, VoiceGatewayFsm,
};

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end two-party DAVE MLS handshake + E2EE Opus audio round-trip"
)]
fn full_two_party_dave_v1_mls_handshake_encrypts_and_decrypts_opus_end_to_end() {
    let channel = ChannelId::new(1_234_567_890);
    let alice_id = UserId::new(1001);
    let bob_id = UserId::new(2002);

    // 1. Voice server creates an MLS ExternalSender (`op: 25`)
    let server_provider = DaveOpenMlsProvider::default();
    let cs = Ciphersuite::MLS_128_DHKEMP256_AES128GCM_SHA256_P256;
    let server_signer = SignatureKeyPair::new(cs.signature_algorithm()).expect("server signer");
    let ext_sender = ExternalSender::new(
        server_signer.public().into(),
        BasicCredential::new(vec![0x00, 0x01, 0x01, 0x00]).into(),
    );
    let ext_bytes = ext_sender.tls_serialize_detached().expect("ext bytes");

    // 2. Both Alice and Bob initialize their DAVE MLS sessions and publish KeyPackages (`op: 26`)
    let mut alice = OpenMlsDaveSession::new();
    let mut bob = OpenMlsDaveSession::new();
    let _alice_kp = alice
        .reinit_epoch(DAVE_PROTOCOL_VERSION_1, 0, channel, alice_id)
        .expect("alice kp");
    let bob_kp = bob
        .reinit_epoch(DAVE_PROTOCOL_VERSION_1, 0, channel, bob_id)
        .expect("bob kp");
    assert!(bob_kp.len() > 100);

    alice
        .set_external_sender(&ext_bytes)
        .expect("alice ext sender");
    bob.set_external_sender(&ext_bytes).expect("bob ext sender");

    // 3. Server emits ExternalProposal::new_add for Bob (`op: 27`), Alice commits & produces Commit+Welcome (`op: 28`)
    let bob_kp_parsed = KeyPackageIn::tls_deserialize_exact_bytes(&bob_kp)
        .expect("parse bob kp")
        .validate(server_provider.crypto(), ProtocolVersion::Mls10)
        .expect("validate bob kp");
    let add_proposal = ExternalProposal::new_add::<DaveOpenMlsProvider>(
        bob_kp_parsed,
        GroupId::from_slice(&channel.get().to_be_bytes()),
        GroupEpoch::from(0),
        &server_signer,
        SenderExtensionIndex::new(0),
    )
    .expect("add proposal");
    let proposals_payload = VLBytes::new(
        add_proposal
            .tls_serialize_detached()
            .expect("serialize proposal"),
    )
    .tls_serialize_detached()
    .expect("vlbytes");

    let commit_welcome = alice
        .process_proposals(0, &proposals_payload)
        .expect("alice process proposals")
        .expect("commit + welcome bytes");

    // Split TLS-serialized Commit and Welcome exactly as Discord's Voice server does
    let (commit_msg, welcome_bytes) =
        MlsMessageIn::tls_deserialize_bytes(&commit_welcome).expect("split commit + welcome");
    let commit_bytes = commit_msg
        .tls_serialize_detached()
        .expect("reserialize commit");
    assert!(!welcome_bytes.is_empty());

    // 4. Server announces Commit (`op: 29`) to Alice and Welcome (`op: 30`) to Bob for transition_id = 1
    alice
        .process_commit(1, &commit_bytes)
        .expect("alice process commit");
    bob.process_welcome(1, welcome_bytes)
        .expect("bob process welcome");

    // 5. Server sends ExecuteTransition (`op: 22`) -> both enter Epoch 1 with matching authenticators!
    alice.execute_transition(1).expect("alice exec");
    bob.execute_transition(1).expect("bob exec");

    assert_eq!(alice.active_protocol_version(), DAVE_PROTOCOL_VERSION_1);
    assert_eq!(bob.active_protocol_version(), DAVE_PROTOCOL_VERSION_1);
    assert_eq!(alice.mls_epoch(), Some(1));
    assert_eq!(bob.mls_epoch(), Some(1));
    assert!(alice.can_encrypt());
    assert!(bob.can_encrypt());
    assert_eq!(alice.epoch_authenticator(), bob.epoch_authenticator());

    // 6. Real DAVE v1 E2EE Opus audio frame encryption by Alice & decryption by Bob!
    let opus = b"\xfc\x12\x34\x56\x78\x9a\xbc\xde\xf0hello-dave-mls";
    let encrypted = alice.encrypt_opus(opus).expect("alice encrypt opus");
    assert_ne!(encrypted.as_slice(), opus);
    assert_eq!(&encrypted[encrypted.len() - 2..], &[0xFA, 0xFA]);

    let decrypted = bob
        .decrypt_opus(alice_id, &encrypted)
        .expect("bob decrypt alice opus");
    assert_eq!(decrypted.as_slice(), opus);

    // 7. Tampered ciphertext MUST fail authentication!
    let mut tampered = encrypted.clone();
    tampered[0] ^= 0xFF;
    assert_eq!(
        bob.decrypt_opus(alice_id, &tampered),
        Err(DaveError::AuthenticationFailed)
    );

    // 8. Opus silence packet passes through unencrypted per DAVE v1 spec
    assert_eq!(
        alice
            .encrypt_opus(&OPUS_SILENCE_FRAME)
            .expect("silence passthrough"),
        OPUS_SILENCE_FRAME
    );

    // 9. Plugs seamlessly into VoiceGatewayFsm
    let cfg = VoiceGatewayConfig {
        server_id: GuildId::new(111),
        channel_id: channel,
        user_id: alice_id,
        session_id: String::from("sess_1"),
        token: String::from("tok_1"),
        endpoint: String::from("rotterdam.discord.media"),
        max_dave_protocol_version: DAVE_PROTOCOL_VERSION_1,
    };
    let mut fsm = VoiceGatewayFsm::new(cfg, OpenMlsDaveSession::new());
    let (cmds, _) = fsm
        .on_text_frame(r#"{"op":8,"d":{"heartbeat_interval":41250}}"#)
        .expect("hello");
    assert!(cmds.len() >= 2);
}
