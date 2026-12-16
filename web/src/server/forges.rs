//! The viewer's Git accounts: each forge of the fleet is connected by
//! signing in there. The UI sends the person to the forge with a state of
//! their own, and hands the code the forge sends back to the front's unit,
//! which exchanges it as root: the UI never holds a token.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Redirect, Response};
use leptos::prelude::ServerFnError;
use vmkit::hostutil;
use workbench::forge::callback_url;
use workbench::forge::github::{authorize_url, is_token};
use workbench::self_service::read_outcome_since;
use workbench_model::Viewer;
use workbench_model::forges::{ForgeRequest, ForgeRow, is_own_path};

use super::{AppState, lock, refuse, see_other, view};

/// How long a sign-in at a forge may take.
const SIGN_IN: Duration = Duration::from_secs(600);
/// The most sign-ins under way at once.
const MAX_SIGN_INS: usize = 1000;

/// A sign-in under way: whose, at which forge, where it comes back to, and
/// when it began.
struct SignIn {
    person: String,
    forge: String,
    back: String,
    at: Instant,
}

/// The sign-ins under way, by their state.
#[derive(Default)]
pub struct SignIns(Mutex<HashMap<String, SignIn>>);

impl SignIns {
    /// A state for `person` to sign in at `forge` with, and come back to
    /// `back`.
    fn start(&self, person: &str, forge: &str, back: &str) -> anyhow::Result<String> {
        let mut all = lock(&self.0);
        all.retain(|_, s| s.at.elapsed() < SIGN_IN);
        anyhow::ensure!(all.len() < MAX_SIGN_INS, "too many sign-ins under way");
        let state = super::connect::random_hex(16)?;
        let sign_in = SignIn { person: person.into(), forge: forge.into(), back: back.into(), at: Instant::now() };
        all.insert(state.clone(), sign_in);
        Ok(state)
    }

    /// Where `person`'s sign-in at `forge` comes back to, if `state` is
    /// one under way: once.
    fn finish(&self, state: &str, person: &str, forge: &str) -> Option<String> {
        let s = lock(&self.0).remove(state)?;
        (s.person == person && s.forge == forge && s.at.elapsed() < SIGN_IN).then_some(s.back)
    }
}

/// `GET /forges/<forge>/connect`: sends the viewer to sign in at the forge,
/// to come back to `?back=`, one of the UI's own paths, or Git accounts.
pub async fn connect(
    State(state): State<AppState>,
    axum::Extension(viewer): axum::Extension<Viewer>,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let settings = &state.backend.fleet().settings;
    let Some(forge) = settings.forges.get(&id) else { return Redirect::to("/forges").into_response() };
    let back = q.get("back").map(String::as_str).filter(|b| is_own_path(b)).unwrap_or("/forges");
    let sign_in = match state.forge_sign_ins.start(&viewer.name, &id, back) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{} connecting {id}: {e:#}", viewer.name);
            return Redirect::to(&format!("/forges?error=failed&forge={id}")).into_response();
        }
    };
    let back = callback_url(&settings.scheme, &settings.domain, &id);
    Redirect::to(&authorize_url(forge, &back, &sign_in)).into_response()
}

/// `GET /forges/<forge>/callback`: where the forge sends the viewer back,
/// with a code, or with none when they didn't allow it.
pub async fn callback(
    State(state): State<AppState>,
    axum::Extension(viewer): axum::Extension<Viewer>,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let back = |error: &str| Redirect::to(&format!("/forges?error={error}&forge={id}")).into_response();
    if !state.backend.fleet().settings.forges.contains_key(&id) {
        return Redirect::to("/forges").into_response();
    }
    let Some(sign_in) = q.get("state") else { return back("expired") };
    let Some(to) = state.forge_sign_ins.finish(sign_in, &viewer.name, &id) else { return back("expired") };
    let Some(code) = q.get("code").filter(|c| is_token(c)) else { return back("denied") };
    let req = ForgeRequest { forge: id.clone(), code: code.clone(), disconnect: false };
    match state.forge_request(&viewer.name, &req).await {
        Ok(()) => Redirect::to(&to).into_response(),
        Err(e) => {
            eprintln!("{} connecting {id}: {e:#}", viewer.name);
            back("failed")
        }
    }
}

