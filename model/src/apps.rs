//! Apps: what runs in a workspace and is opened from outside it, in a
//! browser at an address of its own, or from a terminal for an app with
//! no address. A workspace has none, one or several, and none is its main
//! one.
//!
//! A VM keeps what it booted with for as long as it runs. The host's config
//! says what the next start boots, a [`Boot`]; the record the last start
//! left says what the VM runs, another. Their difference, [`changes`], is
//! everything that waits for a restart, and the only place that is decided:
//! an app added or removed, a newer version, newer packages. What the UI
//! shows of an app, its [`Stage`] and whether it opens, follows from it.

use serde::{Deserialize, Serialize};

/// The longest app id.
const MAX_ID: usize = 16;

/// Whether `id` names an app: a lowercase letter, then lowercase letters
/// and digits, at most 16. No dash, so `<workspace>--<app>` reads one way.
#[must_use]
pub fn is_app_id(id: &str) -> bool {
    let b = id.as_bytes();
    (1..=MAX_ID).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// An app's address: the workspace's, with `--<id>` after its name, so
/// `https://alice.ws.example` and `t3code` give
/// `https://alice--t3code.ws.example`. Every app is an origin of its own.
#[must_use]
pub fn app_url(ws_url: &str, id: &str) -> String {
    let (scheme, rest) = ws_url.split_once("://").unwrap_or(("https", ws_url));
    match rest.split_once('.') {
        Some((name, domain)) => format!("{scheme}://{name}--{id}.{domain}"),
        None => format!("{scheme}://{rest}--{id}"),
    }
}

/// An app as the host offers it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppInfo {
    pub id: String,
    /// What people call it.
    pub name: String,
    /// It has no address: it is reached from a terminal, not a browser.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub terminal: bool,
    /// A new workspace has it unless someone says otherwise.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
}

/// What a VM boots: the workspace's packages, which its agent comes with,
/// and its apps, each at a version.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Boot {
    /// The packages' bundle.
    pub packages: String,
    pub apps: Vec<BootApp>,
}

/// One app a VM boots.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BootApp {
    pub id: String,
    pub name: String,
    /// The port it listens on in the guest; none for an app without an
    /// address, which is reached from a terminal.
    #[serde(default)]
    pub port: Option<u16>,
    /// Its bundle: a new one is a new version.
    pub bundle: String,
    /// Its `serve` starts what it runs and ends, rather than serving until
    /// it is stopped.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub oneshot: bool,
    /// How people reach it from a terminal: see [`App::connect`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connect: Vec<String>,
}

impl Boot {
    #[must_use]
    pub fn app(&self, id: &str) -> Option<&BootApp> {
        self.apps.iter().find(|a| a.id == id)
    }
}

/// One thing the next start changes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Change {
    /// The app comes with it.
    AppAdded { app: String },
    /// The app goes.
    AppRemoved { app: String },
    /// A newer version of the app comes.
    AppUpdated { app: String },
    /// Newer packages come. A newer agent, the host's, comes with every
    /// start too, but changes nothing anyone sees.
    Packages,
}

impl Change {
    /// The app it is about, if any.
    #[must_use]
    pub fn app(&self) -> Option<&str> {
        match self {
            Change::AppAdded { app } | Change::AppRemoved { app } | Change::AppUpdated { app } => Some(app),
            Change::Packages => None,
        }
    }
}

/// What starting `next` changes in a VM that runs `running`: the apps of
/// `next` that come or are updated, in its order, then those that go, then
/// the packages. Nothing when no VM runs: the next start boots `next`
/// whatever it is.
#[must_use]
pub fn changes(running: Option<&Boot>, next: &Boot) -> Vec<Change> {
    let Some(running) = running else { return vec![] };
    let mut out = Vec::new();
    for app in &next.apps {
        match running.app(&app.id) {
            None => out.push(Change::AppAdded { app: app.id.clone() }),
            Some(r) if r.bundle != app.bundle || r.port != app.port || r.oneshot != app.oneshot => {
                out.push(Change::AppUpdated { app: app.id.clone() });
            }
            Some(_) => {}
        }
    }
    for app in &running.apps {
        if next.app(&app.id).is_none() {
            out.push(Change::AppRemoved { app: app.id.clone() });
        }
    }
    if running.packages != next.packages {
        out.push(Change::Packages);
    }
    out
}

/// Where an app stands between the VM that runs and the next start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    /// The next start keeps it as it is; so is every app of a VM that
    /// doesn't run.
    Ready,
    /// The next start brings it; the VM that runs doesn't have it.
    Coming,
    /// It runs until the next start, which leaves it out.
    Going,
    /// It runs, and the next start brings a newer version.
    Updating,
}

