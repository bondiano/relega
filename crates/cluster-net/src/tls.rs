//! Mutual TLS 1.3 configuration, pure-Rust PEM loading, hot cert/CA rotation, and strict
//! ASN.1 DER X.509 node-identity extraction.

use std::fmt::{self, Write as _};
use std::fs;
use std::path::{Path, PathBuf};
use std::str;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::SystemTime;

use relega_cluster::NodeId;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::{ResolvesClientCert, WebPkiServerVerifier};
use rustls::crypto::aws_lc_rs;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::server::{ClientHello, ResolvesServerCert, WebPkiClientVerifier};
use rustls::sign::CertifiedKey;
use rustls::version::TLS13;
use rustls::{
    ClientConfig, DigitallySignedStruct, DistinguishedName, Error as RustlsError, RootCertStore,
    ServerConfig, SignatureScheme,
};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::placement::NodeRole;

const ASN1_SEQUENCE: u8 = 0x30;
const ASN1_SET: u8 = 0x31;
const ASN1_OID: u8 = 0x06;
const ASN1_OCTET_STRING: u8 = 0x04;
const ASN1_UTF8_STRING: u8 = 0x0C;
const ASN1_PRINTABLE_STRING: u8 = 0x13;
const ASN1_IA5_STRING: u8 = 0x16;
const ASN1_CTX_CONSTRUCTED_0: u8 = 0xA0;
const ASN1_CTX_CONSTRUCTED_3: u8 = 0xA3;
const ASN1_SAN_DNS_NAME: u8 = 0x82;
const ASN1_SAN_URI: u8 = 0x86;

/// OID `2.5.4.3` (`commonName`).
const OID_COMMON_NAME: &[u8] = &[0x55, 0x04, 0x03];
/// OID `2.5.29.17` (`subjectAltName`).
const OID_SUBJECT_ALT_NAME: &[u8] = &[0x55, 0x1D, 0x11];

/// Errors building, loading, or validating mutual TLS peer configurations.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum TlsError {
    /// Failed to read TLS PEM material from disk.
    #[error("TLS I/O error: {0}")]
    Io(String),
    /// Failed to parse PEM or DER certificate/key encoding.
    #[error("invalid PEM/DER TLS material: {0}")]
    InvalidPem(String),
    /// Failed to add the cluster CA certificate to the root store.
    #[error("invalid cluster CA certificate: {0}")]
    InvalidCa(String),
    /// Failed to construct a rustls server or client configuration.
    #[error("TLS configuration error: {0}")]
    Rustls(String),
    /// Peer presented no verified client certificate or an unrecognized node identity.
    #[error("could not extract verified node identity from peer certificate")]
    UnauthenticatedPeer,
}

/// DER-encoded mutual TLS identity bundle for one cluster node.
///
/// `ca_cert_der` may hold either a single DER X.509 CA certificate or multiple concatenated
/// DER X.509 CA certificates (for zero-downtime CA rollover bundles). `node_cert_der` may
/// hold either a single leaf DER certificate or a concatenated leaf-plus-intermediates chain.
#[derive(Clone)]
pub struct NodeTlsMaterial {
    /// Trusted cluster CA certificate(s) (DER or concatenated DER bundle).
    pub ca_cert_der: Vec<u8>,
    /// Node leaf certificate (plus optional intermediates) signed by `ca_cert_der` (DER).
    pub node_cert_der: Vec<u8>,
    /// PKCS#8 / SEC1 / PKCS#1 private key for `node_cert_der` (DER).
    pub node_key_der: Vec<u8>,
    /// DNS name or per-peer template (supports `"{node_id}"` placeholder, e.g.
    /// `"node-{node_id}.cluster.relega"` or `"localhost"`) verified during TLS handshake.
    pub server_dns_name: String,
}

impl NodeTlsMaterial {
    /// Parse PEM-encoded CA bundle, leaf certificate chain, and private key into DER material.
    pub fn from_pem_str(
        ca_pem: &str,
        node_cert_pem: &str,
        node_key_pem: &str,
        server_dns_name: impl Into<String>,
    ) -> Result<Self, TlsError> {
        let ca_certs = decode_pem_blocks(ca_pem)?
            .into_iter()
            .filter(|(label, _)| label == "CERTIFICATE" || label == "TRUSTED CERTIFICATE")
            .map(|(_, der)| der)
            .collect::<Vec<_>>();
        if ca_certs.is_empty() {
            return Err(TlsError::InvalidPem(String::from(
                "CA PEM contains no CERTIFICATE block",
            )));
        }
        let leaf_certs = decode_pem_blocks(node_cert_pem)?
            .into_iter()
            .filter(|(label, _)| label == "CERTIFICATE")
            .map(|(_, der)| der)
            .collect::<Vec<_>>();
        if leaf_certs.is_empty() {
            return Err(TlsError::InvalidPem(String::from(
                "node cert PEM contains no CERTIFICATE block",
            )));
        }
        let keys = decode_pem_blocks(node_key_pem)?
            .into_iter()
            .filter(|(label, _)| {
                matches!(
                    label.as_str(),
                    "PRIVATE KEY" | "EC PRIVATE KEY" | "RSA PRIVATE KEY"
                )
            })
            .map(|(_, der)| der)
            .collect::<Vec<_>>();
        let Some(node_key_der) = keys.into_iter().next() else {
            return Err(TlsError::InvalidPem(String::from(
                "node key PEM contains no PRIVATE KEY block",
            )));
        };

        let mut ca_cert_der = Vec::new();
        for cert in ca_certs {
            ca_cert_der.extend_from_slice(&cert);
        }
        let mut node_cert_der = Vec::new();
        for cert in leaf_certs {
            node_cert_der.extend_from_slice(&cert);
        }

        let material = Self {
            ca_cert_der,
            node_cert_der,
            node_key_der,
            server_dns_name: server_dns_name.into(),
        };
        // Validate eagerly so broken PEMs fail immediately before swapping live config.
        let _ = build_tls_snapshot(&material, 0)?;
        Ok(material)
    }

