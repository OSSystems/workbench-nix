# wb-thread-exec COMMAND [ARG]...: COMMAND in the root of the T3 thread in
# T3CODE_THREAD_ID, as its caller, in their directory and with their
# environment. A thread's root is an overlay of a read-only Ubuntu, with
# the guest's homes, store, /tmp, /proc, /sys and /dev: what it installs
# is its own. Outside a thread, or in a guest that doesn't isolate them,
# COMMAND runs as it is. A COMMAND of --shell is the caller's login shell,
# as the accounts of the root it runs in say.

self=@out@/bin/wb-thread-exec
base=@base@
state=/var/lib/wb
run=/run/wb

die() {
  echo "wb-thread-exec: $*" >&2
  exit 1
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
  if [ -z "$id" ] || [ "${WB_THREAD-}" = "$id" ] || [ ! -e /etc/wb/threads ]; then
    if [ "$1" = --shell ]; then
      shift
      set -- "$(login_shell "" "$UID")" "$@"
    fi
    exec "$@"
  fi
  # The environment goes on a pipe: sudo would drop some of it, and
  # rewrite PATH and HOME.
  exec {env}< <(@env@ -0)
  # The repo's .workbench/setup, opened as the caller.
  script=-
  if [ ! -e "$run/threads/$id.ready" ]; then
    d=$PWD
    while :; do
      if [ -e "$d/.git" ]; then
        if [ -f "$d/.workbench/setup" ]; then
          exec {script}<"$d/.workbench/setup"
        fi
        break
      fi
      [ -n "$d" ] && [ "$d" != / ] || break
      d=${d%/*}
    done
  fi
  top=$env
  [ "$script" = - ] || [ "$script" -lt "$top" ] || top=$script
  exec /run/wrappers/bin/sudo -n -C $((top + 1)) -- "$self" --enter "$env" "$script" "$id" "$PWD" "$@"
fi

shift
[ $# -ge 5 ] || die "usage: wb-thread-exec --enter FD FD|- THREAD DIRECTORY COMMAND [ARG]..."
env=$1 script=$2 id=$3 cwd=$4
shift 4
[ "$EUID" = 0 ] && [ -n "${SUDO_UID-}" ] && [ -n "${SUDO_GID-}" ] || die "--enter is sudo's"
[[ $env =~ ^[0-9]+$ ]] || die "$env: not a file descriptor"
[[ $script =~ ^([0-9]+|-)$ ]] || die "$script: not a file descriptor"
[[ $id =~ ^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$ ]] || die "$id: not a thread"
mapfile -d '' -t vars <&"$env"
exec {env}<&-
PATH=@path@
umask 022

dir=$state/threads/$id
root=$run/threads/$id
ready=$run/threads/$id.ready
ns=$run/namespaces/$id
layers=$state/layers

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
  # Layers unpinned and unused for 7 days.
  used=" "
  for old in "$state"/threads/*/layer; do
    [ ! -e "$old" ] || used+="$(<"$old") "
  done
  for old in "$layers"/*.lock; do
    [ -e "$old" ] || continue
    name=${old##*/}
    name=${name%.lock}
    case "$used" in *" $name "*) continue ;; esac
    [ -n "$(find "$old" -maxdepth 0 -mtime +7)" ] || continue
    (
      exec 9<"$old"
      flock -n 9 || exit 0
      rm -rf --one-file-system "${layers:?}/$name" "$layers/$name.new" \
        "$layers/$name.log" "$layers/$name.failed"
      rm -f "$old"
    )
  done
}

