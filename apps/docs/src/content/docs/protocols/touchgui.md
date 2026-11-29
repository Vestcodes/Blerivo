---
title: TouchGui
description: What the TouchGui session syncs, how it runs and its limits.
sidebar:
  order: 10
---

Found in Noise Evolve 2, ColorFit Pulse 2 and other NoiseFit “evolve” watches. Brand names describe compatibility only.

## What it syncs

- Steps
- Sleep
- SpO2

## How a sync runs

Exchange the MTU, read the device info and feature table, bind, set the clock, then pull the health history and end the sync.

## Constructor

```rust
WatchSession::touchgui(settings, saved_state)
```

It takes only `settings` and `saved_state`.

## Limits

No platform limits are documented yet.
