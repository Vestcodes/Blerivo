---
title: Wiiteer
description: What the Wiiteer session syncs, how it runs and its limits.
sidebar:
  order: 12
---

Found in Fire-Boltt watches paired with the Fire-Boltt Fit app. Brand names describe compatibility only.

## What it syncs

- Steps
- Heart rate
- SpO2

## How a sync runs

Raise the MTU, send the handshake, set the clock, then take the history the watch streams.

## Constructor

```rust
WatchSession::wiiteer(settings, saved_state, time_zone_id, hour_format, device_type)
```

Besides `settings` and `saved_state`:

- `time_zone_id`: The phone's IANA zone, such as `Asia/Kolkata`.
- `hour_format`: 12- or 24-hour time.
- `device_type`: The device type named by the QR code the watch was bound with; it decides the clock and whether the watch streams history.

## Limits

No platform limits are documented yet.
