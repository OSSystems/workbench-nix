//! The pages, as Leptos components: the server renders them, and the same
//! components hydrate in the browser. Everything they show comes from a
//! [`Snapshot`] or a [`HostView`] the server made.

use std::collections::HashSet;

use leptos::prelude::*;
use leptos_meta::{MetaTags, Title, provide_meta_context};
use leptos_router::components::{Route, Router, Routes};
use leptos_router::hooks::{use_params_map, use_query_map};
use leptos_router::{SsrMode, path};
use workbench_model::apps::{AppInfo, connect_step, copyable_step};
use workbench_model::connect::{CODE_MINUTES, ConnectView, DEVICE_DAYS, DeviceRow, GROUPS_DAYS, NO_TERMINAL_APP};
use workbench_model::fleet::{NodeSection, NodeState, NodeView};
use workbench_model::forges::{ForgeRow, connect_error, connect_path};
use workbench_model::self_service::{MIN_DISK_GIB, NewView};
use workbench_model::{
    App, Change, Filter, HostView, List, OpenBlocker, PoolView, Quotas, Row, Snapshot, Stage, State, Verb, Viewer,
    Workspace, gib, pct,
};

use crate::api::{self, Control, MakeDeviceLink};

/// An asset's URL with the build's version in it, which `site_pkg_dir`
/// carries as `pkg/<version>`: a browser never keeps one from an older
/// build.
#[must_use]
pub fn asset(options: &LeptosOptions, path: &str) -> String {
    match options.site_pkg_dir.strip_prefix("pkg/") {
        Some(v) => format!("/assets/{path}?v={v}"),
        None => format!("/assets/{path}"),
    }
}

/// The document every page is rendered in.
pub fn shell(options: LeptosOptions) -> impl IntoView {
    #[cfg(feature = "ssr")]
    crate::server::page_csp(false);
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8" />
                <meta name="viewport" content="width=device-width, initial-scale=1" />
                <meta name="color-scheme" content="light dark" />
                <link rel="icon" href=asset(&options, "mark.svg") type="image/svg+xml" />
                <link rel="stylesheet" href=asset(&options, "app.css") />
                <MetaTags />
                <HydrationScripts options />
            </head>
            <body>
                <App />
            </body>
        </html>
    }
}

#[component]
pub fn App() -> impl IntoView {
    provide_meta_context();
    provide_context(Opened(RwSignal::new(HashSet::new())));
    close_menus_outside();
    view! {
        <Router>
            <Routes fallback=|| view! { <Forbidden viewer=None /> }>
                <Route path=path!("/") view=ListPage ssr=SsrMode::Async />
                <Route path=path!("/host") view=HostPage ssr=SsrMode::Async />
                <Route path=path!("/new") view=NewPage ssr=SsrMode::Async />
                <Route path=path!("/w/:ws/console") view=ConsolePage ssr=SsrMode::Async />
                <Route path=path!("/w/:ws/open/:app") view=OpenPage ssr=SsrMode::Async />
                <Route path=path!("/w/:ws/connect") view=ConnectPage ssr=SsrMode::Async />
                <Route path=path!("/w/:ws/connect/:app") view=ConnectPage ssr=SsrMode::Async />
                <Route path=path!("/devices") view=DevicesPage ssr=SsrMode::Async />
                <Route path=path!("/forges") view=ForgesPage ssr=SsrMode::Async />
                <Route path=path!("/w/:ws/move") view=MovePage ssr=SsrMode::Async />
                <Route path=path!("/w/:ws/:action") view=ActionPage ssr=SsrMode::Async />
            </Routes>
        </Router>
    }
}

/// The apps this browser opened with a one-time link, as
/// `<workspace>/<app>`, from `localStorage`: opening them again is just
/// their address.
#[derive(Clone, Copy)]
struct Opened(RwSignal<HashSet<String>>);

const OPENED_KEY: &str = "workbench.opened";

fn local_storage() -> Option<web_sys::Storage> {
    window().local_storage().ok().flatten()
}

impl Opened {
    fn load(self) {
        let names = local_storage()
            .and_then(|s| s.get_item(OPENED_KEY).ok().flatten())
            .and_then(|raw| serde_json::from_str::<HashSet<String>>(&raw).ok())
            .unwrap_or_default();
        self.0.set(names);
    }

    fn remember(self, name: &str) {
        self.0.update(|s| {
            s.insert(name.to_owned());
        });
        if let (Some(store), Ok(raw)) = (local_storage(), serde_json::to_string(&self.0.get_untracked())) {
            let _ = store.set_item(OPENED_KEY, &raw);
        }
    }

    fn has(self, name: &str) -> bool {
        self.0.with(|s| s.contains(name))
    }
}

/// Sets the status of the page the server sends.
#[cfg_attr(not(feature = "ssr"), allow(unused_variables))]
fn set_status(code: u16) {
    #[cfg(feature = "ssr")]
    if let Some(res) = use_context::<leptos_axum::ResponseOptions>() {
        res.set_status(axum::http::StatusCode::from_u16(code).unwrap_or(axum::http::StatusCode::OK));
    }
}

#[component]
fn Icon(d: &'static str) -> impl IntoView {
    view! {
        <svg class="i" viewBox="0 0 24 24" aria-hidden="true">
            <path d=d />
        </svg>
    }
}

const ICON_BACK: &str = "m14 6-6 6 6 6";
const ICON_OUT: &str = "M7 17 17 7M9 7h8v8";
const ICON_LINK: &str =
    "M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1";
const ICON_DESKTOP: &str = "M4 5h16v11H4zM9 20h6M12 16v4";
const ICON_PHONE: &str = "M9 3h6a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H9a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2ZM11 17.5h2";
const ICON_COPY: &str = "M10 8h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-8a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2ZM16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2";
const ICON_PLUS: &str = "M12 5v14M5 12h14";
const ICON_DOTS: &str = "M6 12h.01M12 12h.01M18 12h.01";
const ICON_CONSOLE: &str = "m5 8 4 4-4 4M12 16h7";
const ICON_TERMINAL: &str = "M4 5h16v14H4zM8 10l2 2-2 2M12 14h4";
const ICON_RESTART: &str = "M20 11a8 8 0 1 0-2.3 5.7M20 5v6h-6";
const ICON_STOP: &str = "M12 3v8M6.6 6.6a8 8 0 1 0 10.8 0";
const ICON_EDIT: &str = "M12 20h8M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z";

fn initials(name: &str) -> String {
    name.chars().take(2).collect::<String>().to_uppercase()
}

/// The top bar: the mark, the find field on the list, and the user.
#[component]
fn Top(viewer: Viewer, #[prop(optional)] find: Option<RwSignal<String>>) -> impl IntoView {
    let find_field = find.map(|q| {
        view! {
            <label class="cmd">
                <svg class="i" viewBox="0 0 24 24" aria-hidden="true">
                    <circle cx="11" cy="11" r="6.5" />
                    <path d="m20 20-4.2-4.2" />
                </svg>
                <input
                    id="find"
                    type="search"
                    placeholder="Find a workspace…"
                    autocomplete="off"
                    aria-label="Find a workspace"
                    prop:value=move || q.get()
                    on:input=move |ev| q.set(event_target_value(&ev))
                />
                <kbd>"Ctrl K"</kbd>
            </label>
        }
    });
    let admin = viewer.admin;
    view! {
        <header class="top">
            <a class="brand" href="/">
                <svg viewBox="0 0 24 24" aria-hidden="true">
                    <rect x="2.5" y="6" width="19" height="4" rx="1.5" />
                    <path d="M6 10v9M18 10v9M6 15h12" />
                </svg>
                "workbench"
            </a>
            {find_field}
            <details class="me">
                <summary>
                    {admin.then(|| view! { <span class="role">"admin"</span> })}
                    <span class="who">{viewer.name.clone()}</span>
                    <span class="av" aria-hidden="true">{initials(&viewer.name)}</span>
                </summary>
                <div class="menu">
                    <a href="/devices">"Your devices"</a>
                    <a href="/forges">"Git accounts"</a>
                    <a href="/oauth2/sign_out" rel="external">"Sign out"</a>
                </div>
            </details>
        </header>
    }
}

/// The sidebar: the sections, and the viewer's own workspaces.
#[component]
fn Side(snap: Signal<Snapshot>, nav: &'static str) -> impl IntoView {
    let total = move || snap.with(|s| s.rows.len());
    let mine = move || {
        snap.with(|s| {
            s.rows.iter().filter(|r| s.viewer.owns(&r.ws)).map(|r| (r.ws.name.clone(), r.ws.state)).collect::<Vec<_>>()
        })
    };
    let admin = move || snap.with(|s| s.viewer.admin);
    view! {
        <nav class="side" aria-label="Sections">
            <a class="ni" class:a=nav == "workspaces" href="/">
                <span>"Workspaces"</span>
                <span class="x">{total}</span>
            </a>
            <Show when=admin>
                <a class="ni" class:a=nav == "host" href="/host">
                    <span>"Host"</span>
                </a>
            </Show>
            <Show when=move || !mine().is_empty()>
                <div class="h">"Yours"</div>
                <For each=mine key=|(name, state)| (name.clone(), *state) let:item>
                    <a class="ni" href=format!("/?w={}", item.0)>
                        <span class=format!("dot {}", item.1.dot())></span>
                        <span class="mono">{item.0.clone()}</span>
                    </a>
                </For>
            </Show>
        </nav>
    }
}

/// The page shown when the host cannot be read.
#[component]
fn Unreachable(detail: String) -> impl IntoView {
    set_status(502);
    view! {
        <Title text="Couldn't read the workspaces · workbench" />
        <div class="app">
            <main class="solo">
                <div class="card">
                    <h1>"Couldn't read the workspaces"</h1>
                    <div class="err">
                        <b>"The host didn't answer."</b>
                        <details open>
                            <summary>"Details"</summary>
                            <pre>{detail}</pre>
                        </details>
                    </div>
                    <div class="acts">
                        <a class="btn p" href="" rel="external">
                            "Try again"
                        </a>
                    </div>
                </div>
            </main>
        </div>
    }
}

/// A workspace that is not the viewer's, and one that does not exist,
/// alike, so names don't leak.
#[component]
fn Forbidden(viewer: Option<Viewer>) -> impl IntoView {
    set_status(403);
    let who = viewer.as_ref().map(|v| v.name.clone()).unwrap_or_default();
    view! {
        <Title text="Not yours · workbench" />
        <div class="app">
            {viewer.map(|viewer| view! { <Top viewer /> })}
            <main class="solo">
                <div class="card">
                    <h1>"This workspace isn't yours"</h1>
                    {(!who.is_empty()).then(|| view! { <p>"Signed in as " <b>{who}</b></p> })}
                    <div class="acts">
                        <a class="btn p" href="/">
                            "Your workspaces"
                        </a>
                    </div>
                </div>
            </main>
        </div>
    }
}

/// Loads the viewer's snapshot, then shows `page` with it.
fn with_snapshot<V: IntoView + 'static>(page: impl Fn(Snapshot) -> V + Send + Sync + Clone + 'static) -> impl IntoView {
    let snap = Resource::new_blocking(|| (), |()| api::get_snapshot());
    view! {
        <Suspense>
            {move || {
                let page = page.clone();
                Suspend::new(async move {
                    match snap.await {
                        Ok(s) => page(s).into_any(),
                        Err(e) => view! { <Unreachable detail=e.to_string() /> }.into_any(),
                    }
                })
            }}
        </Suspense>
    }
}

#[component]
fn ListPage() -> impl IntoView {
    with_snapshot(|s| view! { <Live initial=s /> })
}

/// Whether the screen is wide enough for the side panel next to the list.
fn wide() -> bool {
    window().match_media("(min-width: 761px)").ok().flatten().is_some_and(|m| m.matches())
}

