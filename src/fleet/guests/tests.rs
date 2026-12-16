//! The proxy against a fake front and a fake forge on `127.0.0.1`.

use axum::extract::Request as Req;
use axum::http::{HeaderMap, header};
use axum::routing::{get, post};
use tower::ServiceExt as _;

use super::*;

/// A front that answers what it is set to, and counts what it is asked.
#[derive(Default)]
struct Fake {
    answer: Mutex<Option<Result<Answer, CallError>>>,
    asked: Mutex<u32>,
}

impl Fake {
    fn answers(&self, a: Result<Answer, CallError>) {
        *self.answer.lock().unwrap() = Some(a);
    }

    fn asked(&self) -> u32 {
        *self.asked.lock().unwrap()
    }
}

impl Front for Fake {
    fn credential<'a>(&'a self, name: &'a str, _host: &'a str) -> BoxFuture<'a, Result<Answer, CallError>> {
        assert_eq!(name, "alice-dev", "the socket names the workspace");
        *self.asked.lock().unwrap() += 1;
        let a = self.answer.lock().unwrap().clone().unwrap_or_else(|| Ok(Answer::error("nothing set")));
        Box::pin(async move { a })
    }
}

/// A forge whose git takes one token, for `octocat`; its address and that
/// token.
async fn forge() -> (String, Arc<Mutex<String>>) {
    let token = Arc::new(Mutex::new("ghu_1".to_owned()));
    let takes = token.clone();
    let authorized = move |h: &HeaderMap| {
        let want = https::basic("octocat", &takes.lock().unwrap());
        h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) == Some(want.as_str())
    };
    let (refs, pack) = (authorized.clone(), authorized);
    let app = axum::Router::new()
        .route(
            "/acme/app.git/info/refs",
            get(move |h: HeaderMap, req: Req| async move {
                if !refs(&h) {
                    return (StatusCode::UNAUTHORIZED, String::new());
                }
                (StatusCode::OK, format!("refs {}", req.uri().query().unwrap_or_default()))
            }),
        )
        .route(
            "/acme/app.git/git-upload-pack",
            post(move |h: HeaderMap, body: axum::body::Bytes| async move {
                if !pack(&h) {
                    return (StatusCode::UNAUTHORIZED, String::new());
                }
                (StatusCode::OK, format!("{} bytes", body.len()))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    (url, token)
}

async fn send(app: &Router, req: Request) -> (StatusCode, HeaderMap, String) {
    let resp = app.clone().oneshot(req).await.unwrap();
    let (parts, body) = resp.into_parts();
    let body = axum::body::to_bytes(body, 1 << 20).await.unwrap();
    (parts.status, parts.headers, String::from_utf8_lossy(&body).into_owned())
}

fn refs(host: &str) -> Request {
    Request::get(format!("/{host}/acme/app.git/info/refs?service=git-upload-pack")).body(Body::empty()).unwrap()
}

fn later(hours: i64) -> Option<Timestamp> {
    Timestamp::now().checked_add(SignedDuration::from_hours(hours)).ok()
}

#[tokio::test]
async fn git_reaches_the_forge_as_the_owner() {
    let (url, token) = forge().await;
    let host = url.trim_start_matches("http://").to_owned();
    let front = Arc::new(Fake::default());
    let app = router("alice-dev", Credentials::new(front.clone()));

    front.answers(Ok(Answer::not_connected("https://ws.test/forges")));
    let (status, _, body) = send(&app, refs(&host)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, format!("{host} isn't connected. Connect it at https://ws.test/forges\n"));

    front.answers(Ok(Answer::credential(&url, "octocat", "ghu_1", later(8))));
    let (status, _, body) = send(&app, refs(&host)).await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "refs service=git-upload-pack"));
    let pack = Request::post(format!("/{host}/acme/app.git/git-upload-pack"))
        .header(header::CONTENT_TYPE, "application/x-git-upload-pack-request")
        .body(Body::from(vec![b'0'; 300_000]))
        .unwrap();
    let (status, _, body) = send(&app, pack).await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "300000 bytes"), "the body goes on whole");
    assert_eq!(front.asked(), 2, "the credential is kept");

    // The front away: the kept credential goes on.
    front.answers(Err(CallError::Unreachable("down".into())));
    assert_eq!(send(&app, refs(&host)).await.0, StatusCode::OK);

    // The forge refuses the kept token: the front's of now, once more.
    *token.lock().unwrap() = "ghu_2".into();
    front.answers(Ok(Answer::credential(&url, "octocat", "ghu_2", later(8))));
    assert_eq!(send(&app, refs(&host)).await.0, StatusCode::OK);

    let other = Request::get(format!("/{host}/user")).body(Body::empty()).unwrap();
    let (status, _, body) = send(&app, other).await;
    assert_eq!((status, body.as_str()), (StatusCode::FORBIDDEN, "not a repository's path\n"));
}

#[tokio::test]
async fn a_credential_ending_soon_is_asked_for_again() {
    let front = Arc::new(Fake::default());
    let credentials = Credentials::new(front.clone());
    let now = Timestamp::now();
    let soon = now.checked_add(SignedDuration::from_mins(3)).ok();
    front.answers(Ok(Answer::credential("https://github.com", "octocat", "ghu_1", soon)));
    assert!(credentials.get("alice-dev", "github.com", now).await.ok);
    assert!(credentials.get("alice-dev", "github.com", now).await.ok);
    assert_eq!(front.asked(), 2, "within 5 minutes of its end");
    // Until it ends, a front away leaves it.
    front.answers(Err(CallError::Unreachable("down".into())));
    assert_eq!(credentials.get("alice-dev", "github.com", now).await.password, "ghu_1");
    let after = now.checked_add(SignedDuration::from_mins(4)).unwrap();
    assert_eq!(credentials.get("alice-dev", "github.com", after).await.error, forge::NO_FRONT);
    // A front that refuses ends it.
    front.answers(Err(CallError::Refused { status: 403, error: "alice-dev is on node b, not a".into() }));
    assert_eq!(credentials.get("alice-dev", "github.com", now).await.error, "alice-dev is on node b, not a");
    front.answers(Err(CallError::Unreachable("down".into())));
    assert_eq!(credentials.get("alice-dev", "github.com", now).await.error, forge::NO_FRONT);
}
