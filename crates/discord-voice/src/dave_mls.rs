//! Pure-Rust, 100% MIT/Apache-2.0 Discord DAVE v1 MLS session powered directly by `openmls`,
//! `hpke` (RFC 9180), `p256`, `aes-gcm`, `hkdf`, `hmac`, `sha2`, and `getrandom`
//! (zero C/FFI, zero `aws-lc`, zero `MPL-2.0` / `ISC` dependencies).
//!
//! Enabled via `feature = "mls"` on `relega-discord-voice` (or `discord-voice-mls` on `relega`).

use std::collections::BTreeMap;
use std::error::Error as StdError;
use std::fmt;

use aes_gcm::aead::{Aead as _, Payload};
use aes_gcm::{Aes128Gcm, KeyInit as _, Nonce as AesNonce};
use hkdf::Hkdf;
use hmac::{Hmac, KeyInit as HmacKeyInit, Mac as _};
use hpke::aead::{AesGcm128, ExportOnlyAead};
use hpke::kdf::HkdfSha256;
use hpke::kem::DhP256HkdfSha256;
use hpke::{
    Deserializable as _, Kem as _, OpModeR, OpModeS, Serializable as _, setup_receiver,
    setup_sender,
};
use openmls::group::{
    MlsGroup, MlsGroupCreateConfig, MlsGroupJoinConfig, PURE_PLAINTEXT_WIRE_FORMAT_POLICY,
    StagedWelcome,
};
use openmls::prelude::hash_ref::ProposalRef;
use openmls::prelude::tls_codec::{DeserializeBytes as _, Serialize as _, VLBytes};
use openmls::prelude::{
    BasicCredential, Capabilities, Ciphersuite, ContentType, CredentialType, CredentialWithKey,
    Extension, Extensions, ExternalSender, GroupId, KeyPackage, Lifetime, MlsMessageBodyOut,
    MlsMessageIn, ProcessedMessageContent, Proposal, ProtocolMessage, ProtocolVersion, Sender,
    Welcome,
};
use openmls_basic_credential::SignatureKeyPair;
use openmls_memory_storage::MemoryStorage;
use openmls_traits::OpenMlsProvider;
use openmls_traits::crypto::OpenMlsCrypto;
use openmls_traits::random::OpenMlsRand;
use openmls_traits::types::{
    AeadType, CryptoError, ExporterSecret, HashType, HpkeAeadType, HpkeCiphertext, HpkeConfig,
    HpkeKdfType, HpkeKemType, HpkeKeyPair, KemOutput, SignatureScheme,
};
use p256::ecdsa::signature::{Signer as _, Verifier as _};
use p256::ecdsa::{
    Signature as P256Signature, SigningKey as P256SigningKey, VerifyingKey as P256VerifyingKey,
};
use relega_discord_types::{ChannelId, UserId};
use sha2::{Digest as _, Sha256};
use tls_codec::SecretVLBytes;

use crate::dave::{DAVE_PROTOCOL_VERSION_1, DaveError, DaveMediaCipher, DaveSession};
use crate::udp::OPUS_SILENCE_FRAME;

const DAVE_CIPHERSUITE: Ciphersuite = Ciphersuite::MLS_128_DHKEMP256_AES128GCM_SHA256_P256;
const DAVE_MEDIA_EXPORTER_LABEL: &str = "Discord Secure Frames v0";

/// OS CSPRNG error wrapper for [`OpenMlsRand`].
#[derive(Debug)]
pub struct DaveRandError(String);

impl fmt::Display for DaveRandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl StdError for DaveRandError {}

/// Pure-Rust MIT/Apache-2.0 crypto & CSPRNG backend for `openmls` implementing the Discord
/// DAVE v1 ciphersuite (`MLS_128_DHKEMP256_AES128GCM_SHA256_P256`).
#[derive(Debug, Default)]
pub struct DaveCrypto;

impl OpenMlsRand for DaveCrypto {
    type Error = DaveRandError;

    fn random_array<const N: usize>(&self) -> Result<[u8; N], Self::Error> {
        let mut buf = [0_u8; N];
        getrandom::fill(&mut buf).map_err(|err| DaveRandError(err.to_string()))?;
        Ok(buf)
    }

    fn random_vec(&self, len: usize) -> Result<Vec<u8>, Self::Error> {
        let mut buf = vec![0_u8; len];
        getrandom::fill(&mut buf).map_err(|err| DaveRandError(err.to_string()))?;
        Ok(buf)
    }
}

impl OpenMlsCrypto for DaveCrypto {
    fn supports(&self, ciphersuite: Ciphersuite) -> Result<(), CryptoError> {
        if ciphersuite == DAVE_CIPHERSUITE {
            Ok(())
        } else {
            Err(CryptoError::UnsupportedCiphersuite)
        }
    }