/// The workspaces page, kept current by the server's event stream.
#[component]
fn Live(initial: Snapshot) -> impl IntoView {
    let snap = RwSignal::new(initial);
    let lost = RwSignal::new(None::<String>);
    let find = RwSignal::new(String::new());
    let query = use_query_map();
    let filter = Memo::new(move |_| {
        let admin = snap.with(|s| s.viewer.admin);
        Filter::parse(&query.with(|q| q.get("f").unwrap_or_default()), admin)
    });
    let list = Memo::new(move |_| {
        let selected = query.with(|q| q.get("w").unwrap_or_default());
        find.with(|f| snap.with(|s| List::build(s, filter.get(), &selected, f)))
    });
    let opened = expect_context::<Opened>();
    let viewer = snap.with_untracked(|s| s.viewer.clone());

    // In the browser: apps opened before, live updates and the keys.
    Effect::new(move |_| {
        opened.load();
        follow_events(snap, lost, filter.get_untracked());
    });
    let navigate = leptos_router::hooks::use_navigate();
    let select = Callback::new(move |name: String| {
        let f = filter.get_untracked();
        let q = if f == Filter::All { format!("/?w={name}") } else { format!("/?f={}&w={name}", f.as_str()) };
        navigate(&q, leptos_router::NavigateOptions { replace: true, scroll: false, ..Default::default() });
    });
    Effect::new(move |_| keys(list, snap, find, select));

    let snap_sig: Signal<Snapshot> = snap.into();
    view! {
        <Title text="Workspaces · workbench" />
        <div class="app">
            <Top viewer find />
            <div
                class="lay"
                // No workspace, no side panel to keep room for.
                class:np=move || snap.with(|s| s.rows.is_empty())
                class:picked=move || list.with(|l| l.picked)
                id="live"
                data-filter=move || filter.get().as_str()
            >
                <Side snap=snap_sig nav="workspaces" />
                <section class="main" aria-label="Workspaces">
                    {move || {
                        snap.with(|s| s.forges.clone())
                            .into_iter()
                            .map(|f| {
                                let why = "Needed before you open your workspaces' apps: their git signs in as you.".to_owned();
                                view! { <ForgeStep forge=f why back="/".to_owned() /> }
                            })
                            .collect_view()
                    }}
                    <Bar snap list />
                    <Show when=move || snap.with(|s| s.rows.is_empty())>
                        <div class="empty">
                            <div>
                                <h2>"You don't have a workspace yet"</h2>
                                <Show when=move || snap.with(|s| !s.viewer.creates)>
                                    <p>"Ask an admin to make you one."</p>
                                </Show>
                                <Show when=move || snap.with(|s| s.viewer.creates)>
                                    <a class="btn p go" href="/new" rel="external">"New workspace"</a>
                                </Show>
                            </div>
                        </div>
                    </Show>
                    <Show when=move || {
                        snap.with(|s| !s.rows.is_empty()) && list.with(|l| l.groups.is_empty())
                    }>
                        <div class="empty">
                            <div>
                                <p>"No workspace matches."</p>
                            </div>
                        </div>
                    </Show>
                    <div class:adm=move || snap.with(|s| s.viewer.admin)>
                        <For
                            each=move || list.with(|l| l.groups.iter().map(|g| (g.label, g.state)).collect::<Vec<_>>())
                            key=|g| g.0
                            let:group
                        >
                            <GroupHead snap list label=group.0 state=group.1 />
                            <For
                                each=move || {
                                    list.with(|l| {
                                        l.groups
                                            .iter()
                                            .find(|g| g.label == group.0)
                                            .map(|g| {
                                                snap.with(|s| g.rows.iter().map(|&i| s.rows[i].ws.name.clone()).collect::<Vec<_>>())
                                            })
                                            .unwrap_or_default()
                                    })
                                }
                                key=String::clone
                                let:name
                            >
                                <RowView
                                    snap
                                    list
                                    name=name.clone()
                                    select
                                />
                            </For>
                        </For>
                    </div>
                    <Show when=move || list.with(|l| !l.groups.is_empty())>
                        <p class="hint">
                            <span><kbd>"J"</kbd><kbd>"K"</kbd>" move"</span>
                            <span><kbd>"↵"</kbd>" open"</span>
                            <span><kbd>"C"</kbd>" console"</span>
                            <span><kbd>"R"</kbd>" restart"</span>
                        </p>
                    </Show>
                </section>
                <For
                    each=move || snap.with(|s| s.rows.iter().map(|r| r.ws.name.clone()).collect::<Vec<_>>())
                    key=String::clone
                    let:name
                >
                    <Peek snap list name />
                </For>
            </div>
            <div class="banner" id="lost" hidden=move || lost.with(Option::is_none)>
                <b>"Reconnecting…"</b>
                " "
                <span>"As of " <time>{move || lost.get().unwrap_or_default()}</time></span>
            </div>
        </div>
    }
}

#[component]
fn Bar(snap: RwSignal<Snapshot>, list: Memo<List>) -> impl IntoView {
    let chip = move |f: Filter, label: &'static str, href: &'static str| {
        view! {
            <a class="chip" class:a=move || list.with(|l| l.filter == f) href=href>
                {label}
            </a>
        }
    };
    view! {
        <div class="bar">
            <h1>"Workspaces"</h1>
            <span class="x">{move || snap.with(|s| s.rows.len())}</span>
            <nav class="chips" aria-label="Filter">
                {chip(Filter::All, "All", "/")}
                <Show when=move || snap.with(|s| s.viewer.admin)>{chip(Filter::Mine, "Mine", "/?f=mine")}</Show>
                {chip(Filter::Running, "Running", "/?f=running")}
                {chip(Filter::Stopped, "Stopped", "/?f=stopped")}
            </nav>
            <Show when=move || snap.with(|s| s.viewer.creates)>
                <a class="btn new" href="/new" rel="external">"New workspace"</a>
            </Show>
        </div>
    }
}

#[component]
fn GroupHead(snap: RwSignal<Snapshot>, list: Memo<List>, label: &'static str, state: State) -> impl IntoView {
    let _ = snap;
    let count = move || list.with(|l| l.groups.iter().find(|g| g.label == label).map_or(0, |g| g.rows.len()));
    view! {
        <div class="gh">
            <span class=format!("dot {}", state.dot())></span>
            {label}
            <span class="x">{count}</span>
        </div>
    }
}

/// One workspace's row, as it currently is.
fn row_of(snap: RwSignal<Snapshot>, name: String) -> Memo<Option<Row>> {
    Memo::new(move |_| snap.with(|s| s.find(&name).cloned()))
}

#[component]
fn RowView(snap: RwSignal<Snapshot>, list: Memo<List>, name: String, select: Callback<String>) -> impl IntoView {
    let row = row_of(snap, name.clone());
    let selected = {
        let name = name.clone();
        move || list.with(|l| l.selected.as_deref() == Some(&name))
    };
    let admin = snap.with_untracked(|s| s.viewer.admin);
    let on_click = {
        let name = name.clone();
        move |ev: leptos::ev::MouseEvent| {
            let in_action = ev
                .target()
                .and_then(|t| wasm_bindgen::JsCast::dyn_into::<web_sys::Element>(t).ok())
                .and_then(|el| el.closest(".act").ok().flatten())
                .is_some();
            if wide() && !in_action {
                ev.prevent_default();
                select.run(name.clone());
            }
        }
    };
    view! {
        <div class="r" class:sel=selected data-ws=name.clone() on:click=on_click>
            {move || {
                row.get()
                    .map(|r| {
                        let ws = r.ws;
                        let state = ws.state;
                        // What a node that doesn't answer last said is no line.
                        let memory = (ws.memory_bytes > 0 && ws.max_memory_bytes > 0 && !waits_for_node(state))
                            .then(|| {
                                view! {
                                    <i
                                        class=format!("m {}", state.dot())
                                        style=format!("width: {}%", pct(ws.memory_bytes, ws.max_memory_bytes))
                                    ></i>
                                }
                            });
                        view! {
                            <span class=format!("dot {}", state.dot()) title=state.label()></span>
                            <a class="nm" href=format!("/?w={}", ws.name)>
                                <span class="n mono">{ws.name.clone()}</span>
                                <span class="u">{r.note}</span>
                            </a>
                            {admin
                                .then(|| {
                                    view! {
                                        <span class="c">
                                            {if ws.owner.is_empty() { "—".to_owned() } else { ws.owner.clone() }}
                                        </span>
                                    }
                                })}
                            <span class="mem">
                                {if ws.memory_bytes > 0 {
                                    view! { <b>{gib(ws.memory_bytes)}</b> }.into_any()
                                } else {
                                    "—".into_any()
                                }}
                                {(ws.max_memory_bytes > 0).then(|| format!(" / {} GiB", gib(ws.max_memory_bytes)))}
                            </span>
                            <span class="act">
                                <Primary ws=ws.clone() />
                            </span>
                            {memory}
                        }
                            .into_any()
                    })
            }}
        </div>
    }
}

/// A form that starts, stops or restarts a workspace.
#[component]
fn ControlForm(
    ws: String,
    verb: Verb,
    #[prop(optional)] stay: bool,
    #[prop(optional, into)] class: String,
    children: Children,
) -> impl IntoView {
    let action = ServerAction::<Control>::new();
    view! {
        <ActionForm action>
            <input type="hidden" name="ws" value=ws />
            <input type="hidden" name="action" value=verb.as_str() />
            {stay.then(|| view! { <input type="hidden" name="stay" value="true" /> })}
            <button class=format!("btn {class}")>{children()}</button>
        </ActionForm>
    }
}

/// Opens an app in a new tab: the first time in this browser through a
/// one-time link that signs it in, if the app makes them, then at its
/// address.
#[component]
fn OpenButton(
    ws: String,
    app: App,
    #[prop(optional, into)] class: String,
    #[prop(optional)] key: Option<&'static str>,
    children: ChildrenFn,
) -> impl IntoView {
    let opened = expect_context::<Opened>();
    let id = format!("{ws}/{}", app.id);
    let url = app.url.clone().unwrap_or_default();
    if !app.open_link {
        return view! {
            <a class=format!("btn {class}") href=url target="_blank" rel="noopener" data-key=key title=app.name>
                {children()}
            </a>
        }
        .into_any();
    }
    let known = {
        let id = id.clone();
        Signal::derive(move || opened.has(&id))
    };
    view! {
        <form
            method="post"
            action="/api/open"
            target="_blank"
            class="open"
            hidden=known
            on:submit=move |_| opened.remember(&id)
        >
            <input type="hidden" name="ws" value=ws />
            <input type="hidden" name="app" value=app.id.clone() />
            <button class=format!("btn {class}") data-key=key title=app.name.clone()>{children()}</button>
        </form>
        <a
            class=format!("btn {class}")
            href=url
            target="_blank"
            rel="noopener"
            data-key=key
            title=app.name
            hidden=move || !known.get()
        >
            {children()}
        </a>
    }
    .into_any()
}

/// A row's one primary action: open its first app, or else what the
/// workspace needs.
#[component]
fn Primary(ws: Workspace) -> impl IntoView {
    if !ws.configured {
        return view! { <span class="wait">"workbench destroy"</span> }.into_any();
    }
    let first = ws.running_apps().find(|a| a.url.is_some()).cloned();
    let console = |name: &str| {
        view! {
            <a class="btn" href=format!("/w/{name}/console") rel="external" data-key="enter">
                "Console"
            </a>
        }
        .into_any()
    };
    match (ws.state, first) {
        (State::Running, Some(app)) => view! {
            <OpenButton ws=ws.name.clone() app key="enter">
                "Open"
            </OpenButton>
        }
        .into_any(),
        (State::Starting, Some(app)) => view! {
            <a class="btn" href=app.url.unwrap_or_default() target="_blank" rel="noopener" data-key="enter" title=app.name>
                "Open"
            </a>
        }
        .into_any(),
        (State::Running | State::Starting | State::Failing, _) => console(&ws.name),
        (State::Stopped, _) => {
            view! { <ControlForm ws=ws.name.clone() verb=Verb::Start>"Start"</ControlForm> }.into_any()
        }
        (State::Stopping | State::Restarting, _) => view! { <span class="wait">"up to 2 min"</span> }.into_any(),
        (State::Moving, _) => view! { <span class="wait">"until it's there"</span> }.into_any(),
        (State::Unreachable, _) => view! { <span class="wait">"waiting for its node"</span> }.into_any(),
    }
}

/// Whether a workspace's actions wait for its node: it moves, or its node
/// doesn't answer.
fn waits_for_node(state: State) -> bool {
    matches!(state, State::Moving | State::Unreachable)
}

/// A button that is shown and does nothing: an action that waits.
fn off(label: &'static str) -> impl IntoView {
    view! { <span class="btn" aria-disabled="true"><span>{label}</span></span> }
}

/// Opens the `<dialog>` with this id, if the browser has dialogs; the
/// link's page is the fallback.
fn open_dialog(ev: &leptos::ev::MouseEvent, id: &str) {
    let dialog = document()
        .get_element_by_id(id)
        .and_then(|el| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlDialogElement>(el).ok());
    if let Some(d) = dialog
        && d.show_modal().is_ok()
    {
        ev.prevent_default();
    }
}

fn close_dialog(ev: &leptos::ev::Event) {
    let dialog = ev
        .target()
        .and_then(|t| wasm_bindgen::JsCast::dyn_into::<web_sys::Element>(t).ok())
        .and_then(|el| el.closest("dialog").ok().flatten())
        .and_then(|el| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlDialogElement>(el).ok());
    if let Some(d) = dialog {
        d.close();
    }
}

#[component]
fn RestartText(name: String) -> impl IntoView {
    view! {
        <h2 id=format!("restart-{name}-h")>"Restart " <span class="mono">{name.clone()}</span> "?"</h2>
        <dl>
            <dt>"Stops"</dt>
            <dd>"Everything running in the VM. Open app tabs drop for about a minute."</dd>
            <dt>"Keeps"</dt>
            <dd>"Everything on its disk."</dd>
            <dt>"Brings"</dt>
            <dd>"Its apps and packages, as the host has them now."</dd>
        </dl>
    }
}

#[component]
fn StopText(name: String) -> impl IntoView {
    view! {
        <h2 id=format!("stop-{name}-h")>"Stop " <span class="mono">{name.clone()}</span> "?"</h2>
        <dl>
            <dt>"Stops"</dt>
            <dd>"The VM and its apps."</dd>
            <dt>"Keeps"</dt>
            <dd>"Everything on its disk."</dd>
            <dt>"Lasts"</dt>
            <dd>"Stopped until someone starts it, even after a host reboot."</dd>
        </dl>
    }
}

/// The confirmation dialog of a restart or a stop.
#[component]
fn ConfirmDialog(
    name: String,
    verb: Verb,
    #[prop(optional)] stay: bool,
    #[prop(optional)] note: Option<&'static str>,
) -> impl IntoView {
    let id = format!("{}-{name}", verb.as_str());
    let text = match verb {
        Verb::Stop => view! { <StopText name=name.clone() /> }.into_any(),
        _ => view! { <RestartText name=name.clone() /> }.into_any(),
    };
    let class = if verb == Verb::Stop { "danger" } else { "p" };
    view! {
        <dialog id=id.clone() class="dlg" aria-labelledby=format!("{id}-h") on:submit=move |ev| close_dialog(&ev)>
            {text}
            {note.map(|n| view! { <p class="small">{n}</p> })}
            <div class="acts">
                <button class="btn q" type="button" on:click=move |ev| close_dialog(&ev)>
                    "Cancel"
                </button>
                <ControlForm ws=name.clone() verb stay class=class>
                    {format!("{} {name}", verb.label())}
                </ControlForm>
            </div>
        </dialog>
    }
}

