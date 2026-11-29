#!/bin/sh
# Installs the Kronloop CLI from this folder: kronloopctl and kronloop-run,
# side by side (kronloopctl uses the kronloop-run next to it for every
# scheduler unit it writes). It copies the two files and runs nothing else.
#
#   ./install.sh                     into ~/.local/bin
#   ./install.sh --prefix /usr/local into /usr/local/bin (run with sudo)
#
# Run it as the user who runs the jobs. Installing again over an older
# version is an upgrade: run `kronloopctl doctor` afterwards.
set -eu

usage() {
    sed -n '2,10s/^# \{0,1\}//p' "$0"
}

die() {
    echo "install.sh: $*" >&2
    exit "${2:-1}"
}

prefix=""
while [ $# -gt 0 ]; do
    case "$1" in
        --prefix)
            [ $# -ge 2 ] && [ -n "$2" ] || die "--prefix needs a folder" 64
            prefix="$2"
            shift 2
            ;;
        --prefix=*)
            prefix="${1#--prefix=}"
            [ -n "$prefix" ] || die "--prefix needs a folder" 64
            shift
            ;;
        -h | --help)
            usage
            exit 0
            ;;
        *)
            die "unknown option: $1 (see --help)" 64
            ;;
    esac
done

if [ -z "$prefix" ]; then
    if [ "$(id -u)" = 0 ]; then
        die "run this as the user who runs the jobs, not root (or pass --prefix /usr/local)"
    fi
    [ -n "${HOME:-}" ] || die "HOME is not set; pass --prefix"
    prefix="$HOME/.local"
fi

here="$(cd "$(dirname "$0")" && pwd)"
bin="$prefix/bin"
for name in kronloopctl kronloop-run; do
    [ -f "$here/$name" ] || die "$name is missing next to install.sh"
done

mkdir -p "$bin"
# Copy to a temp name in the same folder, then rename: a job that is running
# keeps its old kronloop-run, the next one starts the new one.
for name in kronloop-run kronloopctl; do
    tmp="$bin/.$name.new.$$"
    cp "$here/$name" "$tmp"
    chmod 0755 "$tmp"
    mv -f "$tmp" "$bin/$name"
done

echo "Installed kronloopctl and kronloop-run in $bin"
case ":${PATH:-}:" in
    *":$bin:"*) ;;
    *)
        echo
        echo "Note: $bin is not on your PATH. Add it, then open a new shell:"
        echo "  echo 'export PATH=\"$bin:\$PATH\"' >> ~/.profile"
        ;;
esac
if [ "$bin" != /usr/bin ] && [ -x /usr/bin/kronloopctl ]; then
    echo
    echo "Note: /usr/bin/kronloopctl (from the .deb or .rpm) is installed too; the one first on your PATH is used."
fi

user="${USER:-$(id -un)}"
echo
echo "Next steps:"
echo "  kronloopctl setup                      choose where secrets are kept, then check everything"
echo "  sudo loginctl enable-linger $user   so jobs run while you are logged out"
echo
echo "Upgrading? Run kronloopctl doctor: it says when kronloopctl reconcile is needed."