    /// Load PEM-encoded CA bundle, node leaf certificate chain, and private key from disk.
    pub fn from_pem_files(
        ca_path: impl AsRef<Path>,
        node_cert_path: impl AsRef<Path>,
        node_key_path: impl AsRef<Path>,
        server_dns_name: impl Into<String>,
    ) -> Result<Self, TlsError> {
        let ca_pem = fs::read_to_string(ca_path.as_ref())
            .map_err(|e| TlsError::Io(format!("read CA {}: {e}", ca_path.as_ref().display())))?;
        let cert_pem = fs::read_to_string(node_cert_path.as_ref()).map_err(|e| {
            TlsError::Io(format!(
                "read node cert {}: {e}",
                node_cert_path.as_ref().display()
            ))
        })?;
        let key_pem = fs::read_to_string(node_key_path.as_ref()).map_err(|e| {
            TlsError::Io(format!(
                "read node key {}: {e}",
                node_key_path.as_ref().display()
            ))
        })?;
        Self::from_pem_str(&ca_pem, &cert_pem, &key_pem, server_dns_name)
    }

    /// Append an additional trusted DER CA certificate (for zero-downtime dual-CA rollover).
    #[must_use]
    pub fn with_additional_ca_der(mut self, extra_ca_der: &[u8]) -> Self {
        self.ca_cert_der.extend_from_slice(extra_ca_der);
        self
    }
}

impl fmt::Debug for NodeTlsMaterial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeTlsMaterial")
            .field("server_dns_name", &self.server_dns_name)
            .finish_non_exhaustive()
    }
}

/// Encode raw DER bytes as a standard RFC 7468 PEM block (64-character base64 lines).
#[must_use]
pub fn encode_pem_block(label: &str, der: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut b64 = String::with_capacity(der.len().div_ceil(3) * 4);
    for chunk in der.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        b64.push(char::from(TABLE[((triple >> 18) & 0x3F) as usize]));
        b64.push(char::from(TABLE[((triple >> 12) & 0x3F) as usize]));
        if chunk.len() > 1 {
            b64.push(char::from(TABLE[((triple >> 6) & 0x3F) as usize]));
        } else {
            b64.push('=');
        }
        if chunk.len() > 2 {
            b64.push(char::from(TABLE[(triple & 0x3F) as usize]));
        } else {
            b64.push('=');
        }
    }
    let mut out = format!("-----BEGIN {label}-----\n");
    for line in b64.as_bytes().chunks(64) {
        out.push_str(str::from_utf8(line).unwrap_or_default());
        out.push('\n');
    }
    let _ = writeln!(out, "-----END {label}-----");
    out
}

/// Parse all strict RFC 7468 PEM blocks from `pem`, returning `(label, der_bytes)` pairs.
pub fn decode_pem_blocks(pem: &str) -> Result<Vec<(String, Vec<u8>)>, TlsError> {
    let mut blocks = Vec::new();
    let mut current_label: Option<String> = None;
    let mut body = String::new();

    for raw_line in pem.lines() {
        let line = raw_line.trim();
        if let Some(ref label) = current_label {
            if let Some(end_rest) = line.strip_prefix("-----END ")
                && let Some(end_label) = end_rest.strip_suffix("-----")
            {
                if end_label != label {
                    return Err(TlsError::InvalidPem(format!(
                        "mismatched PEM END label {end_label:?} for BEGIN {label:?}"
                    )));
                }
                let der = decode_base64(&body)?;
                blocks.push((label.clone(), der));
                current_label = None;
                body.clear();
            } else {
                body.push_str(line);
            }
        } else if let Some(begin_rest) = line.strip_prefix("-----BEGIN ")
            && let Some(begin_label) = begin_rest.strip_suffix("-----")
            && !begin_label.is_empty()
        {
            current_label = Some(begin_label.to_owned());
            body.clear();
        }
    }

    if let Some(unclosed) = current_label {
        return Err(TlsError::InvalidPem(format!(
            "unclosed PEM block {unclosed:?}"
        )));
    }
    Ok(blocks)
}

fn decode_base64(input: &str) -> Result<Vec<u8>, TlsError> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.is_empty() || !clean.len().is_multiple_of(4) {
        return Err(TlsError::InvalidPem(String::from(
            "invalid base64 length inside PEM block",
        )));
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for (chunk_idx, chunk) in clean.as_chunks::<4>().0.iter().enumerate() {
        let is_last = (chunk_idx + 1) * 4 == clean.len();
        let v0 = b64_val(chunk[0])?;
        let v1 = b64_val(chunk[1])?;
        let pad2 = chunk[2] == b'=';
        let pad3 = chunk[3] == b'=';
        if (pad2 || pad3) && !is_last {
            return Err(TlsError::InvalidPem(String::from(
                "unexpected base64 padding before end of PEM block",
            )));
        }
        if pad2 && !pad3 {
            return Err(TlsError::InvalidPem(String::from(
                "malformed base64 padding in PEM block",
            )));
        }
        let v2 = if pad2 { 0 } else { b64_val(chunk[2])? };
        let v3 = if pad3 { 0 } else { b64_val(chunk[3])? };
        let triple =
            (u32::from(v0) << 18) | (u32::from(v1) << 12) | (u32::from(v2) << 6) | u32::from(v3);
        out.push(((triple >> 16) & 0xFF) as u8);
        if !pad2 {
            out.push(((triple >> 8) & 0xFF) as u8);
        }
        if !pad3 {
            out.push((triple & 0xFF) as u8);
        }
    }
    Ok(out)
}