# Builds layer KEY once from script FILE on LOWER; clears key on failure.
layer() {
  local file=$2 pinned=$3 lower=$4 lock mnt new d rc=0
  key=$1
  mnt=$run/layers/$key
  new=$layers/$key.new
  # Retry if prune removed the lock meanwhile.
  while :; do
    exec {lock}>>"$layers/$key.lock"
    flock "$lock"
    [ "/proc/self/fd/$lock" -ef "$layers/$key.lock" ] && break
    exec {lock}<&-
  done
  touch "$layers/$key.lock"
  if [ -e "$layers/$key/upper" ]; then
    exec {lock}<&-
    return
  fi
  if [ -e "$layers/$key.failed" ]; then
    echo "wb-thread-exec: .workbench/setup failed before, so this thread has no layer: see $layers/$key.log, and remove $layers/$key.failed to try it again" >&2
    key=
    exec {lock}<&-
    return
  fi

  echo "wb-thread-exec: building the layer of .workbench/setup, once for its threads; log in $layers/$key.log" >&2
  ! mountpoint -q "$mnt" || umount -R "$mnt"
  rm -rf --one-file-system "$new"
  mkdir -p "$new/upper" "$new/work" "$mnt"
  mount -t overlay overlay -o "lowerdir=$lower,upperdir=$new/upper,workdir=$new/work" "$mnt"
  mount --make-private "$mnt"
  for d in dev proc sys nix/store; do
    [ -d "/$d" ] || continue
    mkdir -p "$mnt/$d"
    mount --rbind "/$d" "$mnt/$d"
    mount --make-rslave "$mnt/$d"
  done
  ! mountpoint -q "$mnt/nix/store" || mount -o remount,bind,ro "$mnt/nix/store"
  mkdir -p "$mnt/tmp"
  mount -t tmpfs -o mode=1777 tmpfs "$mnt/tmp"
  for d in resolv.conf hosts; do
    if [ -e "/etc/$d" ]; then
      cp -L --remove-destination "/etc/$d" "$mnt/etc/"
    fi
  done
  install -m 0755 "$file" "$mnt/tmp/setup"
  {
    echo "== $(date -Is) .workbench/setup, on $pinned"
    if [ "$(head -c 2 "$file")" = "#!" ]; then
      set -- /tmp/setup
    else
      set -- /bin/sh /tmp/setup
    fi
    timeout --kill-after=1m 30m chroot "$mnt" /usr/bin/env -i \
      PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
      HOME=/root LANG=C.UTF-8 DEBIAN_FRONTEND=noninteractive \
      "$@" </dev/null || rc=$?
    echo "== exit $rc"
  } >>"$layers/$key.log" 2>&1
  umount -R "$mnt" || umount -R -l "$mnt"
  rm -f "$new/upper/etc/resolv.conf" "$new/upper/etc/hosts"
  rm -rf --one-file-system "$new/upper/var/lib/apt/lists" "$new/upper/var/cache/apt/archives" \
    "$new/upper/nix" "$new/upper/tmp"
  if [ "$rc" != 0 ]; then
    rm -rf --one-file-system "$new"
    touch "$layers/$key.failed"
    echo "wb-thread-exec: .workbench/setup failed with $rc, so this thread has no layer: see $layers/$key.log" >&2
    tail -n 20 "$layers/$key.log" >&2
    key=
    exec {lock}<&-
    return
  fi
  rm -rf --one-file-system "$new/work"
  cp "$file" "$new/setup"
  echo "$pinned" >"$new/base"
  # dpkg leaves its files to be flushed later; the layer is for good.
  sync -f "$new"
  mv "$new" "$layers/$key"
  exec {lock}<&-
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

  # Pinned at first setup.
  key=
  if [ -e "$dir/layer" ]; then
    key=$(<"$dir/layer")
  elif [ ! -e "$dir/base" ]; then
    if [ "$script" != - ]; then
      cat <&"$script" >"$dir/setup"
      key=$({ echo "$pinned"; cat "$dir/setup"; } | sha256sum)
      layer "${key%% *}" "$dir/setup" "$pinned" "$lower"
    fi
    echo "$key" >"$dir/layer"
  fi
  if [ -n "$key" ]; then
    [ -d "$layers/$key/upper" ] || die "thread $id's layer, $layers/$key, is gone: remove $dir to start it over"
    lower=$layers/$key/upper:$lower
  fi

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
  # git asks the host for forge credentials, as on the guest.
  local include="path = /run/workspace/config/agent/gitconfig" gitconfig=$root/etc/gitconfig
  if [ ! -L "$gitconfig" ] && ! { [ -f "$gitconfig" ] && [[ $(<"$gitconfig") == *"$include"* ]]; }; then
    printf '[include]\n%s\n' "$include" >>"$gitconfig"
  fi
}

# Pins the mount namespace the thread's commands run in, with ROOT as its
# /: Linux gives no user namespace, which browsers and bwrap sandbox with,
# to a process in a chroot. One for the thread, not for each entry: what
# one mounts, the next sees.
namespace() {
  local pins
  exec {pins}<"$run/namespaces"
  flock "$pins"
  if ! mountpoint -q "$run/namespaces"; then
    mount --bind "$run/namespaces" "$run/namespaces"
  fi
  # Linux pins no namespace on a shared mount.
  mount --make-private "$run/namespaces"
  exec {pins}<&-
  # Pinned as .new until ROOT is its /: before, it is the guest's.
  if pinned "$ns.new"; then
    umount "$ns.new"
  fi
  touch "$ns" "$ns.new"
  # A slave: the guest keeps the root this unmounts.
  # shellcheck disable=SC2016
  unshare --mount="$ns.new" --propagation slave \
    "$BASH" -euc 'cd "$1"; pivot_root . .; umount -l .' - "$root"
  mount --move "$ns.new" "$ns"
}

pinned() {
  [ -e "$1" ] && [ "$(stat -f -c %T "$1")" = nsfs ]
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

mkdir -p "$state/threads" "$state/bases" "$layers" "$run/threads" "$run/bases" "$run/layers" "$run/namespaces"
chmod 0700 "$state"
mkdir -p "$dir"
exec {lock}<"$dir"
flock "$lock"
if [ ! -e "$ready" ]; then
  setup
  touch "$ready"
fi
# Apart from ready: a wb-thread-exec from before namespaces made that too.
if ! pinned "$ns"; then
  namespace
fi
touch "$dir"
exec {lock}<&-
[ "$script" = - ] || exec {script}<&-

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
exec nsenter --mount="$ns" -- setpriv --reuid="$SUDO_UID" --regid="$SUDO_GID" --init-groups -- \
  env -i -C "$cwd" -- "${vars[@]}" PWD="$cwd" WB_THREAD="$id" "$@"
