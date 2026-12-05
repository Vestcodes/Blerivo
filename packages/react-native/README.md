# react-native-blerivo

React Native turbo module for the Blerivo Rust core. The TypeScript and C++ bindings and the turbo-module glue come
from [uniffi-bindgen-react-native](https://github.com/jhugman/uniffi-bindgen-react-native) over `blerivo-ffi`.

## Install

```bash
npm install react-native-blerivo@dev
```

## Regenerating the bindings

```bash
pnpm run generate
```

## Building the native libraries

The Rust library ships prebuilt inside the package. iOS needs Xcode and the iOS Rust targets; Android needs the NDK.

```bash
pnpm exec ubrn build ios --config ubrn.config.yaml --release
pnpm exec ubrn build android --config ubrn.config.yaml --release
```