fn b64_val(b: u8) -> Result<u8, TlsError> {
    match b {
        b'A'..=b'Z' => Ok(b - b'A'),
        b'a'..=b'z' => Ok(b - b'a' + 26),
        b'0'..=b'9' => Ok(b - b'0' + 52),
        b'+' => Ok(62),
        b'/' => Ok(63),
        _ => Err(TlsError::InvalidPem(format!(
            "invalid base64 byte 0x{b:02X} in PEM block"
        ))),
    }
}

/// Split one or more concatenated ASN.1 DER X.509 certificates into owned [`CertificateDer`]s.
fn parse_der_certs(mut input: &[u8]) -> Result<Vec<CertificateDer<'static>>, TlsError> {
    if input.is_empty() {
        return Err(TlsError::InvalidPem(String::from(
            "empty DER certificate buffer",
        )));
    }
    let mut certs = Vec::new();
    while !input.is_empty() {
        let (_, _, rest) = read_der_tlv(input).ok_or_else(|| {
            TlsError::InvalidPem(String::from("malformed ASN.1 DER certificate sequence"))
        })?;
        let consumed = input.len() - rest.len();
        certs.push(CertificateDer::from(input[..consumed].to_vec()));
        input = rest;
    }
    Ok(certs)
}

struct TlsSnapshot {
    certified_key: Arc<CertifiedKey>,
    client_verifier: Arc<dyn ClientCertVerifier>,
    server_verifier: Arc<dyn ServerCertVerifier>,
    server_dns_name: String,
    generation: u64,
}

