# wb-thread-exec COMMAND [ARG]...: COMMAND in the root of the T3 thread in
# T3CODE_THREAD_ID, as its caller, in their directory and with their
# environment. A thread's root is an overlay of a read-only Ubuntu, with
# the guest's homes, store, /tmp, /proc, /sys and /dev: what it installs
# is its own. Outside a thread, in a guest that doesn't isolate them, or
# in a workspace whose workspace.json has `"threads": false`, COMMAND
# runs as it is. A COMMAND of --shell is the caller's login shell, as the
# accounts of the root it runs in say.

self=@out@/bin/wb-thread-exec
base=@base@
workspace=/run/workspace/config/workspace.json
state=/var/lib/wb
run=/run/wb

die() {
  echo "wb-thread-exec: $*" >&2
  exit 1
}

# Whether the workspace's threads are off, as its workspace.json says:
# on when it says nothing, as a host of an earlier release writes it.
threads_off() {
  [ -e "$workspace" ] && @jq@ -e '.threads == false' "$workspace" >/dev/null 2>&1
}

# The login shell of UID in the accounts of ROOT, or /bin/sh if ROOT
# hasn't it.
login_shell() {
  local name uid shell
  while IFS=: read -r name _ uid _ _ _ shell; do
    if [ "$uid" = "$2" ] && [ -n "$shell" ] && [ -x "$1$shell" ]; then
      echo "$shell"
      return
    fi
  done <"$1/etc/passwd"
  echo /bin/sh
}

if [ "${1-}" != --enter ]; then
  [ $# -gt 0 ] || die "usage: wb-thread-exec COMMAND [ARG]..."
  id=${T3CODE_THREAD_ID-}
  if [ -z "$id" ] || [ "${WB_THREAD-}" = "$id" ] || [ ! -e /etc/wb/threads ] || threads_off; then
    if [ "$1" = --shell ]; then
      shift
      set -- "$(login_shell "" "$UID")" "$@"
    fi
    exec "$@"
  fi
  # The environment goes on a pipe: sudo would drop some of it, and
  # rewrite PATH and HOME.
  exec {env}< <(@env@ -0)
  exec /run/wrappers/bin/sudo -n -C $((env + 1)) -- "$self" --enter "$env" "$id" "$PWD" "$@"
fi

shift
[ $# -ge 4 ] || die "usage: wb-thread-exec --enter FD THREAD DIRECTORY COMMAND [ARG]..."
env=$1 id=$2 cwd=$3
shift 3
[ "$EUID" = 0 ] && [ -n "${SUDO_UID-}" ] && [ -n "${SUDO_GID-}" ] || die "--enter is sudo's"
[[ $env =~ ^[0-9]+$ ]] || die "$env: not a file descriptor"
[[ $id =~ ^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$ ]] || die "$id: not a thread"
mapfile -d '' -t vars <&"$env"
exec {env}<&-
PATH=@path@
umask 022

dir=$state/threads/$id
root=$run/threads/$id
ready=$run/threads/$id.ready

# T3 says nothing when it deletes a thread: one not entered for 30 days,
# and not entered since the guest booted, goes, and so do the bases no
# thread is on any more. Never in the way of an entry.
prune() {
  local old copy name used=" "
  for old in "$state"/threads/*/; do
    old=${old%/}
    name=${old##*/}
    [ "$old" != "$dir" ] || continue
    [ ! -e "$run/threads/$name.ready" ] || continue
    ! mountpoint -q "$run/threads/$name" || continue
    [ -n "$(find "$old" -maxdepth 0 -mtime +30)" ] || continue
    (
      exec 9<"$old"
      flock -n 9 && rm -rf --one-file-system "$old"
    )
  done
  for old in "$state"/threads/*/base; do
    [ ! -e "$old" ] || used+="$(basename "$(<"$old")") "
  done
  for copy in "$state"/bases/*; do
    name=${copy##*/}
    case "$used${base##*/} " in *" $name "*) continue ;; esac
    [[ $name != *.new ]] || continue
    ! mountpoint -q "$run/bases/$name" || continue
    rm -f "$copy"
  done
}

