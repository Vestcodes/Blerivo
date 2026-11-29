---
title: Creek
description: What the Creek session syncs, how it runs and its limits.
sidebar:
  order: 20
---

Found in NoiseFit's “creek” watches. Brand names describe compatibility only.

## What it syncs

- Pairing
- Clock

## How a sync runs

Bind, read the device info and transfer size, then set the clock.

## Constructor

```rust
WatchSession::creek(settings, saved_state, user_id)
```

Besides `settings` and `saved_state`:

- `user_id`: The app's user id, which the watch keeps once bound.

## Limits

- It pulls no history yet: no record has a documented time base.
- Pairing finishes on SUCCESS or BOUND and fails on FAILED or NEED_CHARGING.
