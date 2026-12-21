#!/bin/sh
set -eu
export PATH="$HOME/.cargo/bin:$HOME/.bun/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
export IPHONEOS_DEPLOYMENT_TARGET="${IPHONEOS_DEPLOYMENT_TARGET:-18.0}"
export CMAKE_GENERATOR='Unix Makefiles'
export CMAKE_POLICY_VERSION_MINIMUM=3.5
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
unset SDKROOT CARGO_TARGET_DIR MACOSX_DEPLOYMENT_TARGET CC CXX CPATH LIBRARY_PATH
cd "$SRCROOT/../.."
case "$PLATFORM_NAME" in
  iphoneos) target=aarch64-apple-ios ;;
  iphonesimulator) target=aarch64-apple-ios-sim ;;
  *) echo "Unsupported platform."; exit 1 ;;
esac
sdk=$(xcrun --sdk "$PLATFORM_NAME" --show-sdk-version)
case "$sdk" in
  27.*) ;;
  *) echo "Select Xcode 27 with DEVELOPER_DIR before building Rble."; exit 1 ;;
esac
# CMake caches absolute compiler paths. Keep final library paths stable for Xcode.
export CARGO_BUILD_BUILD_DIR="$PWD/target/apple-sdk-$sdk-ios-$IPHONEOS_DEPLOYMENT_TARGET"
if [ "$CONFIGURATION" = Release ]; then
  # Rust stringifies source paths for diagnostics even in a stripped app.
  # Use Cargo's argument separator so a checkout with spaces is supported.
  maps=$(printf '%s\037%s' "--remap-path-prefix=$HOME=/build" "--remap-path-prefix=$PWD=/rble")
  if [ -n "${CARGO_ENCODED_RUSTFLAGS:-}" ]; then
    maps=$(printf '%s\037%s' "$CARGO_ENCODED_RUSTFLAGS" "$maps")
  elif [ -n "${RUSTFLAGS:-}" ]; then
    maps=$(printf '%s\037%s' "$(printf '%s' "$RUSTFLAGS" | tr ' ' '\037')" "$maps")
  fi
  export CARGO_ENCODED_RUSTFLAGS="$maps"
  export CFLAGS="${CFLAGS:-} -ffile-prefix-map=$HOME=/build"
  export CXXFLAGS="${CXXFLAGS:-} -ffile-prefix-map=$HOME=/build"
  rustup run "${RBLE_RUST_TOOLCHAIN:-stable}" cargo build --locked -p rble-desktop --target "$target" --release
  # Cargo-about resolves licensing offline from the locked crate archives.
  destination="$TARGET_BUILD_DIR/$UNLOCALIZED_RESOURCES_FOLDER_PATH"
  mkdir -p "$destination"
  bun "$SRCROOT/credits.ts" "$destination/Third-Party.txt"
else
  rustup run "${RBLE_RUST_TOOLCHAIN:-stable}" cargo build --locked -p rble-desktop --target "$target"
fi
