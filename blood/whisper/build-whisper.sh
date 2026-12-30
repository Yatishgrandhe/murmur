#!/bin/sh
# Builds whisper.cpp into vendor/: build-whisper.sh <whisper.cpp source folder>
# The source must be the version the Rust app ships (1.8.3, from whisper-rs-sys 0.15.0).
set -eu
src=$(cd "${1:?usage: build-whisper.sh <whisper.cpp folder>}" && pwd)
here=$(cd "$(dirname "$0")" && pwd)
grep -q 'VERSION 1.8.3' "$src/CMakeLists.txt" || { echo "expected whisper.cpp 1.8.3" >&2; exit 1; }
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# GGML_NATIVE off: a build tuned to this Mac could crash on an older one
cmake -S "$src" -B "$work" -DCMAKE_BUILD_TYPE=Release -DCMAKE_OSX_DEPLOYMENT_TARGET=15.0 -DCMAKE_OSX_ARCHITECTURES=arm64 \
  -DBUILD_SHARED_LIBS=OFF -DGGML_NATIVE=OFF -DGGML_METAL_EMBED_LIBRARY=ON -DGGML_OPENMP=OFF \
  -DWHISPER_BUILD_TESTS=OFF -DWHISPER_BUILD_EXAMPLES=OFF -DWHISPER_BUILD_SERVER=OFF >/dev/null
cmake --build "$work" --config Release -j 4 >/dev/null
mkdir -p "$here/vendor/include" "$here/vendor/lib"
find "$work" -name 'lib*.a' -exec cp {} "$here/vendor/lib/" \;
cp "$src"/include/*.h "$src"/ggml/include/*.h "$here/vendor/include/"
ls "$here/vendor/lib"