fn build_tls_snapshot(
    material: &NodeTlsMaterial,
    generation: u64,
) -> Result<TlsSnapshot, TlsError> {
    let provider = Arc::new(aws_lc_rs::default_provider());
    let ca_certs = parse_der_certs(&material.ca_cert_der)?;
    let mut roots = RootCertStore::empty();
    for ca in ca_certs {
        roots
            .add(ca)
            .map_err(|e| TlsError::InvalidCa(e.to_string()))?;
    }
    let roots = Arc::new(roots);
    let client_verifier =
        WebPkiClientVerifier::builder_with_provider(Arc::clone(&roots), Arc::clone(&provider))
            .build()
            .map_err(|e| TlsError::Rustls(e.to_string()))?;
    let server_verifier = WebPkiServerVerifier::builder_with_provider(roots, Arc::clone(&provider))
        .build()
        .map_err(|e| TlsError::Rustls(e.to_string()))?;
    let cert_chain = parse_der_certs(&material.node_cert_der)?;
    let key = PrivateKeyDer::try_from(material.node_key_der.clone())
        .map_err(|e| TlsError::Rustls(e.to_string()))?;
    let signing_key =
        aws_lc_rs::sign::any_supported_type(&key).map_err(|e| TlsError::Rustls(e.to_string()))?;
    let certified_key = Arc::new(CertifiedKey::new(cert_chain, signing_key));
    // Verify leaf public key matches private key eagerly before activating/reloading TLS config!
    certified_key
        .keys_match()
        .map_err(|e| TlsError::Rustls(format!("certificate and private key mismatch: {e}")))?;
    Ok(TlsSnapshot {
        certified_key,
        client_verifier,
        server_verifier,
        server_dns_name: material.server_dns_name.clone(),
        generation,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileFingerprint {
    ca: (Option<SystemTime>, u64, [u8; 32]),
    cert: (Option<SystemTime>, u64, [u8; 32]),
    key: (Option<SystemTime>, u64, [u8; 32]),
}

struct TlsFileSource {
    ca_path: PathBuf,
    cert_path: PathBuf,
    key_path: PathBuf,
    server_dns_name: String,
    last_fingerprint: Mutex<Option<FileFingerprint>>,
}

fn file_digest_fingerprint(path: &Path) -> Result<(Option<SystemTime>, u64, [u8; 32]), TlsError> {
    let meta =
        fs::metadata(path).map_err(|e| TlsError::Io(format!("stat {}: {e}", path.display())))?;
    let bytes =
        fs::read(path).map_err(|e| TlsError::Io(format!("read {}: {e}", path.display())))?;
    let digest = Sha256::digest(&bytes);
    let mut hash = [0_u8; 32];
    hash.copy_from_slice(&digest);
    Ok((meta.modified().ok(), meta.len(), hash))
}

impl TlsFileSource {
    fn fingerprint(&self) -> Result<FileFingerprint, TlsError> {
        Ok(FileFingerprint {
            ca: file_digest_fingerprint(&self.ca_path)?,
            cert: file_digest_fingerprint(&self.cert_path)?,
            key: file_digest_fingerprint(&self.key_path)?,
        })
    }
}

/// Hot-reloadable mutual TLS 1.3 identity & CA trust store.
///
/// Implements dynamic leaf-certificate and CA-bundle rotation without restarting the process
/// via `rustls` [`ResolvesServerCert`], [`ResolvesClientCert`], [`ClientCertVerifier`], and
/// [`ServerCertVerifier`]. Failed reloads leave the previously active valid TLS material intact.
pub struct ReloadableTlsMaterial {
    snapshot: Arc<RwLock<Arc<TlsSnapshot>>>,
    reload_lock: Mutex<()>,
    next_gen: AtomicU64,
    file_source: Option<TlsFileSource>,
}

impl fmt::Debug for ReloadableTlsMaterial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReloadableTlsMaterial")
            .field("generation", &self.generation())
            .field("has_file_backing", &self.has_file_backing())
            .finish_non_exhaustive()
    }
}

impl ReloadableTlsMaterial {
    /// Wrap initial DER [`NodeTlsMaterial`] in a live hot-reloadable TLS holder.
    pub fn new(material: &NodeTlsMaterial) -> Result<Self, TlsError> {
        let snap = build_tls_snapshot(material, 1)?;
        Ok(Self {
            snapshot: Arc::new(RwLock::new(Arc::new(snap))),
            reload_lock: Mutex::new(()),
            next_gen: AtomicU64::new(2),
            file_source: None,
        })
    }

    /// Load PEM files from disk and retain their paths so [`Self::reload_from_files`] can
    /// detect certificate or CA bundle updates automatically without process restart.
    pub fn from_pem_files(
        ca_path: impl AsRef<Path>,
        node_cert_path: impl AsRef<Path>,
        node_key_path: impl AsRef<Path>,
        server_dns_name: impl Into<String>,
    ) -> Result<Self, TlsError> {
        let dns = server_dns_name.into();
        let src = TlsFileSource {
            ca_path: ca_path.as_ref().to_path_buf(),
            cert_path: node_cert_path.as_ref().to_path_buf(),
            key_path: node_key_path.as_ref().to_path_buf(),
            server_dns_name: dns.clone(),
            last_fingerprint: Mutex::new(None),
        };
        let fp = src.fingerprint()?;
        let material =
            NodeTlsMaterial::from_pem_files(&src.ca_path, &src.cert_path, &src.key_path, dns)?;
        *src.last_fingerprint
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(fp);
        let snap = build_tls_snapshot(&material, 1)?;
        Ok(Self {
            snapshot: Arc::new(RwLock::new(Arc::new(snap))),
            reload_lock: Mutex::new(()),
            next_gen: AtomicU64::new(2),
            file_source: Some(src),
        })
    }

    /// True when this reloader was constructed from on-disk PEM files.
    #[must_use]
    pub const fn has_file_backing(&self) -> bool {
        self.file_source.is_some()
    }

    /// Monotonic generation of the currently active TLS snapshot (`>= 1`).
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.snapshot
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .generation
    }

    /// Currently active TLS server DNS name template.
    #[must_use]
    pub fn server_dns_name(&self) -> String {
        self.snapshot
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .server_dns_name
            .clone()
    }

    /// Atomically validate and activate new DER [`NodeTlsMaterial`] (leaf cert, private key,
    /// and/or trusted CA bundle), returning the new monotonic TLS generation.
    pub fn reload(&self, material: &NodeTlsMaterial) -> Result<u64, TlsError> {
        let _reload_guard = self
            .reload_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.reload_locked(material)
    }

    fn reload_locked(&self, material: &NodeTlsMaterial) -> Result<u64, TlsError> {
        let generation = self.next_gen.load(Ordering::SeqCst);
        let snap = Arc::new(build_tls_snapshot(material, generation)?);
        let mut guard = self
            .snapshot
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        self.next_gen.store(generation + 1, Ordering::SeqCst);
        *guard = snap;
        Ok(generation)
    }

    /// Re-check the backing PEM files on disk and atomically reload if any content hash/stat changed.
    ///
    /// Returns `Ok(Some(new_generation))` when reloaded, `Ok(None)` when unchanged or not
    /// file-backed, and `Err(_)` (preserving the previous valid snapshot!) if reading or
    /// parsing fails.
    pub fn reload_from_files(&self) -> Result<Option<u64>, TlsError> {
        let Some(ref src) = self.file_source else {
            return Ok(None);
        };
        let _reload_guard = self
            .reload_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let fp = src.fingerprint()?;
        {
            let guard = src
                .last_fingerprint
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if guard.as_ref() == Some(&fp) {
                return Ok(None);
            }
        }
        let material = NodeTlsMaterial::from_pem_files(
            &src.ca_path,
            &src.cert_path,
            &src.key_path,
            src.server_dns_name.clone(),
        )?;
        let generation = self.reload_locked(&material)?;
        *src.last_fingerprint
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(fp);
        Ok(Some(generation))
    }

    /// Force an unconditional reload from the backing PEM files (ignoring cached fingerprint).
    pub fn force_reload_from_files(&self) -> Result<Option<u64>, TlsError> {
        let Some(ref src) = self.file_source else {
            return Ok(None);
        };
        let _reload_guard = self
            .reload_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let fp = src.fingerprint()?;
        let material = NodeTlsMaterial::from_pem_files(
            &src.ca_path,
            &src.cert_path,
            &src.key_path,
            src.server_dns_name.clone(),
        )?;
        let generation = self.reload_locked(&material)?;
        *src.last_fingerprint
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(fp);
        Ok(Some(generation))
    }

    /// Build a live TLS 1.3-only [`ServerConfig`] bound to this hot-reloadable identity & CA store.
    pub fn build_server_config(&self) -> Result<Arc<ServerConfig>, TlsError> {
        let provider = Arc::new(aws_lc_rs::default_provider());
        let verifier = Arc::new(DynamicClientVerifier {
            snapshot: Arc::clone(&self.snapshot),
        });
        let resolver = Arc::new(DynamicCertResolver {
            snapshot: Arc::clone(&self.snapshot),
        });
        let cfg = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&TLS13])
            .map_err(|e| TlsError::Rustls(e.to_string()))?
            .with_client_cert_verifier(verifier)
            .with_cert_resolver(resolver);
        Ok(Arc::new(cfg))
    }

    /// Build a live TLS 1.3-only [`ClientConfig`] bound to this hot-reloadable identity & CA store.
    pub fn build_client_config(&self) -> Result<Arc<ClientConfig>, TlsError> {
        let provider = Arc::new(aws_lc_rs::default_provider());
        let verifier = Arc::new(DynamicServerVerifier {
            snapshot: Arc::clone(&self.snapshot),
        });
        let resolver = Arc::new(DynamicCertResolver {
            snapshot: Arc::clone(&self.snapshot),
        });
        let cfg = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&TLS13])
            .map_err(|e| TlsError::Rustls(e.to_string()))?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_client_cert_resolver(resolver);
        Ok(Arc::new(cfg))
    }
}

struct DynamicCertResolver {
    snapshot: Arc<RwLock<Arc<TlsSnapshot>>>,
}

