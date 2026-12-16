//! The node's side of each running VM's `hostPort`, where git in its guest
//! reaches the fleet's forges. cloud-hypervisor forwards the guest's
//! connections to the VM's own `<vsock socket>_<hostPort>`, so the socket
//! names the workspace. Each connection is HTTP, which the node sends on to
//! the forge with the owner's credential, as [`crate::forge::proxy`] says.
//! The node asks the front for the credential and keeps it until 5 minutes
//! before it ends, so git goes on while the front is away.

use std::collections::{HashMap, HashSet};
use std::os::unix::fs::{PermissionsExt as _, chown};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{Method, StatusCode};
use axum::response::Response;
use jiff::{SignedDuration, Timestamp};
use tokio::net::UnixListener;
use tokio::task::JoinHandle;
use vmkit::hostutil;

use super::client::{BoxFuture, CallError, FrontClient};
use crate::config::{self, Config};
use crate::forge::{self, Answer, https, proxy};
use crate::memoryd::{run_id, socket_present};

/// How often running VMs are looked for.
const EVERY: Duration = Duration::from_secs(2);
/// How long the front may take.
const FRONT_TIMEOUT: Duration = Duration::from_secs(12);
/// How long before its end a credential is asked for again.
const MARGIN: SignedDuration = SignedDuration::from_mins(5);

/// What the node asks the front; tests give a fake.
pub trait Front: Send + Sync + 'static {
    fn credential<'a>(&'a self, name: &'a str, host: &'a str) -> BoxFuture<'a, Result<Answer, CallError>>;
}

impl Front for FrontClient {
    fn credential<'a>(&'a self, name: &'a str, host: &'a str) -> BoxFuture<'a, Result<Answer, CallError>> {
        Box::pin(self.forge_credential(name, host))
    }
}

/// The owners' credentials, by workspace and forge, as the front last gave
/// them.
pub struct Credentials {
    front: Arc<dyn Front>,
    kept: Mutex<HashMap<(String, String), Answer>>,
}

