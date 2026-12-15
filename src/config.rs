//! A workspace's config, as the host module renders it to
//! `/etc/workbench/<name>.json`, and where its files and sockets live.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail, ensure};
use serde::{Deserialize, Serialize};
use vmkit::hostutil;
use workbench_model::apps::{Boot, BootApp, is_app_id};
pub use workbench_model::memory::Ceiling;
pub use workbench_model::{Threads, is_user_name, is_workspace_name};

/// Searched in order for `<workspace>.json`: the declarative configs Nix
/// renders, then configs made at run time.
pub const DEFAULT_CONFIG_DIRS: [&str; 2] = ["/etc/workbench", "/var/lib/workbench/configs"];

/// The largest config read.
const MAX_CONFIG: u64 = 1 << 20;

/// The largest disk, 1 PiB, and the most memory, 16 TiB: sizes in bytes
/// stay far from overflowing.
const MAX_DISK_GIB: i64 = 1 << 20;
const MAX_MEM_MIB: i64 = 1 << 24;

/// The longest path a Unix socket may have.
const MAX_SOCKET_PATH: usize = 107;

/// One workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Config {
    pub name: String,
    pub owner: String,
    /// The host user cloud-hypervisor runs as.
    pub user: String,
    pub url: String,
    /// Keeps the disk across restarts.
    pub state_dir: String,
    /// Holds the sockets and shares of one run.
    pub runtime_dir: String,

    pub cloud_hypervisor: String,
    pub virtiofsd: String,
    pub qemu_img: String,
    pub firmware: String,
    /// Read and refused but for `nixos`: a config written when workspaces
    /// could be Ubuntu has it.
    #[serde(skip_serializing)]
    pub os: String,
    /// The NixOS image a new disk is made from.
    pub image: String,
    pub image_format: String,
    #[serde(rename = "diskGiB")]
    pub disk_gib: i64,

    pub cpus: i64,
    #[serde(rename = "bootMemMiB")]
    pub boot_mem_mib: i64,
    /// MiB, or `auto`: the host's memory, read whenever it is asked for.
    #[serde(rename = "maxMemMiB")]
    pub max_mem: Ceiling,

    pub tap: String,
    pub mac: String,
    pub ip: String,
    pub gateway: String,
    pub nameservers: Vec<String>,

    pub ssh_authorized_keys: Vec<String>,

    /// The store paths the guest is shared.
    pub closure: String,
    /// Their validity, for a guest that copies them into a store of its own.
    pub registration: String,
    /// The workspace's packages, which the guest finds at `config/app`,
    /// the name it had when it was the one app.
    #[serde(alias = "app")]
    pub packages: String,
    /// The agent, which the guest finds at `config/agent`. Not in a config
    /// from before it was apart: the packages had it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub agent: String,
    /// The apps it runs, each at `<name>--<id>.<domain>`.
    pub apps: Vec<BootApp>,
    /// Whether its T3 Code threads run in roots of their own, which
    /// `workspace.json` tells the guest: on in a config written before
    /// they could be off.
    #[serde(skip_serializing_if = "Threads::is_default")]
    pub threads: Threads,
    /// Only in a config from before apps, whose one app listened here: the
    /// host turns it into one with apps.
    #[serde(rename = "appPort", skip_serializing)]
    pub legacy_app_port: i64,

    pub environment: BTreeMap<String, String>,
    pub environment_files: Vec<String>,
    pub secrets_dir: String,

    pub control_port: i64,
    pub agent_port: i64,

    /// Read and ignored: a config written when the web UI of a host on its
    /// own used the VM's sockets has it, until `workbench node setup`
    /// writes it again.
    #[serde(skip_serializing)]
    pub socket_group: String,

    /// Made at run time by its owner, not declared in Nix.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub self_service: bool,
    /// The VM user's id, for one made at run time: its user is a userdb
    /// record the host writes with it.
    #[serde(skip_serializing_if = "is_zero")]
    pub uid: u32,

    /// The host's SSH certificate authorities: none in a config from
    /// before them.
    #[serde(skip_serializing_if = "SshCa::is_empty")]
    pub ssh: SshCa,
}