impl Stage {
    /// The stage `changes` give the app `id`.
    #[must_use]
    pub fn of(id: &str, changes: &[Change]) -> Self {
        changes
            .iter()
            .find_map(|c| match c {
                Change::AppAdded { app } if app == id => Some(Stage::Coming),
                Change::AppRemoved { app } if app == id => Some(Stage::Going),
                Change::AppUpdated { app } if app == id => Some(Stage::Updating),
                _ => None,
            })
            .unwrap_or(Stage::Ready)
    }

    /// Whether the VM that runs has the app.
    #[must_use]
    pub fn runs(self) -> bool {
        self != Stage::Coming
    }
}

/// One app of a workspace, as people see it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct App {
    pub id: String,
    pub name: String,
    /// Where it is opened; none for an app without an address, which is
    /// reached from a terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The guest makes links that sign a browser in to it; known while
    /// the agent answers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open_link: bool,
    /// For an app without an address: how people reach it from a terminal
    /// of a computer set up for it, one step each, with `@host@` for the
    /// workspace's address, `@name@` for its name, and commands between
    /// backticks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connect: Vec<String>,
    /// Its desktop app, which a one-time link pairs, by name: the front
    /// says, from its settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop: Option<String>,
}

/// A step of [`App::connect`] for a workspace at `host`, in pieces: text,
/// then a command, then text, and so on. A backtick never closed starts
/// no command: it, and what follows it, is text.
#[must_use]
pub fn connect_step(step: &str, host: &str) -> Vec<(bool, String)> {
    let name = host.split('.').next().unwrap_or(host);
    let step = step.replace("@host@", host).replace("@name@", name);
    let mut pieces: Vec<&str> = step.split('`').collect();
    let unclosed = if pieces.len().is_multiple_of(2) { pieces.pop().map(|s| format!("`{s}")) } else { None };
    let mut parts: Vec<(bool, String)> = pieces
        .into_iter()
        .enumerate()
        .filter(|(_, s)| !s.is_empty())
        .map(|(i, s)| (i % 2 == 1, s.to_owned()))
        .collect();
    if let Some(rest) = unclosed {
        match parts.last_mut() {
            Some((false, text)) => text.push_str(&rest),
            _ => parts.push((false, rest)),
        }
    }
    parts
}

/// A step of [`connect_step`]'s pieces as a box to copy from: the text
/// before its command, and the command, when nothing but punctuation
/// follows it. Any other step reads best as it is.
#[must_use]
pub fn copyable_step(parts: &[(bool, String)]) -> Option<(String, String)> {
    let at = parts.iter().position(|(code, _)| *code)?;
    let punctuation = |(code, s): &(bool, String)| !code && s.trim().chars().all(|c| c.is_ascii_punctuation());
    if !parts[at + 1..].iter().all(punctuation) {
        return None;
    }
    let lead = parts[..at].iter().map(|(_, s)| s.as_str()).collect::<String>();
    Some((lead.trim().to_owned(), parts[at].1.clone()))
}

/// Why an app of a workspace doesn't open now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OpenBlocker {
    /// The workspace has no such app.
    Unknown,
    Stopped,
    /// The VM, or its agent, isn't up yet.
    Starting,
    /// It comes with the next start.
    Coming,
    /// It has no address: it is reached from a terminal.
    NoAddress,
}