# Each step is undone by nothing but a reboot, and done again only if it
# isn't yet: an entry that failed halfway leaves what the next one needs.
setup() {
  local pinned name lower bases d
  if [ -e "$dir/base" ]; then
    pinned=$(<"$dir/base")
  else
    pinned=$base
    prune || true
  fi
  # The thread's own copy of its base: the store has only the boot's.
  name=${pinned##*/}
  lower=$run/bases/$name
  exec {bases}<"$state/bases"
  flock "$bases"
  if [ ! -e "$state/bases/$name" ]; then
    [ -e "$pinned" ] || die "thread $id's base, $pinned, is gone: remove $dir to start it over"
    cp "$pinned" "$state/bases/$name.new"
    mv "$state/bases/$name.new" "$state/bases/$name"
  fi
  if ! mountpoint -q "$lower"; then
    mkdir -p "$lower"
    mount -t squashfs -o loop,ro,nodev "$state/bases/$name" "$lower"
  fi
  exec {bases}<&-

  mkdir -p "$dir/upper" "$dir/work" "$root"
  if ! mountpoint -q "$root"; then
    mount -t overlay overlay -o "lowerdir=$lower,upperdir=$dir/upper,workdir=$dir/work" "$root"
  fi
  # Slaves: what the guest mounts there shows here, nothing goes back.
  mount --make-private "$root"
  for d in dev proc sys tmp home nix/store run/user run/workspace; do
    [ -d "/$d" ] || continue
    mkdir -p "$root/$d"
    mountpoint -q "$root/$d" || mount --rbind "/$d" "$root/$d"
    mount --make-rslave "$root/$d"
  done

  if [ ! -e "$dir/base" ]; then
    adopt
    echo "$pinned" >"$dir/base"
  fi
  for d in resolv.conf hosts; do
    if [ -e "/etc/$d" ]; then
      cp -L --remove-destination "/etc/$d" "$root/etc/"
    fi
  done
  cat /proc/sys/kernel/hostname >"$root/etc/hostname"
}

# The base knows no one: the caller joins its accounts, with the groups of
# theirs it has too, as the base's own tools add them, and sudo as root.
# The guest's accounts would clash with the system ones of the base's
# packages.
adopt() {
  local name uid gid gecos home shell group g members
  while IFS=: read -r name _ uid gid gecos home shell; do
    [ "$uid" != "$SUDO_UID" ] || break
  done </etc/passwd
  [ "$uid" = "$SUDO_UID" ] || die "uid $SUDO_UID has no account"
  [ -x "$root$shell" ] || shell=/bin/bash
  if ! inroot getent group "$gid" >/dev/null; then
    while IFS=: read -r group _ g _; do
      [ "$g" != "$gid" ] || break
    done </etc/group
    [ "$g" = "$gid" ] || group=$name
    inroot groupadd --gid "$gid" "$group"
  fi
  if ! inroot getent passwd "$uid" >/dev/null; then
    inroot useradd --no-create-home --uid "$uid" --gid "$gid" --home-dir "$home" \
      --shell "$shell" --comment "$gecos" "$name"
  fi
  while IFS=: read -r group _ _ members; do
    case ",$members," in *",$name,"*) ;; *) continue ;; esac
    if inroot getent group "$group" >/dev/null; then
      inroot usermod --append --groups "$group" "$name"
    fi
  done </etc/group
  echo "$name ALL=(ALL:ALL) NOPASSWD: ALL" >"$root/etc/sudoers.d/90-workbench"
  chmod 0440 "$root/etc/sudoers.d/90-workbench"
}

inroot() {
  chroot "$root" /usr/bin/env PATH=/usr/sbin:/usr/bin:/sbin:/bin "$@"
}

mkdir -p "$state/threads" "$state/bases" "$run/threads" "$run/bases"
chmod 0700 "$state"
mkdir -p "$dir"
exec {lock}<"$dir"
flock "$lock"
if [ ! -e "$ready" ]; then
  setup
  touch "$ready"
fi
touch "$dir"
exec {lock}<&-

if [ "$1" = --shell ]; then
  shift
  set -- "$(login_shell "$root" "$SUDO_UID")" "$@"
fi
# The base's own commands, after the caller's: a NixOS guest's PATH has
# none of the base's directories.
path=PATH=
for i in "${!vars[@]}"; do
  if [[ ${vars[i]} == PATH=* ]]; then
    path=${vars[i]}
    unset 'vars[i]'
  fi
done
for d in /usr/local/sbin /usr/local/bin /usr/sbin /usr/bin /sbin /bin; do
  case ":${path#PATH=}:" in *":$d:"*) ;; *) path+=":$d" ;; esac
done
vars+=("${path/#PATH=:/PATH=}")
exec chroot "$root" setpriv --reuid="$SUDO_UID" --regid="$SUDO_GID" --init-groups -- \
  env -i -C "$cwd" -- "${vars[@]}" PWD="$cwd" WB_THREAD="$id" "$@"
