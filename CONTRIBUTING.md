# Contributing to RustCam

Camera reports help most. RustCam was built with a DJI Osmo Pocket 3, so say what your webcam does: [report a camera](https://github.com/Dallenlol/rustcam/issues/new?template=camera.yml).

## Code

You need Windows 11, Rust 1.95 or later with the MSVC toolchain, and the Windows SDK.

```
cargo build --release
cargo test --workspace
```

- [`AGENTS.md`](AGENTS.md) has the map of the code. Every folder in `crates/` has its own, and every file says at the top what it needs and what it gives.
- Work on the window without a camera: `cargo run -p rustcam-panel --example demo` in one terminal, `rustcam.exe panel` in another.
- RustCam has to stay light. Measure before and after with [`tools/meter.py`](tools/meter.py) and put both numbers in the pull request.
- Open an issue before you start on a large change.