    fn supported_ciphersuites(&self) -> Vec<Ciphersuite> {
        vec![DAVE_CIPHERSUITE]
    }

    fn hkdf_extract(
        &self,
        hash_type: HashType,
        salt: &[u8],
        ikm: &[u8],
    ) -> Result<SecretVLBytes, CryptoError> {
        if hash_type != HashType::Sha2_256 {
            return Err(CryptoError::UnsupportedHashAlgorithm);
        }
        let (prk, _) = Hkdf::<Sha256>::extract(Some(salt), ikm);
        Ok(prk.to_vec().into())
    }

    fn hmac(
        &self,
        hash_type: HashType,
        key: &[u8],
        message: &[u8],
    ) -> Result<SecretVLBytes, CryptoError> {
        if hash_type != HashType::Sha2_256 {
            return Err(CryptoError::UnsupportedHashAlgorithm);
        }
        let mut mac = <Hmac<Sha256> as HmacKeyInit>::new_from_slice(key)
            .map_err(|_| CryptoError::InvalidLength)?;
        mac.update(message);
        Ok(mac.finalize().into_bytes().to_vec().into())
    }

    fn hkdf_expand(
        &self,
        hash_type: HashType,
        prk: &[u8],
        info: &[u8],
        okm_len: usize,
    ) -> Result<SecretVLBytes, CryptoError> {
        if hash_type != HashType::Sha2_256 {
            return Err(CryptoError::UnsupportedHashAlgorithm);
        }
        let hk = Hkdf::<Sha256>::from_prk(prk).map_err(|_| CryptoError::HkdfOutputLengthInvalid)?;
        let mut okm = vec![0_u8; okm_len];
        hk.expand(info, &mut okm)
            .map_err(|_| CryptoError::HkdfOutputLengthInvalid)?;
        Ok(okm.into())
    }

    fn hash(&self, hash_type: HashType, data: &[u8]) -> Result<Vec<u8>, CryptoError> {
        if hash_type != HashType::Sha2_256 {
            return Err(CryptoError::UnsupportedHashAlgorithm);
        }
        Ok(Sha256::digest(data).to_vec())
    }

    fn aead_encrypt(
        &self,
        alg: AeadType,
        key: &[u8],
        data: &[u8],
        nonce: &[u8],
        aad: &[u8],
    ) -> Result<Vec<u8>, CryptoError> {
        if alg != AeadType::Aes128Gcm {
            return Err(CryptoError::UnsupportedAeadAlgorithm);
        }
        if key.len() != 16 || nonce.len() != 12 {
            return Err(CryptoError::InvalidLength);
        }
        let cipher = Aes128Gcm::new_from_slice(key).map_err(|_| CryptoError::InvalidLength)?;
        cipher
            .encrypt(AesNonce::from_slice(nonce), Payload { msg: data, aad })
            .map_err(|_| CryptoError::AeadDecryptionError)
    }

    fn aead_decrypt(
        &self,
        alg: AeadType,
        key: &[u8],
        ct_tag: &[u8],
        nonce: &[u8],
        aad: &[u8],
    ) -> Result<Vec<u8>, CryptoError> {
        if alg != AeadType::Aes128Gcm {
            return Err(CryptoError::UnsupportedAeadAlgorithm);
        }
        if key.len() != 16 || nonce.len() != 12 {
            return Err(CryptoError::InvalidLength);
        }
        let cipher = Aes128Gcm::new_from_slice(key).map_err(|_| CryptoError::InvalidLength)?;
        cipher
            .decrypt(AesNonce::from_slice(nonce), Payload { msg: ct_tag, aad })
            .map_err(|_| CryptoError::AeadDecryptionError)
    }

    fn signature_key_gen(&self, alg: SignatureScheme) -> Result<(Vec<u8>, Vec<u8>), CryptoError> {
        if alg != SignatureScheme::ECDSA_SECP256R1_SHA256 {
            return Err(CryptoError::UnsupportedSignatureScheme);
        }
        let mut seed = [0_u8; 32];
        getrandom::fill(&mut seed).map_err(|_| CryptoError::InsufficientRandomness)?;
        let sk =
            P256SigningKey::from_bytes(&seed.into()).map_err(|_| CryptoError::InvalidLength)?;
        let pk = sk.verifying_key().to_sec1_point(false).as_bytes().to_vec();
        Ok((sk.to_bytes().to_vec(), pk))
    }

    fn verify_signature(
        &self,
        alg: SignatureScheme,
        data: &[u8],
        pk: &[u8],
        signature: &[u8],
    ) -> Result<(), CryptoError> {
        if alg != SignatureScheme::ECDSA_SECP256R1_SHA256 {
            return Err(CryptoError::UnsupportedSignatureScheme);
        }
        let vk = P256VerifyingKey::from_sec1_bytes(pk).map_err(|_| CryptoError::InvalidLength)?;
        let sig = P256Signature::from_der(signature).map_err(|_| CryptoError::InvalidSignature)?;
        vk.verify(data, &sig)
            .map_err(|_| CryptoError::InvalidSignature)
    }

