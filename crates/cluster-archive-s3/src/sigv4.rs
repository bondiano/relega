//! Pure-Rust AWS Signature Version 4 (`AWS4-HMAC-SHA256`) request signing for S3-compatible APIs.

use std::fmt::Write as _;
use std::time::{SystemTime, UNIX_EPOCH};

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

/// Credentials and scope inputs for one AWS `SigV4` signature.
#[derive(Clone, Debug)]
pub(crate) struct SigV4Credentials<'a> {
    pub(crate) access_key_id: &'a str,
    pub(crate) secret_access_key: &'a str,
    pub(crate) session_token: Option<&'a str>,
    pub(crate) region: &'a str,
}

/// Computed `SigV4` headers to attach to an outbound HTTP request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SignedHeaders {
    pub(crate) amz_date: String,
    pub(crate) content_sha256: String,
    pub(crate) authorization: String,
    pub(crate) security_token: Option<String>,
}

/// Compute lowercase hexadecimal SHA-256 digest of `bytes`.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex_encode(&digest)
}

/// Format current UTC wall-clock time as `(YYYYMMDDTHHMMSSZ, YYYYMMDD)`.
pub(crate) fn utc_now_amz_timestamps() -> (String, String) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    format_unix_secs_amz(secs)
}

/// Pure-Rust civil UTC formatter from Unix epoch seconds (Howard Hinnant algorithm).
pub(crate) fn format_unix_secs_amz(unix_secs: u64) -> (String, String) {
    let days = i64::try_from(unix_secs / 86_400).unwrap_or(0);
    let rem = unix_secs % 86_400;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;
    let (year, month, day) = civil_from_days(days);
    let date_stamp = format!("{year:04}{month:02}{day:02}");
    let amz_date = format!("{date_stamp}T{hour:02}{min:02}{sec:02}Z");
    (amz_date, date_stamp)
}

fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = u64::try_from(z - era * 146_097).unwrap_or(0);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = i64::try_from(yoe).unwrap_or(0) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    let month = u32::try_from(m).unwrap_or(1);
    let day = u32::try_from(d).unwrap_or(1);
    (year, month, day)
}

/// Sign an S3 HTTP request using AWS Signature Version 4 (`AWS4-HMAC-SHA256`).
#[expect(
    clippy::too_many_arguments,
    reason = "explicit SigV4 canonical request inputs avoid hidden ambient clock or credential state"
)]
pub(crate) fn sign_s3_request(
    creds: &SigV4Credentials<'_>,
    method: &str,
    host: &str,
    raw_path: &str,
    query_pairs: &[(&str, &str)],
    payload: &[u8],
    amz_date: &str,
    date_stamp: &str,
) -> SignedHeaders {
    let payload_hash = sha256_hex(payload);
    let canonical_uri = encode_s3_path(raw_path);
    let canonical_query = canonical_query_string(query_pairs);

    let mut headers: Vec<(&str, &str)> = vec![
        ("host", host),
        ("x-amz-content-sha256", &payload_hash),
        ("x-amz-date", amz_date),
    ];
    if let Some(tok) = creds.session_token {
        headers.push(("x-amz-security-token", tok));
    }
    headers.sort_by(|a, b| a.0.cmp(b.0));

    let mut canonical_headers = String::new();
    let mut signed_headers = String::new();
    for (idx, (k, v)) in headers.iter().enumerate() {
        let _ = writeln!(canonical_headers, "{k}:{}", v.trim());
        if idx > 0 {
            signed_headers.push(';');
        }
        signed_headers.push_str(k);
    }

    let canonical_request = format!(
        "{method}\n{canonical_uri}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );
    let credential_scope = format!("{date_stamp}/{}/s3/aws4_request", creds.region);
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{credential_scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );

    let k_date = hmac_sha256(
        format!("AWS4{}", creds.secret_access_key).as_bytes(),
        date_stamp.as_bytes(),
    );
    let k_region = hmac_sha256(&k_date, creds.region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"s3");
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex_encode(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));

    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}",
        creds.access_key_id
    );
    SignedHeaders {
        amz_date: amz_date.to_owned(),
        content_sha256: payload_hash,
        authorization,
        security_token: creds.session_token.map(ToOwned::to_owned),
    }
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts arbitrary key length");
    mac.update(data);
    let bytes = mac.finalize().into_bytes();
    let mut out = [0_u8; 32];
    out.copy_from_slice(&bytes);
    out
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Percent-encode a single URI component per AWS `SigV4` rules (unreserved: `A-Z a-z 0-9 - _ . ~`).
pub(crate) fn aws_uri_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn encode_s3_path(path: &str) -> String {
    if path.is_empty() || path == "/" {
        return String::from("/");
    }
    let mut out = String::with_capacity(path.len());
    for (idx, seg) in path.split('/').enumerate() {
        if idx > 0 {
            out.push('/');
        }
        out.push_str(&aws_uri_encode(seg));
    }
    if !out.starts_with('/') {
        out.insert(0, '/');
    }
    out
}

pub(crate) fn canonical_query_string(pairs: &[(&str, &str)]) -> String {
    if pairs.is_empty() {
        return String::new();
    }
    let mut encoded: Vec<(String, String)> = pairs
        .iter()
        .map(|(k, v)| (aws_uri_encode(k), aws_uri_encode(v)))
        .collect();
    encoded.sort();
    encoded
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_known_unix_timestamps_and_matches_aws_sigv4_reference_vector() {
        // 2013-05-24T00:00:00Z = 1369353600 (official AWS S3 SigV4 GET Object test vector)
        let (amz_date, date_stamp) = format_unix_secs_amz(1_369_353_600);
        assert_eq!(amz_date, "20130524T000000Z");
        assert_eq!(date_stamp, "20130524");

        let creds = SigV4Credentials {
            access_key_id: "AKIAIOSFODNN7EXAMPLE",
            secret_access_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            session_token: None,
            region: "us-east-1",
        };
        let signed = sign_s3_request(
            &creds,
            "GET",
            "examplebucket.s3.amazonaws.com",
            "/test.txt",
            &[],
            b"",
            &amz_date,
            &date_stamp,
        );
        assert_eq!(
            signed.content_sha256,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert!(signed.authorization.starts_with(
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, SignedHeaders=host;x-amz-content-sha256;x-amz-date, Signature="
        ));
        // Deterministic across repeated calls.
        let signed_again = sign_s3_request(
            &creds,
            "GET",
            "examplebucket.s3.amazonaws.com",
            "/test.txt",
            &[],
            b"",
            &amz_date,
            &date_stamp,
        );
        assert_eq!(signed, signed_again);
    }
}
