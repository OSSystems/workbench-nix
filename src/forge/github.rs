//! A GitHub App's side of a person's link: the exchange of the code they
//! bring back from signing in, the refresh of their tokens, their login,
//! and the revocation of a token.

use anyhow::{Context, bail};
use axum::http::Method;
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use vmkit::hostutil;

use super::Forge;
use super::https::{self, basic, form};

/// A person's tokens, and when each ends; none ends when the App's tokens
/// don't expire.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tokens {
    pub access_token: String,
    pub expires_at: Option<Timestamp>,
    pub refresh_token: Option<String>,
    pub refresh_expires_at: Option<Timestamp>,
}

/// Why there are no tokens.
#[derive(Debug)]
pub enum Failure {
    /// GitHub refused: the code or the refresh token is no good.
    Refused(String),
    /// GitHub couldn't be reached, or answered what isn't a token.
    Unreachable(anyhow::Error),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Refused(why) => write!(f, "GitHub refused: {why}"),
            Failure::Unreachable(e) => write!(f, "GitHub didn't answer: {e:#}"),
        }
    }
}

/// The App, with its client secret.
pub struct App<'a> {
    forge: &'a Forge,
    secret: String,
}

/// The token endpoint's answer: tokens, or why not.
#[derive(Debug, Default, Deserialize)]
struct TokenAnswer {
    #[serde(default)]
    access_token: String,
    #[serde(default)]
    expires_in: Option<i64>,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    refresh_token_expires_in: Option<i64>,
    #[serde(default)]
    error: String,
    #[serde(default)]
    error_description: String,
}

/// The most of a secret file read.
const MAX_SECRET: u64 = 4096;

impl<'a> App<'a> {
    /// The App, with its client secret from its file.
    pub fn new(forge: &'a Forge) -> anyhow::Result<Self> {
        let raw = hostutil::read_bounded(&forge.client_secret_file, MAX_SECRET)
            .with_context(|| format!("the client secret, {}", forge.client_secret_file))?;
        let secret = String::from_utf8(raw).context("the client secret")?.trim().to_owned();
        if secret.is_empty() {
            bail!("the client secret, {}, is empty", forge.client_secret_file);
        }
        Ok(App { forge, secret })
    }

    /// The person's tokens for the code GitHub gave them, back from
    /// `redirect_uri`.
    pub async fn exchange(&self, code: &str, redirect_uri: &str, now: Timestamp) -> Result<Tokens, Failure> {
        self.token(&[("code", code), ("redirect_uri", redirect_uri)], now).await
    }

    /// New tokens for a refresh token, which works once.
    pub async fn refresh(&self, refresh_token: &str, now: Timestamp) -> Result<Tokens, Failure> {
        self.token(&[("grant_type", "refresh_token"), ("refresh_token", refresh_token)], now).await
    }

    async fn token(&self, fields: &[(&str, &str)], now: Timestamp) -> Result<Tokens, Failure> {
        let mut all = vec![("client_id", self.forge.client_id.as_str()), ("client_secret", self.secret.as_str())];
        all.extend_from_slice(fields);
        let url = format!("{}/login/oauth/access_token", self.forge.url.trim_end_matches('/'));
        let headers = [("accept", "application/json"), ("content-type", "application/x-www-form-urlencoded")];
        let answer = https::send(Method::POST, &url, &headers, form(&all)).await.map_err(Failure::Unreachable)?;
        let t: TokenAnswer = answer.json().map_err(Failure::Unreachable)?;
        if !t.error.is_empty() {
            let why = if t.error_description.is_empty() { t.error } else { t.error_description };
            return Err(Failure::Refused(why));
        }
        if !answer.is_success() || !is_token(&t.access_token) || !t.refresh_token.as_deref().is_none_or(is_token) {
            return Err(Failure::Unreachable(anyhow::anyhow!("an answer without a token ({})", answer.status)));
        }
        let after = |secs: Option<i64>| secs.and_then(|s| now.checked_add(SignedDuration::from_secs(s)).ok());
        Ok(Tokens {
            access_token: t.access_token,
            expires_at: after(t.expires_in),
            refresh_token: t.refresh_token,
            refresh_expires_at: after(t.refresh_token_expires_in),
        })
    }

