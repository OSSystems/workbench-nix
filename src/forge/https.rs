//! A small client for a forge's web and API: one request per connection,
//! over HTTPS with the system's CAs, or over plain HTTP for a forge on the
//! fleet's own network, as the tests' is.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::{Context, bail, ensure};
use axum::body::Bytes;
use axum::http::{Method, Request, header};
use http_body_util::{BodyExt as _, Full, Limited};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};

/// How long a request may take, from connecting to the answer's end.
const TIMEOUT: Duration = Duration::from_secs(10);
/// The largest answer read.
const MAX_ANSWER: usize = 1 << 20;

/// An answer: its status and its body.
#[derive(Debug, Clone)]
pub struct Answer {
    pub status: u16,
    pub body: Bytes,
}

impl Answer {
    #[must_use]
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// The body as JSON.
    pub fn json<T: serde::de::DeserializeOwned>(&self) -> anyhow::Result<T> {
        serde_json::from_slice(&self.body)
            .with_context(|| format!("an answer that isn't the JSON expected ({})", self.status))
    }
}

/// Sends `method` to `url`, with `headers` and `body`.
pub async fn send(method: Method, url: &str, headers: &[(&str, &str)], body: Vec<u8>) -> anyhow::Result<Answer> {
    tokio::time::timeout(TIMEOUT, exchange(method, url, headers, body))
        .await
        .map_err(|_| anyhow::anyhow!("no answer within {}s", TIMEOUT.as_secs()))?
}

async fn exchange(method: Method, url: &str, headers: &[(&str, &str)], body: Vec<u8>) -> anyhow::Result<Answer> {
    let parsed = url::Url::parse(url).with_context(|| format!("{url:?}"))?;
    let tls = match parsed.scheme() {
        "https" => true,
        "http" => false,
        other => bail!("{other}: not HTTP"),
    };
    let host = parsed.host_str().with_context(|| format!("{url:?} has no host"))?.to_owned();
    let port = parsed.port_or_known_default().with_context(|| format!("{url:?} has no port"))?;
    let authority = match parsed.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.clone(),
    };
    let path = match parsed.query() {
        Some(q) => format!("{}?{q}", parsed.path()),
        None => parsed.path().to_owned(),
    };
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, authority)
        .header(header::USER_AGENT, "workbench");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let req = req.body(Full::new(Bytes::from(body)))?;
    let tcp = TcpStream::connect((host.as_str(), port)).await.with_context(|| format!("connecting to {host}"))?;
    if tls {
        let name = ServerName::try_from(host.clone()).with_context(|| format!("{host:?}"))?;
        let stream = connector()?.connect(name, tcp).await.with_context(|| format!("TLS with {host}"))?;
        over(stream, req).await
    } else {
        over(tcp, req).await
    }
}

async fn over<S>(stream: S, req: Request<Full<Bytes>>) -> anyhow::Result<Answer>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let resp = sender.send_request(req).await?;
    let status = resp.status().as_u16();
    let body =
        Limited::new(resp.into_body(), MAX_ANSWER).collect().await.map_err(|e| anyhow::anyhow!("the answer: {e}"))?;
    Ok(Answer { status, body: body.to_bytes() })
}

/// How long a streamed answer's head may take.
const HEAD_TIMEOUT: Duration = Duration::from_secs(60);

/// Sends `req`, whose URI is a path, to the origin of `base`, its body and
/// the answer's as streams, for git's packs however large: only the
/// answer's head has a deadline.
pub async fn stream(
    base: &url::Url,
    req: Request<axum::body::Body>,
) -> anyhow::Result<axum::http::Response<hyper::body::Incoming>> {
    let tls = match base.scheme() {
        "https" => true,
        "http" => false,
        other => bail!("{other}: not HTTP"),
    };
    let host = base.host_str().with_context(|| format!("{base} has no host"))?.to_owned();
    let port = base.port_or_known_default().with_context(|| format!("{base} has no port"))?;
    let exchange = async {
        let tcp = TcpStream::connect((host.as_str(), port)).await.with_context(|| format!("connecting to {host}"))?;
        if tls {
            let name = ServerName::try_from(host.clone()).with_context(|| format!("{host:?}"))?;
            let stream = connector()?.connect(name, tcp).await.with_context(|| format!("TLS with {host}"))?;
            send_on(stream, req).await
        } else {
            send_on(tcp, req).await
        }
    };
    tokio::time::timeout(HEAD_TIMEOUT, exchange)
        .await
        .map_err(|_| anyhow::anyhow!("no answer within {}s", HEAD_TIMEOUT.as_secs()))?
}

async fn send_on<S>(
    stream: S,
    req: Request<axum::body::Body>,
) -> anyhow::Result<axum::http::Response<hyper::body::Incoming>>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    Ok(sender.send_request(req).await?)
}

/// TLS with the system's CAs, as `SSL_CERT_FILE` or the usual places name
/// them, made once.
fn connector() -> anyhow::Result<TlsConnector> {
    static CONFIG: OnceLock<Result<Arc<ClientConfig>, String>> = OnceLock::new();
    let config = CONFIG.get_or_init(|| {
        let mut roots = RootCertStore::empty();
        for cert in rustls_native_certs::load_native_certs().certs {
            let _ = roots.add(cert);
        }
        if roots.is_empty() {
            return Err("this machine has no CA certificates".into());
        }
        // ring builds with a C compiler alone; it has no post-quantum key exchange.
        #[allow(deprecated)]
        let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
        ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map(|b| Arc::new(b.with_root_certificates(roots).with_no_client_auth()))
            .map_err(|e| e.to_string())
    });
    match config {
        Ok(c) => Ok(TlsConnector::from(c.clone())),
        Err(e) => bail!("{e}"),
    }
}

/// A form's body, as `application/x-www-form-urlencoded`.
#[must_use]
pub fn form(fields: &[(&str, &str)]) -> Vec<u8> {
    let mut s = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in fields {
        s.append_pair(k, v);
    }
    s.finish().into_bytes()
}

/// `Basic` credentials for an `Authorization` header.
#[must_use]
pub fn basic(user: &str, password: &str) -> String {
    use base64::Engine as _;
    format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}")))
}

/// Refuses a URL that is neither HTTPS nor HTTP.
pub fn check_url(url: &str) -> anyhow::Result<()> {
    let parsed = url::Url::parse(url).with_context(|| format!("{url:?}"))?;
    ensure!(matches!(parsed.scheme(), "https" | "http") && parsed.host_str().is_some(), "{url:?}: not an HTTP address");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn plain_http() {
        let app = axum::Router::new().route(
            "/echo",
            axum::routing::post(|headers: axum::http::HeaderMap, body: String| async move {
                let ua = headers.get("user-agent").and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
                format!("{ua} {body}")
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await });
        let a = send(Method::POST, &format!("http://{addr}/echo?x=1"), &[], form(&[("a", "b c")])).await.unwrap();
        assert_eq!((a.status, &a.body[..]), (200, &b"workbench a=b+c"[..]));
        let missing = send(Method::GET, &format!("http://{addr}/nothing"), &[], vec![]).await.unwrap();
        assert!(!missing.is_success());
        assert!(send(Method::GET, "ftp://example.com/", &[], vec![]).await.is_err());
    }

    #[test]
    fn helpers() {
        assert_eq!(basic("id", "secret"), "Basic aWQ6c2VjcmV0");
        check_url("https://github.com").unwrap();
        assert!(check_url("file:///etc/passwd").is_err());
    }
}
