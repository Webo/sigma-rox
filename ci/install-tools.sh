#!/usr/bin/env bash
# Installs Rust, Zig and cargo-zigbuild into .tools, for the jobs in .gitlab-ci.yml.
set -euo pipefail

RUST_VERSION=1.93.1
ZIG_VERSION=0.16.0
ZIGBUILD_VERSION=0.25.1
TARGETS=x86_64-apple-darwin,aarch64-apple-darwin,x86_64-unknown-linux-musl,aarch64-unknown-linux-musl,x86_64-pc-windows-gnu

case "$(uname -m)" in
  x86_64)
    ZIG_SHA256=70e49664a74374b48b51e6f3fdfbf437f6395d42509050588bd49abe52ba3d00
    ZIGBUILD_TARGET=x86_64-unknown-linux-musl
    ZIGBUILD_SHA256=20a4b392889ff06823585df5df214db0ba10d083763efe2aa52f097f3fbb6715
    ;;
  aarch64)
    ZIG_SHA256=ea4b09bfb22ec6f6c6ceac57ab63efb6b46e17ab08d21f69f3a48b38e1534f17
    ZIGBUILD_TARGET=aarch64-unknown-linux-gnu
    ZIGBUILD_SHA256=87ebabb438bd71cc31c1a8602dd9e1d7c227f84aa120f85d57b3477d3bab9c38
    ;;
  *)
    echo "No tools for $(uname -m)." >&2
    exit 1
    ;;
esac

cd "$(dirname "$0")/.."
TOOLS="$PWD/.tools"
# Zig and Rust remember absolute paths, so a cache from another folder is of no use.
STAMP="$RUST_VERSION $ZIG_VERSION $ZIGBUILD_VERSION $TARGETS $(uname -m) $TOOLS"
if [ "$(cat "$TOOLS/stamp" 2>/dev/null)" = "$STAMP" ]; then
  exit 0
fi
rm -rf "$TOOLS"
mkdir -p "$TOOLS/bin" "$TOOLS/zig" "$TOOLS/download"

# fetch <url> <sha256> <file>
fetch() {
  curl -fsSL --retry 3 -o "$TOOLS/download/$3" "$1"
  echo "$2  $TOOLS/download/$3" | sha256sum -c -
}

fetch "https://ziglang.org/download/$ZIG_VERSION/zig-$(uname -m)-linux-$ZIG_VERSION.tar.xz" \
  "$ZIG_SHA256" zig.tar.xz
tar -xJf "$TOOLS/download/zig.tar.xz" -C "$TOOLS/zig" --strip-components=1
ln -s ../zig/zig "$TOOLS/bin/zig"

fetch "https://github.com/rust-cross/cargo-zigbuild/releases/download/v$ZIGBUILD_VERSION/cargo-zigbuild-$ZIGBUILD_TARGET.tar.xz" \
  "$ZIGBUILD_SHA256" zigbuild.tar.xz
mkdir "$TOOLS/download/zigbuild"
tar -xJf "$TOOLS/download/zigbuild.tar.xz" -C "$TOOLS/download/zigbuild"
find "$TOOLS/download/zigbuild" -type f -name cargo-zigbuild -exec install -m 755 {} "$TOOLS/bin/" \;

curl -fsSL --retry 3 -o "$TOOLS/download/rustup.sh" https://sh.rustup.rs
CARGO_HOME="$TOOLS/cargo" RUSTUP_HOME="$TOOLS/rustup" RUSTUP_INIT_SKIP_PATH_CHECK=yes \
  sh "$TOOLS/download/rustup.sh" -y --no-modify-path --profile minimal \
  --default-toolchain "$RUST_VERSION" --component clippy,rustfmt \
  --target "$TARGETS"

rm -rf "$TOOLS/download"
echo "$STAMP" > "$TOOLS/stamp"