    /// The login of the person a token is for.
    pub async fn login(&self, access_token: &str) -> anyhow::Result<String> {
        #[derive(Deserialize)]
        struct User {
            login: String,
        }
        let url = format!("{}/user", self.forge.api_url.trim_end_matches('/'));
        let bearer = format!("Bearer {access_token}");
        let answer = https::send(Method::GET, &url, &api_headers(&bearer), vec![]).await?;
        if !answer.is_success() {
            bail!("GitHub answered {} for the user", answer.status);
        }
        let user: User = answer.json()?;
        if !is_token(&user.login) {
            bail!("GitHub named no login");
        }
        Ok(user.login)
    }

    /// Revokes one token. The person's other tokens, such as another
    /// front's, keep working.
    pub async fn revoke(&self, access_token: &str) -> anyhow::Result<()> {
        let url = format!("{}/applications/{}/token", self.forge.api_url.trim_end_matches('/'), self.forge.client_id);
        let auth = basic(&self.forge.client_id, &self.secret);
        let body = serde_json::to_vec(&serde_json::json!({ "access_token": access_token }))?;
        let mut headers = api_headers(&auth);
        headers.push(("content-type", "application/json"));
        let answer = https::send(Method::DELETE, &url, &headers, body).await?;
        if !answer.is_success() && answer.status != 404 {
            bail!("GitHub answered {} to the revocation", answer.status);
        }
        Ok(())
    }
}

/// Where a person signs in to give the App their consent, and comes back
/// to `redirect_uri` with a code and `state`.
#[must_use]
pub fn authorize_url(forge: &Forge, redirect_uri: &str, state: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("client_id", &forge.client_id)
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("state", state)
        .finish();
    format!("{}/login/oauth/authorize?{query}", forge.url.trim_end_matches('/'))
}

fn api_headers(authorization: &str) -> Vec<(&'static str, &str)> {
    vec![
        ("accept", "application/vnd.github+json"),
        ("x-github-api-version", "2022-11-28"),
        ("authorization", authorization),
    ]
}

/// A token or a login: one word of visible ASCII, as git's credential
/// lines and HTTP headers carry it.
#[must_use]
pub fn is_token(s: &str) -> bool {
    !s.is_empty() && s.len() <= 1024 && s.bytes().all(|b| b.is_ascii_graphic())
}

#[cfg(test)]
pub(crate) mod fake {
    //! A GitHub that gives out tokens for one code at a time, and for each
    //! refresh token once, as the real one does, on `127.0.0.1`.

    use std::sync::{Arc, Mutex};

    use axum::Json;
    use axum::extract::{Form, State};
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::{delete, get, post};

    use super::super::Forge;

    #[derive(Debug, Default)]
    pub struct Fake {
        /// The code a person brings back.
        pub code: String,
        /// The refresh tokens that work: one for each front a person
        /// connected.
        pub refreshes: Vec<String>,
        /// How many tokens it gave.
        pub issued: u32,
        /// The tokens revoked.
        pub revoked: Vec<String>,
        /// Whether its tokens expire.
        pub expiring: bool,
    }

    pub type Shared = Arc<Mutex<Fake>>;

