//! Mutual TLS 1.3 configuration and peer certificate node-identity extraction.

use std::fmt;
use std::str;
use std::sync::Arc;

use relega_cluster::NodeId;
use rustls::crypto::aws_lc_rs;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::server::WebPkiClientVerifier;
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use thiserror::Error;

/// Errors building or validating mutual TLS peer configurations.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum TlsError {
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
#[derive(Clone)]
pub struct NodeTlsMaterial {
    /// Trusted cluster CA certificate (DER).
    pub ca_cert_der: Vec<u8>,
    /// Node leaf certificate signed by `ca_cert_der` (DER).
    pub node_cert_der: Vec<u8>,
    /// PKCS#8 private key for `node_cert_der` (DER).
    pub node_key_der: Vec<u8>,
    /// DNS name verified during TLS handshake (for example `"localhost"` or `"node-1.cluster.relega"`).
    pub server_dns_name: String,
}

impl fmt::Debug for NodeTlsMaterial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeTlsMaterial")
            .field("server_dns_name", &self.server_dns_name)
            .finish_non_exhaustive()
    }
}

/// Build a mutual-TLS [`ServerConfig`] requiring client certificates signed by the cluster CA.
pub fn build_server_config(material: &NodeTlsMaterial) -> Result<Arc<ServerConfig>, TlsError> {
    let provider = Arc::new(aws_lc_rs::default_provider());
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(material.ca_cert_der.clone()))
        .map_err(|e| TlsError::InvalidCa(e.to_string()))?;
    let verifier =
        WebPkiClientVerifier::builder_with_provider(Arc::new(roots), Arc::clone(&provider))
            .build()
            .map_err(|e| TlsError::Rustls(e.to_string()))?;
    let key = PrivateKeyDer::try_from(material.node_key_der.clone())
        .map_err(|e| TlsError::Rustls(e.to_string()))?;
    let cfg = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| TlsError::Rustls(e.to_string()))?
        .with_client_cert_verifier(verifier)
        .with_single_cert(
            vec![CertificateDer::from(material.node_cert_der.clone())],
            key,
        )
        .map_err(|e| TlsError::Rustls(e.to_string()))?;
    Ok(Arc::new(cfg))
}

/// Build a mutual-TLS [`ClientConfig`] presenting the node's own client certificate and verifying
/// peer server certificates against the cluster CA.
pub fn build_client_config(material: &NodeTlsMaterial) -> Result<Arc<ClientConfig>, TlsError> {
    let provider = Arc::new(aws_lc_rs::default_provider());
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(material.ca_cert_der.clone()))
        .map_err(|e| TlsError::InvalidCa(e.to_string()))?;
    let key = PrivateKeyDer::try_from(material.node_key_der.clone())
        .map_err(|e| TlsError::Rustls(e.to_string()))?;
    let cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| TlsError::Rustls(e.to_string()))?
        .with_root_certificates(roots)
        .with_client_auth_cert(
            vec![CertificateDer::from(material.node_cert_der.clone())],
            key,
        )
        .map_err(|e| TlsError::Rustls(e.to_string()))?;
    Ok(Arc::new(cfg))
}

/// Construct the TLS SNI [`ServerName`] for a peer node.
pub fn peer_server_name(dns: &str) -> Result<ServerName<'static>, TlsError> {
    ServerName::try_from(dns.to_owned()).map_err(|e| TlsError::Rustls(e.to_string()))
}

/// Extract the verified `NodeId` embedded in a peer X.509 certificate (`relega-node-<id>`).
///
/// The leaf certificate has already been cryptographically verified by `rustls`
/// against the trusted cluster CA before this function runs.
pub fn extract_verified_node_id(
    peer_certs: Option<&[CertificateDer<'_>]>,
) -> Result<NodeId, TlsError> {
    let Some(certs) = peer_certs else {
        return Err(TlsError::UnauthenticatedPeer);
    };
    let Some(leaf) = certs.first() else {
        return Err(TlsError::UnauthenticatedPeer);
    };
    parse_node_id_from_der(leaf.as_ref()).ok_or(TlsError::UnauthenticatedPeer)
}

fn parse_node_id_from_der(der: &[u8]) -> Option<NodeId> {
    const MARKER: &[u8] = b"relega-node-";
    let pos = der.windows(MARKER.len()).position(|w| w == MARKER)?;
    let rest = &der[pos + MARKER.len()..];
    let digits_len = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    if digits_len == 0 || rest.get(digits_len) != Some(&b'.') {
        return None;
    }
    let text = str::from_utf8(&rest[..digits_len]).ok()?;
    text.parse::<NodeId>().ok()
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
    fn extracts_exact_node_id_without_asn1_tag_bleed() {
        let pki = make_unit_pki("unit", &[1, 2, 3, 42]);
        for (&id, material) in &pki {
            let _ = build_server_config(material).expect("server tls");
            let _ = build_client_config(material).expect("client tls");
            let certs = [CertificateDer::from(material.node_cert_der.clone())];
            assert_eq!(extract_verified_node_id(Some(&certs)).expect("node id"), id);
        }
    }
}