impl AppState {
    /// The fleet's forges, and as whom `person` connected each.
    #[must_use]
    pub fn forge_rows(&self, person: &str) -> Vec<ForgeRow> {
        let fleet = self.backend.fleet();
        let (links, now) = (fleet.links(), jiff::Timestamp::now());
        fleet
            .settings
            .forges
            .iter()
            .map(|(id, f)| {
                let account = links.account(id, person);
                ForgeRow {
                    id: id.clone(),
                    name: f.name.clone(),
                    since: account.as_ref().map(|a| view::when(a.connected_at, now)).unwrap_or_default(),
                    login: account.map(|a| a.login),
                    install: f.install_url(),
                    required: f.required,
                }
            })
            .collect()
    }

    /// The forges `person` connects before making a workspace or opening
    /// an app of one, and hasn't.
    #[must_use]
    pub fn missing_forges(&self, person: &str) -> Vec<ForgeRow> {
        self.forge_rows(person).into_iter().filter(|f| f.required && f.login.is_none()).collect()
    }

    /// Why `person` may not make a workspace or open an app yet: the
    /// forges to connect first.
    pub(crate) fn forges_first(&self, person: &str) -> Option<String> {
        let missing = self.missing_forges(person);
        let names: Vec<_> = missing.iter().map(|f| f.name.as_str()).collect();
        (!names.is_empty()).then(|| format!("Connect {} first, in Git accounts.", names.join(" and ")))
    }

    /// The `disconnect-forge` server function: unlinks the viewer from a
    /// forge, and comes back to their Git accounts.
    pub async fn disconnect_forge_action(&self, viewer: &Viewer, forge: &str) -> Result<(), ServerFnError> {
        if !self.backend.fleet().settings.forges.contains_key(forge) {
            return Err(refuse("No such forge.", axum::http::StatusCode::NOT_FOUND));
        }
        let req = ForgeRequest { forge: forge.to_owned(), disconnect: true, ..ForgeRequest::default() };
        self.forge_request(&viewer.name, &req)
            .await
            .map_err(|e| refuse(&format!("{e:#}"), axum::http::StatusCode::BAD_GATEWAY))?;
        see_other("/forges");
        Ok(())
    }

    /// Asks the front's unit, as root, for what `req` says for `person`,
    /// and waits for how it went.
    async fn forge_request(&self, person: &str, req: &ForgeRequest) -> anyhow::Result<()> {
        let paths = self.backend.fleet().paths();
        let (request, outcome) = (paths.forge_request(person), paths.forge_outcome(person));
        let since = std::time::SystemTime::now();
        std::fs::create_dir_all(request.parent().unwrap_or(&paths.dir()))?;
        hostutil::atomic_write(&request, &serde_json::to_vec(req)?, 0o640)?;
        let ran = self.backend.run_unit(&format!("workbench-forge@{person}.service")).await;
        match read_outcome_since(&outcome, since) {
            Some(o) if o.ok => Ok(()),
            Some(o) => anyhow::bail!("{}", o.error),
            None => Err(ran.err().unwrap_or_else(|| anyhow::anyhow!("the host said nothing of it"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sign_in_is_its_person_s_once() {
        let s = SignIns::default();
        let state = s.start("alice", "github", "/new").unwrap();
        assert_eq!(s.finish(&state, "bob", "github"), None, "not bob's");
        let state = s.start("alice", "github", "/new").unwrap();
        assert_eq!(s.finish(&state, "alice", "gitlab"), None, "not at another forge");
        let state = s.start("alice", "github", "/new").unwrap();
        assert_eq!(s.finish(&state, "alice", "github").as_deref(), Some("/new"));
        assert_eq!(s.finish(&state, "alice", "github"), None, "once");
        assert_eq!(s.finish("made-up", "alice", "github"), None);
    }
}
