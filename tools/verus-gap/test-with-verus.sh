#!/bin/sh
# Runs all tests, also the ones that need Verus. Uses the binary in VERUS_GAP_VERUS,
# or downloads the release named here. Verus needs rustup with Rust 1.93.0.
set -eu
cd "$(dirname "$0")"

if [ -z "${VERUS_GAP_VERUS:-}" ]; then
    version=0.2026.02.15.61aa1bf
    case "$(uname -s)-$(uname -m)" in
        Linux-x86_64) platform=x86-linux sum=d02ce8c026e3304e3d463355678dced46d5d8340fdebd9a8cdaea27c29338e0b ;;
        Darwin-arm64) platform=arm64-macos sum=185ac0631d3639da5ba09d6e50218af43efffa58383625dd070e6c2ecc11da65 ;;
        *) echo "no Verus release listed for this platform" >&2; exit 1 ;;
    esac
    dir=$(mktemp -d)
    trap 'rm -rf "$dir"' EXIT
    curl -fsSL --retry 3 -o "$dir/verus.zip" \
        "https://github.com/verus-lang/verus/releases/download/release/$version/verus-$version-$platform.zip"
    if command -v sha256sum >/dev/null; then sha256sum "$dir/verus.zip"; else shasum -a 256 "$dir/verus.zip"; fi |
        grep -q "^$sum " || { echo "checksum of the Verus release differs" >&2; exit 1; }
    unzip -q "$dir/verus.zip" -d "$dir"
    VERUS_GAP_VERUS="$dir/verus-$platform/verus"
    export VERUS_GAP_VERUS
fi

# A build folder shared with another copy of this repo can hold that copy's tool and tests.
export CARGO_TARGET_DIR="$PWD/target"
echo "testing $PWD at $(git rev-parse HEAD), files that differ: $(git status --porcelain . ':!target' | wc -l | tr -d ' ')"
cargo test --locked --no-fail-fast -- --include-ignored --show-output
