---
title: SMA
description: What the SMA session syncs, how it runs and its limits.
sidebar:
  order: 4
---

Found in boAt Mercury, Primia, Wave, Lunar, Ultima, Solaris and Enigma watches. Brand names describe compatibility only.

## What it syncs

- Steps
- Heart rate
- Blood pressure
- Temperature
- SpO2

## How a sync runs

Subscribe, raise the MTU, bind or log in, set the clock, then read and delete each history.

## Constructor

```rust
WatchSession::sma(settings, saved_state)
```

It takes only `settings` and `saved_state`.

## Limits

- The first connect binds; every later one logs in with what the bind returned, so keep the saved state.
- Each history is deleted from the watch once it is read.
