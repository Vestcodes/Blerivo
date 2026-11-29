---
title: Introduction
description: What Blerivo is and what it does today.
---

Blerivo is an India-first, open-source wearable connectivity framework. Many of the smartwatches sold in India run on a
handful of OEM platforms, each with its own Bluetooth protocol. Blerivo speaks those protocols and gives your app one
vendor-agnostic set of readings.

## What it does today

- **Sync sessions for 19 watch protocols.** Each session is sans-IO: your app performs the Bluetooth requests the
  session returns and reports what happened, and the session says what to send next and turns the replies into
  readings. See [Sessions](/concepts/sessions/) and [Protocols](/protocols/).
- **Saved state.** A session hands back a small blob to store per watch, such as bind keys or a login token, so your
  app never tracks pairing itself. See [Saved state](/concepts/saved-state/).
- **One data model.** Every reading is a `Sample`: a start, an end and one measurement in absolute time. See
  [Readings and samples](/concepts/readings/).
- **Merge.** `merge` joins one person's samples from several watches, Health Connect and Apple Health without counting
  anything twice. See [Merge](/concepts/merge/).
- **SDKs from one core.** Kotlin, Swift, Flutter and React Native bindings are generated from the same Rust core. None is
  on a package registry yet; build them from the repository.

## What it is not

Blerivo is an independent open-source project under Apache-2.0. Brand and platform names in these docs describe
compatibility only; Blerivo is not affiliated with any watch brand.
