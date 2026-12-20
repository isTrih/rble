#!/bin/sh
set -eu
export PATH="$HOME/.cargo/bin:$HOME/.bun/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
export WATCHOS_DEPLOYMENT_TARGET=26.0 CMAKE_GENERATOR='Unix Makefiles' CMAKE_POLICY_VERSION_MINIMUM=3.5
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-3}"
unset SDKROOT IPHONEOS_DEPLOYMENT_TARGET MACOSX_DEPLOYMENT_TARGET CC CXX CPATH LIBRARY_PATH CARGO_BUILD_BUILD_DIR
cd "$SRCROOT/../.."
sdk=$(xcrun --sdk "$PLATFORM_NAME" --show-sdk-version)
case "$sdk" in
  27.*) ;;
  *) echo "Rble requires Xcode 27 for watchOS."; exit 1 ;;
esac
out="$BUILT_PRODUCTS_DIR/librble_watch.a"
export CARGO_TARGET_DIR="$PWD/target/watch-sdk-$sdk"
profile=debug
flag=
if [ "$CONFIGURATION" = Release ]; then
  profile=release
  flag=--release
  export CARGO_ENCODED_RUSTFLAGS="$(printf '%s\037%s' "--remap-path-prefix=$HOME=/build" "--remap-path-prefix=$PWD=/rble")"
  export CFLAGS="-ffile-prefix-map=$HOME=/build"
  export CXXFLAGS="-ffile-prefix-map=$HOME=/build"
fi
set --
for arch in $ARCHS; do
  toolchain="${RBLE_RUST_TOOLCHAIN:-stable}"
  std=
  case "$PLATFORM_NAME:$arch" in
    watchsimulator:arm64) target=aarch64-apple-watchos-sim ;;
    watchos:arm64) target=aarch64-apple-watchos ;;
    watchos:arm64_32)
      # Tier 3. The stable channel does not distribute rust-std for this slice.
      target=arm64_32-apple-watchos
      toolchain=nightly-2026-10-15
      std=-Zbuild-std=std,panic_abort ;;
    *) echo "Unsupported watchOS architecture"; exit 1 ;;
  esac
  rustup run "$toolchain" cargo build --locked -p rble-watch --target "$target" $std $flag
  library="$CARGO_TARGET_DIR/$target/$profile/librble_watch.a"
  xcrun lipo "$library" -verify_arch "$arch"
  set -- "$@" "$library"
done
mkdir -p "$BUILT_PRODUCTS_DIR"
xcrun lipo -create "$@" -output "$out"
if [ "$CONFIGURATION" = Release ]; then
  destination="$TARGET_BUILD_DIR/$UNLOCALIZED_RESOURCES_FOLDER_PATH"
  mkdir -p "$destination"
  bun --no-env-file "$SRCROOT/../watch/credits.ts" "$destination/Third-Party.txt"
fi
