---
title: Appscomm
description: What the Appscomm session syncs, how it runs and its limits.
sidebar:
  order: 19
---

Found in NoiseFit's Hybrid, ColorFit Nav and ColorFit Vision watches. Brand names describe compatibility only.

## What it syncs

- Pairing
- Clock

## How a sync runs

Subscribe, bind or check the bind, then set the clock.

## Constructor

```rust
WatchSession::appscomm(settings, saved_state)
```

It takes only `settings` and `saved_state`.

## Limits

- It reads no history yet: the available facts leave open whether record times count UTC or local seconds.
