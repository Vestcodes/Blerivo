# blerivo (Flutter)

Flutter bindings for the Blerivo Rust core, generated with
[flutter_rust_bridge](https://github.com/fzyzcjy/flutter_rust_bridge) from `rust/src/api`, which mirrors the
`blerivo-ffi` surface. Android and iOS builds compile the Rust crate through Cargokit.

## Regenerating the bindings

```bash
cargo install flutter_rust_bridge_codegen --version 2.13.0 --locked
flutter_rust_bridge_codegen generate
```

## Testing on the host

```bash
cargo build -p blerivo-flutter
BLERIVO_FLUTTER_LIBRARY=../../target/debug/libblerivo_flutter.dylib flutter test
```

Use `libblerivo_flutter.so` on Linux.
