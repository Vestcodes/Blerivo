---
title: EastApex
description: What the EastApex session syncs, how it runs and its limits.
sidebar:
  order: 8
---

Found in boAt Leap Call, Storm Call, Wave Call and others. Brand names describe compatibility only.

## What it syncs

- Sleep
- Steps
- Heart rate
- SpO2

## How a sync runs

Set the clock, read the features and watch info, bind an unbound watch, then acknowledge and take the upload until the watch reports its end.

## Constructor

```rust
WatchSession::eastapex(settings, saved_state, bluetooth_address, hour_format)
```

Besides `settings` and `saved_state`:

- `bluetooth_address`: The watch's address, needed to bind an unbound watch.
- `hour_format`: 12- or 24-hour time.

## Limits

- Binding a new watch needs its 6-byte Bluetooth address, which iOS cannot read.
