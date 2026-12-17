//! The front's record of each person's link to each forge, in
//! `<stateDir>/forges/<forge>/`: `<person>.json`, root's, holds their
//! tokens; `<person>.account.json`, which the web UI reads, who they are
//! there and since when. A lock per person orders the refreshes, since a
//! refresh token works once.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow, ensure};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use vmkit::hostutil;
use workbench_model::forges::Account;
use workbench_model::is_user_name;

use super::github::{App, Failure, Tokens};
use super::{Answer, Forge, is_forge_id};

/// How long before its end an access token is refreshed.
const MARGIN: SignedDuration = SignedDuration::from_mins(5);
/// The largest link read.
const MAX_LINK: u64 = 64 << 10;

/// A person's link to a forge: their login there and their tokens.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Link {
    login: String,
    access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_at: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refresh_expires_at: Option<Timestamp>,
    connected_at: Timestamp,
}

impl Link {
    fn take(&mut self, t: Tokens) {
        self.access_token = t.access_token;
        self.expires_at = t.expires_at;
        self.refresh_token = t.refresh_token;
        self.refresh_expires_at = t.refresh_expires_at;
    }

    /// Whether its access token works past `now` and the margin.
    fn fresh(&self, now: Timestamp) -> bool {
        self.expires_at.is_none_or(|end| now.checked_add(MARGIN).is_ok_and(|soon| end > soon))
    }
}

/// Every person's links, under `<stateDir>/forges`.
#[derive(Debug, Clone)]
pub struct Links {
    root: PathBuf,
}

impl Links {
    #[must_use]
    pub fn new(state_dir: &Path) -> Self {
        Links { root: state_dir.join("forges") }
    }

    fn path(&self, id: &str, person: &str, suffix: &str) -> anyhow::Result<PathBuf> {
        ensure!(is_forge_id(id), "invalid forge {id:?}");
        ensure!(is_user_name(person), "invalid user name {person:?}");
        Ok(self.root.join(id).join(format!("{person}{suffix}")))
    }

    /// Who `person` is on forge `id`, and since when; none until they
    /// connect it.
    #[must_use]
    pub fn account(&self, id: &str, person: &str) -> Option<Account> {
        let raw = hostutil::read_bounded(self.path(id, person, ".account.json").ok()?, MAX_LINK).ok()?;
        serde_json::from_slice(&raw).ok()
    }