/// The host's SSH certificate authorities. The guest's host key, which the
/// host keeps, is signed by one at every start, so people's SSH clients
/// know the workspace; the guest trusts keys the other signed, for the
/// person named in them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct SshCa {
    /// `ssh-keygen`, which signs.
    pub keygen: String,
    /// The host CA's private key, root's.
    pub host_ca: String,
    /// The user CA's public key.
    pub user_ca: String,
    /// Where the guests' host keys are kept, root's, each in a directory
    /// named after its workspace.
    pub host_keys: String,
}

impl SshCa {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == SshCa::default()
    }

    /// None at all, or every path.
    fn validate(&self) -> anyhow::Result<()> {
        if self.is_empty() {
            return Ok(());
        }
        for (field, path) in [
            ("keygen", &self.keygen),
            ("hostCa", &self.host_ca),
            ("userCa", &self.user_ca),
            ("hostKeys", &self.host_keys),
        ] {
            ensure!(is_clean_path(path), "ssh.{field} must be a clean absolute path without commas");
        }
        Ok(())
    }
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn is_mac(mac: &str) -> bool {
    let parts: Vec<&str> = mac.split(':').collect();
    parts.len() == 6
        && parts.iter().all(|p| p.len() == 2 && p.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)))
}

pub(crate) fn is_env_name(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && (b[0].is_ascii_alphabetic() || b[0] == b'_')
        && b.iter().all(|&c| c.is_ascii_alphanumeric() || c == b'_')
}

/// An absolute path below `/` with no empty, `.` or `..` component and no
/// trailing slash, and without the characters cloud-hypervisor's arguments
/// split on.
fn is_clean_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix('/') else { return false };
    !path.contains([',', '\n']) && rest.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
}

fn port(p: i64) -> bool {
    (1..=65535).contains(&p)
}

