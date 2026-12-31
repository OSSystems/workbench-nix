# Forges: alice connects one in the web UI, and git in her workspace clones
# and pushes a private repository as her through its node, on NixOS, in an
# app and in a T3 thread, from HTTP and SSH URLs. The guest reaches neither
# the forge nor her token; git goes on while the front is away; until she
# connects the forge, and once she disconnects it, git says where to
# connect it.
{
  pkgs,
  flake,
  ...
}:
let
  sshKey = pkgs.runCommand "forges-test-ssh-key" { nativeBuildInputs = [ pkgs.openssh ]; } ''
    mkdir $out
    ssh-keygen -q -t ed25519 -N "" -C test -f $out/id
  '';

  # A forge that gives out a token for one code, as GitHub does, and serves
  # one private repository over HTTP to that token only.
  fakeForge = pkgs.writers.writePython3 "fake-forge" { flakeIgnore = [ "E501" ]; } ''
    import base64
    import json
    import os
    import re
    import subprocess
    import sys
    import threading
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
    from urllib.parse import parse_qs, urlsplit

    ROOT = sys.argv[1]
    state = {"code": "the-code", "token": None, "refresh": None, "issued": 0, "revoked": []}
    lock = threading.Lock()


    class Forge(BaseHTTPRequestHandler):
        def body(self):
            if self.headers.get("Transfer-Encoding", "").lower() == "chunked":
                data = b""
                while True:
                    size = int(self.rfile.readline().strip(), 16)
                    if size == 0:
                        self.rfile.readline()
                        return data
                    data += self.rfile.read(size)
                    self.rfile.readline()
            return self.rfile.read(int(self.headers.get("Content-Length") or 0))

        def answer(self, status, value, headers=()):
            raw = json.dumps(value).encode()
            self.send_response(status)
            for k, v in headers:
                self.send_header(k, v)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)

        def do_POST(self):
            path = urlsplit(self.path).path
            if path.startswith("/alice/"):
                return self.git()
            if path != "/login/oauth/access_token":
                return self.answer(404, {})
            form = {k: v[0] for k, v in parse_qs(self.body().decode()).items()}
            with lock:
                client = form.get("client_id") == "Iv1.test" and form.get("client_secret") == "s3cret"
                if form.get("grant_type") == "refresh_token":
                    good = state["refresh"] is not None and form.get("refresh_token") == state["refresh"]
                else:
                    good = state["code"] is not None and form.get("code") == state["code"]
                if not (client and good):
                    return self.answer(200, {"error": "bad_verification_code"})
                state["code"] = None
                state["issued"] += 1
                state["token"] = "ghu_%d" % state["issued"]
                state["refresh"] = "ghr_%d" % state["issued"]
                tokens = {"access_token": state["token"], "expires_in": 28800, "refresh_token": state["refresh"]}
            self.answer(200, tokens)

        def do_GET(self):
            path = urlsplit(self.path).path
            if path.startswith("/alice/"):
                return self.git()
            if path == "/api/user":
                if state["token"] and self.headers.get("Authorization") == "Bearer " + state["token"]:
                    return self.answer(200, {"login": "octocat"})
                return self.answer(401, {})
            if path == "/state":
                return self.answer(200, state)
            self.answer(404, {})

        def do_DELETE(self):
            if urlsplit(self.path).path != "/api/applications/Iv1.test/token":
                return self.answer(404, {})
            token = json.loads(self.body() or b"{}").get("access_token")
            with lock:
                state["revoked"].append(token)
                if token == state["token"]:
                    state["token"] = None
            self.send_response(204)
            self.end_headers()

        def git(self):
            auth = self.headers.get("Authorization", "")
            password = base64.b64decode(auth[6:]).decode().partition(":")[2] if auth.startswith("Basic ") else None
            if state["token"] is None or password != state["token"]:
                self.send_response(401)
                self.send_header("WWW-Authenticate", 'Basic realm="forge"')
                self.send_header("Content-Length", "0")
                self.end_headers()
                return
            url = urlsplit(self.path)
            body = self.body() if self.command == "POST" else b""
            env = dict(
                os.environ,
                GIT_PROJECT_ROOT=ROOT,
                GIT_HTTP_EXPORT_ALL="1",
                PATH_INFO=url.path,
                QUERY_STRING=url.query,
                REQUEST_METHOD=self.command,
                CONTENT_TYPE=self.headers.get("Content-Type", ""),
                CONTENT_LENGTH=str(len(body)),
                REMOTE_USER="octocat",
                REMOTE_ADDR=self.client_address[0],
            )
            if self.headers.get("Content-Encoding"):
                env["HTTP_CONTENT_ENCODING"] = self.headers["Content-Encoding"]
            if self.headers.get("Git-Protocol"):
                env["GIT_PROTOCOL"] = self.headers["Git-Protocol"]
            out = subprocess.run(["git", "http-backend"], input=body, env=env, capture_output=True, check=True).stdout
            head, rest = re.split(rb"\r?\n\r?\n", out, maxsplit=1)
            status, headers = 200, []
            for line in head.decode().splitlines():
                k, _, v = line.partition(":")
                if k.lower() == "status":
                    status = int(v.split()[0])
                else:
                    headers.append((k, v.strip()))
            self.send_response(status)
            for k, v in headers:
                self.send_header(k, v)
            self.send_header("Content-Length", str(len(rest)))
            self.end_headers()
            self.wfile.write(rest)


    ThreadingHTTPServer(("", 80), Forge).serve_forever()
  '';
