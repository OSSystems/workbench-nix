//! What the node's proxy does with a guest's request for git, on its VM's
//! host port. The path names the forge by host, then a repository's git
//! endpoint: `/github.com/acme/app.git/info/refs?service=git-upload-pack`.
//! The request goes on to the forge with the owner's credential, and the
//! answer comes back, both as streams. Anything but git's endpoints is
//! refused, so the credential reaches nothing else.

use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, Method, Request, Response, StatusCode, header};

use super::https::basic;

/// The request headers that go on to the forge.
const FORWARDED: [&str; 7] =
    ["accept", "accept-encoding", "content-encoding", "content-length", "content-type", "git-protocol", "user-agent"];
/// The answer's headers that don't come back: the connection's own.
const HOP_BY_HOP: [&str; 8] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// Where a request goes: the forge's host, as git names it, and the path
/// on it, if the request is one of git's.
pub fn route(method: &Method, path: &str, query: Option<&str>) -> Result<(String, String), &'static str> {
    let rest = path.strip_prefix('/').ok_or("not a path")?;
    let (host, rest) = rest.split_once('/').ok_or("no repository")?;
    let host_ok =
        !host.is_empty() && host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'));
    if !host_ok {
        return Err("not a forge's host");
    }
    let segments: Vec<&str> = rest.split('/').collect();
    if segments.iter().any(|s| s.is_empty() || *s == "." || *s == "..") || segments.len() < 3 {
        return Err("not a repository's path");
    }
    let service = query.and_then(|q| q.strip_prefix("service="));
    let git = match (method, segments.as_slice()) {
        (&Method::GET, [.., "info", "refs"]) => matches!(service, Some("git-upload-pack" | "git-receive-pack")),
        (&Method::POST, [.., "git-upload-pack" | "git-receive-pack"]) => query.is_none(),
        (&Method::GET | &Method::POST, _) => segments.windows(2).any(|w| w == ["info", "lfs"]),
        _ => false,
    };
    if !git {
        return Err("not one of git's requests");
    }
    Ok((host.to_owned(), format!("/{rest}")))
}

/// The request to send on to the forge at `base`: the path on it, the
/// headers git's request may carry on, and the credential.
pub fn upstream(
    base: &url::Url,
    path: &str,
    query: Option<&str>,
    req: Request<Body>,
    username: &str,
    password: &str,
) -> anyhow::Result<Request<Body>> {
    let (parts, body) = req.into_parts();
    let prefix = base.path().trim_end_matches('/');
    let uri = match query {
        Some(q) => format!("{prefix}{path}?{q}"),
        None => format!("{prefix}{path}"),
    };
    let authority = match base.port() {
        Some(p) => format!("{}:{p}", base.host_str().unwrap_or_default()),
        None => base.host_str().unwrap_or_default().to_owned(),
    };
    let mut out = Request::builder().method(parts.method).uri(uri);
    for name in FORWARDED {
        for value in parts.headers.get_all(name) {
            out = out.header(name, value);
        }
    }
    let out =
        out.header(header::HOST, authority).header(header::AUTHORIZATION, basic(username, password)).body(body)?;
    Ok(out)
}

/// The forge's answer, to give back: without the connection's own headers,
/// and with a redirect on the forge sent back through the proxy.
pub fn downstream<B>(base: &url::Url, host: &str, resp: Response<B>) -> Response<Body>
where
    B: axum::body::HttpBody<Data = axum::body::Bytes> + Send + 'static,
    B::Error: Into<axum::BoxError>,
{
    let (mut parts, body) = resp.into_parts();
    strip(&mut parts.headers);
    let origin = base.as_str().trim_end_matches('/');
    if let Some(to) = parts.headers.get(header::LOCATION).and_then(|v| v.to_str().ok())
        && let Some(rest) = to.strip_prefix(origin)
        && let Ok(v) = HeaderValue::from_str(&format!("/{host}{rest}"))
    {
        parts.headers.insert(header::LOCATION, v);
    }
    Response::from_parts(parts, Body::new(body))
}

fn strip(headers: &mut HeaderMap) {
    for name in HOP_BY_HOP {
        headers.remove(name);
    }
}

/// A refusal, which git shows as `remote: <why>`.
#[must_use]
pub fn refusal(status: StatusCode, why: &str) -> Response<Body> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(format!("{why}\n")))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_git_s_requests() {
        let get = |p: &str, q: Option<&str>| route(&Method::GET, p, q);
        let post = |p: &str, q: Option<&str>| route(&Method::POST, p, q);
        let refs = get("/github.com/acme/app.git/info/refs", Some("service=git-upload-pack"));
        assert_eq!(refs, Ok(("github.com".into(), "/acme/app.git/info/refs".into())));
        assert!(get("/github.com/acme/app/info/refs", Some("service=git-receive-pack")).is_ok(), "without .git");
        assert!(post("/github.com/acme/app.git/git-upload-pack", None).is_ok());
        assert!(post("/github.com/acme/app.git/git-receive-pack", None).is_ok());
        assert!(post("/github.com/acme/app.git/info/lfs/objects/batch", None).is_ok());
        assert!(post("/forge.test:8080/acme/app.git/git-upload-pack", None).is_ok());
        for (method, path, query) in [
            (Method::GET, "/github.com/acme/app.git/info/refs", None),
            (Method::GET, "/github.com/acme/app.git/info/refs", Some("service=other")),
            (Method::GET, "/api.github.com/user", None),
            (Method::GET, "/github.com/acme/app.git/git-upload-pack", None),
            (Method::POST, "/github.com/acme/app.git/git-upload-pack", Some("x=1")),
            (Method::DELETE, "/github.com/acme/app.git/git-receive-pack", None),
            (Method::GET, "/github.com/acme/../../user/info/refs", Some("service=git-upload-pack")),
            (Method::GET, "/github.com//app.git/info/refs", Some("service=git-upload-pack")),
            (Method::GET, "/evil host/acme/app.git/info/refs", Some("service=git-upload-pack")),
            (Method::GET, "/github.com/info/refs", Some("service=git-upload-pack")),
        ] {
            assert!(route(&method, path, query).is_err(), "{method} {path} {query:?}");
        }
    }

    #[test]
    fn on_to_the_forge_and_back() {
        let base = url::Url::parse("https://github.com").unwrap();
        let req = Request::post("/github.com/acme/app.git/git-upload-pack")
            .header("content-type", "application/x-git-upload-pack-request")
            .header("git-protocol", "version=2")
            .header("authorization", "Basic from-the-guest")
            .header("cookie", "a=b")
            .body(Body::empty())
            .unwrap();
        let out = upstream(&base, "/acme/app.git/git-upload-pack", None, req, "octocat", "ghu_x").unwrap();
        assert_eq!(out.uri(), "/acme/app.git/git-upload-pack");
        let h = out.headers();
        assert_eq!(h["host"], "github.com");
        assert_eq!(h["authorization"], basic("octocat", "ghu_x"), "the owner's, not the guest's");
        assert_eq!((h["git-protocol"].to_str().unwrap(), h.contains_key("cookie")), ("version=2", false));

        let resp = Response::builder()
            .status(301)
            .header("location", "https://github.com/acme/renamed.git/info/refs?service=git-upload-pack")
            .header("connection", "close")
            .body(Body::empty())
            .unwrap();
        let back = downstream(&base, "github.com", resp);
        assert_eq!(back.headers()["location"], "/github.com/acme/renamed.git/info/refs?service=git-upload-pack");
        assert!(!back.headers().contains_key("connection"));
    }
}
