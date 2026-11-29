---
title: ZH NavPlus
description: What the ZH NavPlus session syncs, how it runs and its limits.
sidebar:
  order: 5
---

Found in many older Noise watches. Brand names describe compatibility only.

## What it syncs

- Steps
- Sleep
- Heart rate
- SpO2
- Temperature
- Blood pressure

## How a sync runs

Bind, set the clock, then take the reports the watch pushes until it is done.

## Constructor

```rust
WatchSession::zh_navplus(settings, saved_state)
```

It takes only `settings` and `saved_state`.

## Limits

- The watch keeps no history depth to ask for, so `history_days` is ignored.