in
pkgs.testers.runNixOSTest {
  name = "forges";

  nodes.forge = {
    networking.firewall.allowedTCPPorts = [ 80 ];
    environment.systemPackages = [
      pkgs.curl
      pkgs.git
    ];
    systemd.services.fake-forge = {
      wantedBy = [ "multi-user.target" ];
      path = [ pkgs.git ];
      preStart = ''
        repo=/srv/git/alice/private.git
        if [ ! -d $repo ]; then
          git init -q --bare -b main $repo
          work=$(mktemp -d)
          git -C $work init -q -b main
          echo hello > $work/README
          git -C $work add README
          git -C $work -c user.name=t -c user.email=t@test commit -q -m first
          git -C $work push -q $repo main
        fi
      '';
      serviceConfig.ExecStart = "${fakeForge} /srv/git";
    };
  };

  nodes.host =
    { nodes, ... }:
    let
      forge = nodes.forge.networking.primaryIPAddress;
    in
    {
      imports = [ flake.nixosModules.default ];
      virtualisation = {
        memorySize = 6144;
        cores = 4;
        diskSize = 30720;
        # The store is an overlay here. Without this a directory can have the
        # inode number of a file on another device; virtiofs shows the guest
        # one device, and its cp takes the two for hard links.
        fileSystems."/nix/store".options = [ "xino=on" ];
      };
      environment.systemPackages = [
        pkgs.openssh
        pkgs.curl
      ];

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
          # No endpoint lets the guest reach the forge: its node does.
          extraPackages = [ pkgs.git ];
          forges.github = {
            url = "http://${forge}";
            apiUrl = "http://${forge}/api";
            clientId = "Iv1.test";
            clientSecretFile = "${pkgs.writeText "forge-secret" "s3cret"}";
            slug = "workbench-test";
          };
          workspaces.alice = {
            node = "host";
            owner = "alice";
            ip = "10.232.0.10";
            diskGiB = 16;
            cpus = 2;
            sshAuthorizedKeys = [ (builtins.readFile "${sshKey}/id.pub") ];
          };
        };
      };
    };

  testScript =
    { nodes, ... }:
    let
      forge = nodes.forge.networking.primaryIPAddress;
    in
    ''
      import json
      import re
      import shlex

      ssh_opts = "-i /root/id -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=30 -o BatchMode=yes"
      exec_ = "/run/workspace/config/app/threads/bin/wb-thread-exec"
      git = "/run/workspace/config/app/sw/bin/git"
      repo = "http://${forge}/alice/private.git"
      ui = "curl -s --unix-socket /run/workbench-web/ui.sock -H 'X-Workbench-User: alice'"

      start_all()
      host.succeed("test -c /dev/kvm || (echo 'this test needs nested KVM' >&2; false)")
      host.succeed("install -m 0600 ${sshKey}/id /root/id")
      forge.wait_for_unit("fake-forge.service")
      forge.wait_for_open_port(80)

      def guest(cmd, check=True):
          run = host.succeed if check else host.fail
          return run(f"ssh -n {ssh_opts} alice@10.232.0.10 {shlex.quote(cmd)}")

      def guest_fails(cmd):
          return host.succeed(f"! ssh -n {ssh_opts} alice@10.232.0.10 {shlex.quote(cmd)} 2>&1")

      def clone(to, url=repo):
          return guest(f"rm -rf {to} && {git} clone -q {url} {to} && cat {to}/README")

      host.wait_for_unit("workbench@alice.service")
      host.wait_until_succeeds(f"ssh {ssh_opts} alice@10.232.0.10 true", timeout=900)
      guest("timeout 900 sh -c 'until systemctl is-active workspace-agent.service; do sleep 5; done'")

      with subtest("the guest's git goes through its node, for the forge only"):
          guest("grep -qx 'path = /run/workspace/config/agent/gitconfig' /etc/gitconfig")
          proxied = "http://127.0.0.1:7920/${forge}/alice/private.git"
          assert guest(f"{git} ls-remote --get-url {repo}").strip() == proxied
          assert guest(f"{git} ls-remote --get-url git@${forge}:alice/private.git").strip() == proxied
          assert json.loads(guest("cat /run/workspace/config/workspace.json"))["hostPort"] == 5003
          # The guest itself can't reach the forge.
          guest("! timeout 5 bash -c '</dev/tcp/${forge}/80'")

      with subtest("until she connects the forge, git says where to"):
          out = guest_fails(f"GIT_TERMINAL_PROMPT=0 {git} clone -q {repo} /tmp/none")
          assert "remote: ${forge} isn't connected. Connect it at https://ws.test/forges" in out, out

      with subtest("she connects it in the web UI, and the front keeps her token"):
          out = host.succeed(f"{ui} -D - -o /dev/null http://ui/forges/github/connect")
          found = re.search(r"(?im)^location: (\S+)", out)
          assert found, out
          to = found.group(1)
          assert to.startswith("http://${forge}/login/oauth/authorize?client_id=Iv1.test&redirect_uri=https%3A%2F%2Fws.test%2Fforges%2Fgithub%2Fcallback&state="), to
          state = to.rsplit("state=", 1)[1]
          out = host.succeed(f"{ui} -D - -o /dev/null 'http://ui/forges/github/callback?code=the-code&state={state}'")
          assert re.search(r"(?im)^location: /forges\s*$", out), out
          account = json.loads(host.succeed("cat /var/lib/workbench/forges/github/alice.account.json"))
          assert account["login"] == "octocat", account
          host.succeed("test $(stat -c %a /var/lib/workbench/forges/github/alice.json) = 600")
          assert "octocat · Connected" in host.succeed(f"{ui} http://ui/forges")

      with subtest("git clones and pushes as her, on NixOS, from an SSH URL and in a thread"):
          assert clone("/tmp/c1").strip() == "hello"
          assert clone("/tmp/c2", "git@${forge}:alice/private.git").strip() == "hello"
          thread = f"rm -rf /tmp/c3 && git clone -q {repo} /tmp/c3 && cat /tmp/c3/README"
          assert guest(f"T3CODE_THREAD_ID=f {exec_} bash -c {shlex.quote(thread)}").strip() == "hello"
          guest(f"T3CODE_THREAD_ID=f {exec_} grep -q 'path = /run/workspace/config/agent/gitconfig' /etc/gitconfig")
          guest(f"cd /tmp/c1 && echo again >> README && {git} -c user.name=alice -c user.email=alice@test commit -qam second && {git} push -q origin main")
          assert forge.succeed("git --git-dir=/srv/git/alice/private.git log --format=%s main").split() == ["second", "first"]
          # The token never reaches the guest.
          kept = guest("grep -rlsI ghu_ /home/alice /tmp /etc/gitconfig || true")
          assert kept.strip() == "", kept

      with subtest("an app's git goes through its node on a NixOS from before the include"):
          guest("timeout 600 sh -c 'until systemctl is-active workspace-app-t3code.service; do sleep 5; done'")
          env = guest("systemctl show -P Environment workspace-app-t3code.service").split()
          app = " ".join(e for e in env if e.startswith("GIT_CONFIG_"))
          assert app == "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=include.path GIT_CONFIG_VALUE_0=/run/workspace/config/agent/gitconfig", env
          # GIT_CONFIG_NOSYSTEM skips /etc/gitconfig, which has no include on such a NixOS.
          out = guest(f"rm -rf /tmp/c6 && env GIT_CONFIG_NOSYSTEM=1 {app} {git} clone -q git@${forge}:alice/private.git /tmp/c6 && cat /tmp/c6/README")
          assert out.split() == ["hello", "again"], out

      with subtest("with the front away, git goes on with the token its node keeps"):
          host.succeed("systemctl stop workbench-front.service")
          assert clone("/tmp/c5").split() == ["hello", "again"], "with the push"
          host.succeed("systemctl start workbench-front.service")

      with subtest("once she disconnects it, git can't, and the forge revoked its tokens"):
          out = host.succeed(f"{ui} -D - -o /dev/null -X POST -H 'Origin: https://ws.test' -H 'Accept: text/html' --data forge=github http://ui/api/disconnect-forge")
          assert re.search(r"(?im)^location: /forges\s*$", out), out
          host.succeed("test ! -e /var/lib/workbench/forges/github/alice.json")
          # Its token, and the one its refresh token was spent on.
          assert json.loads(forge.succeed("curl -sf http://localhost/state"))["revoked"] == ["ghu_1", "ghu_2"]
          out = guest_fails(f"GIT_TERMINAL_PROMPT=0 {git} clone -q {repo} /tmp/c4")
          assert "remote: ${forge} isn't connected" in out, out
    '';
}
