# T3 threads in roots of their own: two threads install packages that
# conflict, each sees its own across entries and a restart, commands
# outside a thread run as they are, old threads go, and T3 Code runs its
# shell and agents through wb-thread-exec. A workspace whose threads are
# off runs them on its NixOS, where shebangs and binaries made for other
# systems run.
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
  # A binary made for another system: its loader is /lib64's, and it
  # finds zlib nowhere in the store.
  foreign = pkgs.runCommand "wb-probe-foreign" { nativeBuildInputs = [ pkgs.patchelf ]; } ''
    mkdir -p $out/bin
    cp ${lib.getExe pkgs.pigz} $out/bin/wb-probe-foreign
    chmod +w $out/bin/wb-probe-foreign
    patchelf --set-interpreter /lib64/ld-linux-x86-64.so.2 --remove-rpath $out/bin/wb-probe-foreign
  '';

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
      diskSize = 30720;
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
        memory = {
          bootMiB = 2048;
          maxGiB = 3;
        };
        workspaces.alice = {
          node = "host";
          owner = "alice";
          ip = "10.232.0.10";
          diskGiB = 16;
          cpus = 2;
          sshAuthorizedKeys = [ (builtins.readFile "${sshKey}/id.pub") ];
          extraPackages = [ debs ];
        };
        workspaces.bob = {
          node = "host";
          owner = "bob";
          ip = "10.232.0.11";
          diskGiB = 16;
          cpus = 2;
          sshAuthorizedKeys = [ (builtins.readFile "${sshKey}/id.pub") ];
          extraPackages = [ foreign ];
          threads = false;
        };
      };
    };
  };

  testScript = ''
    import shlex

    ssh_opts = "-i /root/id -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=30 -o BatchMode=yes"
    threads = "/run/workspace/config/app/threads/bin"
    exec_ = f"{threads}/wb-thread-exec"
    debs = "${debs}"

    start_all()
    host.succeed("test -c /dev/kvm || (echo 'this test needs nested KVM' >&2; false)")
    host.succeed("install -m 0600 ${sshKey}/id /root/id")

    def guest(cmd, check=True, at="alice@10.232.0.10"):
        run = host.succeed if check else host.fail
        return run(f"ssh -n {ssh_opts} {at} {shlex.quote(cmd)}")

    def bob(cmd, check=True):
        return guest(cmd, check, "bob@10.232.0.11")

    def thread(id, cmd, check=True):
        return guest(f"T3CODE_THREAD_ID={id} {exec_} bash -c {shlex.quote(cmd)}", check)

    # The guest copies the app's closure first.
    def booted(at="alice@10.232.0.10"):
        host.wait_until_succeeds(f"ssh {ssh_opts} {at} true", timeout=900)
        guest("timeout 900 sh -c 'until systemctl is-active workspace-agent.service workspace-app-t3code.service; do sleep 5; done'", at=at)

    host.wait_for_unit("workbench@alice.service")
    host.wait_for_unit("workbench@bob.service")
    booted()
    booted("bob@10.232.0.11")

    with subtest("two threads install packages that conflict, each its own"):
        guest("test -e /etc/wb/threads")
        thread("a", f"sudo apt-get install -y {debs}/a.deb")
        thread("b", f"sudo apt-get install -y {debs}/b.deb")
        assert thread("a", "cat /usr/share/wb-probe/which").strip() == "a"
        assert thread("b", "cat /usr/share/wb-probe/which").strip() == "b"
        thread("a", "dpkg -s wb-probe-a >/dev/null && ! dpkg -s wb-probe-b 2>/dev/null")
        thread("b", "dpkg -s wb-probe-b >/dev/null && ! dpkg -s wb-probe-a 2>/dev/null")
        # In one root, they would.
        thread("a", f"! sudo dpkg -i {debs}/b.deb")
        guest("test ! -e /usr/share/wb-probe")

    with subtest("a thread's command runs as its caller, where they are, with their environment"):
        probe = "id -u; id -g; pwd; printf '%s\\n' \"$FOO\"; printenv T3CODE_THREAD_ID; cat /proc/self/cgroup"
        # From one session, as is its cgroup.
        outside, inside = guest(
            f"cd /tmp && export FOO='a b' T3CODE_THREAD_ID=a"
            f" && sh -c {shlex.quote(probe)} && echo --"
            f" && {exec_} sh -c {shlex.quote(probe)}"
        ).split("--\n")
        assert inside == outside, (inside, outside)
        assert guest(f"T3CODE_THREAD_ID=a {exec_} printf '<%s>' 'x y' z") == "<x y><z>"
        guest(f"T3CODE_THREAD_ID=a {exec_} sh -c 'exit 7'; test $? = 7")
        assert thread("a", "id -un").strip() == "alice"
        assert thread("a", "getent passwd $(id -u) | cut -d: -f7").strip() == "/bin/bash"
        # The base's accounts stay, for the packages that chown to them.
        thread("a", "getent passwd _apt && getent group adm")
        thread("a", "sudo -n true && test -x /usr/sbin/policy-rc.d && test ! -e /etc/NIXOS")

    with subtest("without a thread, a command runs as it is"):
        guest(f"{exec_} test -e /etc/NIXOS")
        # But for what a shell script sets.
        env = "env | grep -v -e ^SHLVL= -e ^_= | sort"
        outside, inside = guest(f"{env} && echo -- && {exec_} sh -c {shlex.quote(env)}").split("--\n")
        assert inside == outside, (inside, outside)
        guest(f"T3CODE_THREAD_ID= {exec_} test -e /etc/NIXOS")

    with subtest("a thread keeps its root and its base across a restart"):
        base = guest("sudo cat /var/lib/wb/threads/a/base").strip()
        guest(f"sudo test -f /var/lib/wb/bases/{base.split('/')[-1]}")
        host.succeed("workbench restart alice")
        booted()
        assert thread("a", "cat /usr/share/wb-probe/which").strip() == "a"
        assert thread("b", "cat /usr/share/wb-probe/which").strip() == "b"

    with subtest("threads not entered for 30 days go, with the bases no thread is on"):
        guest("sudo mkdir /var/lib/wb/threads/old /var/lib/wb/threads/recent")
        guest("sudo touch -d '31 days ago' /var/lib/wb/threads/old /var/lib/wb/threads/b")
        guest("sudo touch /var/lib/wb/bases/x-unused.sqfs")
        thread("c", "true")
        guest("sudo test ! -e /var/lib/wb/threads/old")
        guest("sudo test ! -e /var/lib/wb/bases/x-unused.sqfs")
        guest("sudo test -d /var/lib/wb/threads/recent")
        # Mounted since the restart.
        guest("sudo test -d /var/lib/wb/threads/b")
        guest(f"sudo test -f /var/lib/wb/bases/{base.split('/')[-1]}")

    with subtest("T3 Code runs its shell and agents in their thread"):
        pid = guest("systemctl show -P MainPID workspace-app-t3code.service").strip()
        env = dict(
            line.split("=", 1)
            for line in guest(f"sudo cat /proc/{pid}/environ | tr '\\0' '\\n'").splitlines()
            if "=" in line
        )
        assert env["SHELL"] == f"{threads}/wb-shell", env["SHELL"]
        assert env["T3CODE_TERMINAL_SHELL"] == f"{threads}/wb-shell"
        # The server says it loaded the policy once it is up.
        t3 = "T3CODE_HOME=~/.t3 timeout 60 /run/workspace/config/app/sw/bin/t3 policy show"
        guest(f"timeout 300 sh -c 'until {t3} | grep -q \"loaded this policy\"; do sleep 2; done'")
        policy = guest(t3)
        assert "Managed by workbench" in policy, policy
        assert "loaded this policy" in policy, policy
        assert "-workbench-threads/bin/wb-codex" in policy, policy
        assert "-workbench-threads/bin/wb-claude" in policy, policy
        assert thread("a", f"{threads}/wb-shell -c 'cat /usr/share/wb-probe/which'").strip() == "a"
        # Outside a thread, the guest's own login shell.
        login = guest("getent passwd $(id -u) | cut -d: -f7").strip()
        assert guest(f"{threads}/wb-shell -c 'echo $0'").strip() == login
        path = shlex.quote(env["PATH"])
        for agent in ["claude", "codex"]:
            guest(f"T3CODE_THREAD_ID=a PATH={path} {threads}/wb-{agent} --version")

    with subtest("without threads, T3 Code runs its shell and agents on the workspace's NixOS"):
        bob("grep -q '\"threads\": false' /run/workspace/config/workspace.json")
        pid = bob("systemctl show -P MainPID workspace-app-t3code.service").strip()
        env = dict(
            line.split("=", 1)
            for line in bob(f"sudo cat /proc/{pid}/environ | tr '\\0' '\\n'").splitlines()
            if "=" in line
        )
        assert env["SHELL"] == f"{threads}/wb-shell", env["SHELL"]
        on_nixos = "test -e /etc/NIXOS && grep -qx ID=nixos /etc/os-release && ! command -v apt-get"
        bob(f"T3CODE_THREAD_ID=a {exec_} sh -c {shlex.quote(on_nixos)}")
        # The owner's own login shell, as in a terminal of theirs.
        login = bob("getent passwd $(id -u) | cut -d: -f7").strip()
        assert bob(f"T3CODE_THREAD_ID=a {threads}/wb-shell -c 'echo $0'").strip() == login
        bob(f"T3CODE_THREAD_ID=a {threads}/wb-shell -c {shlex.quote(on_nixos)}")
        path = shlex.quote(env["PATH"])
        for agent in ["claude", "codex"]:
            bob(f"T3CODE_THREAD_ID=a PATH={path} {threads}/wb-{agent} --version")
        bob("sudo test ! -e /var/lib/wb/threads")
        bob("test -f /etc/claude-code/CLAUDE.md")

    with subtest("without threads, shebangs and binaries made for other systems run"):
        bob("printf '#!/bin/bash\\necho \"$BASH_VERSION\"\\n' > /tmp/script && chmod +x /tmp/script")
        assert bob(f"T3CODE_THREAD_ID=a {threads}/wb-shell -c /tmp/script").strip() != ""
        foreign = "/run/workspace/config/app/sw/bin/wb-probe-foreign"
        assert bob(f"echo hi | {foreign} -c | {foreign} -dc").strip() == "hi"
  '';
}