    fn sign(&self, alg: SignatureScheme, data: &[u8], key: &[u8]) -> Result<Vec<u8>, CryptoError> {
        if alg != SignatureScheme::ECDSA_SECP256R1_SHA256 {
            return Err(CryptoError::UnsupportedSignatureScheme);
        }
        let sk = P256SigningKey::from_slice(key).map_err(|_| CryptoError::InvalidLength)?;
        let sig: P256Signature = sk.sign(data);
        Ok(sig.to_der().as_bytes().to_vec())
    }

    fn hpke_seal(
        &self,
        config: HpkeConfig,
        pk_r: &[u8],
        info: &[u8],
        aad: &[u8],
        ptxt: &[u8],
    ) -> Result<HpkeCiphertext, CryptoError> {
        check_hpke_config(&config)?;
        let recip_pk = <DhP256HkdfSha256 as hpke::Kem>::PublicKey::from_bytes(pk_r)
            .map_err(|_| CryptoError::InvalidLength)?;
        let (enc, mut ctx) = setup_sender::<AesGcm128, HkdfSha256, DhP256HkdfSha256>(
            &OpModeS::Base,
            &recip_pk,
            info,
        )
        .map_err(|_| CryptoError::HpkeEncryptionError)?;
        let ciphertext = ctx
            .seal(ptxt, aad)
            .map_err(|_| CryptoError::HpkeEncryptionError)?;
        Ok(HpkeCiphertext {
            kem_output: enc.to_bytes().to_vec().into(),
            ciphertext: ciphertext.into(),
        })
    }

    fn hpke_open(
        &self,
        config: HpkeConfig,
        input: &HpkeCiphertext,
        sk_r: &[u8],
        info: &[u8],
        aad: &[u8],
    ) -> Result<Vec<u8>, CryptoError> {
        check_hpke_config(&config)?;
        let recip_sk = <DhP256HkdfSha256 as hpke::Kem>::PrivateKey::from_bytes(sk_r)
            .map_err(|_| CryptoError::InvalidLength)?;
        let enc =
            <DhP256HkdfSha256 as hpke::Kem>::EncappedKey::from_bytes(input.kem_output.as_slice())
                .map_err(|_| CryptoError::HpkeDecryptionError)?;
        let mut ctx = setup_receiver::<AesGcm128, HkdfSha256, DhP256HkdfSha256>(
            &OpModeR::Base,
            &recip_sk,
            &enc,
            info,
        )
        .map_err(|_| CryptoError::HpkeDecryptionError)?;
        ctx.open(input.ciphertext.as_slice(), aad)
            .map_err(|_| CryptoError::HpkeDecryptionError)
    }

    fn hpke_setup_sender_and_export(
        &self,
        config: HpkeConfig,
        pk_r: &[u8],
        info: &[u8],
        exporter_context: &[u8],
        exporter_length: usize,
    ) -> Result<(KemOutput, ExporterSecret), CryptoError> {
        check_hpke_export_config(&config)?;
        let recip_pk = <DhP256HkdfSha256 as hpke::Kem>::PublicKey::from_bytes(pk_r)
            .map_err(|_| CryptoError::InvalidLength)?;
        let mut secret = vec![0_u8; exporter_length];
        let enc = if config.2 == HpkeAeadType::Export {
            let (enc, ctx) = setup_sender::<ExportOnlyAead, HkdfSha256, DhP256HkdfSha256>(
                &OpModeS::Base,
                &recip_pk,
                info,
            )
            .map_err(|_| CryptoError::HpkeEncryptionError)?;
            ctx.export(exporter_context, &mut secret)
                .map_err(|_| CryptoError::HpkeEncryptionError)?;
            enc
        } else {
            let (enc, ctx) = setup_sender::<AesGcm128, HkdfSha256, DhP256HkdfSha256>(
                &OpModeS::Base,
                &recip_pk,
                info,
            )
            .map_err(|_| CryptoError::HpkeEncryptionError)?;
            ctx.export(exporter_context, &mut secret)
                .map_err(|_| CryptoError::HpkeEncryptionError)?;
            enc
        };
        Ok((enc.to_bytes().to_vec(), secret.into()))
    }

