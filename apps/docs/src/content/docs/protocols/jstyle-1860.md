---
title: J-Style 1860
description: What the J-Style 1860 session syncs, how it runs and its limits.
sidebar:
  order: 14
---

Found in the boAt Wanderer, advertised as “GPSfit Pro 1860” or “WANDERER”. Brand names describe compatibility only.

## What it syncs

- Steps
- Spot heart rate
- SpO2

## How a sync runs

Turn on notifications, raise the MTU, read and set the clock, then pull the history.

## Constructor

```rust
WatchSession::jstyle_j1860(settings, saved_state)
```

It takes only `settings` and `saved_state`.

## Limits

- The watch needs no bond or PIN and keeps no keys between syncs.
