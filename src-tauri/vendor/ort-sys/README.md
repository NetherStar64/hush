# Hush's ONNX Runtime sys patch

This is `ort-sys` 2.0.0-rc.13 from [pykeio/ort](https://github.com/pykeio/ort), vendored to fix runtime-provider staging for Hush's Linux and Windows GPU builds. The upstream copy-dylibs helper assumed output directories already existed and selected the wrong ancestor of Cargo's `OUT_DIR`; this fork stages provider libraries beside the executable. All other files are unchanged.

The crate is dual-licensed MIT/Apache-2.0; see `LICENSE-MIT` and `LICENSE-APACHE`.