    fn hpke_setup_receiver_and_export(
        &self,
        config: HpkeConfig,
        enc: &[u8],
        sk_r: &[u8],
        info: &[u8],
        exporter_context: &[u8],
        exporter_length: usize,
    ) -> Result<ExporterSecret, CryptoError> {
        check_hpke_export_config(&config)?;
        let recip_sk = <DhP256HkdfSha256 as hpke::Kem>::PrivateKey::from_bytes(sk_r)
            .map_err(|_| CryptoError::InvalidLength)?;
        let encapped = <DhP256HkdfSha256 as hpke::Kem>::EncappedKey::from_bytes(enc)
            .map_err(|_| CryptoError::HpkeDecryptionError)?;
        let mut secret = vec![0_u8; exporter_length];
        if config.2 == HpkeAeadType::Export {
            let ctx = setup_receiver::<ExportOnlyAead, HkdfSha256, DhP256HkdfSha256>(
                &OpModeR::Base,
                &recip_sk,
                &encapped,
                info,
            )
            .map_err(|_| CryptoError::HpkeDecryptionError)?;
            ctx.export(exporter_context, &mut secret)
                .map_err(|_| CryptoError::HpkeDecryptionError)?;
        } else {
            let ctx = setup_receiver::<AesGcm128, HkdfSha256, DhP256HkdfSha256>(
                &OpModeR::Base,
                &recip_sk,
                &encapped,
                info,
            )
            .map_err(|_| CryptoError::HpkeDecryptionError)?;
            ctx.export(exporter_context, &mut secret)
                .map_err(|_| CryptoError::HpkeDecryptionError)?;
        }
        Ok(secret.into())
    }

    fn derive_hpke_keypair(
        &self,
        config: HpkeConfig,
        ikm: &[u8],
    ) -> Result<HpkeKeyPair, CryptoError> {
        if config.0 != HpkeKemType::DhKemP256 {
            return Err(CryptoError::UnsupportedCiphersuite);
        }
        let (sk, pk) = DhP256HkdfSha256::derive_keypair(ikm);
        Ok(HpkeKeyPair {
            private: sk.to_bytes().to_vec().into(),
            public: pk.to_bytes().to_vec(),
        })
    }
}

fn check_hpke_config(config: &HpkeConfig) -> Result<(), CryptoError> {
    if config.0 != HpkeKemType::DhKemP256 {
        return Err(CryptoError::UnsupportedCiphersuite);
    }
    if config.1 != HpkeKdfType::HkdfSha256 {
        return Err(CryptoError::UnsupportedKdf);
    }
    if config.2 != HpkeAeadType::AesGcm128 {
        return Err(CryptoError::UnsupportedAeadAlgorithm);
    }
    Ok(())
}

fn check_hpke_export_config(config: &HpkeConfig) -> Result<(), CryptoError> {
    if config.0 != HpkeKemType::DhKemP256 {
        return Err(CryptoError::UnsupportedCiphersuite);
    }
    if config.1 != HpkeKdfType::HkdfSha256 {
        return Err(CryptoError::UnsupportedKdf);
    }
    if !matches!(config.2, HpkeAeadType::AesGcm128 | HpkeAeadType::Export) {
        return Err(CryptoError::UnsupportedAeadAlgorithm);
    }
    Ok(())
}

/// Complete [`OpenMlsProvider`] combining [`DaveCrypto`] and [`MemoryStorage`].
#[derive(Debug, Default)]
pub struct DaveOpenMlsProvider {
    crypto: DaveCrypto,
    storage: MemoryStorage,
}

impl OpenMlsProvider for DaveOpenMlsProvider {
    type CryptoProvider = DaveCrypto;
    type RandProvider = DaveCrypto;
    type StorageProvider = MemoryStorage;

    fn storage(&self) -> &Self::StorageProvider {
        &self.storage
    }

    fn crypto(&self) -> &Self::CryptoProvider {
        &self.crypto
    }

    fn rand(&self) -> &Self::RandProvider {
        &self.crypto
    }
}

/// Pure-Rust Discord DAVE v1 MLS session built directly on `openmls` + MIT/Apache-2.0 `hpke`.
///
/// Implements [`DaveSession`] for [`crate::VoiceGatewayFsm`] while deriving per-sender
/// AES-128-GCM DAVE v1 [`DaveMediaCipher`] keys directly from the MLS epoch exporter secret.
pub struct OpenMlsDaveSession {
    provider: DaveOpenMlsProvider,
    channel_id: Option<ChannelId>,
    user_id: Option<UserId>,
    signer: Option<SignatureKeyPair>,
    credential_with_key: Option<CredentialWithKey>,
    external_sender: Option<ExternalSender>,
    group: Option<MlsGroup>,
    active_version: u16,
    pending_versions: BTreeMap<u16, u16>,
    sender_cipher: Option<DaveMediaCipher>,
    receiver_ciphers: BTreeMap<u64, DaveMediaCipher>,
}

impl fmt::Debug for OpenMlsDaveSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenMlsDaveSession")
            .field("active_version", &self.active_version)
            .field("channel_id", &self.channel_id)
            .field("user_id", &self.user_id)
            .field("has_group", &self.group.is_some())
            .field("can_encrypt", &self.sender_cipher.is_some())
            .finish_non_exhaustive()
    }
}

