//! What the web UI shows of a person's links to the fleet's forges, such
//! as GitHub, which git in their workspaces signs in with.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// Who a person is on a forge, and since when: what the front writes for
/// the web UI next to the link itself, which is root's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub login: String,
    pub connected_at: Timestamp,
}

/// What the web UI asks the front's unit for a person: to connect a forge,
/// with the code the forge gave them, or to disconnect it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeRequest {
    pub forge: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub code: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disconnect: bool,
}

/// A forge of the fleet, as the viewer's Git accounts page lists it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgeRow {
    /// Its id, in its addresses: `/forges/<id>/connect`.
    pub id: String,
    pub name: String,
    /// The viewer's login on it, and since when, as the server says it;
    /// none until they connect it.
    pub login: Option<String>,
    pub since: String,
    /// Where they install the fleet's App on their own account, for their
    /// own repositories.
    pub install: String,
    /// Whether they connect it before making a workspace or opening an
    /// app of one.
    #[serde(default)]
    pub required: bool,
}

/// Where a person connects forge `id`, and comes back to `back`, one of
/// the UI's own paths.
#[must_use]
pub fn connect_path(id: &str, back: &str) -> String {
    format!("/forges/{id}/connect?back={back}")
}

/// Whether `back` is one of the UI's own paths: where a forge's sign-in
/// may send a person back to.
#[must_use]
pub fn is_own_path(back: &str) -> bool {
    back.starts_with('/')
        && !back.starts_with("//")
        && back.len() <= 256
        && back.bytes().all(|b| b.is_ascii_graphic() && b != b'\\')
}

/// Why connecting a forge failed, as the page says it after the forge
/// sends the person back.
#[must_use]
pub fn connect_error(code: &str, forge: &str) -> Option<String> {
    Some(match code {
        "expired" => "That sign-in expired. Connect again.".to_owned(),
        "denied" => format!("{forge} wasn't connected."),
        "failed" => format!("{forge} didn't connect. Try again."),
        _ => return None,
    })
}