impl fmt::Debug for DynamicCertResolver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DynamicCertResolver")
            .finish_non_exhaustive()
    }
}

impl ResolvesServerCert for DynamicCertResolver {
    fn resolve(&self, _client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let snap = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
        Some(Arc::clone(&snap.certified_key))
    }
}

impl ResolvesClientCert for DynamicCertResolver {
    fn resolve(
        &self,
        _root_hint_subjects: &[&[u8]],
        _sigschemes: &[SignatureScheme],
    ) -> Option<Arc<CertifiedKey>> {
        let snap = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
        Some(Arc::clone(&snap.certified_key))
    }

    fn has_certs(&self) -> bool {
        true
    }
}

struct DynamicClientVerifier {
    snapshot: Arc<RwLock<Arc<TlsSnapshot>>>,
}

impl fmt::Debug for DynamicClientVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DynamicClientVerifier")
            .finish_non_exhaustive()
    }
}

impl ClientCertVerifier for DynamicClientVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        now: UnixTime,
    ) -> Result<ClientCertVerified, RustlsError> {
        let verifier = Arc::clone(
            &self
                .snapshot
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .client_verifier,
        );
        verifier.verify_client_cert(end_entity, intermediates, now)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        let verifier = Arc::clone(
            &self
                .snapshot
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .client_verifier,
        );
        verifier.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        let verifier = Arc::clone(
            &self
                .snapshot
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .client_verifier,
        );
        verifier.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        let verifier = Arc::clone(
            &self
                .snapshot
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .client_verifier,
        );
        verifier.supported_verify_schemes()
    }
}

struct DynamicServerVerifier {
    snapshot: Arc<RwLock<Arc<TlsSnapshot>>>,
}

impl fmt::Debug for DynamicServerVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DynamicServerVerifier")
            .finish_non_exhaustive()
    }
}

impl ServerCertVerifier for DynamicServerVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, RustlsError> {
        let verifier = Arc::clone(
            &self
                .snapshot
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .server_verifier,
        );
        verifier.verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        let verifier = Arc::clone(
            &self
                .snapshot
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .server_verifier,
        );
        verifier.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        let verifier = Arc::clone(
            &self
                .snapshot
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .server_verifier,
        );
        verifier.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        let verifier = Arc::clone(
            &self
                .snapshot
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .server_verifier,
        );
        verifier.supported_verify_schemes()
    }
}

/// Build a mutual-TLS 1.3-only [`ServerConfig`] requiring client certificates signed by the cluster CA.
pub fn build_server_config(material: &NodeTlsMaterial) -> Result<Arc<ServerConfig>, TlsError> {
    ReloadableTlsMaterial::new(material)?.build_server_config()
}

/// Build a mutual-TLS 1.3-only [`ClientConfig`] presenting the node's own client certificate
/// and verifying peer server certificates against the cluster CA.
pub fn build_client_config(material: &NodeTlsMaterial) -> Result<Arc<ClientConfig>, TlsError> {
    ReloadableTlsMaterial::new(material)?.build_client_config()
}

/// Construct the TLS SNI [`ServerName`] for a peer node from a literal DNS name.
pub fn peer_server_name(dns: &str) -> Result<ServerName<'static>, TlsError> {
    ServerName::try_from(dns.to_owned()).map_err(|e| TlsError::Rustls(e.to_string()))
}

/// Construct the TLS SNI [`ServerName`] for `peer_id`, substituting `"{node_id}"` (`peer_id`)
/// and/or `"{pod_ordinal}"` (`peer_id - 1` for Kubernetes `StatefulSet` CSI certificates).
pub fn peer_server_name_for_node(
    template: &str,
    peer_id: NodeId,
) -> Result<ServerName<'static>, TlsError> {
    let mut resolved = template.to_owned();
    if resolved.contains("{node_id}") {
        resolved = resolved.replace("{node_id}", &peer_id.to_string());
    }
    if resolved.contains("{pod_ordinal}") {
        resolved = resolved.replace("{pod_ordinal}", &peer_id.saturating_sub(1).to_string());
    }
    ServerName::try_from(resolved).map_err(|e| TlsError::Rustls(e.to_string()))
}

/// Cryptographically verified peer identity claims extracted from the peer's X.509 leaf cert.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerCertIdentity {
    /// Verified persistent node ID.
    pub node_id: NodeId,
    /// Optional verified cluster ID embedded in `node-<id>.<cluster_id>.relega` SAN/CN.
    pub cluster_id: Option<String>,
    /// Optional verified cluster role embedded in SAN (`role-voter.relega`, `role-worker.relega`,
    /// or `spiffe://<domain>/role/<voter|worker>/...`).
    pub role: Option<NodeRole>,
}

