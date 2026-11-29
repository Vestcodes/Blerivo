---
title: Noise_Wear
description: What the Noise_Wear session syncs, how it runs and its limits.
sidebar:
  order: 17
---

Found in watches on Noise's own protocol. Brand names describe compatibility only.

## What it syncs

- Health history

## How a sync runs

Read the device status, bind or log in with the token, set the clock, then pull the stored health blocks.

## Constructor

```rust
WatchSession::noise_wear(settings, saved_state, time_zone, hour_format)
```

Besides `settings` and `saved_state`:

- `time_zone`: The phone's zone id, standard offset and daylight-saving shift.
- `hour_format`: 12- or 24-hour time.

## Limits

- The watch, not the phone, decides which days of history it holds.
