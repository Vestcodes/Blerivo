# Contributing to Blerivo

Thanks for helping. This guide covers setup, the checks every change must pass, and the rules for protocol work.

## Setup

You need Node.js 24, pnpm (through `corepack enable`) and Rust through [rustup](https://rustup.rs). The Rust
version is pinned in `rust-toolchain.toml`, and rustup installs it on first use. The React Native web build also
needs the `wasm-bindgen` command at the version `Cargo.lock` names:

```bash
cargo install wasm-bindgen-cli --locked --version "$(cargo pkgid wasm-bindgen | cut -d@ -f2)"
```

```bash
pnpm install
pnpm run ci
```

`pnpm run ci` runs lint, typecheck, tests and builds for every package, exactly as CI does.

## Repository layout

| Path | Package |
| --- | --- |
| `crates/core` | `blerivo-core`: pure protocol codecs in Rust, bytes in and typed records out |
| `crates/ffi` | `blerivo-ffi`: Kotlin and Swift bindings for the core, generated with UniFFI into `crates/ffi/dist` |
| `packages/flutter` | `blerivo`: the Flutter plugin, bindings generated with flutter_rust_bridge from `rust/src/api` |
| `packages/react-native` | `react-native-blerivo`: the React Native turbo module, with a WebAssembly build for the web, bindings generated with uniffi-bindgen-react-native |
| `apps/server` | `@blerivo/server`: the NestJS API |
| `apps/website` | `@blerivo/website`: the Astro website |

## Making a change

- Keep each pull request to one logical change, and each commit to one step of it.
- Write commit subjects as one-line [Conventional Commits](https://www.conventionalcommits.org), for example
  `feat(core): decode moyoung sleep records`.
- Every change comes with tests. Each test checks one behaviour with one assertion, and protocol code is tested
  against byte fixtures.
- Run `pnpm run ci` before you push.

## Protocol work: clean room only

Blerivo implements wearable protocols for interoperability. To keep the project safe to use and redistribute:

- Write code from protocol descriptions, captured traffic you recorded yourself, or published specifications.
- Never copy code from vendor apps, vendor SDKs, decompiled sources, or projects under GPL or AGPL licences.
- Never commit vendor binaries, APKs, SDK archives or decompiled output.
- Never commit captures that contain anyone's personal or health data.

## Licence

By contributing, you agree that your contribution is licensed under the [Apache License 2.0](LICENSE).
