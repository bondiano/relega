//! Scheduled upstream Telegram Bot API update checker.
//!
//! Normal workspace builds and tests never touch the network. Running
//! `cargo relega api-watch` compares the local pinned `codegen/telegram/api.json`
//! against Telegram's official changelog and `PaulSonOfLars/telegram-bot-api-spec`,
//! distinguishing upstream spec-provider lag from transport/parse errors.

use std::fs;
use std::path::Path;
use std::process::Command;

use miette::{IntoDiagnostic, Result, WrapErr, bail};
use serde::Deserialize;

const CHANGELOG_URL: &str = "https://core.telegram.org/bots/api-changelog";
const UPSTREAM_SPEC_URL: &str =
    "https://raw.githubusercontent.com/PaulSonOfLars/telegram-bot-api-spec/main/api.json";

#[derive(Deserialize)]
struct SpecVersion {
    version: String,
}

/// Classification of the upstream Bot API state relative to the pinned local snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WatchStatus {
    /// Local snapshot, upstream spec provider, and Telegram changelog agree.
    UpToDate { version: String },
    /// Telegram announced a newer Bot API version, but the spec provider has not caught up yet.
    SpecProviderLagging {
        local: String,
        changelog: String,
        upstream_spec: String,
    },
    /// The upstream spec provider already published a newer version ready to vendor.
    UpdateAvailable {
        local: String,
        changelog: String,
        upstream_spec: String,
    },
    /// Fetching or parsing one of the upstream sources failed.
    FetchError {
        source: &'static str,
        detail: String,
    },
}

pub(super) fn run(repo_root: &Path) -> Result<()> {
    let local_bytes = fs::read(repo_root.join("codegen/telegram/api.json"))
        .into_diagnostic()
        .wrap_err("failed to read local codegen/telegram/api.json")?;
    let local: SpecVersion = serde_json::from_slice(&local_bytes)
        .into_diagnostic()
        .wrap_err("failed to parse local codegen/telegram/api.json")?;

    let changelog_result = fetch_url(CHANGELOG_URL).and_then(|html| {
        extract_latest_changelog_version(&html)
            .ok_or_else(|| "could not find a `Bot API X.Y` heading in changelog HTML".to_owned())
    });
    let spec_result = fetch_url(UPSTREAM_SPEC_URL).and_then(|json| {
        serde_json::from_str::<SpecVersion>(&json)
            .map(|s| s.version)
            .map_err(|e| format!("invalid upstream spec JSON: {e}"))
    });

    let status = classify(&local.version, changelog_result, spec_result);
    match status {
        WatchStatus::UpToDate { version } => {
            println!("up to date: {version}");
            Ok(())
        }
        WatchStatus::SpecProviderLagging {
            local,
            changelog,
            upstream_spec,
        } => {
            println!(
                "spec provider lagging: local={local}, upstream_spec={upstream_spec}, telegram_changelog={changelog}"
            );
            Ok(())
        }
        WatchStatus::UpdateAvailable {
            local,
            changelog,
            upstream_spec,
        } => {
            println!(
                "Bot API update available: local={local}, upstream_spec={upstream_spec}, telegram_changelog={changelog}"
            );
            Ok(())
        }
        WatchStatus::FetchError { source, detail } => {
            bail!("upstream check failed for {source}: {detail}");
        }
    }
}

