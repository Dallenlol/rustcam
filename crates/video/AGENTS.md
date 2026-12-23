module: crates/video/
level: L2
parent: /AGENTS.md
members:
  Cargo.toml: package manifest, Win32 features for Direct3D 11, Media Foundation and DirectShow camera control
  src/lib.rs: public surface of the crate, re-exports every type the engine uses
  src/gpu.rs: the one D3D11 device, with the DXGI device manager that shares it with the video decoder
  src/capture.rs: lists the webcams, opens the chosen or automatic one, picks size, codec (MJPEG before H.264 before raw; H.264 for 4K from a Pocket 3) and rate, decodes through Media Foundation, NV12 GpuFrame out
  src/ptz.rs: pan, tilt, roll and zoom through IAMCameraControl, clamped to the ranges the camera reports
  src/lut.rs: .cube text to a 3D table, 1D files expanded to 33 points per side, errors in plain words
  src/grade.rs: runs grade.hlsl on a GpuFrame, reads tight BT.709 NV12 back with zero added frames of delay
  src/grade.hlsl: two pixel passes, picture (box scale, YUV to RGB, tetrahedral LUT, colour matrix) and encode (RGB to NV12)
  examples/probe.rs: command-line check of capture, gimbal reading and grading on a real webcam, with one codec on request
picture order: camera signal -> LUT blended by lut_strength -> exposure, white balance, contrast, saturation -> NV12
[PROTOCOL]: Update this header on change, then check AGENTS.md
