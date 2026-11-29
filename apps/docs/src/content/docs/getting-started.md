---
title: Getting started
description: Build Blerivo and its SDKs from the repository.
---

:::note
The SDKs are not published to any package registry yet. Build them from the repository as below.
:::

## Prerequisites

- Node.js 24 and pnpm, through `corepack enable`.
- Rust through [rustup](https://rustup.rs). The version is pinned in `rust-toolchain.toml`, and rustup installs it on
  first use.
- For the mobile SDKs: Android Studio with the NDK, Xcode, or Flutter, depending on your target.

## Build and test everything

```bash
git clone https://github.com/Vestcodes/Blerivo.git
cd Blerivo
pnpm install
pnpm run ci
```

`pnpm run ci` runs lint, typecheck, tests and builds for every package, exactly as CI does.

## Build one piece

| Piece | Command | Output |
| --- | --- | --- |
| Rust core | `cargo build -p blerivo-core --release` | `blerivo-core`, the codecs and sessions |
| Kotlin and Swift | `pnpm --filter @blerivo/ffi build` | Bindings in `crates/ffi/dist` |
| Flutter | See [Flutter](/sdks/flutter/) | The `blerivo` plugin in `packages/flutter` |
| React Native | See [React Native](/sdks/react-native/) | `react-native-blerivo` in `packages/react-native` |

## Next

Read [Sessions](/concepts/sessions/) to see how your app drives a watch, then pick your [protocol](/protocols/).
