# T3 threads in roots of their own, in an Ubuntu and a NixOS workspace:
# two threads install packages that conflict, each sees its own across
# entries and a restart, commands outside a thread run as they are, old
# threads go, and T3 Code runs its shell and agents through wb-thread-exec.
{
  pkgs,
  flake,
  ...
}:
let
  inherit (pkgs) lib;

  sshKey = pkgs.runCommand "threads-test-ssh-key" { nativeBuildInputs = [ pkgs.openssh ]; } ''
    mkdir $out
    ssh-keygen -q -t ed25519 -N "" -C test -f $out/id
  '';

  # Two packages that conflict, as libcurl4-gnutls-dev and
  # libcurl4-openssl-dev do: the guest has no network.
  probe =
    name: other:
    pkgs.runCommand "wb-probe-${name}.deb" { nativeBuildInputs = [ pkgs.dpkg ]; } ''
      mkdir -p pkg/DEBIAN pkg/usr/share/wb-probe
      cat > pkg/DEBIAN/control <<EOF
      Package: wb-probe-${name}
      Version: 1.0
      Architecture: all
      Maintainer: workbench <workbench@example.com>
      Conflicts: wb-probe-${other}
      Description: probe ${name}
      EOF
      echo ${name} > pkg/usr/share/wb-probe/which
      dpkg-deb --root-owner-group --build pkg $out
    '';
  # Each with a file its root has and a thread's hasn't.
  workspaces = {
    alice = {
      ip = "10.232.0.10";
      os = "ubuntu";
      own = "/etc/cloud";
    };
    bob = {
      ip = "10.232.0.11";
      os = "nixos";
      own = "/etc/NIXOS";
    };
  };

  debs = pkgs.linkFarm "wb-probe-debs" [
    {
      name = "a.deb";
      path = probe "a" "b";
    }
    {
      name = "b.deb";
      path = probe "b" "a";
    }
  ];