impl Default for OpenMlsDaveSession {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenMlsDaveSession {
    /// Construct a fresh DAVE v1 MLS session ready for [`crate::VoiceGatewayFsm`] handshakes.
    #[must_use]
    pub fn new() -> Self {
        Self {
            provider: DaveOpenMlsProvider::default(),
            channel_id: None,
            user_id: None,
            signer: None,
            credential_with_key: None,
            external_sender: None,
            group: None,
            active_version: 0,
            pending_versions: BTreeMap::new(),
            sender_cipher: None,
            receiver_ciphers: BTreeMap::new(),
        }
    }

    /// Returns `true` once an MLS epoch `>= 1` has been activated and a sender media key exists.
    #[must_use]
    pub const fn can_encrypt(&self) -> bool {
        self.active_version == DAVE_PROTOCOL_VERSION_1 && self.sender_cipher.is_some()
    }

    /// Current MLS group epoch number (`0` for pending group, `>= 1` for established epochs).
    #[must_use]
    pub fn mls_epoch(&self) -> Option<u64> {
        self.group.as_ref().map(|g| g.epoch().as_u64())
    }

    /// Current MLS epoch authenticator bytes (used to derive DAVE voice privacy codes).
    #[must_use]
    pub fn epoch_authenticator(&self) -> Option<Vec<u8>> {
        self.group
            .as_ref()
            .map(|g| g.epoch_authenticator().as_slice().to_vec())
    }

    /// End-to-end encrypt an Opus frame using the MLS-derived local sender media key.
    ///
    /// Passes Discord's 3-byte Opus silence packet through unencrypted per DAVE v1.
    pub fn encrypt_opus(&mut self, opus_frame: &[u8]) -> Result<Vec<u8>, DaveError> {
        if opus_frame == OPUS_SILENCE_FRAME || self.active_version == 0 {
            return Ok(opus_frame.to_vec());
        }
        let Some(cipher) = &mut self.sender_cipher else {
            return Err(DaveError::AuthenticationFailed);
        };
        cipher.encrypt_opus(opus_frame)
    }

    /// End-to-end decrypt a remote member's Opus frame using their MLS-derived sender key.
    pub fn decrypt_opus(
        &self,
        sender: UserId,
        encrypted_frame: &[u8],
    ) -> Result<Vec<u8>, DaveError> {
        if encrypted_frame == OPUS_SILENCE_FRAME || self.active_version == 0 {
            return Ok(encrypted_frame.to_vec());
        }
        let Some(cipher) = self.receiver_ciphers.get(&sender.get()) else {
            return Err(DaveError::AuthenticationFailed);
        };
        cipher.decrypt_opus(encrypted_frame)
    }

    fn ensure_pending_group(&mut self) -> Result<(), DaveError> {
        let (Some(channel_id), Some(signer), Some(cwk), Some(ext)) = (
            self.channel_id,
            &self.signer,
            &self.credential_with_key,
            &self.external_sender,
        ) else {
            return Ok(());
        };
        if let Some(mut old) = self.group.take() {
            let _ = old.delete(self.provider.storage());
        }
        let group_id = GroupId::from_slice(&channel_id.get().to_be_bytes());
        let exts =
            Extensions::single(Extension::ExternalSenders(vec![ext.clone()])).map_err(|err| {
                DaveError::InvalidMlsTransition {
                    transition_id: 0,
                    reason: format!("external sender extension failed: {err}"),
                }
            })?;
        let cfg = MlsGroupCreateConfig::builder()
            .ciphersuite(DAVE_CIPHERSUITE)
            .use_ratchet_tree_extension(true)
            .wire_format_policy(PURE_PLAINTEXT_WIRE_FORMAT_POLICY)
            .with_group_context_extensions(exts)
            .capabilities(dave_capabilities())
            .build();
        let group =
            MlsGroup::new_with_group_id(&self.provider, signer, &cfg, group_id, cwk.clone())
                .map_err(|err| DaveError::InvalidMlsTransition {
                    transition_id: 0,
                    reason: format!("creating pending MLS group failed: {err}"),
                })?;
        self.group = Some(group);
        Ok(())
    }

