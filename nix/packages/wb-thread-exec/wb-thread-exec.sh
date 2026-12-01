# wb-thread-exec COMMAND [ARG]...: COMMAND in the root of the T3 thread in
# T3CODE_THREAD_ID, as its caller, in their directory and with their
# environment. A thread's root is an overlay of a read-only Ubuntu, with
# the guest's homes, store, /tmp, /proc, /sys and /dev: what it installs
# is its own. Outside a thread, or in a guest that doesn't isolate them,
# COMMAND runs as it is.

self=@out@/bin/wb-thread-exec
base=@base@
state=/var/lib/wb
run=/run/wb

die() {
  echo "wb-thread-exec: $*" >&2
  exit 1
}

if [ "${1-}" != --enter ]; then
  [ $# -gt 0 ] || die "usage: wb-thread-exec COMMAND [ARG]..."
  id=${T3CODE_THREAD_ID-}
  if [ -z "$id" ] || [ "${WB_THREAD-}" = "$id" ] || [ ! -e /etc/wb/threads ]; then
    exec "$@"
  fi
  # The environment goes on a pipe: sudo would drop some of it, and
  # rewrite PATH and HOME.
  exec {env}< <(@env@ -0)
  exec /usr/bin/sudo -n -C $((env + 1)) -- "$self" --enter "$env" "$id" "$PWD" "$@"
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

  # The base knows no one: the guest's accounts, the first time.
  if [ ! -e "$dir/base" ]; then
    cp -p /etc/passwd /etc/group /etc/shadow /etc/gshadow "$root/etc/"
    cp -a /etc/sudoers.d/. "$root/etc/sudoers.d/"
    echo "$pinned" >"$dir/base"
  fi
  cp -L --remove-destination /etc/resolv.conf /etc/hosts /etc/hostname "$root/etc/"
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

exec chroot "$root" setpriv --reuid="$SUDO_UID" --regid="$SUDO_GID" --init-groups -- \
  env -i -C "$cwd" -- "${vars[@]}" PWD="$cwd" WB_THREAD="$id" "$@"
