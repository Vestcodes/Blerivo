---
title: YC/UTE
description: What the YC/UTE session syncs, how it runs and its limits.
sidebar:
  order: 13
---

Found in boAt GloryFit and Crossbeats SmartFit watches. Brand names describe compatibility only.

## What it syncs

- Steps
- Heart rate
- SpO2

## How a sync runs

Read the feature lists, set the clock, then pull steps, heart rate and SpO2.

## Constructor

```rust
WatchSession::yc_ute(settings, saved_state)
```

It takes only `settings` and `saved_state`.

## Limits

No platform limits are documented yet.
