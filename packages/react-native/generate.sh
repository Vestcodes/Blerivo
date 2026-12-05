#!/bin/sh
set -eu

package_dir=$(pwd)
library_extension=so
if [ "$(uname)" = Darwin ]; then
  library_extension=dylib
fi

cd ../..
cargo build -p blerivo-ffi --release
ubrn generate jsi bindings --library --no-format \
  --ts-dir "$package_dir/src/generated" --cpp-dir "$package_dir/cpp/generated" \
  "target/release/libblerivo.$library_extension"
cd "$package_dir"
ubrn generate jsi turbo-module --config ubrn.config.yaml blerivo
ubrn build wasm2 --config ubrn.config.yaml --release