/// A workspace's side panel, shown when it is selected.
#[component]
fn Peek(snap: RwSignal<Snapshot>, list: Memo<List>, name: String) -> impl IntoView {
    let row = row_of(snap, name.clone());
    let selected = {
        let name = name.clone();
        move || list.with(|l| l.selected.as_deref() == Some(&name))
    };
    let configured = Memo::new(move |_| row.with(|r| r.as_ref().is_some_and(|r| r.ws.configured)));
    let state = Memo::new(move |_| row.with(|r| r.as_ref().map_or(State::Stopped, |r| r.ws.state)));
    // Another device's link: which app it is for, and making it.
    let make = ServerAction::<MakeDeviceLink>::new();
    let for_app = RwSignal::new(String::new());
    let device = {
        let name = name.clone();
        Callback::new(move |(id, app_name): (String, String)| {
            for_app.set(app_name);
            make.dispatch(MakeDeviceLink { ws: name.clone(), app: id });
            if let Some(d) = document()
                .get_element_by_id(&format!("device-{name}"))
                .and_then(|el| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlDialogElement>(el).ok())
            {
                let _ = d.show_modal();
            }
        })
    };
    let make = (make, for_app);
    let ws = move || row.with(|r| r.as_ref().map(|r| r.ws.clone()).unwrap_or_default());
    // An admin sizes one made at run time, where the front offers sizes.
    let resizable = row.with_untracked(|r| r.as_ref().is_some_and(|r| r.ws.self_service))
        && snap.with_untracked(|s| s.viewer.admin && s.memory_gib.is_some());
    let head = move || {
        row.get().map(|r| {
            let ws = r.ws;
            let st = ws.state;
            view! {
                <div>
                    <h2 class="mono">{ws.name.clone()}</h2>
                    <div class="st">
                        <span class=format!("dot {}", st.dot())></span>
                        {st.label()}
                        {(!r.since.is_empty()).then(|| format!(" since {}", r.since))}
                    </div>
                </div>
                {(!ws.changes.is_empty() && st != State::Restarting).then(|| view! { <PendingNote ws=ws.clone() /> })}
                {(st == State::Failing)
                    .then(|| {
                        view! {
                            <div class="note bad">
                                <b>"Won't stay up."</b>
                                {(ws.restarts > 0).then(|| format!(" Restarted {} times.", ws.restarts))}
                                " See its console."
                            </div>
                        }
                    })}
                {(st == State::Unreachable)
                    .then(|| {
                        view! {
                            <div class="note bad">
                                <b>"Its node doesn't answer."</b>
                                " Last known state shown; actions wait for it."
                            </div>
                        }
                    })}
                {(st == State::Moving)
                    .then(|| {
                        view! {
                            <div class="note">
                                <b>"Moving to another node."</b>
                                " Down while its disk is copied."
                            </div>
                        }
                    })}
                {(!ws.configured)
                    .then(|| {
                        view! {
                            <div class="note bad">
                                <b>"Removed from the configuration."</b>
                                {format!(
                                    " Its disk stays on {} until you run ",
                                    if ws.node.is_empty() { "its node".to_owned() } else { format!("node {}", ws.node) },
                                )}
                                <code>{format!("workbench destroy {}", ws.name)}</code>
                                " there."
                            </div>
                        }
                    })}
                <dl class="kv" class:gone=st == State::Unreachable>
                    {(!ws.owner.is_empty()).then(|| view! { <dt>"Owner"</dt><dd>{ws.owner.clone()}</dd> })}
                    {(!ws.node.is_empty()).then(|| view! { <dt>"Node"</dt><dd class="mono">{ws.node.clone()}</dd> })}
                    {(!ws.ip.is_empty()).then(|| view! { <dt>"IP"</dt><dd class="mono">{ws.ip.clone()}</dd> })}
                    {(ws.max_memory_bytes > 0)
                        .then(|| {
                            // An admin changes how far one made at run time grows,
                            // in its dialog.
                            let edit = (resizable && !waits_for_node(ws.state)).then(|| {
                                let id = format!("memory-{}", ws.name);
                                view! {
                                    <a
                                        class="btn sm"
                                        href=format!("/w/{}/memory", ws.name)
                                        rel="external"
                                        aria-label=format!("Edit memory of {}…", ws.name)
                                        on:click=move |ev| open_dialog(&ev, &id)
                                    >
                                        <Icon d=ICON_EDIT />
                                        "Edit…"
                                    </a>
                                }
                            });
                            view! {
                                <dt>"Memory"</dt>
                                <dd>
                                    <div class="kv-v">
                                        <span>
                                            {if ws.memory_bytes > 0 { gib(ws.memory_bytes) } else { "—".into() }}
                                            {format!(
                                                " of {} GiB{}",
                                                gib(ws.max_memory_bytes),
                                                if ws.memory_auto { " (auto)" } else { "" },
                                            )}
                                        </span>
                                        {edit}
                                    </div>
                                    <span class="meter">
                                        <i style=format!("width: {}%", pct(ws.memory_bytes, ws.max_memory_bytes))></i>
                                        <b
                                            style=format!("left: {}%", pct(ws.boot_memory_bytes, ws.max_memory_bytes))
                                            title="boot size"
                                        ></b>
                                    </span>
                                </dd>
                            }
                        })}
                    <dt>{if ws.node.is_empty() { "Disk on host" } else { "Disk on its node" }}</dt>
                    <dd>
                        {format!(
                            "{} of {} GiB",
                            gib(i64::try_from(ws.disk_used_bytes).unwrap_or(i64::MAX)),
                            gib(i64::try_from(ws.disk_bytes).unwrap_or(i64::MAX)),
                        )}
                    </dd>
                </dl>
            }
        })
    };
    let actions = move || {
        let ws = ws();
        let st = state.get();
        if !configured.get() {
            return None;
        }
        let name = ws.name.clone();
        let (offered, owns) = snap.with(|s| (s.apps.clone(), s.viewer.owns(&ws)));
        let apps = view! { <AppsSection ws=ws.clone() offered owns device /> };
        if waits_for_node(st) {
            let destroy = ws.self_service.then(|| {
                view! { <span class="btn q bad" aria-disabled="true">"Destroy…"</span> }
            });
            return Some(
                view! {
                    {apps}
                    <div class="stack">{off("Console")} {owns.then(|| off("SSH…"))} {off("Restart…")}</div>
                    <div class="foot">{off("Stop…")} {destroy}</div>
                }
                .into_any(),
            );
        }
        let start = (st == State::Stopped).then(|| {
            let label = format!("Start {name}");
            view! {
                <ControlForm ws=name.clone() verb=Verb::Start class="p">
                    <span>{label}</span>
                    <kbd>"↵"</kbd>
                </ControlForm>
            }
        });
        let console = (st != State::Stopped).then(|| {
            view! {
                <a class="btn" href=format!("/w/{name}/console") rel="external" data-key="c">
                    <span><Icon d=ICON_CONSOLE /> "Console"</span>
                    <kbd>"C"</kbd>
                </a>
            }
        });
        // Only its owner's: SSH signs in as them.
        let ssh = owns.then(|| {
            view! {
                <a class="btn" href=format!("/w/{name}/connect") rel="external">
                    <span><Icon d=ICON_TERMINAL /> "SSH…"</span>
                </a>
            }
        });
        // What waits for a restart makes it the next thing to do.
        let restart_class = if ws.changes.is_empty() { "btn" } else { "btn p" };
        let restart = (st != State::Stopped && !st.changing()).then(|| {
            let id = format!("restart-{name}");
            let click = id.clone();
            view! {
                <a
                    class=restart_class
                    href=format!("/w/{name}/restart")
                    data-dialog=id
                    data-key="r"
                    on:click=move |ev| open_dialog(&ev, &click)
                >
                    <span><Icon d=ICON_RESTART /> "Restart…"</span>
                    <kbd>"R"</kbd>
                </a>
            }
        });
        let stop = (st != State::Stopped && !st.changing()).then(|| {
            let id = format!("stop-{name}");
            let click = id.clone();
            view! {
                <a
                    class="btn"
                    href=format!("/w/{name}/stop")
                    data-dialog=id
                    aria-label=format!("Stop {name}…")
                    on:click=move |ev| open_dialog(&ev, &click)
                >
                    <span><Icon d=ICON_STOP /> "Stop…"</span>
                </a>
            }
        });
        // Only one made at run time may go from here.
        let destroy = (ws.self_service && !st.changing()).then(|| {
            view! {
                <a class="btn q bad" href=format!("/w/{name}/destroy") rel="external" aria-label=format!("Destroy {name}…")>
                    "Destroy…"
                </a>
            }
        });
        let foot = (stop.is_some() || destroy.is_some()).then(|| view! { <div class="foot">{stop} {destroy}</div> });
        Some(
            view! {
                {apps}
                <div class="stack">{start} {console} {ssh} {restart}</div>
                {foot}
            }
            .into_any(),
        )
    };
    // The dialogs stay put while the panel changes, so live updates never
    // close one someone is reading.
    let editable = row.with_untracked(|r| r.as_ref().is_some_and(|r| r.ws.self_service))
        && snap.with_untracked(|s| !s.apps.is_empty());
    // The apps dialog follows what its form shows, whether the VM runs and
    // the apps its config has, and nothing else, so an update that changes
    // neither leaves the boxes someone is ticking alone.
    let form_of = Memo::new(move |_| {
        row.with(|r| {
            r.as_ref().map(|r| {
                let ws = &r.ws;
                let has: Vec<String> =
                    ws.apps.iter().filter(|a| ws.stage(&a.id) != Stage::Going).map(|a| a.id.clone()).collect();
                (ws.state == State::Stopped, has)
            })
        })
    });
    // The memory dialog follows whether the VM runs and how far it grows,
    // not what it holds now, which changes as someone types.
    let memory_of = Memo::new(move |_| {
        row.with(|r| {
            r.as_ref().map(|r| {
                let ws = &r.ws;
                (ws.state == State::Stopped, ws.max_memory_bytes, ws.memory_auto, ws.boot_memory_bytes)
            })
        })
    });
    let dialogs = configured.get_untracked().then(|| {
        let offered = snap.with_untracked(|s| s.apps.clone());
        view! {
            <ConfirmDialog name=name.clone() verb=Verb::Restart />
            <ConfirmDialog name=name.clone() verb=Verb::Stop />
            <DeviceDialog name=name.clone() make />
            {editable
                .then(|| {
                    view! {
                        <dialog id=format!("apps-{name}") class="dlg" aria-labelledby=format!("apps-{name}-h")>
                            {move || {
                                form_of.track();
                                let ws = row.with_untracked(|r| r.as_ref().map(|r| r.ws.clone()).unwrap_or_default());
                                view! { <AppsForm ws offered=offered.clone() dialog=true /> }
                            }}
                        </dialog>
                    }
                })}
            {resizable
                .then(|| {
                    view! {
                        <dialog id=format!("memory-{name}") class="dlg" aria-labelledby=format!("memory-{name}-h")>
                            {move || {
                                memory_of.track();
                                let ws = row.with_untracked(|r| r.as_ref().map(|r| r.ws.clone()).unwrap_or_default());
                                let (range, auto) = snap
                                    .with_untracked(|s| (s.memory_gib_on(&ws.node).unwrap_or_default(), s.memory_auto));
                                view! { <MemoryForm ws range auto dialog=true /> }
                            }}
                        </dialog>
                    }
                })}
        }
    });
    view! {
        <aside class="peek" class:sel=selected data-ws=name.clone() aria-label=name.clone()>
            <a class="back" href="/">
                <Icon d=ICON_BACK />
                "Workspaces"
            </a>
            {head}
            {actions}
            {dialogs}
        </aside>
    }
}

