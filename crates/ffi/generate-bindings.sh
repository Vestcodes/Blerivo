#!/bin/sh
set -eu

library_extension=so
if [ "$(uname)" = Darwin ]; then
  library_extension=dylib
fi

cargo run -q -p blerivo-ffi --bin uniffi-bindgen -- generate \
  --library "../../target/release/libblerivo.$library_extension" \
  --language kotlin --language swift --no-format --out-dir dist