    fn read(&self, id: &str, person: &str) -> anyhow::Result<Option<Link>> {
        let path = self.path(id, person, ".json")?;
        match hostutil::read_bounded(&path, MAX_LINK) {
            Ok(raw) => Ok(Some(serde_json::from_slice(&raw).with_context(|| path.display().to_string())?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).context(path.display().to_string()),
        }
    }

    fn write(&self, id: &str, person: &str, link: &Link) -> anyhow::Result<()> {
        let path = self.path(id, person, ".json")?;
        fs::create_dir_all(path.parent().context("forge directory")?)?;
        hostutil::atomic_write(&path, &serde_json::to_vec(link)?, 0o600)?;
        let account = Account { login: link.login.clone(), connected_at: link.connected_at };
        hostutil::atomic_write(self.path(id, person, ".account.json")?, &serde_json::to_vec(&account)?, 0o644)?;
        Ok(())
    }

    fn remove(&self, id: &str, person: &str) -> anyhow::Result<()> {
        for suffix in [".account.json", ".json"] {
            match fs::remove_file(self.path(id, person, suffix)?) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        Ok(())
    }

    /// The person's lock on their link, for as long as it is held.
    async fn lock(&self, id: &str, person: &str) -> anyhow::Result<nix::fcntl::Flock<fs::File>> {
        let path = self.path(id, person, ".lock")?;
        tokio::task::spawn_blocking(move || crate::self_service::lock_file(&path)).await?
    }

    /// The person's credential on forge `id`, its access token refreshed
    /// when it ends within 5 minutes; or why there is none, with `connect`,
    /// the page that connects it, when they must connect it again.
    pub async fn credential(&self, forge: &Forge, id: &str, person: &str, connect: &str, now: Timestamp) -> Answer {
        match self.credential_or_error(forge, id, person, connect, now).await {
            Ok(answer) => answer,
            Err(e) => {
                eprintln!("{person}'s credential on {id}: {e:#}");
                Answer::error(format!("{e:#}"))
            }
        }
    }

    async fn credential_or_error(
        &self,
        forge: &Forge,
        id: &str,
        person: &str,
        connect: &str,
        now: Timestamp,
    ) -> anyhow::Result<Answer> {
        let _held = self.lock(id, person).await?;
        let Some(mut link) = self.read(id, person)? else { return Ok(Answer::not_connected(connect)) };
        if !link.fresh(now) {
            let refresh = link.refresh_token.clone().filter(|_| link.refresh_expires_at.is_none_or(|end| end > now));
            let Some(refresh) = refresh else {
                eprintln!("{person}'s link to {id} ended");
                self.remove(id, person)?;
                return Ok(Answer::not_connected(connect));
            };
            match App::new(forge)?.refresh(&refresh, now).await {
                Ok(t) => {
                    link.take(t);
                    self.write(id, person, &link)?;
                }
                Err(Failure::Refused(why)) => {
                    eprintln!("{} refused {person}'s refresh token: {why}", forge.name);
                    self.remove(id, person)?;
                    return Ok(Answer::not_connected(connect));
                }
                Err(e @ Failure::Unreachable(_)) => return Ok(Answer::error(e.to_string())),
            }
        }
        Ok(Answer::credential(&forge.url, &link.login, &link.access_token, link.expires_at))
    }

    /// Links `person` to forge `id` with the code it gave them, back from
    /// `redirect_uri`: who they are there.
    pub async fn connect(
        &self,
        forge: &Forge,
        id: &str,
        person: &str,
        code: &str,
        redirect_uri: &str,
        now: Timestamp,
    ) -> anyhow::Result<Account> {
        let app = App::new(forge)?;
        let tokens = app.exchange(code, redirect_uri, now).await.map_err(|f| anyhow!("{f}"))?;
        let login = app.login(&tokens.access_token).await?;
        let _held = self.lock(id, person).await?;
        let replaced = self.read(id, person).ok().flatten();
        let mut link = Link { login, connected_at: now, ..Link::default() };
        link.take(tokens);
        self.write(id, person, &link)?;
        // The tokens of another account of theirs go.
        if let Some(old) = replaced.filter(|old| old.login != link.login)
            && let Err(e) = revoke(&app, &old, now).await
        {
            eprintln!("revoking {person}'s tokens as {} on {id}: {e:#}", old.login);
        }
        Ok(Account { login: link.login, connected_at: now })
    }

    /// Unlinks `person` from forge `id`, and revokes the tokens this front
    /// held for them. Their tokens on other fronts keep working.
    pub async fn disconnect(&self, forge: &Forge, id: &str, person: &str, now: Timestamp) -> anyhow::Result<()> {
        let _held = self.lock(id, person).await?;
        let Some(link) = self.read(id, person)? else { return Ok(()) };
        self.remove(id, person)?;
        if let Err(e) = revoke(&App::new(forge)?, &link, now).await {
            eprintln!("revoking {person}'s tokens on {id}: {e:#}");
        }
        Ok(())
    }
}

/// Revokes the tokens `link` holds and no other: its access token, and the
/// one its refresh token is spent on, which ends that refresh token.
async fn revoke(app: &App<'_>, link: &Link, now: Timestamp) -> anyhow::Result<()> {
    let access =
        if link.expires_at.is_none_or(|end| end > now) { app.revoke(&link.access_token).await } else { Ok(()) };
    if let Some(refresh) = &link.refresh_token
        && link.refresh_expires_at.is_none_or(|end| end > now)
    {
        match app.refresh(refresh, now).await {
            Ok(spent) => app.revoke(&spent.access_token).await?,
            // It no longer works.
            Err(Failure::Refused(_)) => {}
            Err(e @ Failure::Unreachable(_)) => return Err(anyhow!("{e}")),
        }
    }
    access
}

#[cfg(test)]
mod tests {
    use super::super::github::fake;
    use super::*;

    #[tokio::test]
    async fn connect_refresh_disconnect() {
        let dir = tempfile::tempdir().unwrap();
        let (forge, fake) = fake::start(dir.path()).await;
        let links = Links::new(dir.path());
        let now: Timestamp = "2026-12-16T12:00:00Z".parse().unwrap();
        let cb = "https://ws.test/forges/github/callback";
        let page = "https://ws.test/forges";

        assert_eq!(links.credential(&forge, "github", "alice", page, now).await, Answer::not_connected(page));
        assert!(links.connect(&forge, "github", "alice", "wrong", cb, now).await.is_err());
        let account = links.connect(&forge, "github", "alice", "the-code", cb, now).await.unwrap();
        assert_eq!(account, Account { login: "octocat".into(), connected_at: now });
        assert_eq!(links.account("github", "alice"), Some(account));
        assert_eq!(links.account("github", "bob"), None);
        let mode = |p: &str| {
            use std::os::unix::fs::PermissionsExt as _;
            fs::metadata(dir.path().join("forges/github").join(p)).unwrap().permissions().mode() & 0o777
        };
        assert_eq!((mode("alice.json"), mode("alice.account.json")), (0o600, 0o644));

        let first = Answer::credential(&forge.url, "octocat", "ghu_1", Some("2026-12-16T20:00:00Z".parse().unwrap()));
        assert_eq!(links.credential(&forge, "github", "alice", page, now).await, first);
        // Within 5 minutes of its end, a new token, and a new refresh token.
        let later: Timestamp = "2026-12-16T19:56:00Z".parse().unwrap();
        let second = links.credential(&forge, "github", "alice", page, later).await;
        assert_eq!(
            (second.password.as_str(), second.expires_at),
            ("ghu_2", Some("2026-12-17T03:56:00Z".parse().unwrap()))
        );
        assert_eq!(links.credential(&forge, "github", "alice", page, later).await, second, "kept");

        // GitHub down: no credential, and the link stays.
        let gone = Forge { url: "http://127.0.0.1:9".into(), ..forge.clone() };
        let much_later: Timestamp = "2026-12-17T03:55:00Z".parse().unwrap();
        let down = links.credential(&gone, "github", "alice", page, much_later).await;
        assert!(down.error.starts_with("GitHub didn't answer") && down.connect.is_empty(), "{down:?}");
        assert!(links.account("github", "alice").is_some());

        // A refresh token GitHub no longer takes ends the link.
        fake.lock().unwrap().refreshes.clear();
        assert_eq!(links.credential(&forge, "github", "alice", page, much_later).await, Answer::not_connected(page));
        assert_eq!(links.account("github", "alice"), None);

        fake.lock().unwrap().code = "the-code".into();
        links.connect(&forge, "github", "alice", "the-code", cb, now).await.unwrap();
        links.disconnect(&forge, "github", "alice", now).await.unwrap();
        assert_eq!(links.account("github", "alice"), None);
        // Its access token, and the one its refresh token was spent on.
        assert_eq!(fake.lock().unwrap().revoked, ["ghu_3", "ghu_4"]);
        links.disconnect(&forge, "github", "alice", now).await.unwrap();
        assert!(links.connect(&forge, "../x", "alice", "c", cb, now).await.is_err());
    }

    #[tokio::test]
    async fn disconnect_spares_other_fronts() {
        let dir = tempfile::tempdir().unwrap();
        let (forge, fake) = fake::start(dir.path()).await;
        let (here, there) = (Links::new(&dir.path().join("here")), Links::new(&dir.path().join("there")));
        let now: Timestamp = "2026-12-16T12:00:00Z".parse().unwrap();
        let (cb, page) = ("https://ws.test/forges/github/callback", "https://ws.test/forges");
        here.connect(&forge, "github", "alice", "the-code", cb, now).await.unwrap();
        fake.lock().unwrap().code = "the-code".into();
        there.connect(&forge, "github", "alice", "the-code", cb, now).await.unwrap();

        here.disconnect(&forge, "github", "alice", now).await.unwrap();
        assert_eq!(fake.lock().unwrap().revoked, ["ghu_1", "ghu_3"]);
        // The other front's refresh token still works.
        let later: Timestamp = "2026-12-16T19:56:00Z".parse().unwrap();
        assert_eq!(
            there.credential(&forge, "github", "alice", page, later).await,
            Answer::credential(&forge.url, "octocat", "ghu_4", Some("2026-12-17T03:56:00Z".parse().unwrap()))
        );
    }

    #[tokio::test]
    async fn tokens_that_dont_expire() {
        let dir = tempfile::tempdir().unwrap();
        let (forge, fake) = fake::start(dir.path()).await;
        fake.lock().unwrap().expiring = false;
        let links = Links::new(dir.path());
        let now: Timestamp = "2026-12-16T12:00:00Z".parse().unwrap();
        links
            .connect(&forge, "github", "bob", "the-code", "https://ws.test/forges/github/callback", now)
            .await
            .unwrap();
        let years: Timestamp = "2030-01-01T00:00:00Z".parse().unwrap();
        let a = links.credential(&forge, "github", "bob", "https://ws.test/forges", years).await;
        assert_eq!(a, Answer::credential(&forge.url, "octocat", "gho_1", None));
    }
}