/// What waits for a restart, said as what the next one brings.
#[component]
fn PendingNote(ws: Workspace) -> impl IntoView {
    let name_of = |id: &str| ws.app(id).map_or_else(|| id.to_owned(), |a| a.name.clone());
    let parts: Vec<String> = ws
        .changes
        .iter()
        .map(|c| match c {
            Change::AppAdded { app } => format!("{} comes", name_of(app)),
            Change::AppRemoved { app } => format!("{} goes", name_of(app)),
            Change::AppUpdated { app } => format!("a new version of {} comes", name_of(app)),
            Change::Packages => "new packages come".into(),
        })
        .collect();
    let said = match parts.as_slice() {
        [one] => format!("{} with the next restart.", capitalized(one)),
        [rest @ .., last] => format!("With the next restart, {} and {last}.", rest.join(", ")),
        [] => String::new(),
    };
    view! {
        <div class="note">
            <b>{said}</b>
            " The VM runs what it booted with."
        </div>
    }
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// A workspace's apps on its panel: each opens, and one made at run time
/// changes its apps here. `owns`: the viewer's own, whose apps without an
/// address they reach from a terminal.
#[component]
fn AppsSection(ws: Workspace, offered: Vec<AppInfo>, owns: bool, device: Callback<(String, String)>) -> impl IntoView {
    let name = ws.name.clone();
    // Its apps change once its node answers again, or it's there.
    let editable = ws.self_service && !offered.is_empty() && !waits_for_node(ws.state);
    let dialog = format!("apps-{name}");
    let edit = editable.then(|| {
        let id = dialog.clone();
        view! {
            <a href=format!("/w/{name}/apps") rel="external" on:click=move |ev| open_dialog(&ev, &id)>
                "Edit…"
            </a>
        }
    });
    let head = view! { <div class="apps-h"><span>"Apps"</span>{(!ws.apps.is_empty()).then_some(edit)}</div> };
    if ws.apps.is_empty() {
        let add = editable.then(|| {
            let id = dialog.clone();
            view! {
                <a class="btn" href=format!("/w/{name}/apps") rel="external" on:click=move |ev| open_dialog(&ev, &id)>
                    <Icon d=ICON_PLUS />
                    "Add app…"
                </a>
            }
        });
        let text = "Use its console until it has one.";
        return view! {
            {head}
            <div class="none"><b>{if editable { "No apps yet" } else { "No apps" }}</b>{text}{add}</div>
        }
        .into_any();
    }
    let first = ws.apps.iter().position(|a| ws.open_blocker(&a.id).is_none());
    let rows = ws
        .apps
        .iter()
        .enumerate()
        .map(|(i, app)| view! { <AppRow ws=ws.clone() app=app.clone() first=first == Some(i) owns device /> })
        .collect_view();
    view! { {head} <div class="apps">{rows}</div> }.into_any()
}

/// One app on a panel: Open, and the other ways to it, or why it doesn't
/// open now.
#[component]
fn AppRow(ws: Workspace, app: App, first: bool, owns: bool, device: Callback<(String, String)>) -> impl IntoView {
    let stage = ws.stage(&app.id);
    let until = (stage == Stage::Going).then_some(" · until a restart");
    let dot = if ws.state == State::Running { "dot on" } else { "dot go" };
    if waits_for_node(ws.state) {
        return view! {
            <div class="appo">
                <span class="btn" aria-disabled="true"><span><span class="dot off"></span>{app.name.clone()}</span></span>
            </div>
        }
        .into_any();
    }
    match ws.open_blocker(&app.id) {
        None => {
            let label = format!("Open {}", app.name);
            let class = if first { "p" } else { "" };
            view! {
                <div class="appo">
                    <OpenButton ws=ws.name.clone() app=app.clone() class=class>
                        <span><span class=dot></span>{label.clone()}{until}<Icon d=ICON_OUT /></span>
                        {first.then(|| view! { <kbd>"↵"</kbd> })}
                    </OpenButton>
                    <MoreMenu ws=ws.name.clone() app device />
                </div>
            }
            .into_any()
        }
        // Reached from a terminal: its page says how, with a code that sets
        // a computer up for it. Only by its owner: SSH signs in as them.
        Some(OpenBlocker::NoAddress) if !owns => view! {
            <div class="appo">
                <span class="btn" aria-disabled="true" title="SSH to a workspace signs in as its owner">
                    <span><span class="dot off"></span>{format!("{} · from {}'s terminal", app.name, ws.owner)}</span>
                </span>
            </div>
        }
        .into_any(),
        Some(OpenBlocker::NoAddress) => view! {
            <div class="appo">
                <a class="btn" href=format!("/w/{}/connect/{}", ws.name, app.id) rel="external" title="From your terminal">
                    <span><span class=dot></span>{format!("Connect to {}…", app.name)}{until}<Icon d=ICON_TERMINAL /></span>
                </a>
            </div>
        }
        .into_any(),
        Some(OpenBlocker::Starting) => view! {
            <div class="appo">
                <a class="btn" href=app.url.clone().unwrap_or_default() target="_blank" rel="noopener" title="Still starting">
                    <span><span class="dot go"></span>{format!("Open {}", app.name)}<Icon d=ICON_OUT /></span>
                </a>
            </div>
        }
        .into_any(),
        Some(why) => {
            let label = match why {
                OpenBlocker::Coming => format!("{} · after a restart", app.name),
                _ => app.name.clone(),
            };
            view! {
                <div class="appo">
                    <span class="btn" aria-disabled="true"><span><span class="dot off"></span>{label}</span></span>
                </div>
            }
            .into_any()
        }
    }
}

/// An app's other ways in, each with a fresh one-time link: on another
/// device, here again, as when its session here ended, and in its desktop
/// app. None for an app without a sign-in of its own, which opens at its
/// address.
#[component]
fn MoreMenu(ws: String, app: App, device: Callback<(String, String)>) -> impl IntoView {
    if !app.open_link {
        return ().into_any();
    }
    let page = format!("/w/{ws}/open/{}", app.id);
    let close = |ev: &leptos::ev::MouseEvent| {
        let menu = ev
            .target()
            .and_then(|t| wasm_bindgen::JsCast::dyn_into::<web_sys::Element>(t).ok())
            .and_then(|el| el.closest("details").ok().flatten());
        if let Some(m) = menu {
            let _ = m.remove_attribute("open");
        }
    };
    let other = {
        let (id, name) = (app.id.clone(), app.name.clone());
        view! {
            <a
                href=page.clone()
                rel="external"
                on:click=move |ev| {
                    ev.prevent_default();
                    close(&ev);
                    device.run((id.clone(), name.clone()));
                }
            >
                <Icon d=ICON_PHONE />
                "Open on another device…"
            </a>
            <form method="post" action="/api/open" target="_blank">
                <input type="hidden" name="ws" value=ws.clone() />
                <input type="hidden" name="app" value=app.id.clone() />
                <button>
                    <Icon d=ICON_LINK />
                    "Open with a new link"
                </button>
            </form>
        }
    };
    // The desktop app opens from the address the link is in: without
    // JavaScript, the open page opens the app here instead.
    let desktop = app.desktop.clone().map(|desktop| {
        let (ws, id) = (ws.clone(), app.id.clone());
        view! {
            <a
                href=page.clone()
                rel="external"
                on:click=move |ev| {
                    ev.prevent_default();
                    close(&ev);
                    let (ws, id) = (ws.clone(), id.clone());
                    leptos::task::spawn_local(async move {
                        match api::make_desktop_link(ws, id).await {
                            Ok(address) => {
                                let _ = window().location().set_href(&address);
                            }
                            Err(e) => {
                                let _ = window().alert_with_message(&format!("Couldn't make a link. {e}"));
                            }
                        }
                    });
                }
            >
                <Icon d=ICON_DESKTOP />
                {format!("Open in {desktop}")}
            </a>
        }
    });
    view! {
        <details class="more">
            <summary class="btn" aria-label=format!("More for {}", app.name)>
                <Icon d=ICON_DOTS />
            </summary>
            <div class="pop">{other}{desktop}</div>
        </details>
    }
    .into_any()
}

/// The dialog with a one-time link to an app for another device, and its
/// QR code.
#[component]
fn DeviceDialog(name: String, make: (ServerAction<MakeDeviceLink>, RwSignal<String>)) -> impl IntoView {
    let (make, app) = make;
    let body = move || {
        if make.pending().get() {
            return view! { <p class="small">"Making a link…"</p> }.into_any();
        }
        match make.value().get() {
            Some(Ok(d)) => {
                let link = d.link.clone();
                view! {
                    <div class="qr">
                        <svg viewBox=format!("0 0 {0} {0}", d.size) role="img" aria-label="QR code of the link">
                            <path d=d.qr />
                        </svg>
                    </div>
                    <div class="linkrow">
                        <input readonly aria-label="Link" value=d.link.clone() />
                        <button
                            type="button"
                            class="btn"
                            on:click=move |_| {
                                let _ = window().navigator().clipboard().write_text(&link);
                            }
                        >
                            <Icon d=ICON_COPY />
                            "Copy"
                        </button>
                    </div>
                }
                .into_any()
            }
            Some(Err(e)) => view! {
                <div class="err">
                    <b>"Couldn't make a link."</b>
                    {e.to_string()}
                </div>
            }
            .into_any(),
            None => ().into_any(),
        }
    };
    view! {
        <dialog id=format!("device-{name}") class="dlg" aria-labelledby=format!("device-{name}-h")>
            <h2 id=format!("device-{name}-h")>"Open " {move || app.get()} " on another device"</h2>
            <p class="small">"Works once, for whoever has it."</p>
            {body}
            <div class="acts">
                <button class="btn q" type="button" on:click=move |ev| close_dialog(&ev)>
                    "Done"
                </button>
            </div>
        </dialog>
    }
}

/// The apps a workspace made at run time has, as checkboxes: in its dialog
/// on the panel, or on its own page.
#[component]
fn AppsForm(
    ws: Workspace,
    offered: Vec<AppInfo>,
    #[prop(optional)] dialog: bool,
    #[prop(optional)] error: String,
) -> impl IntoView {
    let name = ws.name.clone();
    // What its config has: not an app that goes with the next start.
    let has: Vec<String> = ws.apps.iter().filter(|a| ws.stage(&a.id) != Stage::Going).map(|a| a.id.clone()).collect();
    let boxes = offered
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let url = workbench_model::apps::app_url(&ws.url, &a.id);
            let host = url.split_once("://").map_or(url.clone(), |(_, h)| h.to_owned());
            let opens = if a.terminal {
                view! { <small>"Terminal · " <span class="mono">{ws.host().to_owned()}</span></small> }.into_any()
            } else {
                view! { <small>"Browser · " <span class="mono">{host}</span></small> }.into_any()
            };
            view! {
                <label class="check">
                    <input type="checkbox" name=format!("apps[{i}]") value=a.id.clone() checked=has.contains(&a.id) />
                    <span><b>{a.name.clone()}</b></span>
                    {opens}
                </label>
            }
        })
        .collect_view();
    let stopped = ws.state == State::Stopped;
    let cancel = if dialog {
        view! { <button type="button" class="btn q" on:click=move |ev| close_dialog(&ev)>"Cancel"</button> }.into_any()
    } else {
        view! { <a class="btn q" href=format!("/?w={name}")>"Cancel"</a> }.into_any()
    };
    let save = if stopped {
        view! { <button class="btn p">"Save"</button> }.into_any()
    } else {
        view! {
            <button class="btn">"Save"</button>
            <button class="btn p" name="restart" value="true">"Save and restart"</button>
        }
        .into_any()
    };
    view! {
        <h2 id=format!("apps-{name}-h")>"Apps in " <span class="mono">{name.clone()}</span></h2>
        {(!error.is_empty()).then(|| view! { <div class="err"><b>{error.clone()}</b></div> })}
        <form class="form" method="post" action="/api/apps">
            <input type="hidden" name="ws" value=name.clone() />
            {boxes}
            {(!stopped).then(|| view! { <p class="small">"Changes take effect on the next restart."</p> })}
            <div class="acts">{cancel} {save}</div>
        </form>
    }
}

/// The field of the most memory a VM grows to, in GiB from `lo` to `hi`,
/// or `auto` where the front offers it: as far as its node has memory, at
/// most `hi` GiB now. `then` follows its hint, and `list` names its suggestions,
/// one per page.
fn memory_input(lo: i64, hi: i64, auto: bool, value: String, then: &str, list: String) -> AnyView {
    if auto {
        view! {
            <input name="memory_gib" type="text" inputmode="numeric" pattern="auto|[0-9]+" list=list.clone() required value=value />
            <datalist id=list>
                <option value="auto"></option>
            </datalist>
            <small>{format!("GiB, {lo} to {hi}, or auto (its node's memory). {then}")}</small>
        }
        .into_any()
    } else {
        view! {
            <input name="memory_gib" type="number" min=lo max=hi required value=value />
            <small>{format!("GiB, {lo} to {hi}. {then}")}</small>
        }
        .into_any()
    }
}

/// The most memory a workspace made at run time grows to, which an admin
/// changes within `range`, in GiB, or to `auto` where the front offers it:
/// in its dialog on the panel, or on its own page.
#[component]
fn MemoryForm(
    ws: Workspace,
    range: (i64, i64),
    auto: bool,
    #[prop(optional)] dialog: bool,
    #[prop(optional)] error: String,
) -> impl IntoView {
    let name = ws.name.clone();
    let (lo, hi) = range;
    let now =
        if ws.memory_auto { "auto".to_owned() } else { ((ws.max_memory_bytes + (1 << 30) - 1) >> 30).to_string() };
    let stopped = ws.state == State::Stopped;
    let save = if stopped {
        view! { <button class="btn p">"Save"</button> }.into_any()
    } else {
        view! {
            <button class="btn">"Save"</button>
            <button class="btn p" name="restart" value="true">"Save and restart"</button>
        }
        .into_any()
    };
    let cancel = if dialog {
        view! { <button type="button" class="btn q" on:click=move |ev| close_dialog(&ev)>"Cancel"</button> }.into_any()
    } else {
        view! { <a class="btn q" href=format!("/?w={name}")>"Cancel"</a> }.into_any()
    };
    view! {
        <h2 id=format!("memory-{name}-h")>"Memory of " <span class="mono">{name.clone()}</span></h2>
        {(!error.is_empty()).then(|| view! { <div class="err"><b>{error.clone()}</b></div> })}
        <form class="form" method="post" action="/api/memory">
            <input type="hidden" name="ws" value=name.clone() />
            <label>
                <span>"Max memory"</span>
                {memory_input(
                    lo,
                    hi,
                    auto,
                    now,
                    &format!("Boots with {} GiB.", gib(ws.boot_memory_bytes)),
                    format!("memory-sizes-{name}"),
                )}
            </label>
            {(!stopped).then(|| view! { <p class="small">"Takes effect on the next restart."</p> })}
            <div class="acts">{cancel} {save}</div>
        </form>
    }
}

/// The menus, the ⋯ of an app and the viewer's, close as a press lands
/// outside them, or on Escape, like any other menu.
fn close_menus_outside() {
    use wasm_bindgen::JsCast;
    let close = |inside: Option<web_sys::Node>| {
        let Ok(open) = document().query_selector_all("details.more[open], details.me[open]") else { return };
        for i in 0..open.length() {
            let Some(menu) = open.item(i).and_then(|n| n.dyn_into::<web_sys::Element>().ok()) else { continue };
            if !inside.as_ref().is_some_and(|n| menu.contains(Some(n))) {
                let _ = menu.remove_attribute("open");
            }
        }
    };
    let press = window_event_listener(leptos::ev::pointerdown, move |e| {
        close(e.target().and_then(|t| t.dyn_into::<web_sys::Node>().ok()));
    });
    let escape = window_event_listener(leptos::ev::keydown, move |e| {
        if e.key() == "Escape" {
            close(None);
        }
    });
    on_cleanup(move || {
        press.remove();
        escape.remove();
    });
}