/// Extract verified [`PeerCertIdentity`] (`node_id` plus optional `cluster_id` and `role`)
/// from a peer X.509 leaf certificate's `Subject` `CommonName` and `SubjectAltName` extension
/// via strict ASN.1 DER parsing (never scanning the Issuer DN).
pub fn extract_verified_peer_identity(
    peer_certs: Option<&[CertificateDer<'_>]>,
) -> Result<PeerCertIdentity, TlsError> {
    let Some(certs) = peer_certs else {
        return Err(TlsError::UnauthenticatedPeer);
    };
    let Some(leaf) = certs.first() else {
        return Err(TlsError::UnauthenticatedPeer);
    };
    parse_peer_identity_from_der(leaf.as_ref()).ok_or(TlsError::UnauthenticatedPeer)
}

/// Extract the verified `NodeId` from a peer X.509 certificate's `Subject` `CommonName` or
/// `SubjectAltName` extension via strict ASN.1 DER parsing (never scanning the Issuer DN).
///
/// The leaf certificate has already been cryptographically verified by `rustls`
/// against the trusted cluster CA before this function runs.
pub fn extract_verified_node_id(
    peer_certs: Option<&[CertificateDer<'_>]>,
) -> Result<NodeId, TlsError> {
    Ok(extract_verified_peer_identity(peer_certs)?.node_id)
}

/// Read one strict ASN.1 DER Tag-Length-Value element, returning `(tag, value, remainder)`.
fn read_der_tlv(input: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let &tag = input.first()?;
    // High-tag-number form (>= 31) is not used in X.509 TBS/Subject/SAN fields.
    if (tag & 0x1F) == 0x1F {
        return None;
    }
    let &first_len = input.get(1)?;
    let (len, header_len) = if first_len & 0x80 == 0 {
        (usize::from(first_len), 2_usize)
    } else {
        let num_bytes = usize::from(first_len & 0x7F);
        // Reject indefinite length (0) and overly long length encodings (> 4 bytes).
        if num_bytes == 0 || num_bytes > 4 {
            return None;
        }
        let len_slice = input.get(2..2 + num_bytes)?;
        // DER requires minimal-length encoding: leading byte must be non-zero.
        if len_slice[0] == 0 {
            return None;
        }
        let mut len = 0_usize;
        for &b in len_slice {
            len = (len << 8) | usize::from(b);
        }
        // DER forbids long-form encoding for lengths < 128.
        if len < 128 {
            return None;
        }
        (len, 2 + num_bytes)
    };
    let end = header_len.checked_add(len)?;
    let value = input.get(header_len..end)?;
    let rest = input.get(end..)?;
    Some((tag, value, rest))
}

fn read_der_expected(input: &[u8], expected_tag: u8) -> Option<(&[u8], &[u8])> {
    let (tag, value, rest) = read_der_tlv(input)?;
    if tag != expected_tag {
        return None;
    }
    Some((value, rest))
}

fn parse_node_id_label(text: &str) -> Option<NodeId> {
    for prefix in ["relega-node-", "node-"] {
        if let Some(rest) = text.strip_prefix(prefix) {
            let digits_len = rest.bytes().take_while(u8::is_ascii_digit).count();
            if digits_len > 0 && rest.as_bytes().get(digits_len) == Some(&b'.') {
                return rest[..digits_len].parse::<NodeId>().ok();
            }
        }
    }
    // Also recognize SPIFFE URI identities like `spiffe://<trust-domain>/.../relega-node-<id>`.
    if let Some(after_spiffe) = text.strip_prefix("spiffe://") {
        let last = after_spiffe.rsplit('/').next()?;
        if let Some(digits) = last
            .strip_prefix("relega-node-")
            .or_else(|| last.strip_prefix("node-"))
            && !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
        {
            return digits.parse::<NodeId>().ok();
        }
    }
    // Kubernetes cert-manager CSI `StatefulSet` certificates emit
    // `<release>-<ordinal>.<cluster_id>.relega` or `<release>-<ordinal>.<headless>.<ns>.svc...`
    // where `<ordinal>` is 0-based -> `node_id = ordinal + 1`.
    if let Some((first_label, rest)) = text.split_once('.')
        && !rest.is_empty()
        && let Some((prefix, ordinal_str)) = first_label.rsplit_once('-')
        && !prefix.is_empty()
        && !ordinal_str.is_empty()
        && ordinal_str.bytes().all(|b| b.is_ascii_digit())
        && (rest.ends_with(".relega") || rest.contains(".svc."))
    {
        return ordinal_str.parse::<u64>().ok()?.checked_add(1);
    }
    None
}

fn parse_cluster_id_and_role_from_label(text: &str) -> (Option<String>, Option<NodeRole>) {
    let mut cluster_id = None;
    let mut role = None;

    for prefix in ["relega-node-", "node-"] {
        if let Some(rest) = text.strip_prefix(prefix) {
            let digits_len = rest.bytes().take_while(u8::is_ascii_digit).count();
            if digits_len > 0 && rest.as_bytes().get(digits_len) == Some(&b'.') {
                let tail = &rest[digits_len + 1..];
                if let Some(cid) = tail.strip_suffix(".relega")
                    && !cid.is_empty()
                    && !cid.contains('.')
                {
                    cluster_id = Some(cid.to_owned());
                }
            }
        }
    }

    if cluster_id.is_none()
        && let Some((first_label, tail)) = text.split_once('.')
        && let Some((prefix, ordinal_str)) = first_label.rsplit_once('-')
        && !prefix.is_empty()
        && !ordinal_str.is_empty()
        && ordinal_str.bytes().all(|b| b.is_ascii_digit())
        && let Some(cid) = tail.strip_suffix(".relega")
        && !cid.is_empty()
        && !cid.contains('.')
    {
        cluster_id = Some(cid.to_owned());
    }

    if text == "role-voter.relega" || text.starts_with("role-voter.") {
        role = Some(NodeRole::Voter);
    } else if text == "role-worker.relega" || text.starts_with("role-worker.") {
        role = Some(NodeRole::Worker);
    } else if let Some(after_spiffe) = text.strip_prefix("spiffe://") {
        let segments: Vec<&str> = after_spiffe.split('/').collect();
        for win in segments.windows(2) {
            if win[0] == "role" {
                if win[1] == "voter" {
                    role = Some(NodeRole::Voter);
                } else if win[1] == "worker" {
                    role = Some(NodeRole::Worker);
                }
            } else if win[0] == "cluster" && !win[1].is_empty() {
                cluster_id = Some(win[1].to_owned());
            }
        }
    }

    (cluster_id, role)
}

fn collect_subject_cn_texts<'a>(mut subject_bytes: &'a [u8], out: &mut Vec<&'a str>) -> Option<()> {
    while !subject_bytes.is_empty() {
        let (rdn_set, next_subject) = read_der_expected(subject_bytes, ASN1_SET)?;
        subject_bytes = next_subject;
        let mut rdn = rdn_set;
        while !rdn.is_empty() {
            let (atv, next_rdn) = read_der_expected(rdn, ASN1_SEQUENCE)?;
            rdn = next_rdn;
            let (oid, after_oid) = read_der_expected(atv, ASN1_OID)?;
            let (val_tag, val_bytes, trailing) = read_der_tlv(after_oid)?;
            if !trailing.is_empty() {
                return None;
            }
            if oid == OID_COMMON_NAME
                && matches!(
                    val_tag,
                    ASN1_UTF8_STRING | ASN1_PRINTABLE_STRING | ASN1_IA5_STRING
                )
                && let Ok(text) = str::from_utf8(val_bytes)
            {
                out.push(text);
            }
        }
    }
    Some(())
}

fn collect_san_texts<'a>(mut exts_bytes: &'a [u8], out: &mut Vec<&'a str>) -> Option<()> {
    while !exts_bytes.is_empty() {
        let (ext, next_exts) = read_der_expected(exts_bytes, ASN1_SEQUENCE)?;
        exts_bytes = next_exts;
        let (oid, after_oid) = read_der_expected(ext, ASN1_OID)?;
        if oid != OID_SUBJECT_ALT_NAME {
            continue;
        }
        // Optional `critical BOOLEAN` before `extnValue OCTET STRING`.
        let (tag, val, rest) = read_der_tlv(after_oid)?;
        let octets = if tag == ASN1_OCTET_STRING {
            if !rest.is_empty() {
                return None;
            }
            val
        } else {
            let (oct, trailing) = read_der_expected(rest, ASN1_OCTET_STRING)?;
            if !trailing.is_empty() {
                return None;
            }
            oct
        };
        let (mut names, trailing) = read_der_expected(octets, ASN1_SEQUENCE)?;
        if !trailing.is_empty() {
            return None;
        }
        while !names.is_empty() {
            let (name_tag, name_bytes, next_names) = read_der_tlv(names)?;
            names = next_names;
            if matches!(name_tag, ASN1_SAN_DNS_NAME | ASN1_SAN_URI)
                && let Ok(text) = str::from_utf8(name_bytes)
            {
                out.push(text);
            }
        }
    }
    Some(())
}