    fn refresh_media_ciphers(&mut self) -> Result<(), DaveError> {
        let Some(group) = &self.group else {
            return Ok(());
        };
        if group.epoch().as_u64() == 0 {
            return Ok(());
        }
        let self_uid = self.user_id.map_or(0, UserId::get);
        let mut receivers = BTreeMap::new();
        for member in group.members() {
            let Ok(bytes): Result<[u8; 8], _> = member.credential.serialized_content().try_into()
            else {
                continue;
            };
            let uid = u64::from_be_bytes(bytes);
            let secret = group
                .export_secret(
                    self.provider.crypto(),
                    DAVE_MEDIA_EXPORTER_LABEL,
                    &uid.to_le_bytes(),
                    16,
                )
                .map_err(|err| DaveError::InvalidMlsTransition {
                    transition_id: 0,
                    reason: format!("exporting DAVE sender key failed: {err}"),
                })?;
            let key: [u8; 16] = secret
                .as_slice()
                .try_into()
                .map_err(|_| DaveError::AuthenticationFailed)?;
            if uid == self_uid {
                self.sender_cipher = Some(DaveMediaCipher::new(key));
            } else {
                let _ = receivers.insert(uid, DaveMediaCipher::new(key));
            }
        }
        self.receiver_ciphers = receivers;
        Ok(())
    }
}

fn dave_capabilities() -> Capabilities {
    Capabilities::builder()
        .versions(vec![ProtocolVersion::Mls10])
        .ciphersuites(vec![DAVE_CIPHERSUITE])
        .credentials(vec![CredentialType::Basic])
        .build()
}

fn dave_max_lifetime() -> Lifetime {
    const MAX_SPAN: [u8; 16] = [
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // not_before = 0
        0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, // not_after = u64::MAX
    ];
    Lifetime::tls_deserialize_exact_bytes(&MAX_SPAN).unwrap_or_else(|_| Lifetime::new(u64::MAX))
}

impl DaveSession for OpenMlsDaveSession {
    fn reinit_epoch(
        &mut self,
        protocol_version: u16,
        _epoch: u64,
        channel_id: ChannelId,
        self_user_id: UserId,
    ) -> Result<Vec<u8>, DaveError> {
        if protocol_version == 0 {
            self.group = None;
            self.active_version = 0;
            self.pending_versions.clear();
            self.sender_cipher = None;
            self.receiver_ciphers.clear();
            return Ok(Vec::new());
        }
        if protocol_version != DAVE_PROTOCOL_VERSION_1 {
            return Err(DaveError::InvalidMlsTransition {
                transition_id: 0,
                reason: format!("unsupported DAVE protocol version {protocol_version}"),
            });
        }

        // Fresh in-memory provider so key packages & epochs never collide across reinits.
        self.provider = DaveOpenMlsProvider::default();
        self.channel_id = Some(channel_id);
        self.user_id = Some(self_user_id);

        let signer =
            SignatureKeyPair::new(DAVE_CIPHERSUITE.signature_algorithm()).map_err(|err| {
                DaveError::InvalidMlsTransition {
                    transition_id: 0,
                    reason: format!("signature keygen failed: {err}"),
                }
            })?;
        signer
            .store(self.provider.storage())
            .map_err(|err| DaveError::InvalidMlsTransition {
                transition_id: 0,
                reason: format!("storing signature key failed: {err}"),
            })?;
        let credential = BasicCredential::new(self_user_id.get().to_be_bytes().to_vec());
        let cwk = CredentialWithKey {
            credential: credential.into(),
            signature_key: signer.public().into(),
        };
        let bundle = KeyPackage::builder()
            .leaf_node_capabilities(dave_capabilities())
            .key_package_lifetime(dave_max_lifetime())
            .build(DAVE_CIPHERSUITE, &self.provider, &signer, cwk.clone())
            .map_err(|err| DaveError::InvalidMlsTransition {
                transition_id: 0,
                reason: format!("creating MLS KeyPackage failed: {err}"),
            })?;
        let kp_bytes = bundle
            .key_package()
            .tls_serialize_detached()
            .map_err(|err| DaveError::InvalidMlsTransition {
                transition_id: 0,
                reason: format!("serializing MLS KeyPackage failed: {err}"),
            })?;

        self.signer = Some(signer);
        self.credential_with_key = Some(cwk);
        self.ensure_pending_group()?;
        Ok(kp_bytes)
    }

    fn set_external_sender(&mut self, external_sender: &[u8]) -> Result<(), DaveError> {
        let parsed =
            ExternalSender::tls_deserialize_exact_bytes(external_sender).map_err(|err| {
                DaveError::InvalidMlsTransition {
                    transition_id: 0,
                    reason: format!("invalid MLS ExternalSender: {err}"),
                }
            })?;
        self.external_sender = Some(parsed);
        self.ensure_pending_group()
    }

