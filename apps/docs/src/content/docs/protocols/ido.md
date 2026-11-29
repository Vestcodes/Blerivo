---
title: IDO V3
description: What the IDO V3 session syncs, how it runs and its limits.
sidebar:
  order: 9
---

Found in Noise ColorFit Pro watches, NoiseFit Assist and boAt ProGear. Brand names describe compatibility only.

## What it syncs

- Sleep

## How a sync runs

Bind or answer the challenge, set the clock, then pull the stored sleep.

## Constructor

```rust
WatchSession::ido(settings, saved_state)
```

It takes only `settings` and `saved_state`.

## Limits

- The session pulls sleep only for now.
