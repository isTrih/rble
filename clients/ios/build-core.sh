#!/bin/sh
set -eu
export PATH="$HOME/.cargo/bin:$HOME/.bun/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
export IPHONEOS_DEPLOYMENT_TARGET=26.0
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
if [ "$CONFIGURATION" = Release ]; then
  rustup run "${RBLE_RUST_TOOLCHAIN:-stable}" cargo build --locked -p rble-desktop --target "$target" --release
  # Cargo-about resolves licensing offline from the locked crate archives.
  destination="$TARGET_BUILD_DIR/$UNLOCALIZED_RESOURCES_FOLDER_PATH"
  mkdir -p "$destination"
  bun "$SRCROOT/credits.ts" "$destination/Third-Party.txt"
else
  rustup run "${RBLE_RUST_TOOLCHAIN:-stable}" cargo build --locked -p rble-desktop --target "$target"
fi