/// Follows `/events`: every message is the viewer's snapshot.
fn follow_events(snap: RwSignal<Snapshot>, lost: RwSignal<Option<String>>, filter: Filter) {
    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;
    let url = if filter == Filter::All { "/events".to_owned() } else { format!("/events?f={}", filter.as_str()) };
    let Ok(events) = web_sys::EventSource::new(&url) else { return };
    // The stream ends with the page that follows it.
    let open = send_wrapper::SendWrapper::new(events.clone());
    on_cleanup(move || open.close());
    let last_good = RwSignal::new(String::new());
    let now = || js_sys::Date::new_0().to_locale_time_string("en-GB").as_string().unwrap_or_default();
    last_good.set(now());
    let on_rows = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |e: web_sys::MessageEvent| {
        if let Some(s) = e.data().as_string().and_then(|raw| serde_json::from_str::<Snapshot>(&raw).ok()) {
            snap.set(s);
            last_good.set(now());
            lost.set(None);
        }
    });
    let _ = events.add_event_listener_with_callback("rows", on_rows.as_ref().unchecked_ref());
    let on_lost = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| lost.set(Some(last_good.get_untracked())));
    let _ = events.add_event_listener_with_callback("lost", on_lost.as_ref().unchecked_ref());
    events.set_onerror(Some(on_lost.as_ref().unchecked_ref()));
    on_rows.forget();
    on_lost.forget();
}

/// The list's keys: `J`/`K` move, `↵` opens, `C` opens the console, `R`
/// restarts, `/` or `Ctrl K` finds. They press the buttons a
/// click would, so they never act on their own.
fn keys(list: Memo<List>, snap: RwSignal<Snapshot>, find: RwSignal<String>, select: Callback<String>) {
    use wasm_bindgen::JsCast;
    let press = |scope: Option<web_sys::Element>, key: &str| {
        let Some(scope) = scope else { return };
        let Ok(all) = scope.query_selector_all(&format!("[data-key=\"{key}\"]")) else { return };
        for i in 0..all.length() {
            let Some(el) = all.item(i).and_then(|n| n.dyn_into::<web_sys::HtmlElement>().ok()) else { continue };
            if el.closest("[hidden]").ok().flatten().is_none() {
                el.click();
                return;
            }
        }
    };
    let handle = window_event_listener(leptos::ev::keydown, move |e: web_sys::KeyboardEvent| {
        let doc = document();
        let target = e.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok());
        let typing =
            target.as_ref().and_then(|t| t.closest("input, textarea, select, .xterm").ok().flatten()).is_some();
        let find_el = doc.get_element_by_id("find").and_then(|el| el.dyn_into::<web_sys::HtmlInputElement>().ok());
        let key = e.key();
        if let Some(f) = &find_el {
            if (key == "k" && (e.ctrl_key() || e.meta_key())) || (key == "/" && !typing) {
                e.prevent_default();
                let _ = f.focus();
                f.select();
                return;
            }
            if target.as_ref().is_some_and(|t| t.id() == "find") {
                match key.as_str() {
                    "Escape" => {
                        find.set(String::new());
                        let _ = f.blur();
                    }
                    "Enter" => {
                        if let Some(first) = visible_rows(list, snap, find).first() {
                            select.run(first.clone());
                        }
                        let _ = f.blur();
                    }
                    _ => {}
                }
                return;
            }
        }
        if typing
            || e.ctrl_key()
            || e.meta_key()
            || e.alt_key()
            || doc.query_selector("dialog[open]").ok().flatten().is_some()
        {
            return;
        }
        let names = visible_rows(list, snap, find);
        let current = list.with_untracked(|l| l.selected.clone());
        let i = current.as_ref().and_then(|c| names.iter().position(|n| n == c));
        let peek = doc.query_selector(".peek.sel").ok().flatten();
        match key.as_str() {
            "j" | "ArrowDown" if !names.is_empty() => {
                e.prevent_default();
                select.run(names[i.map_or(0, |i| (i + 1).min(names.len() - 1))].clone());
            }
            "k" | "ArrowUp" if !names.is_empty() => {
                e.prevent_default();
                select.run(names[i.map_or(0, |i| i.saturating_sub(1))].clone());
            }
            "Enter" if target.as_ref().is_some_and(|t| t.tag_name() == "BODY") => {
                press(doc.query_selector(".r.sel .act").ok().flatten(), "enter");
            }
            "c" => press(peek, "c"),
            "r" => press(peek, "r"),
            _ => {}
        }
    });
    on_cleanup(move || handle.remove());
}

/// The names of the rows shown, in order.
fn visible_rows(list: Memo<List>, snap: RwSignal<Snapshot>, find: RwSignal<String>) -> Vec<String> {
    let q = find.get_untracked().trim().to_lowercase();
    list.with_untracked(|l| {
        snap.with_untracked(|s| {
            l.groups
                .iter()
                .flat_map(|g| g.rows.iter().map(|&i| s.rows[i].ws.name.clone()))
                .filter(|n| q.is_empty() || n.contains(&q))
                .collect()
        })
    })
}

#[component]
fn HostPage() -> impl IntoView {
    let data = Resource::new_blocking(|| (), |()| api::get_host());
    view! {
        <Title text="Host · workbench" />
        <Suspense>
            {move || Suspend::new(async move {
                match data.await {
                    Ok((snap, host)) => view! { <Host snap host /> }.into_any(),
                    Err(e) if e.to_string().contains("for admins") => view! { <Forbidden viewer=None /> }.into_any(),
                    Err(e) => view! { <Unreachable detail=e.to_string() /> }.into_any(),
                }
            })}
        </Suspense>
    }
}

#[component]
fn Host(snap: Snapshot, host: HostView) -> impl IntoView {
    let viewer = snap.viewer.clone();
    let snap = Signal::stored(snap);
    let targets: Vec<Target> = host.nodes.iter().filter(|n| n.node.takes()).map(Target::of).collect();
    let body = host.nodes.into_iter().map(|n| view! { <NodePanel n targets=targets.clone() /> }).collect_view();
    view! {
        <div class="app">
            <Top viewer />
            <div class="lay np">
                <Side snap nav="host" />
                <section class="main">
                    <div class="bar">
                        <h1>"Host"</h1>
                        <span class="chips small">{format!("updated {}", host.at)}</span>
                    </div>
                    <div class="hostw">
                        {body}
                        {host.quotas.map(|q| view! { <QuotasPanel q /> })}
                    </div>
                </section>
            </div>
        </div>
    }
}

/// A node's memory: one bar of its total, what each pool holds and waits
/// for, the reserve and what's free, then a row per pool.
#[component]
fn Memory(total: i64, reserve: i64, free: i64, pools: Vec<PoolView>) -> impl IntoView {
    let bar = |i: usize| if i == 0 { "sw1" } else { "sw2" };
    let committed = pools
        .iter()
        .enumerate()
        .map(|(i, p)| {
            view! { <i class=bar(i) style=format!("width: {}%", pct(p.committed, total)) title=p.name.clone()></i> }
        })
        .collect_view();
    let pending = pools
        .iter()
        .filter(|p| p.pending > 0)
        .map(|p| {
            view! {
                <i class="sw3" style=format!("width: {}%", pct(p.pending, total)) title=format!("{} waiting", p.name)></i>
            }
        })
        .collect_view();
    let waiting: i64 = pools.iter().map(|p| p.pending).sum();
    let legend = pools
        .iter()
        .enumerate()
        .map(|(i, p)| view! { <span><i class=bar(i)></i>{format!("{} {} GiB", p.name, gib(p.committed))}</span> })
        .collect_view();
    let pool_rows = pools
        .iter()
        .map(|p| {
            view! {
                <div role="row">
                    <span class="mono">{p.name.clone()}</span>
                    <span class="num">{format!("{} GiB", gib(p.committed))}</span>
                    <span class="num">{if p.pending > 0 { format!("{} GiB", gib(p.pending)) } else { "—".into() }}</span>
                    <span>{if p.denied.is_empty() { "—".to_owned() } else { p.denied.clone() }}</span>
                    {if p.stale {
                        view! { <span class="stale">{p.report.clone()}</span> }.into_any()
                    } else {
                        view! { <span class="small">{p.report.clone()}</span> }.into_any()
                    }}
                </div>
            }
        })
        .collect_view();
    view! {
        <div class="hbar">
            {committed}
            {pending}
            <i class="sw4" style=format!("width: {}%", pct(reserve, total)) title="reserve"></i>
        </div>
        <div class="legend">
            {legend}
            <span><i class="sw3"></i>{format!("waiting {} GiB", gib(waiting))}</span>
            <span><i class="sw4"></i>{format!("reserve {} GiB", gib(reserve))}</span>
            <span><i class="sw5"></i>{format!("free {} GiB", gib(free))}</span>
        </div>
        <div class="tbl" role="table">
            <div class="hd" role="row">
                <span>"Pool"</span>
                <span class="num">"Holds"</span>
                <span class="num">"Waiting"</span>
                <span>"Last denied"</span>
                <span>"Report"</span>
            </div>
            {pool_rows}
        </div>
    }
}

/// A disk's size, in bytes, as whole GiB or with one decimal.
fn disk_gib(bytes: u64) -> String {
    gib(i64::try_from(bytes).unwrap_or(i64::MAX))
}

/// A node a workspace may move to: one that takes moves, with its free
/// memory and disk.
#[derive(Debug, Clone)]
struct Target {
    name: String,
    free: i64,
    disk_free: u64,
}

impl Target {
    fn of(n: &NodeSection) -> Self {
        let (free, disk_free) = n.node.host.as_ref().map_or((0, 0), |h| (h.free(), h.disk_free));
        Target { name: n.node.name.clone(), free, disk_free }
    }
}

/// A node's section of a front's host page: its state, Close or Reopen,
/// its memory and disk as it says them, and its workspaces, each made at
/// run time with Move….
#[component]
fn NodePanel(n: NodeSection, targets: Vec<Target>) -> impl IntoView {
    let NodeSection { node: n, closed, pools, workspaces } = n;
    let name = n.name.clone();
    // Closed or not, whether it answers: a node closed for maintenance stays
    // closed while it is down.
    let (label, value, title) = if closed {
        ("Reopen", "false", "Takes new workspaces and moves again")
    } else {
        ("Close", "true", "Stops new workspaces and moves; running ones stay")
    };
    let toggle = view! {
        <form method="post" action="/api/node">
            <input type="hidden" name="node" value=name.clone() />
            <input type="hidden" name="closed" value=value />
            <button class="btn" title=title>{format!("{label} {name}")}</button>
        </form>
    };
    let also_closed =
        (closed && n.state != NodeState::Closed).then(|| view! { <span class="ns closed">"closed"</span> });
    let says = match n.state {
        NodeState::Up => None,
        NodeState::Closed => Some("Takes no new workspaces or moves."),
        NodeState::Unreachable => {
            Some("Not answering. Actions on its workspaces wait; their apps still answer while their VMs run.")
        }
        NodeState::OtherVersion => Some("Another build. Deploy it to control its workspaces; their apps still answer."),
    };
    let note = says.map(|text| {
        let class = if n.state == NodeState::Closed { "note" } else { "note bad" };
        let detail = (!n.detail.is_empty()).then(|| view! { <span class="small">{format!(" {}", n.detail)}</span> });
        view! { <div class=class><b>{text}</b>{detail}</div> }
    });
    let memory = n.host.as_ref().map(|h| {
        view! {
            <Memory total=h.mem_total reserve=h.reserve free=h.free() pools />
            <p class="nodedisk">
                {format!(
                    "Disk free · {} of {} GiB · Workspaces' max memory · {} GiB",
                    disk_gib(h.disk_free),
                    disk_gib(h.disk_total),
                    gib(h.max_memory),
                )}
            </p>
        }
    });
    let sizes = n.host.as_ref().map(|h| {
        view! {
            <span>{format!("{} GiB total", gib(h.mem_total))}</span>
            <span class="rt">{format!("{} GiB free", gib(h.free()))}</span>
        }
    });
    let rows = if workspaces.is_empty() {
        view! {
            <div>
                <span></span>
                <span class="small">"No workspaces"</span>
            </div>
        }
        .into_any()
    } else {
        workspaces
            .iter()
            .map(|w| {
                let to: Vec<Target> = targets.iter().filter(|t| t.name != w.node).cloned().collect();
                view! { <NodeRow ws=w.clone() targets=to /> }
            })
            .collect_view()
            .into_any()
    };
    view! {
        <section class="panel" aria-label=format!("Node {name}")>
            <header>
                <h2>"Node " <span class="mono">{name.clone()}</span></h2>
                <span class=format!("ns {}", n.state.label().replace(' ', "-"))>{n.state.label()}</span>
                {also_closed}
                {sizes}
                <span class:rt=n.host.is_none()>{toggle}</span>
            </header>
            {note}
            {memory}
            <div class="tbl nws" role="table">
                <div class="hd" role="row">
                    <span></span>
                    <span>"Workspace"</span>
                    <span>"Owner"</span>
                    <span class="num">"Now"</span>
                    <span class="num">"Boot"</span>
                    <span class="num">"Most"</span>
                    <span class="num">"Disk"</span>
                    <span></span>
                </div>
                {rows}
            </div>
        </section>
    }
}

