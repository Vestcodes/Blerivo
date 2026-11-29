---
title: FitCloud
description: What the FitCloud session syncs, how it runs and its limits.
sidebar:
  order: 11
---

Found in some Noise, boAt and Boult watches. Brand names describe compatibility only.

## What it syncs

- Heart rate
- SpO2
- Steps

## How a sync runs

Bind or log in, announce the SDK functions, read the features, set the clock, then pull the history.

## Constructor

```rust
WatchSession::fitcloud(settings, saved_state, bluetooth_address, user_id, auth)
```

Besides `settings` and `saved_state`:

- `bluetooth_address`: With `user_id`, keys the encryption the watch may switch on.
- `user_id`: The app's account id.
- `auth`: Bind on a new pairing, log in on every later connect.

## Limits

- Needs the watch's 6-byte Bluetooth address, which iOS cannot read.
