---
title: KaHa
description: What the KaHa session syncs, how it runs and its limits.
sidebar:
  order: 3
---

Found in many boAt watches, over the Nordic UART service. Brand names describe compatibility only.

## What it syncs

- Steps
- Sleep
- Heart rate
- Skin temperature
- SpO2

## How a sync runs

Exchange the MTU, read and set the clock, announce the phone, then pull the history.

## Constructor

```rust
WatchSession::kaha(settings, saved_state, phone_type_command, histories)
```

Besides `settings` and `saved_state`:

- `phone_type_command`: Whether the watch type takes the phone-type command after the clock.
- `histories`: The histories the watch type keeps by day.

## Limits

- Which watch types take the phone-type command is not documented, so the app chooses it per watch type.