/// A workspace on a node's section: its memory and disk, and Move… for
/// one made at run time, in a dialog or on its own page.
#[component]
fn NodeRow(ws: Workspace, targets: Vec<Target>) -> impl IntoView {
    let name = ws.name.clone();
    let act = if !ws.configured {
        view! { <span class="small">"not in the registry"</span> }.into_any()
    } else if !ws.self_service {
        view! { <span class="small" title="Change its node in Nix and deploy">"declared in Nix"</span> }.into_any()
    } else if waits_for_node(ws.state) {
        view! { <span class="btn" aria-disabled="true">"Move…"</span> }.into_any()
    } else {
        let id = format!("move-{name}");
        let click = id.clone();
        view! {
            <a class="btn" href=format!("/w/{name}/move") data-dialog=id.clone() on:click=move |ev| open_dialog(&ev, &click)>
                "Move…"
            </a>
            <dialog id=id class="dlg" aria-labelledby=format!("move-{name}-h")>
                <MoveForm ws=ws.clone() targets dialog=true />
            </dialog>
        }
        .into_any()
    };
    let sized = |b: i64| if b > 0 { format!("{} GiB", gib(b)) } else { "—".into() };
    view! {
        <div role="row">
            <span class=format!("dot {}", ws.state.dot()) title=ws.state.label()></span>
            <a class="mono" href=format!("/?w={name}")>{name.clone()}</a>
            <span>{if ws.owner.is_empty() { "—".to_owned() } else { ws.owner.clone() }}</span>
            <span class="num">{sized(ws.memory_bytes)}</span>
            <span class="num">{sized(ws.boot_memory_bytes)}</span>
            <span class="num">{sized(ws.max_memory_bytes)}</span>
            <span class="num">{format!("{} GiB", disk_gib(ws.disk_bytes))}</span>
            <span class="act">{act}</span>
        </div>
    }
}

/// Where a workspace made at run time may move: each open node of the same
/// build but its own, with its free memory and disk. A declared one moves
/// by changing Nix.
#[component]
fn MoveForm(
    ws: Workspace,
    targets: Vec<Target>,
    #[prop(optional)] dialog: bool,
    #[prop(optional)] error: String,
) -> impl IntoView {
    let name = ws.name.clone();
    let head = view! { <h2 id=format!("move-{name}-h")>"Move " <span class="mono">{name.clone()}</span></h2> };
    let cancel = if dialog {
        view! { <button type="button" class="btn q" on:click=move |ev| close_dialog(&ev)>"Cancel"</button> }.into_any()
    } else {
        view! { <a class="btn q" href="/host">"Cancel"</a> }.into_any()
    };
    if !ws.self_service {
        return view! {
            {head}
            <p>"Change its " <code>"node"</code> " in Nix and deploy."</p>
            <div class="acts">{cancel}</div>
        }
        .into_any();
    }
    let none = targets.is_empty();
    let choices = if none {
        view! {
            <div class="none">
                <b>"No node can take it now."</b>
                "The others are closed, not answering or on another build."
            </div>
        }
        .into_any()
    } else {
        targets
            .iter()
            .enumerate()
            .map(|(i, t)| {
                view! {
                    <label class="check">
                        <input type="radio" name="node" value=t.name.clone() checked=i == 0 required />
                        <span><b class="mono">{t.name.clone()}</b></span>
                        <small>{format!("Memory {} GiB free · Disk {} GiB free", gib(t.free), disk_gib(t.disk_free))}</small>
                    </label>
                }
            })
            .collect_view()
            .into_any()
    };
    view! {
        {head}
        <p class="small">
            {format!("Now on {}. ", ws.node)}
            "Down while its disk is copied, about 6 min per 40 GiB. Its IP changes."
        </p>
        {(!error.is_empty()).then(|| view! { <div class="err"><b>{error.clone()}</b></div> })}
        <form class="form" method="post" action="/api/move">
            <input type="hidden" name="ws" value=name.clone() />
            <fieldset>
                <legend>"To"</legend>
                {choices}
            </fieldset>
            <div class="acts">
                {cancel}
                <button class="btn p" disabled=none>{format!("Move {name}")}</button>
            </div>
        </form>
    }
    .into_any()
}

/// A workspace's move page, `/w/<ws>/move`, for admins: the
/// host page's dialog without JavaScript, and where a refused move comes
/// back to.
#[component]
fn MovePage() -> impl IntoView {
    let params = use_params_map();
    let query = use_query_map();
    let data = Resource::new_blocking(|| (), |()| api::get_host());
    view! {
        <Suspense>
            {move || Suspend::new(async move {
                let name = params.with_untracked(|p| p.get("ws").unwrap_or_default());
                let error = query.with_untracked(|q| q.get("error").unwrap_or_default());
                match data.await {
                    Ok((snap, host)) => {
                        let nodes = host.nodes;
                        let found = nodes.iter().flat_map(|n| &n.workspaces).find(|w| w.name == name && w.configured);
                        let Some(ws) = found.cloned() else {
                            return view! { <Forbidden viewer=Some(snap.viewer) /> }.into_any();
                        };
                        if !error.is_empty() {
                            set_status(422);
                        }
                        let targets =
                            nodes.iter().filter(|n| n.node.takes() && n.node.name != ws.node).map(Target::of).collect();
                        view! {
                            <Title text=format!("Move {name} · workbench") />
                            <div class="app">
                                <Top viewer=snap.viewer />
                                <main class="solo">
                                    <div class="card"><MoveForm ws targets error /></div>
                                </main>
                            </div>
                        }
                        .into_any()
                    }
                    Err(e) if e.to_string().contains("for admins") => view! { <Forbidden viewer=None /> }.into_any(),
                    Err(e) => view! { <Unreachable detail=e.to_string() /> }.into_any(),
                }
            })}
        </Suspense>
    }
}

/// The confirmation pages of start, stop, restart and destroy, and the
/// apps page, at `/w/<ws>/<action>`.
#[component]
fn ActionPage() -> impl IntoView {
    let params = use_params_map();
    let query = use_query_map();
    with_snapshot(move |snap| {
        let name = params.with_untracked(|p| p.get("ws").unwrap_or_default());
        let action = params.with_untracked(|p| p.get("action").unwrap_or_default());
        let (error, detail) =
            query.with_untracked(|q| (q.get("error").unwrap_or_default(), q.get("detail").unwrap_or_default()));
        let viewer = snap.viewer.clone();
        let Some(ws) = snap.find(&name).map(|r| r.ws.clone()).filter(|ws| ws.configured) else {
            return view! { <Forbidden viewer=Some(viewer) /> }.into_any();
        };
        let body = if action == "apps" && ws.self_service && !snap.apps.is_empty() {
            if !error.is_empty() {
                set_status(422);
            }
            view! { <AppsForm ws offered=snap.apps.clone() error /> }.into_any()
        } else if let (true, true, Some(range)) = (
            action == "memory",
            ws.self_service && viewer.admin && !waits_for_node(ws.state),
            snap.memory_gib_on(&ws.node),
        ) {
            if !error.is_empty() {
                set_status(422);
            }
            let auto = snap.memory_auto;
            view! { <MemoryForm ws range auto error /> }.into_any()
        } else if action == "destroy" && ws.self_service {
            view! { <DestroyPage ws error detail /> }.into_any()
        } else if let Ok(verb) = action.parse::<Verb>() {
            view! { <ConfirmPage ws verb error detail /> }.into_any()
        } else {
            return view! { <Forbidden viewer=Some(viewer) /> }.into_any();
        };
        let title = if action == "apps" {
            format!("Apps in {name} · workbench")
        } else if action == "memory" {
            format!("Memory of {name} · workbench")
        } else if action == "destroy" {
            format!("Destroy {name} · workbench")
        } else {
            format!("{} {name} · workbench", action.parse::<Verb>().map_or("", Verb::label))
        };
        view! {
            <Title text=title />
            <div class="app">
                <Top viewer />
                <main class="solo">
                    <div class="card">{body}</div>
                </main>
            </div>
        }
        .into_any()
    })
}

#[component]
fn ConfirmPage(ws: Workspace, verb: Verb, error: String, detail: String) -> impl IntoView {
    let name = ws.name.clone();
    let back = format!("/?w={name}");
    match error.as_str() {
        "busy" => {
            set_status(409);
            view! {
                <h1><span class="mono">{name.clone()}</span>{ws.state.busy_suffix()}</h1>
                <p>
                    {match ws.state {
                        State::Moving => "Try again once it's there.",
                        State::Unreachable => "Try again once its node answers.",
                        _ => "Wait until it's done, then try again.",
                    }}
                </p>
                <div class="acts"><a class="btn p" href=back>"Back to workspaces"</a></div>
            }
            .into_any()
        }
        "failed" => {
            set_status(502);
            view! {
                <h1>{format!("Couldn't {verb} ")}<span class="mono">{name.clone()}</span></h1>
                <div class="err">
                    <b>"systemd refused."</b>
                    <details open><summary>"Details"</summary><pre>{detail}</pre></details>
                </div>
                <div class="acts"><a class="btn p" href=back>"Back to workspaces"</a></div>
            }
            .into_any()
        }
        _ => {
            let text = match verb {
                Verb::Restart => view! { <RestartText name=name.clone() /> }.into_any(),
                Verb::Stop => view! { <StopText name=name.clone() /> }.into_any(),
                Verb::Start => view! { <h1>"Start " <span class="mono">{name.clone()}</span> "?"</h1> }.into_any(),
            };
            let class = if verb == Verb::Stop { "danger" } else { "p" };
            view! {
                {text}
                <div class="acts">
                    <ControlForm ws=name.clone() verb class=class>{format!("{} {name}", verb.label())}</ControlForm>
                    <a class="btn q" href=back>"Cancel"</a>
                </div>
            }
            .into_any()
        }
    }
}

/// An app's open page, at `/w/<ws>/open/<app>`: it opens the app with a
/// one-time link, or says why it doesn't open.
#[component]
fn OpenPage() -> impl IntoView {
    let params = use_params_map();
    let query = use_query_map();
    with_snapshot(move |snap| {
        let get = |k: &str| params.with_untracked(|p| p.get(k).unwrap_or_default());
        let (name, id) = (get("ws"), get("app"));
        let (error, detail) =
            query.with_untracked(|q| (q.get("error").unwrap_or_default(), q.get("detail").unwrap_or_default()));
        let viewer = snap.viewer.clone();
        let Some(ws) = snap.find(&name).map(|r| r.ws.clone()).filter(|ws| ws.configured) else {
            return view! { <Forbidden viewer=Some(viewer) /> }.into_any();
        };
        let title = ws.app(&id).map_or_else(|| id.clone(), |a| a.name.clone());
        let forges = snap.forges.clone();
        let body = if let Some(app) = ws.app(&id).cloned() {
            view! { <OpenBody ws app error detail forges /> }.into_any()
        } else {
            set_status(404);
            view! {
                <h1><span class="mono">{name.clone()}</span>" has no app " <span class="mono">{id.clone()}</span></h1>
                <div class="acts"><a class="btn p" href=format!("/?w={name}")>"Back to workspaces"</a></div>
            }
            .into_any()
        };
        view! {
            <Title text=format!("Open {title} · workbench") />
            <div class="app">
                <Top viewer />
                <main class="solo">
                    <div class="card">{body}</div>
                </main>
            </div>
        }
        .into_any()
    })
}

#[component]
fn OpenBody(ws: Workspace, app: App, error: String, detail: String, forges: Vec<ForgeRow>) -> impl IntoView {
    let name = ws.name.clone();
    let page = format!("/w/{name}/open/{}", app.id);
    let console = format!("/w/{name}/console");
    let blocker = ws.open_blocker(&app.id);
    let kind = if error.is_empty() {
        match blocker {
            Some(OpenBlocker::Unknown) => "unknown",
            Some(OpenBlocker::NoAddress) => "no-address",
            _ if !forges.is_empty() => "forge",
            Some(OpenBlocker::Stopped) => "stopped",
            Some(OpenBlocker::Starting) => "starting",
            Some(OpenBlocker::Coming) => "coming",
            None if !app.open_link => "no-hook",
            None => "",
        }
        .to_owned()
    } else {
        error
    };
    let mono = |s: String| view! { <span class="mono">{s}</span> };
    let an = app.name.clone();
    let back = view! { <a class="btn q" href=format!("/?w={name}")>"Back to workspaces"</a> };
    let url = app.url.clone().unwrap_or_default();
    let body = match kind.as_str() {
        "forge" => {
            let steps = forges
                .iter()
                .map(|f| {
                    let why = format!("Needed before you open {an}: git in {name} signs in as you.");
                    view! { <ForgeStep forge=f.clone() why back=page.clone() /> }
                })
                .collect_view();
            view! {
                {steps}
                <div class="acts">{back}</div>
            }
            .into_any()
        }
        "no-address" => view! {
            <p>{format!("{an} has no address to open in a browser. Reach it from your terminal.")}</p>
            <div class="acts"><a class="btn p" href=format!("/?w={name}")>{format!("Open {name}'s panel")}</a></div>
        }
        .into_any(),
        "" => view! {
            <div class="acts">
                <form method="post" action="/api/open">
                    <input type="hidden" name="ws" value=name.clone() />
                    <input type="hidden" name="app" value=app.id.clone() />
                    <button class="btn p">{format!("Open {an}")} <Icon d=ICON_OUT /></button>
                </form>
                {back}
            </div>
        }
        .into_any(),
        "no-hook" => view! {
            <div class="acts"><a class="btn p" href=url.clone()>{format!("Open {an}")} <Icon d=ICON_OUT /></a>{back}</div>
        }
        .into_any(),
        "stopped" => view! {
            <div class="err"><b>{mono(name.clone())} " is stopped."</b></div>
            <div class="acts">
                <ControlForm ws=name.clone() verb=Verb::Start class="p">{format!("Start {name}")}</ControlForm>
                {back}
            </div>
        }
        .into_any(),
        "starting" => view! {
            <div class="err">
                <b>{format!("{an} isn't answering in ")} {mono(name.clone())} " yet."</b>
                "It may still be booting; the first boot after an update takes longer."
            </div>
            <div class="acts">
                <a class="btn p" href=page rel="external">"Try again"</a>
                <a class="btn" href=console rel="external">"Console"</a>
                {back}
            </div>
        }
        .into_any(),
        "coming" => view! {
            <div class="err">
                <b>{format!("{an} comes with the next restart of ")} {mono(name.clone())} "."</b>
            </div>
            <div class="acts">
                <a class="btn p" href=format!("/w/{name}/restart")>{format!("Restart {name}…")}</a>
                {back}
            </div>
        }
        .into_any(),
        "timeout" => view! {
            <div class="err"><b>{format!("{an} didn't answer within 90 seconds.")}</b></div>
            <div class="acts">
                <a class="btn p" href=page rel="external">"Try again"</a>
                <a class="btn" href=console rel="external">"Console"</a>
            </div>
        }
        .into_any(),
        "not-a-link" => view! {
            <div class="err">
                <b>{format!("{an} didn't return a link.")}</b>
                "Its sign-in hook must print one URL on " {mono(url.clone())} "."
            </div>
            <div class="acts"><a class="btn p" href=page rel="external">"Try again"</a></div>
        }
        .into_any(),
        _ => view! {
            <div class="err">
                <b>{format!("{an} couldn't make a sign-in link.")}</b>
                {(!detail.is_empty()).then(|| view! { <details open><summary>"Details"</summary><pre>{detail.clone()}</pre></details> })}
            </div>
            <div class="acts">
                <a class="btn p" href=page rel="external">"Try again"</a>
                <a class="btn" href=console rel="external">"Console"</a>
            </div>
        }
        .into_any(),
    };
    if !kind.is_empty() && kind != "no-hook" {
        set_status(match kind.as_str() {
            "forge" | "stopped" | "starting" | "coming" | "no-address" => 409,
            _ => 502,
        });
    }
    view! {
        <h1>{format!("Open {} in ", app.name)} <span class="mono">{name.clone()}</span></h1>
        {body}
    }
}

