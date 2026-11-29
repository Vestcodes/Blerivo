---
title: Swift
description: Use Blerivo from Swift.
sidebar:
  order: 2
---

:::caution[Not published yet]
The Swift bindings are not on any package registry yet. Build them from the repository.
:::

The Swift SDK is for iOS, through UniFFI bindings generated into `crates/ffi/dist`.

## Build the bindings

```bash
pnpm install
pnpm --filter @blerivo/ffi build
```

This builds `blerivo-ffi` in release mode and writes the Kotlin and Swift sources to `crates/ffi/dist`, next to the
native library in `target/release`.

## The API

`WatchSession` has one constructor per protocol, such as `moyoung` or `kaha`, plus `handle(event)` and
`saved_state()`. Names follow Swift conventions. See [Sessions](/concepts/sessions/) for the loop and
[Protocols](/protocols/) for each constructor's arguments.

:::note[Stub]
A step-by-step guide that wires the session to the platform's Bluetooth APIs is still to be written.
:::
