#!/usr/bin/env bash
# The CLI-only package for servers: kronloopctl + kronloop-run (release), no
# webkit or GTK, as target/dist/kronloop-cli-<version>-x86_64-linux.tar.gz
# with install.sh and README.txt, plus its line in target/dist/SHA256SUMS.
#
#   scripts/package-cli.sh                build on this machine (its glibc)
#   scripts/package-cli.sh --container    build in rust:<pinned toolchain>-bookworm
#                                         with Docker (glibc 2.36, Debian 12 and newer)
#   scripts/package-cli.sh --bin-dir DIR  package binaries already built in DIR
#   --out DIR                             write the tarball and SHA256SUMS there
#                                         (default target/dist)
#
# The version comes from Cargo.toml ([workspace.package]).
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
mode=host
bin_dir=""
out="$repo/target/dist"

die() {
    echo "package-cli: $*" >&2
    exit "${2:-1}"
}

while [ $# -gt 0 ]; do
    case "$1" in
        --container)
            [ "$mode" = host ] || die "--container and --bin-dir don't go together" 64
            mode=container
            ;;
        --bin-dir)
            [ "$mode" = host ] || die "--container and --bin-dir don't go together" 64
            [ $# -ge 2 ] || die "--bin-dir needs a folder" 64
            mode=prebuilt
            bin_dir="$2"
            shift
            ;;
        --out)
            [ $# -ge 2 ] || die "--out needs a folder" 64
            out="$2"
            shift
            ;;
        -h | --help)
            sed -n '2,13s/^# \{0,1\}//p' "$0"
            exit 0
            ;;
        *)
            die "unknown option: $1 (see --help)" 64
            ;;
    esac
    shift
done

version="$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version *= *"\([^"]*\)".*/\1/p' "$repo/Cargo.toml" | head -n 1)"
[ -n "$version" ] || die "no version in $repo/Cargo.toml [workspace.package]"
name="kronloop-cli-$version-x86_64-linux"

if [ "$mode" != prebuilt ] && [ "$(uname -m)" != x86_64 ]; then
    die "this builds the x86_64 package; this machine is $(uname -m)"
fi

case "$mode" in
    host)
        target="${CARGO_TARGET_DIR:-$repo/target}"
        echo "[package-cli] cargo build --release (kronloopctl, kronloop-run)"
        cargo build --manifest-path "$repo/Cargo.toml" --release --locked \
            -p kronloopctl -p kronloop-run
        bin_dir="$target/release"
        ;;
    container)
        command -v docker >/dev/null || die "--container needs docker"
        toolchain="$(sed -n 's/^channel *= *"\([^"]*\)".*/\1/p' "$repo/rust-toolchain.toml")"
        [ -n "$toolchain" ] || die "no channel in rust-toolchain.toml"
        image="rust:$toolchain-bookworm"
        # Its own target folder and crate cache, so the host build stays as it is.
        build="$repo/target/container"
        mkdir -p "$build/cargo-registry"
        echo "[package-cli] building in $image (output in $build)"
        # The repo is mounted read-only. The build runs as root (apt needs it)
        # and hands everything it wrote back to this user, also on failure.
        docker run --rm \
            -v "$repo:/src:ro" \
            -v "$build:/build" \
            -v "$build/cargo-registry:/usr/local/cargo/registry" \
            -e CARGO_TARGET_DIR=/build/target \
            -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
            -w /src "$image" \
            bash -euo pipefail -c '
                trap "chown -R \"\$HOST_UID:\$HOST_GID\" /build" EXIT
                apt-get update -qq
                apt-get install -y -qq --no-install-recommends libdbus-1-dev pkg-config >/dev/null
                # The image has the pinned version; this keeps rustup from
                # fetching it again under the name in rust-toolchain.toml.
                RUSTUP_TOOLCHAIN="$(rustup default | cut -d " " -f 1)"
                export RUSTUP_TOOLCHAIN
                ldd --version | head -n 1
                cargo build --release --locked -p kronloopctl -p kronloop-run
            '
        bin_dir="$build/target/release"
        ;;
esac

for bin in kronloopctl kronloop-run; do
    [ -f "$bin_dir/$bin" ] || die "$bin_dir/$bin is missing"
done

stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
pkg="$stage/$name"
mkdir "$pkg"
install -m 0755 "$bin_dir/kronloopctl" "$bin_dir/kronloop-run" "$pkg/"
install -m 0755 "$repo/scripts/install-cli.sh" "$pkg/install.sh"
cat >"$pkg/README.txt" <<EOF
Kronloop CLI $version for Linux servers (x86_64, glibc)

kronloopctl manages scheduled Claude Code jobs without the desktop app.
kronloop-run is the runner the scheduler starts; it must stay in the same
folder as kronloopctl.

Install (as the user who runs the jobs):
  ./install.sh                      into ~/.local/bin
  sudo ./install.sh --prefix /usr/local

Then:
  kronloopctl setup
  sudo loginctl enable-linger \$USER

Upgrading: run ./install.sh from the new version, then kronloopctl doctor.
Uninstall: kronloopctl uninstall
More: https://github.com/0xcvj/kronloop
EOF

mkdir -p "$out"
tar -C "$stage" --sort=name --owner=0 --group=0 --numeric-owner -czf "$out/$name.tar.gz" "$name"
(
    cd "$out"
    { grep -v "  $name.tar.gz\$" SHA256SUMS 2>/dev/null || true; sha256sum "$name.tar.gz"; } >SHA256SUMS.new
    mv SHA256SUMS.new SHA256SUMS
)

echo "[package-cli] $out/$name.tar.gz"
grep "  $name.tar.gz\$" "$out/SHA256SUMS"
if command -v objdump >/dev/null; then
    glibc="$(objdump -T "$bin_dir/kronloopctl" "$bin_dir/kronloop-run" | grep -o 'GLIBC_[0-9.]*' | sort -u -V | tail -n 1 || true)"
    echo "[package-cli] needs ${glibc:-no versioned glibc symbols}"
fi