    #[expect(
        clippy::too_many_lines,
        reason = "handles DAVE MLS append/revoke proposals batch and produces Commit + Welcome bytes"
    )]
    fn process_proposals(
        &mut self,
        operation_type: u8,
        proposals: &[u8],
    ) -> Result<Option<Vec<u8>>, DaveError> {
        let (Some(group), Some(signer)) = (&mut self.group, &self.signer) else {
            return Err(DaveError::InvalidMlsTransition {
                transition_id: 0,
                reason: String::from("proposals received before MLS group initialization"),
            });
        };
        let raw_list: Vec<u8> = VLBytes::tls_deserialize_exact_bytes(proposals)
            .map_err(|err| DaveError::InvalidMlsTransition {
                transition_id: 0,
                reason: format!("malformed proposals VLBytes: {err}"),
            })?
            .into();

        if operation_type == 0 {
            let mut cursor: &[u8] = &raw_list;
            while !cursor.is_empty() {
                let (msg_in, rest) =
                    MlsMessageIn::tls_deserialize_bytes(cursor).map_err(|err| {
                        DaveError::InvalidMlsTransition {
                            transition_id: 0,
                            reason: format!("malformed proposal message: {err}"),
                        }
                    })?;
                cursor = rest;
                let proto = msg_in.try_into_protocol_message().map_err(|err| {
                    DaveError::InvalidMlsTransition {
                        transition_id: 0,
                        reason: format!("proposal not protocol message: {err}"),
                    }
                })?;
                let ProtocolMessage::PublicMessage(ref pub_msg) = proto else {
                    return Err(DaveError::InvalidMlsTransition {
                        transition_id: 0,
                        reason: String::from("DAVE proposals must use PublicMessage wire format"),
                    });
                };
                if pub_msg.content_type() != ContentType::Proposal
                    || !matches!(pub_msg.sender(), Sender::External(_))
                {
                    return Err(DaveError::InvalidMlsTransition {
                        transition_id: 0,
                        reason: String::from("unexpected proposal sender or content type"),
                    });
                }
                let processed = group
                    .process_message(&self.provider, proto)
                    .map_err(|err| DaveError::InvalidMlsTransition {
                        transition_id: 0,
                        reason: format!("processing external proposal failed: {err}"),
                    })?;
                match processed.into_content() {
                    ProcessedMessageContent::ProposalMessage(queued)
                        if matches!(queued.proposal(), Proposal::Add(_) | Proposal::Remove(_)) =>
                    {
                        group
                            .store_pending_proposal(self.provider.storage(), *queued)
                            .map_err(|err| DaveError::InvalidMlsTransition {
                                transition_id: 0,
                                reason: format!("storing pending proposal failed: {err}"),
                            })?;
                    }
                    _ => {
                        return Err(DaveError::InvalidMlsTransition {
                            transition_id: 0,
                            reason: String::from("unsupported MLS proposal kind"),
                        });
                    }
                }
            }
        } else if operation_type == 1 {
            let mut cursor: &[u8] = &raw_list;
            while !cursor.is_empty() {
                let (pref, rest) = ProposalRef::tls_deserialize_bytes(cursor).map_err(|err| {
                    DaveError::InvalidMlsTransition {
                        transition_id: 0,
                        reason: format!("malformed proposal ref: {err}"),
                    }
                })?;
                cursor = rest;
                group
                    .remove_pending_proposal(self.provider.storage(), &pref)
                    .map_err(|err| DaveError::InvalidMlsTransition {
                        transition_id: 0,
                        reason: format!("revoking proposal failed: {err}"),
                    })?;
            }
        } else {
            return Err(DaveError::InvalidGatewayFrame(format!(
                "unknown DAVE proposals operation_type {operation_type}"
            )));
        }

        if group.pending_proposals().next().is_none() {
            let _ = group.clear_pending_commit(self.provider.storage());
            return Ok(None);
        }

        if group.pending_commit().is_some() {
            let _ = group.clear_pending_commit(self.provider.storage());
        }
        let (commit, welcome, _group_info) = group
            .commit_to_pending_proposals(&self.provider, signer)
            .map_err(|err| DaveError::InvalidMlsTransition {
                transition_id: 0,
                reason: format!("committing pending proposals failed: {err}"),
            })?;
        let mut payload =
            commit
                .tls_serialize_detached()
                .map_err(|err| DaveError::InvalidMlsTransition {
                    transition_id: 0,
                    reason: format!("serializing MLS commit failed: {err}"),
                })?;
        if let Some(welcome_msg) = welcome
            && let MlsMessageBodyOut::Welcome(w) = welcome_msg.body()
        {
            let w_bytes =
                w.tls_serialize_detached()
                    .map_err(|err| DaveError::InvalidMlsTransition {
                        transition_id: 0,
                        reason: format!("serializing MLS welcome failed: {err}"),
                    })?;
            payload.extend_from_slice(&w_bytes);
        }
        Ok(Some(payload))
    }

    fn process_commit(&mut self, transition_id: u16, commit: &[u8]) -> Result<(), DaveError> {
        let Some(group) = &mut self.group else {
            return Err(DaveError::InvalidMlsTransition {
                transition_id,
                reason: String::from("commit received before MLS group initialization"),
            });
        };
        let msg_in = MlsMessageIn::tls_deserialize_exact_bytes(commit).map_err(|err| {
            DaveError::InvalidMlsTransition {
                transition_id,
                reason: format!("malformed MLS commit: {err}"),
            }
        })?;
        let proto =
            msg_in
                .try_into_protocol_message()
                .map_err(|err| DaveError::InvalidMlsTransition {
                    transition_id,
                    reason: format!("commit not protocol message: {err}"),
                })?;
        let processed = group
            .process_message(&self.provider, proto)
            .map_err(|err| DaveError::InvalidMlsTransition {
                transition_id,
                reason: format!("processing MLS commit failed: {err}"),
            })?;
        match processed.into_content() {
            ProcessedMessageContent::OwnPendingCommit => {
                group.merge_pending_commit(&self.provider).map_err(|err| {
                    DaveError::InvalidMlsTransition {
                        transition_id,
                        reason: format!("merging own pending commit failed: {err}"),
                    }
                })?;
            }
            ProcessedMessageContent::StagedCommitMessage(staged) => {
                group
                    .merge_staged_commit(&self.provider, *staged)
                    .map_err(|err| DaveError::InvalidMlsTransition {
                        transition_id,
                        reason: format!("merging staged commit failed: {err}"),
                    })?;
            }
            _ => {
                return Err(DaveError::InvalidMlsTransition {
                    transition_id,
                    reason: String::from("announced commit was not a commit message"),
                });
            }
        }
        self.prepare_transition(transition_id, DAVE_PROTOCOL_VERSION_1)
    }

    fn process_welcome(&mut self, transition_id: u16, welcome: &[u8]) -> Result<(), DaveError> {
        let Some(expected_ext) = &self.external_sender else {
            return Err(DaveError::InvalidMlsTransition {
                transition_id,
                reason: String::from("welcome received before external sender was set"),
            });
        };
        let parsed = Welcome::tls_deserialize_exact_bytes(welcome).map_err(|err| {
            DaveError::InvalidMlsTransition {
                transition_id,
                reason: format!("malformed MLS welcome: {err}"),
            }
        })?;
        let join_cfg = MlsGroupJoinConfig::builder()
            .use_ratchet_tree_extension(true)
            .wire_format_policy(PURE_PLAINTEXT_WIRE_FORMAT_POLICY)
            .build();
        let staged = StagedWelcome::build_from_welcome(&self.provider, &join_cfg, parsed)
            .map_err(|err| DaveError::InvalidMlsTransition {
                transition_id,
                reason: format!("building staged welcome failed: {err}"),
            })?
            .replace_old_group()
            .build()
            .map_err(|err| DaveError::InvalidMlsTransition {
                transition_id,
                reason: format!("finalizing staged welcome failed: {err}"),
            })?;
        if let Some(ch) = self.channel_id {
            let expected_gid = GroupId::from_slice(&ch.get().to_be_bytes());
            if staged.group_context().group_id() != &expected_gid {
                return Err(DaveError::InvalidMlsTransition {
                    transition_id,
                    reason: String::from("welcome group_id mismatch"),
                });
            }
        }
        let ext_matches = staged
            .group_context()
            .extensions()
            .external_senders()
            .is_some_and(|exts| exts.as_slice() == [expected_ext.clone()]);
        if !ext_matches {
            return Err(DaveError::InvalidMlsTransition {
                transition_id,
                reason: String::from("welcome external sender mismatch"),
            });
        }
        if let Some(mut old) = self.group.take() {
            let _ = old.delete(self.provider.storage());
        }
        let joined =
            staged
                .into_group(&self.provider)
                .map_err(|err| DaveError::InvalidMlsTransition {
                    transition_id,
                    reason: format!("entering welcomed MLS group failed: {err}"),
                })?;
        self.group = Some(joined);
        self.prepare_transition(transition_id, DAVE_PROTOCOL_VERSION_1)
    }

    fn prepare_transition(
        &mut self,
        transition_id: u16,
        protocol_version: u16,
    ) -> Result<(), DaveError> {
        if transition_id == 0 {
            self.active_version = protocol_version;
            if protocol_version == 0 {
                self.sender_cipher = None;
                self.receiver_ciphers.clear();
            } else {
                self.refresh_media_ciphers()?;
            }
        } else {
            let _ = self
                .pending_versions
                .insert(transition_id, protocol_version);
        }
        Ok(())
    }

    fn execute_transition(&mut self, transition_id: u16) -> Result<(), DaveError> {
        if let Some(ver) = self.pending_versions.remove(&transition_id) {
            self.active_version = ver;
            if ver == 0 {
                self.sender_cipher = None;
                self.receiver_ciphers.clear();
                self.group = None;
            } else {
                self.refresh_media_ciphers()?;
            }
        }
        Ok(())
    }

    fn active_protocol_version(&self) -> u16 {
        self.active_version
    }
}
