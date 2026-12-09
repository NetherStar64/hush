# Hush's Charon audio fork

This is a narrowly scoped fork of [`charon-audio` 0.1.2](https://github.com/Valkyra-Labs/charon-audio), vendored so Hush can expose ONNX Runtime CUDA and DirectML providers while retaining the same audio decode, HTDemucs segmentation, overlap-add, and streaming-stem pipeline.

The upstream crate is dual-licensed MIT/Apache-2.0; see `LICENSE-MIT` and `LICENSE-APACHE`. Hush changes are tracked in the containing repository. GPU execution is opt-in by build target and always keeps CPU fallback.
