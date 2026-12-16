//! Forges, such as GitHub: git in a workspace reaches one as its owner
//! through its node's [`proxy`], which puts the owner's credential in each
//! request; the guest never holds it. The node asks the front, which keeps
//! each person's [`links`]. The exchange is a contract: see
//! `docs/contracts.md`.

pub mod github;
pub mod https;
pub mod links;
pub mod proxy;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// The owner hasn't connected the forge, or the forge ended the link.
pub const NOT_CONNECTED: &str = "not connected";
/// The host isn't one of the fleet's forges.
pub const UNKNOWN_FORGE: &str = "unknown forge";
/// The node couldn't reach the front.
pub const NO_FRONT: &str = "no answer from the front";

/// The front's answer to a node: the owner's credential on a forge, and
/// where the forge is; or why there is none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ok: bool,
    /// What git sends.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub username: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password: String,
    /// When the password stops working; none for one that doesn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<Timestamp>,
    /// The forge's address, which the node sends the request on to.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
    /// With [`NOT_CONNECTED`]: the web UI's page that connects the forge.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub connect: String,
}

impl Answer {
    #[must_use]
    pub fn credential(url: &str, username: &str, password: &str, expires_at: Option<Timestamp>) -> Self {
        Answer {
            ok: true,
            url: url.into(),
            username: username.into(),
            password: password.into(),
            expires_at,
            ..Answer::default()
        }
    }

    pub fn error(reason: impl Into<String>) -> Self {
        Answer { error: reason.into(), ..Answer::default() }
    }

    #[must_use]
    pub fn not_connected(connect: &str) -> Self {
        Answer { error: NOT_CONNECTED.into(), connect: connect.into(), ..Answer::default() }
    }
}

/// A forge of the fleet: a GitHub App, as the front's settings have it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Forge {
    /// Its name, as people read it.
    pub name: String,
    /// Where people and git reach it, such as `https://github.com`.
    pub url: String,
    /// Its API, such as `https://api.github.com`.
    pub api_url: String,
    /// The App's client ID, and the file of its client secret, root's.
    pub client_id: String,
    pub client_secret_file: String,
    /// The App's slug, in the address that installs it.
    pub slug: String,
    /// Whether a person connects it before making a workspace or opening
    /// an app of one.
    #[serde(default)]
    pub required: bool,
}

impl Forge {
    /// The host git names it by: its address's host, and its port if it
    /// isn't the scheme's.
    #[must_use]
    pub fn host(&self) -> Option<String> {
        let url = url::Url::parse(&self.url).ok()?;
        let host = url.host_str()?;
        Some(match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        })
    }

    /// Where a person installs the App on their own account.
    #[must_use]
    pub fn install_url(&self) -> String {
        format!("{}/apps/{}/installations/new", self.url.trim_end_matches('/'), self.slug)
    }
}

/// The web UI's page that connects forges.
#[must_use]
pub fn page_url(scheme: &str, domain: &str) -> String {
    format!("{scheme}://{domain}/forges")
}

/// Where a forge sends a person back after they sign in: the same in the
/// authorization and the exchange of its code.
#[must_use]
pub fn callback_url(scheme: &str, domain: &str, id: &str) -> String {
    format!("{scheme}://{domain}/forges/{id}/callback")
}

/// Whether `id` may name a forge: in paths and file names.
#[must_use]
pub fn is_forge_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        let mut f = Forge { url: "https://github.com".into(), ..Forge::default() };
        assert_eq!(f.host().as_deref(), Some("github.com"));
        f.url = "http://forge.test:8080/".into();
        assert_eq!(f.host().as_deref(), Some("forge.test:8080"));
        f.url = "not a url".into();
        assert_eq!(f.host(), None);
    }

    #[test]
    fn answers_on_the_wire() {
        let at: Timestamp = "2026-12-16T22:04:05Z".parse().unwrap();
        let ok = serde_json::to_value(Answer::credential("https://github.com", "octocat", "ghu_x", Some(at))).unwrap();
        assert_eq!(
            ok,
            serde_json::json!({
                "ok": true,
                "url": "https://github.com",
                "username": "octocat",
                "password": "ghu_x",
                "expiresAt": "2026-12-16T22:04:05Z",
            })
        );
        let no = serde_json::to_value(Answer::not_connected("https://ws.test/forges")).unwrap();
        assert_eq!(no, serde_json::json!({"error": "not connected", "connect": "https://ws.test/forges"}));
    }

    #[test]
    fn forge_ids() {
        assert!(is_forge_id("github"));
        assert!(!is_forge_id("") && !is_forge_id("GitHub") && !is_forge_id("../x") && !is_forge_id("git-hub"));
    }
}
