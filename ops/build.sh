#!/usr/bin/env bash
# Run from a checkout with its pinned submodules initialized.
set -euo pipefail
cd "$(dirname "$0")/.."
cmake -S . -B build -G Ninja \
  -DCMAKE_BUILD_TYPE=Release -DCMAKE_EXPORT_COMPILE_COMMANDS=ON -Dlto=OFF -Dtests="${TESTS:-ON}" \
  -Dice="${ICE:-OFF}" -Dzeroconf=OFF -Dwarnings-as-errors=OFF
cmake --build build --parallel "${JOBS:-2}"
build/rble-server --version
if [[ "${TESTS:-ON}" == ON ]]; then
  ctest --test-dir build --timeout 180 --output-on-failure
fi