/// The Connect page of a workspace, at `/w/<ws>/connect`, or of its app
/// without an address, at `/w/<ws>/connect/<app>`: the command that sets
/// a computer up, with a fresh code, then how to reach either from it, and
/// the viewer's devices. A GET makes a code, which nothing spends until a
/// computer trades it.
#[component]
fn ConnectPage() -> impl IntoView {
    let params = use_params_map();
    let get = move |k: &str| params.with_untracked(|p| p.get(k).unwrap_or_default());
    let (name, id) = (get("ws"), get("app"));
    let asked = (name.clone(), id.clone());
    let data = Resource::new_blocking(move || asked.clone(), |(ws, app)| api::get_connect(ws, app));
    view! {
        <Suspense>
            {move || {
                let (name, id) = (name.clone(), id.clone());
                Suspend::new(async move {
                    match data.await {
                        Ok((snap, c)) if id.is_empty() => {
                            view! { <ConnectBody viewer=snap.viewer name app=None c /> }.into_any()
                        }
                        Ok((snap, c)) => match snap.find(&name).and_then(|r| r.ws.app(&id)).cloned() {
                            Some(app) => view! { <ConnectBody viewer=snap.viewer name app=Some(app) c /> }.into_any(),
                            None => view! { <NoTerminalApp name /> }.into_any(),
                        },
                        Err(e) if e.to_string().contains("isn't yours") => view! { <Forbidden viewer=None /> }.into_any(),
                        Err(e) if e.to_string().contains(NO_TERMINAL_APP) => view! { <NoTerminalApp name /> }.into_any(),
                        Err(e) => view! { <Unreachable detail=e.to_string() /> }.into_any(),
                    }
                })
            }}
        </Suspense>
    }
}

/// The Connect page of an app the workspace `name` hasn't, or one that
/// opens in a browser.
#[component]
fn NoTerminalApp(name: String) -> impl IntoView {
    set_status(404);
    view! {
        <Title text="No such app · workbench" />
        <div class="app">
            <main class="solo">
                <div class="card">
                    <h1><span class="mono">{name.clone()}</span>{format!(" has {NO_TERMINAL_APP}")}</h1>
                    <div class="acts"><a class="btn p" href=format!("/?w={name}")>"Back to workspaces"</a></div>
                </div>
            </main>
        </div>
    }
}

/// The Connect page of `app`, of the workspace `name`, or of its SSH
/// server without one.
#[component]
fn ConnectBody(viewer: Viewer, name: String, app: Option<App>, c: ConnectView) -> impl IntoView {
    let install = c.install();
    let (what, id, steps) = app.map_or_else(|| ("SSH".to_owned(), None, vec![]), |a| (a.name, Some(a.id), a.connect));
    let steps = if steps.is_empty() { vec!["In a terminal: `ssh @host@`".to_owned()] } else { steps };
    let mut steps = steps.iter().map(|s| connect_step(s, &c.host));
    let an = if id.is_some() { what.clone() } else { name.clone() };
    let first = steps.next().unwrap_or_default();
    let first = match copyable_step(&first) {
        Some((lead, text)) => view! {
            {(!lead.is_empty()).then(|| view! { <p class="stepnote">{lead}</p> })}
            <CopyBox text label=format!("Copy what reaches {an}") />
        }
        .into_any(),
        None => view! { <p class="stepnote">{inline_step(first)}</p> }.into_any(),
    };
    let more = steps.map(|parts| view! { <p class="stepnote">{inline_step(parts)}</p> }).collect_view();
    let reach = move |n: &'static str| {
        view! {
            <section class="step">
                <div class="sh"><span class="n">{n}</span><h2>{format!("Reach {an}")}</h2></div>
                {first}
                {more}
            </section>
        }
    };
    let set_up = view! {
        <p class="stepnote">
            {format!("Run it in a terminal on that computer (Linux). The code works once, for {CODE_MINUTES} minutes.")}
        </p>
        <CopyBox text=install label="Copy the setup command".to_owned() />
    };
    // Once a computer is set up, reaching the app comes first.
    let steps = if c.devices.is_empty() {
        view! {
            <section class="step">
                <div class="sh"><span class="n">"1"</span><h2>"Set this computer up"</h2><span class="meta">"once"</span></div>
                {set_up}
            </section>
            {reach("2")}
        }
        .into_any()
    } else {
        view! {
            {reach("1")}
            <details class="step">
                <summary class="sh">
                    <span class="n ok">"✓"</span>
                    <h2>"Another computer?"</h2>
                    <span class="btn q">"Set it up"</span>
                </summary>
                {set_up}
            </details>
        }
        .into_any()
    };
    let title = match &id {
        Some(_) => format!("Connect to {what} · workbench"),
        None => format!("Connect to {name} · workbench"),
    };
    let here = id.map_or_else(|| format!("/w/{name}/connect"), |id| format!("/w/{name}/connect/{id}"));
    view! {
        <Title text=title />
        <div class="app">
            <Top viewer />
            <main class="solo">
                <div class="card wide">
                    <a class="back" href=format!("/?w={name}")><Icon d=ICON_BACK />"Workspaces"</a>
                    <h1>{what} " " <span class="ws mono">{name.clone()}</span></h1>
                    {steps}
                    <section class="devsec">
                        <h3 class="label">"Your devices"</h3>
                        <DeviceList devices=c.devices back=here />
                    </section>
                </div>
            </main>
        </div>
    }
    .into_any()
}

/// A step's pieces, its commands as code.
fn inline_step(parts: Vec<(bool, String)>) -> impl IntoView {
    parts
        .into_iter()
        .map(|(code, text)| if code { view! { <code>{text}</code> }.into_any() } else { text.into_any() })
        .collect_view()
}

/// A command or name, whole, and a button that copies it, named `label`.
/// It says "Copied" only once the clipboard took the text: what is copied
/// here goes into a terminal. When it can't, the text is selected for the
/// person to copy.
#[component]
fn CopyBox(text: String, label: String) -> impl IntoView {
    // Whether the last click copied, once the clipboard answers.
    let copied = RwSignal::new(None::<bool>);
    let code = NodeRef::<leptos::html::Code>::new();
    let copy = text.clone();
    view! {
        <div class="copy">
            <code node_ref=code>{text}</code>
            <button
                type="button"
                class="btn"
                aria-label=label
                on:click=move |_| {
                    let copy = copy.clone();
                    leptos::task::spawn_local(async move {
                        let ok = copy_text(&copy).await;
                        if !ok
                            && let (Some(code), Ok(Some(selection))) = (code.get_untracked(), window().get_selection())
                        {
                            let _ = selection.select_all_children(&code);
                        }
                        copied.set(Some(ok));
                    });
                }
            >
                <Icon d=ICON_COPY />
                {move || match copied.get() {
                    None => "Copy",
                    Some(true) => "Copied",
                    Some(false) => "Selected. Copy it",
                }}
            </button>
        </div>
    }
}

/// Puts `text` on the clipboard; whether it took it. A page without the
/// Clipboard API, as one not served over HTTPS, has none to take it.
async fn copy_text(text: &str) -> bool {
    let navigator = window().navigator();
    let has_clipboard = js_sys::Reflect::get(&navigator, &"clipboard".into()).is_ok_and(|c| !c.is_undefined());
    has_clipboard && wasm_bindgen_futures::JsFuture::from(navigator.clipboard().write_text(text)).await.is_ok()
}

/// A person's devices, each with Revoke, which brings the form back to
/// `back`.
#[component]
fn DeviceList(devices: Vec<DeviceRow>, back: String) -> impl IntoView {
    if devices.is_empty() {
        return view! { <p class="devs-none">"No computer is set up yet."</p> }.into_any();
    }
    let rows = devices
        .into_iter()
        .map(|d| {
            let used = if d.last_used.is_empty() { "Never used".to_owned() } else { format!("Used {}", d.last_used) };
            view! {
                <form method="post" action="/api/revoke-device" data-device=d.id.clone()>
                    <input type="hidden" name="id" value=d.id.clone() />
                    <input type="hidden" name="back" value=back.clone() />
                    <div>
                        <b>{d.label.clone()}</b>
                        <span class="small">{format!("Set up {} · {used} · Expires {}", d.created, d.expires)}</span>
                    </div>
                    <button class="btn q bad" aria-label=format!("Revoke {}", d.label)>"Revoke"</button>
                </form>
            }
        })
        .collect_view();
    view! { <div class="devs">{rows}</div> }.into_any()
}

/// The viewer's devices, at `/devices`.
#[component]
fn DevicesPage() -> impl IntoView {
    let data = Resource::new_blocking(|| (), |()| api::get_devices());
    view! {
        <Title text="Your devices · workbench" />
        <Suspense>
            {move || Suspend::new(async move {
                match data.await {
                    Ok((viewer, devices)) => view! {
                        <div class="app">
                            <Top viewer />
                            <main class="solo">
                                <div class="card wide">
                                    <h1>"Your devices"</h1>
                                    <p>
                                        {format!("Each works for {DEVICE_DAYS} days, as long as you sign in here at least every {GROUPS_DAYS} days.")}
                                    </p>
                                    <DeviceList devices back="/devices".to_owned() />
                                    <p class="small">"Add a computer from SSH… on your workspace."</p>
                                    <div class="acts"><a class="btn q" href="/">"Back to workspaces"</a></div>
                                </div>
                            </main>
                        </div>
                    }
                    .into_any(),
                    Err(e) => view! { <Unreachable detail=e.to_string() /> }.into_any(),
                }
            })}
        </Suspense>
    }
}

/// GitHub's mark, from GitHub's Octicons (MIT).
const GITHUB_MARK: &str = "M8 0c4.42 0 8 3.58 8 8a8.013 8.013 0 0 1-5.45 7.59c-.4.08-.55-.17-.55-.38 0-.27.01-1.13.01-2.2 0-.75-.25-1.23-.54-1.48 1.78-.2 3.65-.88 3.65-3.95 0-.88-.31-1.59-.82-2.15.08-.2.36-1.02-.08-2.12 0 0-.67-.22-2.2.82-.64-.18-1.32-.27-2-.27-.68 0-1.36.09-2 .27-1.53-1.03-2.2-.82-2.2-.82-.44 1.1-.16 1.92-.08 2.12-.51.56-.82 1.28-.82 2.15 0 3.06 1.86 3.75 3.64 3.95-.23.2-.44.55-.51 1.07-.46.21-1.61.55-2.33-.66-.15-.24-.6-.83-1.23-.82-.67.01-.27.38.01.53.34.19.73.9.82 1.13.16.45.68 1.31 2.69.94 0 .67.01 1.3.01 1.49 0 .21-.15.45-.55.38A7.995 7.995 0 0 1 0 8c0-4.42 3.58-8 8-8Z";

/// A forge's mark, by its id: GitHub's, or none.
#[component]
fn ForgeMark(id: String) -> impl IntoView {
    (id == "github").then(|| {
        view! {
            <svg class="fmark" viewBox="0 0 16 16" aria-hidden="true">
                <path d=GITHUB_MARK />
            </svg>
        }
    })
}

/// A forge to connect before going on: why, and Connect, which comes back
/// to `back`.
#[component]
fn ForgeStep(forge: ForgeRow, why: String, back: String) -> impl IntoView {
    view! {
        <div class="gate" data-forge=forge.id.clone()>
            <ForgeMark id=forge.id.clone() />
            <div>
                <b>{format!("Connect {}", forge.name)}</b>
                <span class="small">{why}</span>
            </div>
            <a class="btn p" href=connect_path(&forge.id, &back) rel="external">"Connect"</a>
        </div>
    }
}

