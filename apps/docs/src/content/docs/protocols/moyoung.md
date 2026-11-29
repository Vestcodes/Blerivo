---
title: Moyoung V2
description: What the Moyoung V2 session syncs, how it runs and its limits.
sidebar:
  order: 2
---

Found in many Fire-Boltt, Noise, Boult and Zebronics watches. Brand names describe compatibility only.

## What it syncs

- Sleep
- Steps
- Heart rate
- SpO2
- Blood pressure

## How a sync runs

Identify the protocol, bind when asked, set the clock, then pull the history.

## Constructor

```rust
WatchSession::moyoung(settings, saved_state, function_bits)
```

Besides `settings` and `saved_state`:

- `function_bits`: The function bits of the watch's FEEA advertisement, when it has them.

## Limits

No platform limits are documented yet.
