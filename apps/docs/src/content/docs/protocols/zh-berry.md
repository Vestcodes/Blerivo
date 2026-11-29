---
title: ZH Berry
description: What the ZH Berry session syncs, how it runs and its limits.
sidebar:
  order: 15
---

Found in ZH Berry watches. Brand names describe compatibility only.

## What it syncs

- Steps
- Sleep
- Spot SpO2

## How a sync runs

Bind, set the clock, then pull each record the watch lists.

## Constructor

```rust
WatchSession::zh_berry(settings, saved_state, phone_name, system_version)
```

Besides `settings` and `saved_state`:

- `phone_name`: The phone model, Android's `Build.MODEL`.
- `system_version`: The Android version, `Build.VERSION.RELEASE`.

## Limits

- Android only: the watch talks over classic Bluetooth SPP. Feed the socket in as characteristic 1101 of service 1101: `Connected` when it opens, writes as bytes, reads as `Notified`.
- The watch lists every record it holds, so `history_days` is ignored.