in
pkgs.testers.runNixOSTest {
  name = "threads";

  nodes.host = {
    imports = [ flake.nixosModules.default ];
    virtualisation = {
      memorySize = 8192;
      cores = 4;
      diskSize = 40960;
    };
    environment.systemPackages = [ pkgs.openssh ];

    services.workbench = {
      front = {
        enable = true;
        virtualHost = { };
        oidc = {
          issuerUrl = "https://sso.example.com/realms/example";
          clientSecretFile = "${pkgs.writeText "client-secret" "secret"}";
          cookieSecretFile = "${pkgs.writeText "cookie-secret" "0123456789abcdef0123456789abcdef"}";
        };
      };
      node = {
        enable = true;
        name = "host";
        network.externalInterface = "eth1";
      };
      fleet = {
        domain = "ws.test";
        nodes.host = {
          subnet = "10.232.0";
          wireguard.address = "10.231.0.10";
        };
        threads.enable = true;
        memory = {
          bootMiB = 2048;
          maxGiB = 3;
        };
        workspaces = lib.mapAttrs (name: ws: {
          node = "host";
          owner = name;
          inherit (ws) ip os;
          diskGiB = if ws.os == "nixos" then 16 else 8;
          cpus = 2;
          sshAuthorizedKeys = [ (builtins.readFile "${sshKey}/id.pub") ];
          extraPackages = [ debs ];
        }) workspaces;
      };
    };
  };

  testScript = ''
    import shlex

    workspaces = ${builtins.toJSON workspaces}
    ssh_opts = "-i /root/id -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=30 -o BatchMode=yes"
    threads = "/run/workspace/config/app/threads/bin"
    exec_ = f"{threads}/wb-thread-exec"
    debs = "${debs}"

    start_all()
    host.succeed("test -c /dev/kvm || (echo 'this test needs nested KVM' >&2; false)")
    host.succeed("install -m 0600 ${sshKey}/id /root/id")

    def guest(name, cmd, check=True):
        run = host.succeed if check else host.fail
        return run(f"ssh -n {ssh_opts} {name}@{workspaces[name]['ip']} {shlex.quote(cmd)}")

    def thread(name, id, cmd, check=True):
        return guest(name, f"T3CODE_THREAD_ID={id} {exec_} bash -c {shlex.quote(cmd)}", check)

    def booted(name):
        host.wait_until_succeeds(f"ssh {ssh_opts} {name}@{workspaces[name]['ip']} true", timeout=900)
        if workspaces[name]["os"] == "ubuntu":
            guest(name, "cloud-init status --wait >/dev/null")
        # A NixOS guest copies the app's closure first.
        guest(name, "timeout 900 sh -c 'until systemctl is-active workspace-agent.service workspace-app-t3code.service; do sleep 5; done'")

    for name in workspaces:
        host.wait_for_unit(f"workbench@{name}.service")
        booted(name)

    for name, ws in workspaces.items():
        own = ws["own"]

        def on(cmd, check=True):
            return guest(name, cmd, check)

        def at(id, cmd, check=True):
            return thread(name, id, cmd, check)

        with subtest(f"{name}: two threads install packages that conflict, each its own"):
            on("test -e /etc/wb/threads")
            at("a", f"sudo apt-get install -y {debs}/a.deb")
            at("b", f"sudo apt-get install -y {debs}/b.deb")
            assert at("a", "cat /usr/share/wb-probe/which").strip() == "a"
            assert at("b", "cat /usr/share/wb-probe/which").strip() == "b"
            at("a", "dpkg -s wb-probe-a >/dev/null && ! dpkg -s wb-probe-b 2>/dev/null")
            at("b", "dpkg -s wb-probe-b >/dev/null && ! dpkg -s wb-probe-a 2>/dev/null")
            # In one root, they would.
            at("a", f"! sudo dpkg -i {debs}/b.deb")
            on("test ! -e /usr/share/wb-probe")

        with subtest(f"{name}: a thread's command runs as its caller, where they are, with their environment"):
            probe = "id -u; id -g; pwd; printf '%s\\n' \"$FOO\"; printenv T3CODE_THREAD_ID; cat /proc/self/cgroup"
            # From one session, as is its cgroup.
            outside, inside = on(
                f"cd /tmp && export FOO='a b' T3CODE_THREAD_ID=a"
                f" && sh -c {shlex.quote(probe)} && echo --"
                f" && {exec_} sh -c {shlex.quote(probe)}"
            ).split("--\n")
            assert inside == outside, (inside, outside)
            assert on(f"T3CODE_THREAD_ID=a {exec_} printf '<%s>' 'x y' z") == "<x y><z>"
            on(f"T3CODE_THREAD_ID=a {exec_} sh -c 'exit 7'; test $? = 7")
            assert at("a", "id -un").strip() == name
            assert at("a", "getent passwd $(id -u) | cut -d: -f7").strip() == "/bin/bash"
            # The base's accounts stay, for the packages that chown to them.
            at("a", "getent passwd _apt && getent group adm")
            at("a", f"sudo -n true && test -x /usr/sbin/policy-rc.d && test ! -e {own}")

        with subtest(f"{name}: without a thread, a command runs as it is"):
            on(f"{exec_} test -e {own}")
            # But for what a shell script sets.
            env = "env | grep -v -e ^SHLVL= -e ^_= | sort"
            outside, inside = on(f"{env} && echo -- && {exec_} sh -c {shlex.quote(env)}").split("--\n")
            assert inside == outside, (inside, outside)
            on(f"T3CODE_THREAD_ID= {exec_} test -e {own}")

        with subtest(f"{name}: a thread keeps its root and its base across a restart"):
            base = on("sudo cat /var/lib/wb/threads/a/base").strip()
            on(f"sudo test -f /var/lib/wb/bases/{base.split('/')[-1]}")
            host.succeed(f"workbench restart {name}")
            booted(name)
            assert at("a", "cat /usr/share/wb-probe/which").strip() == "a"
            assert at("b", "cat /usr/share/wb-probe/which").strip() == "b"

        with subtest(f"{name}: threads not entered for 30 days go, with the bases no thread is on"):
            on("sudo mkdir /var/lib/wb/threads/old /var/lib/wb/threads/recent")
            on("sudo touch -d '31 days ago' /var/lib/wb/threads/old /var/lib/wb/threads/b")
            on("sudo touch /var/lib/wb/bases/x-unused.sqfs")
            at("c", "true")
            on("sudo test ! -e /var/lib/wb/threads/old")
            on("sudo test ! -e /var/lib/wb/bases/x-unused.sqfs")
            on("sudo test -d /var/lib/wb/threads/recent")
            # Mounted since the restart.
            on("sudo test -d /var/lib/wb/threads/b")
            on(f"sudo test -f /var/lib/wb/bases/{base.split('/')[-1]}")

        with subtest(f"{name}: T3 Code runs its shell and agents in their thread"):
            pid = on("systemctl show -P MainPID workspace-app-t3code.service").strip()
            env = dict(
                line.split("=", 1)
                for line in on(f"sudo cat /proc/{pid}/environ | tr '\\0' '\\n'").splitlines()
                if "=" in line
            )
            assert env["SHELL"] == f"{threads}/wb-shell", env["SHELL"]
            assert env["T3CODE_TERMINAL_SHELL"] == f"{threads}/wb-shell"
            # The server says it loaded the policy once it is up.
            t3 = "T3CODE_HOME=~/.t3 timeout 60 /run/workspace/config/app/sw/bin/t3 policy show"
            on(f"timeout 300 sh -c 'until {t3} | grep -q \"loaded this policy\"; do sleep 2; done'")
            policy = on(t3)
            assert "Managed by workbench" in policy, policy
            assert "loaded this policy" in policy, policy
            assert "-workbench-threads/bin/wb-codex" in policy, policy
            assert "-workbench-threads/bin/wb-claude" in policy, policy
            assert at("a", f"{threads}/wb-shell -c 'cat /usr/share/wb-probe/which'").strip() == "a"
            # Outside a thread, the guest's own login shell.
            assert on(f"{threads}/wb-shell -c 'echo $0'").strip() == on("getent passwd $(id -u) | cut -d: -f7").strip()
            path = shlex.quote(env["PATH"])
            for agent in ["claude", "codex"]:
                on(f"T3CODE_THREAD_ID=a PATH={path} {threads}/wb-{agent} --version")
  '';
}
