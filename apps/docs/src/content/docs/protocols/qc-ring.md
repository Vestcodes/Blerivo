---
title: QC ring
description: What the QC ring session syncs, how it runs and its limits.
sidebar:
  order: 6
---

Found in the boAt Smart Ring Active and other QRing rings. Brand names describe compatibility only.

## What it syncs

- Steps
- Sleep
- Heart rate
- Temperature
- SpO2

## How a sync runs

Subscribe, send the bind-success frame, set the clock, then pull the history.

## Constructor

```rust
WatchSession::qc_ring(settings, saved_state)
```

It takes only `settings` and `saved_state`.

## Limits

No platform limits are documented yet.
