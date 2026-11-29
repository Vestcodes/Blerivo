---
title: React Native
description: Use Blerivo from React Native.
sidebar:
  order: 4
---

:::caution[Not published yet]
`react-native-blerivo` is not on npm yet. Use it from the repository, in `packages/react-native`.
:::

The React Native turbo module's TypeScript and C++ bindings come from
[uniffi-bindgen-react-native](https://github.com/jhugman/uniffi-bindgen-react-native) over `blerivo-ffi`. The Rust
library ships prebuilt inside the package.

## Regenerate the bindings

```bash
pnpm --filter react-native-blerivo run generate
```

## Build the native libraries

iOS needs Xcode and the iOS Rust targets; Android needs the NDK. From `packages/react-native`:

```bash
pnpm exec ubrn build ios --config ubrn.config.yaml --release
pnpm exec ubrn build android --config ubrn.config.yaml --release
```

## The API

`WatchSession` has one constructor per protocol plus `handle(event)` and `saved_state()`, named in TypeScript style.
See [Sessions](/concepts/sessions/) and [Protocols](/protocols/).

:::note[Stub]
A guide that wires the session to a React Native Bluetooth library is still to be written.
:::