impl Config {
    /// Checks everything the host relies on.
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(is_workspace_name(&self.name), "invalid workspace name {:?}", self.name);
        ensure!(is_user_name(&self.owner) && self.owner != "root", "invalid owner {:?}", self.owner);
        ensure!(is_user_name(&self.user) && self.user != "root", "invalid VM user {:?}", self.user);
        for (field, path) in [
            ("stateDir", &self.state_dir),
            ("runtimeDir", &self.runtime_dir),
            ("cloudHypervisor", &self.cloud_hypervisor),
            ("virtiofsd", &self.virtiofsd),
            ("qemuImg", &self.qemu_img),
            ("firmware", &self.firmware),
            ("image", &self.image),
            ("closure", &self.closure),
            ("registration", &self.registration),
            ("packages", &self.packages),
            ("secretsDir", &self.secrets_dir),
        ] {
            ensure!(is_clean_path(path), "{field} must be a clean absolute path without commas");
        }
        ensure!(
            self.agent.is_empty() || is_clean_path(&self.agent),
            "agent must be a clean absolute path without commas"
        );
        self.ssh.validate()?;
        workbench_model::check_legacy_os(&self.os).map_err(anyhow::Error::msg)?;
        for f in &self.environment_files {
            ensure!(f.starts_with('/'), "environment file {f:?} must be absolute");
        }
        ensure!(matches!(self.image_format.as_str(), "qcow2" | "raw"), "unknown image format {:?}", self.image_format);
        ensure!(
            (1..=MAX_DISK_GIB).contains(&self.disk_gib) && (0..=i64::from(u32::MAX)).contains(&self.cpus),
            "diskGiB must be positive and at most {MAX_DISK_GIB}, and cpus nonnegative"
        );
        let max = self.max_mem.or_host(MAX_MEM_MIB);
        ensure!(
            self.boot_mem_mib > 0
                && self.boot_mem_mib % 128 == 0
                && max >= self.boot_mem_mib
                && max % 128 == 0
                && max <= MAX_MEM_MIB,
            "bootMemMiB and maxMemMiB must be multiples of 128 with bootMemMiB <= maxMemMiB <= {MAX_MEM_MIB}, \
             or maxMemMiB auto"
        );
        ensure!(
            !self.tap.is_empty() && self.tap.len() <= 15 && !self.tap.contains(['/', ' ', '\t', '\n']),
            "invalid tap {:?}",
            self.tap
        );
        ensure!(is_mac(&self.mac), "invalid MAC {:?}", self.mac);
        for ip in [&self.ip, &self.gateway].into_iter().chain(&self.nameservers) {
            ensure!(ip.parse::<Ipv4Addr>().is_ok(), "invalid IPv4 address {ip:?}");
        }
        for key in &self.ssh_authorized_keys {
            ensure!(!key.is_empty() && !key.contains(['\n', '\r', '\0']), "an SSH key must be one nonempty line");
        }
        ensure!(port(self.control_port) && port(self.agent_port), "invalid port");
        for (i, app) in self.apps.iter().enumerate() {
            ensure!(is_app_id(&app.id), "invalid app id {:?}", app.id);
            ensure!(
                !app.name.trim().is_empty() && !app.name.contains(char::is_control),
                "app {} needs a name on one line",
                app.id
            );
            ensure!(
                app.port != Some(0) && is_clean_path(&app.bundle),
                "app {} needs a port, or none, and a clean bundle path",
                app.id
            );
            ensure!(
                self.apps[..i].iter().all(|a| a.id != app.id && (app.port.is_none() || a.port != app.port)),
                "app {} repeats another's id or port",
                app.id
            );
        }
        ensure!(self.control_port != self.agent_port, "controlPort and agentPort must differ");
        for (k, v) in &self.environment {
            ensure!(is_env_name(k) && !v.contains(['\n', '\0']), "invalid environment variable {k:?}");
        }
        // The serial console socket is the longest path in the VM directory.
        ensure!(
            self.vm_dir().join("vsock.sock_65535").as_os_str().len() <= MAX_SOCKET_PATH,
            "runtimeDir too long for its sockets"
        );
        Ok(())
    }

    /// The most memory the VM grows to, in MiB: for `auto`, the host's as
    /// it is now, and no less than it boots with.
    #[must_use]
    pub fn max_mem_mib(&self) -> i64 {
        match self.max_mem {
            Ceiling::Size(n) => n,
            Ceiling::Auto => host_mem_mib().map_or(self.boot_mem_mib, |host| host.max(self.boot_mem_mib)),
        }
    }

    /// The persistent disk.
    #[must_use]
    pub fn disk(&self) -> PathBuf {
        Path::new(&self.state_dir).join("disk.raw")
    }

    /// cloud-hypervisor's directory: its sockets, made anew by every start.
    #[must_use]
    pub fn vm_dir(&self) -> PathBuf {
        Path::new(&self.runtime_dir).join("vm")
    }

    /// Where the shares of one run are made.
    #[must_use]
    pub fn shares_dir(&self) -> PathBuf {
        Path::new(&self.runtime_dir).join("shares")
    }

    #[must_use]
    pub fn api_socket(&self) -> PathBuf {
        self.vm_dir().join("api.sock")
    }

    #[must_use]
    pub fn vsock(&self) -> PathBuf {
        self.vm_dir().join("vsock.sock")
    }

    #[must_use]
    pub fn serial(&self) -> PathBuf {
        self.vm_dir().join("serial.sock")
    }

    /// Records what the running VM booted with, to tell what its next
    /// start changes.
    #[must_use]
    pub fn booted(&self) -> PathBuf {
        Path::new(&self.runtime_dir).join("booted.json")
    }

    /// What the next start boots.
    #[must_use]
    pub fn boot(&self) -> Boot {
        Boot { packages: self.packages.clone(), apps: self.apps.clone() }
    }

    /// The address the guest's SSH host certificate names: the workspace's.
    #[must_use]
    pub fn host_name(&self) -> &str {
        let rest = self.url.split_once("://").map_or(self.url.as_str(), |(_, r)| r);
        rest.split(['/', ':']).next().unwrap_or(rest)
    }

    /// Where the host keeps the guest's SSH host key, if it signs one.
    #[must_use]
    pub fn host_key_dir(&self) -> Option<PathBuf> {
        (!self.ssh.is_empty()).then(|| Path::new(&self.ssh.host_keys).join(&self.name))
    }

    /// The host side of the guest's control port.
    #[must_use]
    pub fn control_socket(&self) -> PathBuf {
        vmkit::ch::guest_port_socket(&self.vsock().to_string_lossy(), self.control_port_u32()).into()
    }

    /// The control port; [`Config::validate`] keeps it in range.
    #[must_use]
    pub fn control_port_u32(&self) -> u32 {
        u32::try_from(self.control_port).unwrap_or(0)
    }

    /// The agent port; [`Config::validate`] keeps it in range.
    #[must_use]
    pub fn agent_port_u32(&self) -> u32 {
        u32::try_from(self.agent_port).unwrap_or(0)
    }

    /// What the guest mounts read-only over virtiofs: its closure, the
    /// workspace's settings and its secrets.
    #[must_use]
    pub fn shares(&self) -> [Share; 3] {
        let dir = self.shares_dir();
        ["store", "config", "secrets"].map(|tag| Share { tag, dir: dir.join(tag) })
    }

    /// virtiofsd's socket for a share.
    #[must_use]
    pub fn share_socket(&self, share: &Share) -> PathBuf {
        self.vm_dir().join(format!("fs-{}.sock", share.tag))
    }
}