/// A one-time link to open an app on another device, and its QR code: one
/// SVG path of unit squares on a grid of `size`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceLink {
    pub link: String,
    pub size: u32,
    pub qr: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, bundle: &str) -> BootApp {
        BootApp {
            id: id.into(),
            name: id.to_uppercase(),
            port: Some(3773),
            bundle: bundle.into(),
            ..BootApp::default()
        }
    }

    fn boot(packages: &str, apps: &[BootApp]) -> Boot {
        Boot { packages: packages.into(), apps: apps.to_vec() }
    }

    #[test]
    fn ids_and_addresses() {
        for ok in ["t3code", "a", "herdr2", &"a".repeat(16)] {
            assert!(is_app_id(ok), "{ok}");
        }
        for bad in ["", "T3", "t3-code", "2fa", "a.b", &"a".repeat(17)] {
            assert!(!is_app_id(bad), "{bad}");
        }
        assert_eq!(app_url("https://alice.ws.test", "t3code"), "https://alice--t3code.ws.test");
        assert_eq!(app_url("http://alice-dev.wb.example.com", "x"), "http://alice-dev--x.wb.example.com");
    }

    #[test]
    fn what_the_next_start_changes() {
        let t3 = app("t3code", "/nix/store/a-t3code");
        let next = boot("/nix/store/p1", std::slice::from_ref(&t3));
        assert!(changes(None, &next).is_empty(), "no VM runs: nothing waits");
        assert!(changes(Some(&next), &next).is_empty(), "the VM runs what the config says");
        let bare = boot("/nix/store/p1", &[]);
        assert_eq!(changes(Some(&bare), &next), [Change::AppAdded { app: "t3code".into() }]);
        assert_eq!(changes(Some(&next), &bare), [Change::AppRemoved { app: "t3code".into() }]);
        let newer = boot("/nix/store/p2", &[app("t3code", "/nix/store/b-t3code"), app("herdr", "/nix/store/h")]);
        assert_eq!(
            changes(Some(&next), &newer),
            [Change::AppUpdated { app: "t3code".into() }, Change::AppAdded { app: "herdr".into() }, Change::Packages]
        );
        let moved = boot("/nix/store/p1", &[BootApp { port: Some(8080), ..t3.clone() }]);
        assert_eq!(changes(Some(&next), &moved), [Change::AppUpdated { app: "t3code".into() }], "a new port too");
        let oneshot = boot("/nix/store/p1", &[BootApp { oneshot: true, ..t3.clone() }]);
        assert_eq!(changes(Some(&next), &oneshot), [Change::AppUpdated { app: "t3code".into() }], "another kind");
        let unaddressed = boot("/nix/store/p1", &[BootApp { port: None, ..t3 }]);
        assert_eq!(
            changes(Some(&next), &unaddressed),
            [Change::AppUpdated { app: "t3code".into() }],
            "and none at all"
        );
    }

    /// An app without an address has no port in the config, and none in
    /// what a VM booted with; one with a port reads as before.
    #[test]
    fn apps_without_an_address() {
        let herdr: BootApp =
            serde_json::from_str(r#"{"id":"herdr","name":"Herdr","port":null,"bundle":"/b"}"#).unwrap();
        assert_eq!(herdr.port, None);
        let old: BootApp = serde_json::from_str(r#"{"id":"t3code","name":"T3","port":3773,"bundle":"/b"}"#).unwrap();
        assert_eq!(old.port, Some(3773));
        let app = App { id: "herdr".into(), name: "Herdr".into(), ..App::default() };
        assert_eq!(serde_json::to_string(&app).unwrap(), r#"{"id":"herdr","name":"Herdr"}"#);
        assert_eq!(
            connect_step("In Herdr app, Add machine with `@host@`.", "alice.ws.test"),
            [(false, "In Herdr app, Add machine with ".into()), (true, "alice.ws.test".into()), (false, ".".into())]
        );
        assert_eq!(connect_step("`ssh @host@`", "a.ws.test"), [(true, "ssh a.ws.test".into())]);
        assert_eq!(connect_step("`hc run --on @name@ x`", "a-b.ws.test"), [(true, "hc run --on a-b x".into())]);
        assert_eq!(connect_step("Run `hc ls", "a.ws.test"), [(false, "Run `hc ls".into())], "never closed");
        assert_eq!(
            connect_step("`ssh @host@` or `hc", "a.ws.test"),
            [(true, "ssh a.ws.test".into()), (false, " or `hc".into())]
        );
        assert_eq!(connect_step("`hc", "a.ws.test"), [(false, "`hc".into())]);

        let copyable = |step: &str| copyable_step(&connect_step(step, "a.ws.test"));
        assert_eq!(
            copyable("In Herdr app: Add machine, with `@host@`."),
            Some(("In Herdr app: Add machine, with".into(), "a.ws.test".into()))
        );
        assert_eq!(copyable("`ssh @host@`"), Some((String::new(), "ssh a.ws.test".into())));
        assert_eq!(copyable("Or `hc machine add @host@`, then `hc run --on @name@ x`."), None);
        assert_eq!(copyable("Run `x` as root."), None);
        assert_eq!(copyable("Ask an admin."), None);
        assert_eq!(copyable("Run `hc ls"), None, "nothing to copy that the step never closed");
    }

    #[test]
    fn stages() {
        let c = [
            Change::AppAdded { app: "a".into() },
            Change::AppRemoved { app: "r".into() },
            Change::AppUpdated { app: "u".into() },
            Change::Packages,
        ];
        assert_eq!(
            ["a", "r", "u", "kept"].map(|id| Stage::of(id, &c)),
            [Stage::Coming, Stage::Going, Stage::Updating, Stage::Ready]
        );
        assert!(!Stage::Coming.runs() && Stage::Going.runs());
    }

    /// Changes are in the status JSON the UI and `workbench status --json`
    /// give.
    #[test]
    fn change_json() {
        let c = [Change::AppAdded { app: "t3code".into() }, Change::Packages];
        assert_eq!(serde_json::to_string(&c).unwrap(), r#"[{"kind":"appAdded","app":"t3code"},{"kind":"packages"}]"#);
    }
}