fn fetch_url(url: &str) -> Result<String, String> {
    let output = Command::new("curl")
        .args(["-fsSL", "--max-time", "20", url])
        .output()
        .map_err(|e| format!("failed to execute curl: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "curl exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    String::from_utf8(output.stdout).map_err(|e| format!("non-UTF-8 response: {e}"))
}

pub(crate) fn classify(
    local: &str,
    changelog: Result<String, String>,
    upstream_spec: Result<String, String>,
) -> WatchStatus {
    let changelog = match changelog {
        Ok(version) => version,
        Err(detail) => {
            return WatchStatus::FetchError {
                source: "telegram-changelog",
                detail,
            };
        }
    };
    let upstream_spec = match upstream_spec {
        Ok(version) => version,
        Err(detail) => {
            return WatchStatus::FetchError {
                source: "telegram-bot-api-spec",
                detail,
            };
        }
    };
    let Some(local_v) = parse_version(local) else {
        return WatchStatus::FetchError {
            source: "local-spec",
            detail: format!("unparseable local version `{local}`"),
        };
    };
    let Some(changelog_v) = parse_version(&changelog) else {
        return WatchStatus::FetchError {
            source: "telegram-changelog",
            detail: format!("unparseable changelog version `{changelog}`"),
        };
    };
    let Some(upstream_v) = parse_version(&upstream_spec) else {
        return WatchStatus::FetchError {
            source: "telegram-bot-api-spec",
            detail: format!("unparseable upstream spec version `{upstream_spec}`"),
        };
    };

    if upstream_v > local_v {
        WatchStatus::UpdateAvailable {
            local: local.to_owned(),
            changelog,
            upstream_spec,
        }
    } else if changelog_v > upstream_v {
        WatchStatus::SpecProviderLagging {
            local: local.to_owned(),
            changelog,
            upstream_spec,
        }
    } else {
        WatchStatus::UpToDate {
            version: local.to_owned(),
        }
    }
}

pub(crate) fn parse_version(raw: &str) -> Option<(u32, u32)> {
    let trimmed = raw.trim().strip_prefix("Bot API ").unwrap_or(raw.trim());
    let (major, minor) = trimmed.split_once('.')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

pub(crate) fn extract_latest_changelog_version(html: &str) -> Option<String> {
    let mut best: Option<(u32, u32)> = None;
    let bytes = html.as_bytes();
    let needle = b"Bot API ";
    let mut i = 0;
    while i + needle.len() < bytes.len() {
        if &bytes[i..i + needle.len()] == needle {
            let start = i + needle.len();
            let rest = &html[start..];
            let token_len = rest
                .bytes()
                .take_while(|b| b.is_ascii_digit() || *b == b'.')
                .count();
            if token_len > 0 {
                let token = rest[..token_len].trim_end_matches('.');
                if let Some(parsed) = parse_version(token) {
                    best = Some(best.map_or(parsed, |prev| prev.max(parsed)));
                }
            }
            i = start + token_len;
        } else {
            i += 1;
        }
    }
    best.map(|(major, minor)| format!("Bot API {major}.{minor}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn extracts_highest_version_from_changelog_html() {
        let html = r"
            <h4>November 22, 2026</h4>
            <p><strong>Bot API 10.5</strong></p>
            <h4>November 9, 2026</h4>
            <p><strong>Bot API 10.4</strong></p>
        ";
        assert_eq!(
            extract_latest_changelog_version(html),
            Some("Bot API 10.5".to_owned())
        );
    }

    #[test]
    fn distinguishes_up_to_date_provider_lag_available_update_and_fetch_errors() {
        assert_eq!(
            classify(
                "Bot API 10.5",
                Ok("Bot API 10.5".to_owned()),
                Ok("Bot API 10.5".to_owned()),
            ),
            WatchStatus::UpToDate {
                version: "Bot API 10.5".to_owned(),
            }
        );

        assert_eq!(
            classify(
                "Bot API 10.5",
                Ok("Bot API 10.6".to_owned()),
                Ok("Bot API 10.5".to_owned()),
            ),
            WatchStatus::SpecProviderLagging {
                local: "Bot API 10.5".to_owned(),
                changelog: "Bot API 10.6".to_owned(),
                upstream_spec: "Bot API 10.5".to_owned(),
            }
        );

        assert_eq!(
            classify(
                "Bot API 10.4",
                Ok("Bot API 10.5".to_owned()),
                Ok("Bot API 10.5".to_owned()),
            ),
            WatchStatus::UpdateAvailable {
                local: "Bot API 10.4".to_owned(),
                changelog: "Bot API 10.5".to_owned(),
                upstream_spec: "Bot API 10.5".to_owned(),
            }
        );

        assert!(matches!(
            classify(
                "Bot API 10.5",
                Err("timeout".to_owned()),
                Ok("Bot API 10.5".to_owned()),
            ),
            WatchStatus::FetchError {
                source: "telegram-changelog",
                ..
            }
        ));
        assert!(matches!(
            classify(
                "Bot API 10.5",
                Ok("Bot API 10.5".to_owned()),
                Err("HTTP 503".to_owned()),
            ),
            WatchStatus::FetchError {
                source: "telegram-bot-api-spec",
                ..
            }
        ));
    }
}