/// Strictly walk `Certificate -> TBSCertificate -> {subject, extensions[SAN]}` in ASN.1 DER,
/// skipping `issuer` completely so an adversarial CA Issuer DN can never spoof a `NodeId`,
/// `cluster_id`, or `NodeRole`.
fn parse_peer_identity_from_der(der: &[u8]) -> Option<PeerCertIdentity> {
    let (cert_seq, cert_trailing) = read_der_expected(der, ASN1_SEQUENCE)?;
    if !cert_trailing.is_empty() {
        return None;
    }
    let (mut tbs, _after_tbs) = read_der_expected(cert_seq, ASN1_SEQUENCE)?;

    // Optional [0] EXPLICIT Version
    if tbs.first() == Some(&ASN1_CTX_CONSTRUCTED_0) {
        let (_, _, rest) = read_der_tlv(tbs)?;
        tbs = rest;
    }
    // 1. serialNumber (INTEGER)
    let (_, _, tbs) = read_der_tlv(tbs)?;
    // 2. signature AlgorithmIdentifier (SEQUENCE)
    let (_, tbs) = read_der_expected(tbs, ASN1_SEQUENCE)?;
    // 3. issuer Name (SEQUENCE) — skipped intentionally!
    let (_, tbs) = read_der_expected(tbs, ASN1_SEQUENCE)?;
    // 4. validity Validity (SEQUENCE)
    let (_, tbs) = read_der_expected(tbs, ASN1_SEQUENCE)?;
    // 5. subject Name (SEQUENCE)
    let (subject, tbs) = read_der_expected(tbs, ASN1_SEQUENCE)?;
    let mut texts = Vec::new();
    collect_subject_cn_texts(subject, &mut texts)?;
    // 6. subjectPublicKeyInfo (SEQUENCE)
    let (_, mut rest) = read_der_expected(tbs, ASN1_SEQUENCE)?;
    // Optional [1] issuerUniqueID, [2] subjectUniqueID, [3] EXPLICIT extensions
    while !rest.is_empty() {
        let (tag, val, next) = read_der_tlv(rest)?;
        rest = next;
        if tag == ASN1_CTX_CONSTRUCTED_3 {
            let (exts_seq, ext_trailing) = read_der_expected(val, ASN1_SEQUENCE)?;
            if !ext_trailing.is_empty() {
                return None;
            }
            collect_san_texts(exts_seq, &mut texts)?;
        }
    }

    let mut node_id = None;
    let mut cluster_id = None;
    let mut role = None;
    for text in texts {
        if node_id.is_none() {
            node_id = parse_node_id_label(text);
        }
        let (cid, r) = parse_cluster_id_and_role_from_label(text);
        if cluster_id.is_none() {
            cluster_id = cid;
        }
        if role.is_none() {
            role = r;
        }
    }
    Some(PeerCertIdentity {
        node_id: node_id?,
        cluster_id,
        role,
    })
}

/// Generate a self-contained ephemeral CA + per-node mTLS certificate bundle for tests.
#[cfg(feature = "test-pki")]
pub mod test_pki {
    use std::collections::BTreeMap;

    use rcgen::{
        BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
    };
    use relega_cluster::NodeId;

    use super::NodeTlsMaterial;