impl Credentials {
    pub fn new(front: Arc<dyn Front>) -> Arc<Self> {
        Arc::new(Credentials { front, kept: Mutex::default() })
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, HashMap<(String, String), Answer>> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Workspace `name`'s owner's credential on the forge at `host`: the
    /// one kept, unless it ends within 5 minutes; then the front's, or,
    /// while the front doesn't answer, the one kept if it still works.
    pub async fn get(&self, name: &str, host: &str, now: Timestamp) -> Answer {
        let key = (name.to_owned(), host.to_owned());
        let soon = now.checked_add(MARGIN).unwrap_or(now);
        let kept = self.kept().get(&key).cloned();
        if let Some(a) = kept.as_ref().filter(|a| a.expires_at.is_none_or(|end| end > soon)) {
            return a.clone();
        }
        match tokio::time::timeout(FRONT_TIMEOUT, self.front.credential(name, host)).await {
            Ok(Ok(a)) => {
                if a.ok {
                    self.kept().insert(key, a.clone());
                } else {
                    self.kept().remove(&key);
                }
                a
            }
            Ok(Err(CallError::Refused { error, .. })) => {
                self.kept().remove(&key);
                Answer::error(error)
            }
            Ok(Err(e)) => {
                eprintln!("{name}'s credential on {host}: the front {e}");
                kept.filter(|a| a.expires_at.is_none_or(|end| end > now))
                    .unwrap_or_else(|| Answer::error(forge::NO_FRONT))
            }
            Err(_) => kept
                .filter(|a| a.expires_at.is_none_or(|end| end > now))
                .unwrap_or_else(|| Answer::error(forge::NO_FRONT)),
        }
    }

    /// Forgets a credential the forge refused.
    pub fn forget(&self, name: &str, host: &str) {
        self.kept().remove(&(name.to_owned(), host.to_owned()));
    }
}

/// One VM's proxy: its workspace and the credentials.
#[derive(Clone)]
struct Vm {
    name: String,
    credentials: Arc<Credentials>,
}

/// The proxy for workspace `name`'s guest.
pub fn router(name: &str, credentials: Arc<Credentials>) -> Router {
    Router::new().fallback(forward).with_state(Vm { name: name.to_owned(), credentials })
}

async fn forward(State(vm): State<Vm>, req: Request) -> Response {
    let (method, path, query) =
        (req.method().clone(), req.uri().path().to_owned(), req.uri().query().map(str::to_owned));
    let (host, rest) = match proxy::route(&method, &path, query.as_deref()) {
        Ok(r) => r,
        Err(why) => return proxy::refusal(StatusCode::FORBIDDEN, why),
    };
    // A GET has no body, so one the forge refused goes once more, with the
    // front's credential of now; a POST's body goes once.
    let head = clone_head(&req);
    let mut once = Some(req);
    for again in [false, true] {
        let a = vm.credentials.get(&vm.name, &host, Timestamp::now()).await;
        if !a.ok {
            return refused(&host, &a);
        }
        let Ok(base) = url::Url::parse(&a.url) else {
            return proxy::refusal(StatusCode::BAD_GATEWAY, "no forge address");
        };
        let this = if method == Method::GET { clone_head(&head) } else { once.take().unwrap_or_default() };
        let upstream = match proxy::upstream(&base, &rest, query.as_deref(), this, &a.username, &a.password) {
            Ok(u) => u,
            Err(e) => return proxy::refusal(StatusCode::BAD_GATEWAY, &format!("{e:#}")),
        };
        match https::stream(&base, upstream).await {
            Ok(resp) if resp.status() == StatusCode::UNAUTHORIZED => {
                vm.credentials.forget(&vm.name, &host);
                if method != Method::GET || again {
                    let why = format!("{host} refused {}'s token. Connect it again in Git accounts.", a.username);
                    return proxy::refusal(StatusCode::FORBIDDEN, &why);
                }
            }
            Ok(resp) => return proxy::downstream(&base, &host, resp),
            Err(e) => return proxy::refusal(StatusCode::BAD_GATEWAY, &format!("{host} didn't answer: {e:#}")),
        }
    }
    proxy::refusal(StatusCode::BAD_GATEWAY, "no answer")
}

/// A bodiless copy of a GET, to send again.
fn clone_head(req: &Request) -> Request {
    let mut out = Request::new(Body::empty());
    *out.method_mut() = req.method().clone();
    *out.uri_mut() = req.uri().clone();
    *out.headers_mut() = req.headers().clone();
    out
}

/// Why there is no credential, as git shows it.
fn refused(host: &str, a: &Answer) -> Response {
    match a.error.as_str() {
        forge::NOT_CONNECTED => {
            proxy::refusal(StatusCode::FORBIDDEN, &format!("{host} isn't connected. Connect it at {}", a.connect))
        }
        forge::UNKNOWN_FORGE => {
            proxy::refusal(StatusCode::NOT_FOUND, &format!("{host} isn't one of this host's forges"))
        }
        why => proxy::refusal(StatusCode::BAD_GATEWAY, &format!("no credential for {host}: {why}")),
    }
}

/// What answers a VM's run on its socket.
struct Listening {
    run: u64,
    task: JoinHandle<()>,
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Answers the guests of the VMs that run, each on its own socket, for as
/// long as the node does.
pub async fn serve(dirs: Vec<PathBuf>, front: Arc<dyn Front>) -> anyhow::Result<()> {
    let credentials = Credentials::new(front);
    let mut listening = HashMap::new();
    let mut tick = tokio::time::interval(EVERY);
    loop {
        tick.tick().await;
        track(&dirs, &credentials, &mut listening);
    }
}

/// Listens for every configured workspace whose VM runs, anew for a new
/// run, and for none that stopped.
fn track(dirs: &[PathBuf], credentials: &Arc<Credentials>, listening: &mut HashMap<String, Listening>) {
    let mut seen = HashSet::new();
    for name in config::configured(dirs) {
        let Ok(c) = config::load(dirs, &name) else { continue };
        let (Some(socket), Some(run)) = (c.host_socket(), run_id(&c.vm_dir())) else { continue };
        seen.insert(name.clone());
        let same = listening.get(&name).is_some_and(|l| l.run == run && !l.task.is_finished());
        if same && socket_present(&socket) {
            continue;
        }
        listening.remove(&name);
        match listen(&c, &socket, credentials.clone()) {
            Ok(task) => {
                listening.insert(name, Listening { run, task });
            }
            Err(e) => eprintln!("git of {name}: {e:#}"),
        }
    }
    listening.retain(|name, _| seen.contains(name));
}

/// Binds a VM's host port, for its user only.
fn listen(c: &Config, socket: &Path, credentials: Arc<Credentials>) -> anyhow::Result<JoinHandle<()>> {
    let vm_user = hostutil::lookup_account(&c.user)?;
    let _ = std::fs::remove_file(socket);
    let listener = UnixListener::bind(socket)?;
    chown(socket, Some(vm_user.uid), Some(vm_user.gid))?;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))?;
    let (name, app) = (c.name.clone(), router(&c.name, credentials));
    Ok(tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            eprintln!("git of {name} stopped: {e}");
        }
    }))
}

#[cfg(test)]
mod tests;
