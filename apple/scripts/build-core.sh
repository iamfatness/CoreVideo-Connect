#!/usr/bin/env bash
# Builds connect-core for Apple platforms (phase 2 plan Task 7):
#
#   apple/build/ConnectCoreFFI.xcframework   slices ios-arm64, ios-arm64-simulator, macos-arm64:
#                                            static libconnect_core.a + the UniFFI header and module
#                                            map (module `connect_coreFFI`)
#   apple/build/generated/connect_core.swift the UniFFI Swift bindings (pinned uniffi-bindgen)
#
# and stages both into the ConnectKit package (SwiftPM only takes targets inside the package root;
# both staged paths are git-ignored): ConnectKit/Frameworks/ConnectCoreFFI.xcframework and
# ConnectKit/Sources/ConnectCore/connect_core.swift.
#
# Never builds with the `test-roots` feature: it fails if `cargo tree` shows it for any Apple target.
# No signing: the owner signs the app on their own Mac.
#
# Usage: apple/scripts/build-core.sh   (macOS with Xcode; rustup installs the three targets)
set -euo pipefail

# Xcode build phases run with a minimal PATH.
if [ -f "$HOME/.cargo/env" ]; then
  # shellcheck disable=SC1091
  . "$HOME/.cargo/env"
fi

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
root=$(cd "$here/../.." && pwd)
build="$root/apple/build"
kit="$root/apple/ConnectKit"
target_dir="${CARGO_TARGET_DIR:-$root/target}"
targets=(aarch64-apple-ios aarch64-apple-ios-sim aarch64-apple-darwin)

# From an Xcode build phase SDKROOT names the app's SDK; cargo and the cc crate pick each target's
# SDK themselves, and build scripts run for the host.
unset SDKROOT
export IPHONEOS_DEPLOYMENT_TARGET=17.4
export MACOSX_DEPLOYMENT_TARGET=14.0

cd "$root"

installed=$(rustup target list --installed)
for t in "${targets[@]}"; do
  if ! grep -qx "$t" <<<"$installed"; then
    rustup target add "$t"
  fi
done

# The product build never trusts the test-only TLS roots (feature `test-roots`). A failing
# `cargo tree` fails the script (never read as "no test-roots").
for t in "${targets[@]}"; do
  tree=$(cargo tree -p connect-core --target "$t" -e normal,build --prefix none -f '{p} {f}')
  core=$(printf '%s\n' "$tree" | grep '^connect-core ' | sort -u || true)
  echo "cargo tree ($t): $core"
  if [ -z "$core" ]; then
    echo "error: connect-core not in its own tree ($t)" >&2
    exit 1
  fi
  if grep -q 'test-roots' <<<"$core"; then
    echo "error: test-roots enabled in the Apple build ($t)" >&2
    exit 1
  fi
done

# aws-lc-sys 0.48 (aws-lc-rs 1.20, str0m and rustls): without its `all-bindings`/`ssl` feature
# (the case here) every non-FIPS target uses the crate's pregenerated `universal` crypto bindings,
# aarch64-apple-ios-sim included, so neither bindgen nor AWS_LC_SYS_EXTERNAL_BINDGEN is needed.
for t in "${targets[@]}"; do
  cargo build -p connect-core --lib --release --locked --target "$t"
done

gen="$build/generated"
headers="$build/headers"
xcf="$build/ConnectCoreFFI.xcframework"
rm -rf "$gen" "$headers" "$xcf"
mkdir -p "$gen" "$headers"

# The binding generator from the same pinned uniffi as the scaffolding (feature `bindgen` builds it;
# never part of the library build). Library mode reads the metadata from the static library.
cargo run -p connect-core --locked --features bindgen --bin uniffi-bindgen -- \
  generate --library "$target_dir/aarch64-apple-darwin/release/libconnect_core.a" \
  --language swift --no-format --out-dir "$gen"

cp "$gen/connect_coreFFI.h" "$headers/"
cp "$gen/connect_coreFFI.modulemap" "$headers/module.modulemap"

xcodebuild -create-xcframework \
  -library "$target_dir/aarch64-apple-ios/release/libconnect_core.a" -headers "$headers" \
  -library "$target_dir/aarch64-apple-ios-sim/release/libconnect_core.a" -headers "$headers" \
  -library "$target_dir/aarch64-apple-darwin/release/libconnect_core.a" -headers "$headers" \
  -output "$xcf"

# Stage into the package (APFS clones when available, so no extra disk).
mkdir -p "$kit/Frameworks" "$kit/Sources/ConnectCore"
rm -rf "$kit/Frameworks/ConnectCoreFFI.xcframework"
cp -Rc "$xcf" "$kit/Frameworks/" 2>/dev/null || cp -R "$xcf" "$kit/Frameworks/"
cp "$gen/connect_core.swift" "$kit/Sources/ConnectCore/connect_core.swift"

echo "built $xcf"
ls "$xcf"