    /// Generate a fresh cluster CA and signed leaf certificates for every node in `nodes`.
    pub fn generate_cluster_pki(
        cluster_id: &str,
        nodes: &[NodeId],
    ) -> BTreeMap<NodeId, NodeTlsMaterial> {
        let ca_key = KeyPair::generate().expect("ca key");
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("ca params");
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let mut ca_dn = DistinguishedName::new();
        ca_dn.push(DnType::CommonName, format!("relega-ca-{cluster_id}"));
        ca_params.distinguished_name = ca_dn;
        let ca_cert = ca_params.self_signed(&ca_key).expect("sign ca");
        let ca_der = ca_cert.der().to_vec();
        let issuer = Issuer::new(ca_params, ca_key);

        let mut out = BTreeMap::new();
        for &node_id in nodes {
            let leaf_key = KeyPair::generate().expect("leaf key");
            let cn = format!("relega-node-{node_id}.relega");
            let mut params = CertificateParams::new(vec![
                "localhost".to_owned(),
                format!("node-{node_id}.{cluster_id}.relega"),
            ])
            .expect("leaf params");
            let mut dn = DistinguishedName::new();
            dn.push(DnType::CommonName, cn);
            params.distinguished_name = dn;
            let leaf_cert = params.signed_by(&leaf_key, &issuer).expect("sign leaf");
            out.insert(
                node_id,
                NodeTlsMaterial {
                    ca_cert_der: ca_der.clone(),
                    node_cert_der: leaf_cert.der().to_vec(),
                    node_key_der: leaf_key.serialize_der(),
                    server_dns_name: "localhost".to_owned(),
                },
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use rcgen::{
        BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
    };
    use relega_cluster::NodeId;
    use rustls::pki_types::CertificateDer;

    use super::{
        NodeTlsMaterial, build_client_config, build_server_config, extract_verified_node_id,
        peer_server_name_for_node,
    };

    fn make_unit_pki(cluster_id: &str, nodes: &[NodeId]) -> BTreeMap<NodeId, NodeTlsMaterial> {
        let ca_key = KeyPair::generate().expect("ca key");
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("ca params");
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let mut ca_dn = DistinguishedName::new();
        ca_dn.push(DnType::CommonName, format!("relega-ca-{cluster_id}"));
        ca_params.distinguished_name = ca_dn;
        let ca_cert = ca_params.self_signed(&ca_key).expect("sign ca");
        let ca_der = ca_cert.der().to_vec();
        let issuer = Issuer::new(ca_params, ca_key);

        let mut out = BTreeMap::new();
        for &node_id in nodes {
            let leaf_key = KeyPair::generate().expect("leaf key");
            let mut params = CertificateParams::new(vec![
                "localhost".to_owned(),
                format!("node-{node_id}.{cluster_id}.relega"),
            ])
            .expect("leaf params");
            let mut dn = DistinguishedName::new();
            dn.push(DnType::CommonName, format!("relega-node-{node_id}.relega"));
            params.distinguished_name = dn;
            let leaf_cert = params.signed_by(&leaf_key, &issuer).expect("sign leaf");
            out.insert(
                node_id,
                NodeTlsMaterial {
                    ca_cert_der: ca_der.clone(),
                    node_cert_der: leaf_cert.der().to_vec(),
                    node_key_der: leaf_key.serialize_der(),
                    server_dns_name: "localhost".to_owned(),
                },
            );
        }
        out
    }

    #[test]
    fn extracts_exact_node_id_from_subject_cn_and_san_while_ignoring_issuer_dn() {
        let pki = make_unit_pki("unit", &[1, 2, 3, 42]);
        for (&id, material) in &pki {
            let _ = build_server_config(material).expect("server tls 1.3");
            let _ = build_client_config(material).expect("client tls 1.3");
            let certs = [CertificateDer::from(material.node_cert_der.clone())];
            assert_eq!(extract_verified_node_id(Some(&certs)).expect("node id"), id);
        }

        // Adversarial Issuer CN containing `relega-node-999.` MUST be ignored; SAN fallback works.
        let ca_key = KeyPair::generate().expect("ca key");
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("ca params");
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let mut ca_dn = DistinguishedName::new();
        ca_dn.push(DnType::CommonName, "relega-node-999.evil-ca");
        ca_params.distinguished_name = ca_dn;
        let issuer = Issuer::new(ca_params, ca_key);

        let leaf_key = KeyPair::generate().expect("leaf key");
        let mut params =
            CertificateParams::new(vec!["node-7.prod.relega".to_owned()]).expect("san-only leaf");
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, "generic-workload");
        params.distinguished_name = dn;
        let leaf = params.signed_by(&leaf_key, &issuer).expect("sign leaf");
        let certs = [CertificateDer::from(leaf.der().to_vec())];
        assert_eq!(extract_verified_node_id(Some(&certs)).expect("san id"), 7);

        let sni = peer_server_name_for_node("node-{node_id}.prod.relega", 7).expect("sni");
        assert_eq!(sni.to_str(), "node-7.prod.relega");

        // Cert-manager CSI StatefulSet certificate (`relega-0.relega-prod.relega` -> node_id = 1, cluster = relega-prod).
        let csi_key = KeyPair::generate().expect("csi key");
        let mut csi_params = CertificateParams::new(vec![
            "relega-2.relega-prod.relega".to_owned(),
            "relega-2.relega-headless.default.svc.cluster.local".to_owned(),
        ])
        .expect("csi params");
        let mut csi_dn = DistinguishedName::new();
        csi_dn.push(DnType::CommonName, "relega-2.relega-prod.relega");
        csi_params.distinguished_name = csi_dn;
        let csi_leaf = csi_params.signed_by(&csi_key, &issuer).expect("sign csi");
        let csi_certs = [CertificateDer::from(csi_leaf.der().to_vec())];
        let csi_ident =
            super::extract_verified_peer_identity(Some(&csi_certs)).expect("csi identity");
        assert_eq!(csi_ident.node_id, 3);
        assert_eq!(csi_ident.cluster_id.as_deref(), Some("relega-prod"));

        let csi_sni = peer_server_name_for_node("relega-{pod_ordinal}.relega-prod.relega", 3)
            .expect("csi sni");
        assert_eq!(csi_sni.to_str(), "relega-2.relega-prod.relega");
    }
}
