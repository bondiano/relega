//! Shared mTLS PKI fixture helper for `relega-cluster-net` integration tests.

use std::collections::BTreeMap;

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
};
use relega_cluster::NodeId;
use relega_cluster_net::NodeTlsMaterial;

pub(crate) fn generate_cluster_pki(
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
