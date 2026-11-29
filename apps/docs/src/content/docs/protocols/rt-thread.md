---
title: RT-Thread
description: What the RT-Thread session syncs, how it runs and its limits.
sidebar:
  order: 7
---

Found in NoiseFit's “dfuture” watches, built on RT-Thread PersimWear. Brand names describe compatibility only.

## What it syncs

- Steps
- Heart rate
- SpO2
- Sleep

## How a sync runs

Link up, give the account id, set the clock, flush the activity app, then read the time series.

## Constructor

```rust
WatchSession::rt_thread(settings, saved_state, account_id)
```

Besides `settings` and `saved_state`:

- `account_id`: The app's user id, which the watch gets in clear on every connect.

## Limits

- The session uses the SDK's BLE mode; NoiseFit itself talks to these watches over classic Bluetooth SPP.
- The saved state carries the sync checkpoint, so the next sync continues where this one stopped.