/// One host directory the guest mounts over virtiofs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Share {
    pub tag: &'static str,
    pub dir: PathBuf,
}

/// Parses and validates a config.
pub fn parse(raw: &[u8]) -> anyhow::Result<Config> {
    let c: Config = serde_json::from_slice(raw).context("workspace config")?;
    c.validate()?;
    Ok(c)
}

/// The host's memory in whole 128 MiB: how far `auto` lets a VM grow. The
/// memory daemon still keeps the host's reserve out of its reach.
pub fn host_mem_mib() -> anyhow::Result<i64> {
    let total = hostutil::meminfo_kib()?.get("MemTotal").copied().context("no MemTotal in /proc/meminfo")?;
    Ok(mem_mib_of(total))
}

fn mem_mib_of(total_kib: i64) -> i64 {
    (total_kib / 1024 / 128 * 128).min(MAX_MEM_MIB)
}

/// Finds a workspace's config in the first directory that has it.
pub fn load(dirs: &[PathBuf], name: &str) -> anyhow::Result<Config> {
    ensure!(is_workspace_name(name), "invalid workspace name {name:?}");
    for dir in dirs {
        let path = dir.join(format!("{name}.json"));
        let raw = match hostutil::read_bounded(&path, MAX_CONFIG) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            r => r.with_context(|| path.display().to_string())?,
        };
        let c = parse(&raw).with_context(|| path.display().to_string())?;
        ensure!(c.name == name, "{} names workspace {:?}", path.display(), c.name);
        // A workspace made at run time whose name the Nix configuration
        // took later: neither starts on the other's disk.
        let later = dirs.iter().skip_while(|d| *d != dir).skip(1);
        if let Some(other) = later.into_iter().find(|d| d.join(format!("{name}.json")).exists()) {
            bail!("{name} is in both {} and {}; remove one", dir.display(), other.display());
        }
        return Ok(c);
    }
    let dirs: Vec<_> = dirs.iter().map(|d| d.display().to_string()).collect();
    bail!("no workspace {name:?} in {}", dirs.join(", "))
}

