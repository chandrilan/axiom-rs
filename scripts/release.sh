#!/usr/bin/env bash
# Builds the release files (V-004) and, with --publish, creates the GitHub
# release. Run it by hand on the laptop, never on the server:
#
#   scripts/release.sh 0.4.0              # build and checksum into dist/
#   scripts/release.sh 0.4.0 --publish    # ... and create the GitHub release
#
# The files are named like `axiom --self-update` expects them:
#   axiom-<arch> and axiom-<arch>.sha256
# Needs: the musl targets (rustup, or on Fedora the rust-std-static-<target> packages), cargo-zigbuild with zig (pip install ziglang;
# without it a musl-capable C compiler and a linker for aarch64 are needed), and gh for --publish.
set -euo pipefail

version="${1:-}"
publish="${2:-}"
if [[ ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || [[ -n "$publish" && "$publish" != "--publish" ]]; then
    echo "Usage: scripts/release.sh X.Y.Z [--publish]" >&2
    exit 2
fi
cd "$(dirname "$0")/.."

cargo_version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
if [[ "$cargo_version" != "$version" ]]; then
    echo "Cargo.toml says $cargo_version, not $version: raise the version first." >&2
    exit 1
fi
if [[ -n "$(git status --porcelain)" ]]; then
    echo "The working tree is not clean." >&2
    exit 1
fi
awk -v v="$version" '/^## /{p=($2==v)} p' CHANGELOG.md >dist-notes.md
if [[ $(wc -l <dist-notes.md) -le 2 ]]; then
    rm -f dist-notes.md
    echo "CHANGELOG.md has no section for $version." >&2
    exit 1
fi
# The commit was checked before it was pushed (hooks, make check); CI skips it.
[[ -n "${RELEASE_SKIP_CHECK:-}" ]] || make check

targets=(x86_64-unknown-linux-musl aarch64-unknown-linux-musl)
rm -rf dist
mkdir dist
for target in "${targets[@]}"; do
    arch="${target%%-*}"
    if command -v rustup >/dev/null; then
        rustup target add "$target" >/dev/null
    elif ! ls "$(rustc --print target-libdir --target "$target")"/libstd-*.rlib >/dev/null 2>&1; then
        echo "The standard library for $target is missing (Fedora: sudo dnf install rust-std-static-$target)." >&2
        exit 1
    fi
    # The bundled SQLite is C code: it must be compiled against musl, which
    # `cargo zigbuild` (zig as the C compiler and linker) does for both targets.
    if cargo zigbuild --help >/dev/null 2>&1; then
        cargo zigbuild --release --locked --target "$target"
    else
        export "CARGO_TARGET_$(echo "$target" | tr 'a-z-' 'A-Z_')_LINKER=${LINKER_PREFIX:-}$([[ "$arch" == aarch64 ]] && echo aarch64-linux-gnu-gcc || echo gcc)"
        cargo build --release --locked --target "$target"
    fi
    name="axiom-${arch}"
    cp "target/$target/release/axiom" "dist/$name"
    (cd dist && sha256sum "$name" >"$name.sha256")
done

# The x86_64 file must run here: the same selftest the update runs.
dist/axiom-x86_64 version
ls -l dist

if [[ -n "$publish" ]]; then
    gh release create "v$version" dist/* --title "AXIOM $version" --notes-file dist-notes.md
    rm -f dist-notes.md
    echo "Release v$version created."
else
    echo "Built. Publish with: scripts/release.sh $version --publish"
fi
