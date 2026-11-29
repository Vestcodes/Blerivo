---
title: ZH Apricot
description: What the ZH Apricot session syncs, how it runs and its limits.
sidebar:
  order: 16
---

Found in many Noise watches. Brand names describe compatibility only.

## What it syncs

- Sleep
- Spot heart rate
- Spot SpO2

## How a sync runs

Agree the packet size, verify the token or bind, set the clock, then fetch and confirm each sleep and spot record.

## Constructor

```rust
WatchSession::zh_apricot(settings, saved_state)
```

It takes only `settings` and `saved_state`.

## Limits

- The watch lists every record it keeps, so `history_days` is ignored.