/// The workspaces the config directories declare, sorted.
#[must_use]
pub fn configured(dirs: &[PathBuf]) -> Vec<String> {
    let mut names = BTreeSet::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for e in entries.flatten() {
            if let Some(name) = e.file_name().to_str().and_then(|n| n.strip_suffix(".json"))
                && is_workspace_name(name)
            {
                names.insert(name.to_owned());
            }
        }
    }
    names.into_iter().collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn test_config() -> Config {
        Config {
            name: "alice-dev".into(),
            owner: "alice".into(),
            user: "wb-alice-dev".into(),
            url: "https://alice-dev.ws.test".into(),
            state_dir: "/var/lib/workbench/alice-dev".into(),
            runtime_dir: "/run/workbench/alice-dev".into(),
            cloud_hypervisor: "/nix/store/x-ch/bin/cloud-hypervisor".into(),
            virtiofsd: "/nix/store/x-virtiofsd/bin/virtiofsd".into(),
            qemu_img: "/nix/store/x-qemu/bin/qemu-img".into(),
            firmware: "/nix/store/x-ovmf/FV/CLOUDHV.fd".into(),
            os: String::new(),
            image: "/nix/store/x-nixos.qcow2".into(),
            image_format: "qcow2".into(),
            disk_gib: 64,
            cpus: 0,
            boot_mem_mib: 2048,
            max_mem: Ceiling::Size(16384),
            tap: "wb0ae8000a".into(),
            mac: "02:00:0a:e8:00:0a".into(),
            ip: "10.232.0.10".into(),
            gateway: "10.232.0.1".into(),
            nameservers: vec!["1.1.1.1".into()],
            ssh_authorized_keys: vec!["ssh-ed25519 AAAA alice@laptop".into()],
            closure: "/nix/store/x-closure/store-paths".into(),
            registration: "/nix/store/x-closure/registration".into(),
            packages: "/nix/store/x-packages".into(),
            agent: "/nix/store/x-agent".into(),
            apps: vec![BootApp {
                id: "t3code".into(),
                name: "T3 Code".into(),
                port: Some(3773),
                bundle: "/nix/store/x-t3code-app".into(),
                ..BootApp::default()
            }],
            threads: Threads::ON,
            legacy_app_port: 0,
            environment: [("LLM_URL".to_owned(), "https://llm.example".to_owned())].into(),
            environment_files: vec![],
            secrets_dir: "/var/lib/workbench-secrets/alice-dev".into(),
            control_port: 5001,
            agent_port: 5002,
            socket_group: String::new(),
            self_service: false,
            uid: 0,
            ssh: SshCa {
                keygen: "/nix/store/x-openssh/bin/ssh-keygen".into(),
                host_ca: "/var/lib/workbench/ssh/host-ca".into(),
                user_ca: "/var/lib/workbench/ssh/user-ca.pub".into(),
                host_keys: "/var/lib/workbench/ssh/hosts".into(),
            },
        }
    }

    #[test]
    fn validation() {
        type Change = fn(&mut Config);
        test_config().validate().unwrap();
        let changes: &[(&str, Change)] = &[
            ("uppercase name", |c| c.name = "Alice".into()),
            ("name too long", |c| c.name = "a".repeat(29)),
            ("trailing dash", |c| c.name = "alice-".into()),
            ("root owner", |c| c.owner = "root".into()),
            ("owner with slash", |c| c.owner = "a/b".into()),
            ("root VM user", |c| c.user = "root".into()),
            ("relative state dir", |c| c.state_dir = "var/lib/x".into()),
            ("comma in disk path", |c| c.state_dir = "/var/lib/a,b".into()),
            ("unclean path", |c| c.image = "/nix/store/../etc/shadow".into()),
            ("trailing slash", |c| c.image = "/nix/store/x/".into()),
            ("root as state dir", |c| c.state_dir = "/".into()),
            ("huge disk", |c| c.disk_gib = 9_000_000_000),
            ("huge memory", |c| c.max_mem = Ceiling::Size(1 << 40)),
            ("max not aligned", |c| c.max_mem = Ceiling::Size(16_100)),
            ("unknown format", |c| c.image_format = "vmdk".into()),
            ("boot over max", |c| c.boot_mem_mib = 32768),
            ("boot not aligned", |c| c.boot_mem_mib = 1000),
            ("long tap", |c| c.tap = "wb0123456789abcd".into()),
            ("bad mac", |c| c.mac = "02:00:0a".into()),
            ("ipv6", |c| c.ip = "fd00::1".into()),
            ("bad gateway", |c| c.gateway = "host".into()),
            ("bad nameserver", |c| c.nameservers = vec!["dns.example".into()]),
            ("two keys in one", |c| c.ssh_authorized_keys = vec!["ssh-ed25519 A\nssh-ed25519 B".into()]),
            ("ubuntu", |c| c.os = "ubuntu".into()),
            ("unknown os", |c| c.os = "arch".into()),
            ("same vsock ports", |c| c.agent_port = c.control_port),
            ("app id", |c| c.apps[0].id = "t3-code".into()),
            ("app port 0", |c| c.apps[0].port = Some(0)),
            ("app bundle", |c| c.apps[0].bundle = "x".into()),
            ("app name", |c| c.apps[0].name = String::new()),
            ("app twice", |c| c.apps.push(BootApp { port: Some(1), ..c.apps[0].clone() })),
            ("port twice", |c| c.apps.push(BootApp { id: "other".into(), ..c.apps[0].clone() })),
            ("env newline", |c| c.environment = [("A".into(), "x\nB=y".into())].into()),
            ("env name", |c| c.environment = [("A-B".into(), "x".into())].into()),
            ("relative env file", |c| c.environment_files = vec!["keys.env".into()]),
            ("long runtime dir", |c| c.runtime_dir = format!("/run/{}", "x".repeat(100))),
            ("relative ssh-keygen", |c| c.ssh.keygen = "ssh-keygen".into()),
            ("half the CAs", |c| c.ssh.host_ca = String::new()),
        ];
        for (name, change) in changes {
            let mut c = test_config();
            change(&mut c);
            assert!(c.validate().is_err(), "{name}: accepted");
        }
        // Apps without an address share no port.
        let mut terminal = test_config();
        for id in ["herdr", "herdrcore"] {
            terminal.apps.push(BootApp { id: id.into(), port: None, ..terminal.apps[0].clone() });
        }
        terminal.validate().unwrap();
        let old = Config { ssh: SshCa::default(), ..test_config() };
        old.validate().unwrap();
        assert!(serde_json::to_value(&old).unwrap().get("ssh").is_none(), "a config from before the CAs");
        assert_eq!(test_config().host_name(), "alice-dev.ws.test");
        assert_eq!(test_config().host_key_dir().unwrap(), Path::new("/var/lib/workbench/ssh/hosts/alice-dev"));
    }

    /// A config written before apps: its app and port, and nothing else,
    /// which `workbench node setup` turns into one with apps.
    #[test]
    fn configs_from_before_apps() {
        let mut v = serde_json::to_value(test_config()).unwrap();
        let m = v.as_object_mut().unwrap();
        m.remove("apps");
        let packages = m.remove("packages").unwrap();
        m.insert("app".into(), packages);
        m.insert("appPort".into(), 3773.into());
        let c = parse(&serde_json::to_vec(&v).unwrap()).unwrap();
        assert_eq!((c.packages.as_str(), c.apps.len(), c.legacy_app_port), ("/nix/store/x-packages", 0, 3773));
        let again = serde_json::to_value(&c).unwrap();
        assert!(again.get("appPort").is_none() && again.get("app").is_none(), "{again}");
    }

    /// A config written when workspaces could be Ubuntu: a NixOS one loads,
    /// and is written again without its system; an Ubuntu one is refused.
    #[test]
    fn configs_with_a_system() {
        let with = |os: &str| {
            let mut v = serde_json::to_value(test_config()).unwrap();
            v["os"] = os.into();
            parse(&serde_json::to_vec(&v).unwrap())
        };
        let nixos = with("nixos").unwrap();
        assert_eq!(nixos.os, "nixos");
        assert!(serde_json::to_value(&nixos).unwrap().get("os").is_none(), "written again without it");
        let ubuntu = with("ubuntu").unwrap_err().to_string();
        assert!(ubuntu.contains("Ubuntu guests are no longer supported"), "{ubuntu}");
    }

    /// A config that doesn't say has threads, as one written before they
    /// could be off; only off is written.
    #[test]
    fn config_threads() {
        let v = serde_json::to_value(test_config()).unwrap();
        assert!(v.get("threads").is_none(), "{v}");
        assert_eq!(parse(&serde_json::to_vec(&v).unwrap()).unwrap().threads, Threads::ON);
        let off = Config { threads: Threads::OFF, ..test_config() };
        let v = serde_json::to_value(&off).unwrap();
        assert_eq!(v["threads"], false);
        assert_eq!(parse(&serde_json::to_vec(&v).unwrap()).unwrap(), off);
    }

    /// `auto` grows to the host's memory, in whole 128 MiB.
    #[test]
    fn auto_memory_is_the_hosts() {
        assert_eq!(mem_mib_of(8_388_608), 8192);
        assert_eq!(mem_mib_of(72_019_512), 70_272);
        assert_eq!(mem_mib_of(1 << 40), MAX_MEM_MIB);
        let mut v = serde_json::to_value(test_config()).unwrap();
        v["maxMemMiB"] = "auto".into();
        let c = parse(&serde_json::to_vec(&v).unwrap()).unwrap();
        assert_eq!((c.max_mem, c.max_mem_mib()), (Ceiling::Auto, host_mem_mib().unwrap()));
        assert_eq!(serde_json::to_value(&c).unwrap()["maxMemMiB"], "auto", "it is written back as auto");
        assert_eq!(test_config().max_mem_mib(), 16384);
        v["maxMemMiB"] = "most".into();
        assert!(parse(&serde_json::to_vec(&v).unwrap()).is_err(), "only auto stands for a size");
    }

    #[test]
    fn parse_rejects_unknown_fields() {
        let raw = serde_json::to_vec(&test_config()).unwrap();
        parse(&raw).unwrap();
        let mut m: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        m["sudoers"] = "ALL".into();
        assert!(parse(&serde_json::to_vec(&m).unwrap()).is_err(), "an unknown field was accepted");
    }

    /// The module renders every field; the names are camelCase with the
    /// units capitalised as Nix writes them.
    #[test]
    fn field_names() {
        let v = serde_json::to_value(test_config()).unwrap();
        for key in ["diskGiB", "bootMemMiB", "maxMemMiB", "sshAuthorizedKeys", "environmentFiles", "qemuImg"] {
            assert!(v.get(key).is_some(), "{key} missing from {v}");
        }
    }

    /// A later directory only adds workspaces, which is where self-service
    /// configs go; a name in two directories loads from neither.
    #[test]
    fn config_directories_precedence() {
        let (etc, lib) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let write = |dir: &Path, c: &Config| {
            std::fs::write(dir.join(format!("{}.json", c.name)), serde_json::to_vec(c).unwrap()).unwrap();
        };
        let a = test_config();
        write(etc.path(), &a);
        let mut shadow = a.clone();
        shadow.owner = "mallory".into();
        write(lib.path(), &shadow);
        let mut b = test_config();
        b.name = "bob".into();
        b.owner = "bob".into();
        write(lib.path(), &b);
        std::fs::write(lib.path().join("notes.txt"), "").unwrap();
        std::fs::write(lib.path().join("Bad.json"), "").unwrap();
        let dirs = [etc.path().to_owned(), lib.path().to_owned()];
        assert_eq!(configured(&dirs), ["alice-dev", "bob"]);
        let both = load(&dirs, "alice-dev").unwrap_err().to_string();
        assert!(both.contains("in both"), "{both}");
        std::fs::remove_file(lib.path().join("alice-dev.json")).unwrap();
        assert_eq!(load(&dirs, "alice-dev").unwrap().owner, "alice");
        load(&dirs, "bob").unwrap();
        assert!(load(&dirs, "../etc/passwd").is_err(), "loaded a path outside the config directories");
        let mut renamed = test_config();
        renamed.name = "carol".into();
        std::fs::write(lib.path().join("dave.json"), serde_json::to_vec(&renamed).unwrap()).unwrap();
        assert!(load(&dirs, "dave").is_err(), "a config was loaded under another workspace's name");
    }
}