/// The fleet's forges, each with Connect, or Disconnect once connected.
#[component]
fn ForgeList(forges: Vec<ForgeRow>) -> impl IntoView {
    if forges.is_empty() {
        return view! { <p class="devs-none">"This host connects no Git account."</p> }.into_any();
    }
    let rows = forges
        .into_iter()
        .map(|f| match f.login {
            Some(login) => view! {
                <form method="post" action="/api/disconnect-forge" data-forge=f.id.clone()>
                    <input type="hidden" name="forge" value=f.id.clone() />
                    <ForgeMark id=f.id.clone() />
                    <div>
                        <b>{f.name.clone()}</b>
                        <span class="small">
                            {format!("{login} · Connected {} · ", f.since)}
                            <a href=f.install.clone() rel="external">"Install on your account"</a>
                        </span>
                    </div>
                    <button class="btn q bad" aria-label=format!("Disconnect {}", f.name)>"Disconnect"</button>
                </form>
            }
            .into_any(),
            None => view! {
                <form method="get" action=format!("/forges/{}/connect", f.id) data-forge=f.id.clone()>
                    <ForgeMark id=f.id.clone() />
                    <div>
                        <b>{f.name.clone()}</b>
                        <span class="small">"Not connected"</span>
                    </div>
                    <button class="btn p" aria-label=format!("Connect {}", f.name)>"Connect"</button>
                </form>
            }
            .into_any(),
        })
        .collect_view();
    view! { <div class="devs">{rows}</div> }.into_any()
}

/// The viewer's Git accounts, at `/forges`: what git in their workspaces
/// signs in with.
#[component]
fn ForgesPage() -> impl IntoView {
    let data = Resource::new_blocking(|| (), |()| api::get_forges());
    let query = use_query_map();
    view! {
        <Title text="Git accounts · workbench" />
        <Suspense>
            {move || Suspend::new(async move {
                match data.await {
                    Ok((viewer, forges)) => {
                        let error = query
                            .with_untracked(|q| {
                                let id = q.get("forge").unwrap_or_default();
                                let name = forges.iter().find(|f| f.id == id).map(|f| f.name.clone())?;
                                connect_error(&q.get("error")?, &name)
                            });
                        view! {
                            <div class="app">
                                <Top viewer />
                                <main class="solo">
                                    <div class="card wide">
                                        <h1>"Git accounts"</h1>
                                        <p>"Git in your workspaces signs in with these, as you."</p>
                                        {error.map(|e| view! { <div class="err"><b>{e}</b></div> })}
                                        <ForgeList forges />
                                        <div class="acts"><a class="btn q" href="/">"Back to workspaces"</a></div>
                                    </div>
                                </main>
                            </div>
                        }
                        .into_any()
                    }
                    Err(e) => view! { <Unreachable detail=e.to_string() /> }.into_any(),
                }
            })}
        </Suspense>
    }
}

/// The shared serial console.
#[component]
fn ConsolePage() -> impl IntoView {
    let params = use_params_map();
    with_snapshot(move |snap| {
        let name = params.with_untracked(|p| p.get("ws").unwrap_or_default());
        let viewer = snap.viewer.clone();
        let Some(ws) = snap.find(&name).map(|r| r.ws.clone()).filter(|ws| ws.configured) else {
            return view! { <Forbidden viewer=Some(viewer) /> }.into_any();
        };
        #[cfg(feature = "ssr")]
        crate::server::page_csp(true);
        let viewers = RwSignal::new(String::new());
        let me = viewer.name.clone();
        {
            let name = name.clone();
            Effect::new(move |_| crate::term::attach(&name, &me, viewers));
        }
        let restart_id = format!("restart-{name}");
        view! {
            <Title text=format!("{name} console · workbench") />
            <link rel="stylesheet" href="/assets/xterm/xterm.css" />
            <script src="/assets/xterm/xterm.js"></script>
            <div class="app">
                <Top viewer=viewer.clone() />
                <div class="cbar">
                    <a class="back" href=format!("/?w={name}")>
                        <Icon d=ICON_BACK />
                        "Workspaces"
                    </a>
                    <span class="x">"/"</span>
                    <b class="mono">{name.clone()}</b>
                    <span class="st">
                        <span class=format!("dot {}", ws.state.dot())></span>
                        {ws.state.label()}
                    </span>
                    <div class="r2">
                        <span class="small" id="viewers">{move || viewers.get()}</span>
                        {(!ws.state.changing())
                            .then(|| {
                                let id = restart_id.clone();
                                view! {
                                    <a
                                        class="btn"
                                        href=format!("/w/{name}/restart")
                                        data-dialog=id.clone()
                                        on:click=move |ev| open_dialog(&ev, &id)
                                    >
                                        <Icon d=ICON_RESTART />
                                        "Restart…"
                                    </a>
                                }
                            })}
                    </div>
                </div>
                <div class="term" id="term" data-ws=name.clone()>
                    <noscript>"The console needs JavaScript."</noscript>
                </div>
                <ConfirmDialog
                    name=name.clone()
                    verb=Verb::Restart
                    stay=true
                    note="The boot menu shows here; any key stops its countdown."
                />
            </div>
        }
        .into_any()
    })
}

/// The New workspace page, for whoever may make one.
#[component]
fn NewPage() -> impl IntoView {
    let data = Resource::new_blocking(|| (), |()| api::get_new());
    let query = use_query_map();
    view! {
        <Title text="New workspace · workbench" />
        <Suspense>
            {move || Suspend::new(async move {
                match data.await {
                    Ok((snap, new)) => {
                        let get = |k: &str| query.with_untracked(|q| q.get(k).unwrap_or_default());
                        let filled = Filled {
                            error: get("error"),
                            name: get("name"),
                            memory: get("memory"),
                            disk: get("disk"),
                            keys: get("keys"),
                            apps: query.with_untracked(|q| q.get("apps")),
                            node: get("node"),
                        };
                        view! { <NewForm viewer=snap.viewer new filled /> }.into_any()
                    }
                    Err(e) if e.to_string().contains("may not") => view! { <Forbidden viewer=None /> }.into_any(),
                    Err(e) => view! { <Unreachable detail=e.to_string() /> }.into_any(),
                }
            })}
        </Suspense>
    }
}

/// What a refused form had, to fill it again.
#[derive(Clone, Default)]
struct Filled {
    error: String,
    name: String,
    memory: String,
    disk: String,
    keys: String,
    /// The apps picked, by id and comma: none when the form wasn't sent.
    apps: Option<String>,
    node: String,
}

/// A node as New workspace offers it: what it has free and what its
/// workspaces may grow to, or why it takes none.
fn node_choice(n: &NodeView) -> String {
    let state = if n.state == NodeState::Up { String::new() } else { format!(" · {}", n.state.label()) };
    match &n.host {
        Some(h) => format!(
            "{}{state} · {} GiB free · workspaces' max {} GiB · {} GiB disk free",
            n.name,
            gib(h.free()),
            gib(h.max_memory),
            disk_gib(h.disk_free),
        ),
        None => format!("{}{state}", n.name),
    }
}

#[component]
fn NewForm(viewer: Viewer, new: NewView, filled: Filled) -> impl IntoView {
    let l = &new.limits;
    let left = new.quota.saturating_sub(new.owned);
    let or = |v: &str, d: String| if v.is_empty() { d } else { v.to_owned() };
    let name = or(&filled.name, if new.owned == 0 { new.slug.clone() } else { format!("{}-", new.slug) });
    // Where the front offers it, a new workspace grows as far as its node has memory.
    let memory = or(&filled.memory, l.first_memory().to_string());
    let disk = or(&filled.disk, l.first_disk_gib().to_string());
    // The apps a new workspace has, unless a refused form picked others.
    let picked = |a: &AppInfo| filled.apps.as_ref().map_or(a.default, |p| p.split(',').any(|id| id == a.id));
    let apps = (!l.apps.is_empty()).then(|| {
        let boxes = l
            .apps
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let opens = if a.terminal {
                    view! { <small>"Terminal · " <span class="mono">"<name>.<domain>"</span></small> }.into_any()
                } else {
                    view! {
                        <small>"Browser · " <span class="mono">{format!("<name>--{}.<domain>", a.id)}</span></small>
                    }
                    .into_any()
                };
                view! {
                    <label class="check">
                        <input type="checkbox" name=format!("apps[{i}]") value=a.id.clone() checked=picked(a) />
                        <span><b>{a.name.clone()}</b></span>
                        {opens}
                    </label>
                }
            })
            .collect_view();
        view! {
            <fieldset>
                <legend>"Apps"</legend>
                {boxes}
            </fieldset>
        }
    });
    // An admin picks the node, from the one placement takes.
    let node = (!new.nodes.is_empty()).then(|| {
        let chosen = if filled.node.is_empty() { new.node.clone() } else { filled.node.clone() };
        let options = new
            .nodes
            .iter()
            .map(|n| {
                view! { <option value=n.name.clone() selected=n.name == chosen disabled=!n.takes()>{node_choice(n)}</option> }
            })
            .collect_view();
        view! {
            <label>
                <span>"Node"</span>
                <select name="node">{options}</select>
            </label>
        }
    });
    if !filled.error.is_empty() {
        set_status(422);
    }
    let quota = if left == 0 {
        view! {
            <div class="err">
                <b>{format!("You've used your quota of {}.", new.quota)}</b>
                "Ask an admin for more, or destroy one."
            </div>
        }
        .into_any()
    } else {
        view! { <p class="small">{format!("Quota · {left} of {} left", new.quota)}</p> }.into_any()
    };
    view! {
        <div class="app">
            <Top viewer />
            <main class="solo">
                <form class="card form" method="post" action="/api/create">
                    <h1>"New workspace"</h1>
                    {quota}
                    {(!filled.error.is_empty()).then(|| view! { <div class="err"><b>{filled.error.clone()}</b></div> })}
                    {new
                        .forges
                        .iter()
                        .map(|f| {
                            let why = "Needed before you make a workspace: its git signs in as you.".to_owned();
                            view! { <ForgeStep forge=f.clone() why back="/new".to_owned() /> }
                        })
                        .collect_view()}
                    <label>
                        <span>"Name"</span>
                        <input name="name" class="mono" value=name required autocomplete="off" spellcheck="false" />
                        <small>{format!("{0} or {0}-something: lowercase letters, digits and dashes.", new.slug)}</small>
                    </label>
                    {apps}
                    {node}
                    <label>
                        <span>"SSH keys"</span>
                        <textarea name="ssh_keys" class="mono" rows="3" spellcheck="false" placeholder="ssh-ed25519 AAAA… you@laptop">
                            {filled.keys.clone()}
                        </textarea>
                        <small>"Optional. One per line."</small>
                    </label>
                    <div class="pair">
                        <label>
                            <span>"Max memory"</span>
                            {memory_input(
                                l.min_memory_gib(),
                                l.max_memory_gib(),
                                l.memory_auto(),
                                memory,
                                &format!("Boots with {} GiB.", gib(l.boot_mem_mib << 20)),
                                "memory-sizes".into(),
                            )}
                        </label>
                        <label>
                            <span>"Disk"</span>
                            <input name="disk_gib" type="number" min=MIN_DISK_GIB max=l.max_disk_gib value=disk />
                            <small>{format!("GiB, {MIN_DISK_GIB} to {}", l.max_disk_gib)}</small>
                        </label>
                    </div>
                    <div class="acts">
                        <button class="btn p" disabled=left == 0 || !new.forges.is_empty()>"Create workspace"</button>
                        <a class="btn q" href="/">"Cancel"</a>
                    </div>
                </form>
            </main>
        </div>
    }
}

/// The Destroy page of a workspace made at run time: its name is typed
/// again.
#[component]
fn DestroyPage(ws: Workspace, error: String, detail: String) -> impl IntoView {
    let name = ws.name.clone();
    let err = match error.as_str() {
        "confirm" => {
            set_status(422);
            Some(
                view! { <div class="err"><b>{format!("That isn't {name}.")}</b>"Type its name exactly."</div> }
                    .into_any(),
            )
        }
        "failed" => {
            set_status(502);
            Some(
                view! {
                    <div class="err">
                        <b>"The host couldn't destroy it."</b>
                        <details open><summary>"Details"</summary><pre>{detail}</pre></details>
                    </div>
                }
                .into_any(),
            )
        }
        _ => None,
    };
    view! {
        <h1>"Destroy " <span class="mono">{name.clone()}</span> "?"</h1>
        <dl>
            <dt>"Deletes"</dt>
            <dd>"The VM and its disk, for good. There is no undo."</dd>
        </dl>
        {err}
        <form class="form" method="post" action="/api/destroy">
            <input type="hidden" name="ws" value=name.clone() />
            <label>
                <span>"Type " <b class="mono">{name.clone()}</b> " to confirm"</span>
                <input name="confirm" class="mono" required autocomplete="off" spellcheck="false" />
            </label>
            <div class="acts">
                <button class="btn danger">{format!("Destroy {name}")}</button>
                <a class="btn q" href=format!("/?w={name}")>"Cancel"</a>
            </div>
        </form>
    }
}

/// The host page's quotas: each person's, which an admin changes in place.
#[component]
fn QuotasPanel(q: Quotas) -> impl IntoView {
    let rows = q
        .people
        .iter()
        .map(|p| {
            view! {
                <form role="row" method="post" action="/api/quota">
                    <input type="hidden" name="user" value=p.user.clone() />
                    <span>{p.user.clone()}</span>
                    <span class="num">{p.owned}</span>
                    <span class="set">
                        <input name="quota" type="number" min="0" max="100" value=p.quota aria-label=format!("Quota of {}", p.user) />
                        <button class="btn">"Save"</button>
                        {(!p.own).then(|| view! { <span class="small">"default"</span> })}
                    </span>
                </form>
            }
        })
        .collect_view();
    view! {
        <section class="panel">
            <header>
                <h2>"Quotas"</h2>
                <span>{format!("Default · {}", q.default)}</span>
            </header>
            <div class="tbl quotas" role="table">
                <div class="hd" role="row">
                    <span>"Person"</span>
                    <span class="num">"Has"</span>
                    <span>"Quota"</span>
                </div>
                {rows}
                <form role="row" method="post" action="/api/quota">
                    <span><input name="user" placeholder="uid" aria-label="uid" autocomplete="off" spellcheck="false" /></span>
                    <span></span>
                    <span class="set">
                        <input name="quota" type="number" min="0" max="100" value=q.default aria-label="Quota" />
                        <button class="btn">"Set"</button>
                    </span>
                </form>
            </div>
        </section>
    }
}