    /// Runs it; the forge's settings, with its secret in `dir`.
    pub async fn start(dir: &std::path::Path) -> (Forge, Shared) {
        let shared: Shared = Arc::new(Mutex::new(Fake { code: "the-code".into(), expiring: true, ..Fake::default() }));
        let app = axum::Router::new()
            .route("/login/oauth/access_token", post(token))
            .route("/api/user", get(user))
            .route("/api/applications/{client}/token", delete(revoke))
            .with_state(shared.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await });
        let secret = dir.join("client-secret");
        std::fs::write(&secret, "s3cret\n").unwrap();
        let forge = Forge {
            name: "GitHub".into(),
            url: format!("http://{addr}"),
            api_url: format!("http://{addr}/api"),
            client_id: "Iv1.app".into(),
            client_secret_file: secret.display().to_string(),
            slug: "workbench-test".into(),
            required: true,
        };
        (forge, shared)
    }

    async fn token(State(s): State<Shared>, Form(f): Form<Vec<(String, String)>>) -> Json<serde_json::Value> {
        let get = |k: &str| f.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap_or_default();
        let mut s = s.lock().unwrap();
        if get("client_id") != "Iv1.app" || get("client_secret") != "s3cret" {
            return Json(serde_json::json!({"error": "incorrect_client_credentials"}));
        }
        let good = if get("grant_type") == "refresh_token" {
            let spent = s.refreshes.iter().position(|r| *r == get("refresh_token"));
            spent.map(|i| s.refreshes.remove(i)).is_some()
        } else {
            !s.code.is_empty() && get("code") == s.code && get("redirect_uri").ends_with("/forges/github/callback")
        };
        if !good {
            return Json(serde_json::json!({"error": "bad_verification_code", "error_description": "no good"}));
        }
        s.code.clear();
        s.issued += 1;
        let n = s.issued;
        if !s.expiring {
            return Json(serde_json::json!({"access_token": format!("gho_{n}"), "token_type": "bearer"}));
        }
        let refresh = format!("ghr_{n}");
        s.refreshes.push(refresh.clone());
        Json(serde_json::json!({
            "access_token": format!("ghu_{n}"),
            "expires_in": 28800,
            "refresh_token": refresh,
            "refresh_token_expires_in": 15_897_600,
            "token_type": "bearer",
        }))
    }

    async fn user(headers: HeaderMap) -> Result<Json<serde_json::Value>, StatusCode> {
        let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or_default();
        if auth.starts_with("Bearer gh") {
            Ok(Json(serde_json::json!({"login": "octocat", "id": 1})))
        } else {
            Err(StatusCode::UNAUTHORIZED)
        }
    }

    async fn revoke(State(s): State<Shared>, headers: HeaderMap, body: String) -> StatusCode {
        let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or_default();
        if auth != super::basic("Iv1.app", "s3cret") {
            return StatusCode::UNAUTHORIZED;
        }
        let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
        s.lock().unwrap().revoked.push(v["access_token"].as_str().unwrap_or_default().to_owned());
        StatusCode::NO_CONTENT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn exchange_refresh_login_revoke() {
        let dir = tempfile::tempdir().unwrap();
        let (forge, fake) = fake::start(dir.path()).await;
        let app = App::new(&forge).unwrap();
        let now: Timestamp = "2026-12-16T12:00:00Z".parse().unwrap();
        let cb = "https://ws.test/forges/github/callback";

        assert!(matches!(app.exchange("wrong", cb, now).await, Err(Failure::Refused(why)) if why == "no good"));
        let t = app.exchange("the-code", cb, now).await.unwrap();
        assert_eq!(t.access_token, "ghu_1");
        assert_eq!(t.expires_at, Some("2026-12-16T20:00:00Z".parse().unwrap()));
        assert_eq!(t.refresh_token.as_deref(), Some("ghr_1"));
        assert!(matches!(app.exchange("the-code", cb, now).await, Err(Failure::Refused(_))), "a code works once");

        let t2 = app.refresh("ghr_1", now).await.unwrap();
        assert_eq!((t2.access_token.as_str(), t2.refresh_token.as_deref()), ("ghu_2", Some("ghr_2")));
        assert!(matches!(app.refresh("ghr_1", now).await, Err(Failure::Refused(_))), "a refresh token works once");

        assert_eq!(app.login("ghu_2").await.unwrap(), "octocat");
        app.revoke("ghu_2").await.unwrap();
        assert_eq!(fake.lock().unwrap().revoked, ["ghu_2"]);

        let wrong = Forge { client_secret_file: dir.path().join("none").display().to_string(), ..forge.clone() };
        assert!(App::new(&wrong).is_err());
        let gone = Forge { url: "http://127.0.0.1:9".into(), ..forge };
        assert!(matches!(App::new(&gone).unwrap().refresh("x", now).await, Err(Failure::Unreachable(_))));
    }

    #[test]
    fn where_people_sign_in() {
        let f = Forge { url: "https://github.com/".into(), client_id: "Iv1.app".into(), ..Forge::default() };
        assert_eq!(
            authorize_url(&f, "https://ws.test/forges/github/callback", "s1"),
            "https://github.com/login/oauth/authorize?client_id=Iv1.app&redirect_uri=https%3A%2F%2Fws.test%2Fforges%2Fgithub%2Fcallback&state=s1"
        );
    }

    #[test]
    fn tokens() {
        assert!(is_token("ghu_abc"));
        assert!(!is_token("") && !is_token("a b") && !is_token("a\nb"));
    }
}
