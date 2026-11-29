---
title: Ryeex
description: What the Ryeex session syncs, how it runs and its limits.
sidebar:
  order: 18
---

Found in NoiseFit's Ryeex Wear watches. Brand names describe compatibility only.

## What it syncs

- Health history

## How a sync runs

Read the status, log in with the stored token or bind, set the clock, then pull health.

## Constructor

```rust
WatchSession::ryeex(settings, saved_state, bluetooth_address, time_zone)
```

Besides `settings` and `saved_state`:

- `bluetooth_address`: Needed for a first bind only; later logins use the saved state.
- `time_zone`: The phone's IANA zone and whether daylight saving is in force.

## Limits

- A first bind needs the watch's 6-byte Bluetooth address, which iOS cannot read. Later logins use the saved state instead.
