project: RustCam - a Windows 11 tray app that turns any webcam into a virtual camera with LUTs, colour, and gimbal and zoom control
stack: Rust 1.95 + windows 0.101 + Direct3D 11 + Media Foundation (IMFVirtualCamera) + eframe 0.38 (window only)

processes:
  rustcam.exe: tray icon and engine. It owns the settings, the webcam and the virtual camera registration.
  rustcam.exe panel: the one window, started on tray click: small for the camera controls, big while the user records. It exits on close.
  rustcam_source.dll: media source. The Windows camera service (FrameServer, session 0, LocalService) loads it.

data flow:
  webcam (H.264, MJPEG or raw over USB) -> video::Camera (Media Foundation, GPU decode) -> video::Grader (shader) -> NV12 1920x1080 in app::engine
  app::engine -> camera pipe, named after a hash of the secret that Windows hands from our virtual camera to the DLL -> source DLL -> Windows camera service -> Zoom, Meet, Discord, OBS
  app::engine -> frame pipe -> panel preview, or studio::Recorder -> MP4 in Videos\RustCam
  panel and command line -> control pipe (JSON lines) -> app::engine

on demand: a client that asks for pictures is the signal that somebody watches. The engine releases the webcam 3 seconds after the last client leaves. The panel is a client while its window is visible.

camera choice: the camera picked in the panel, or Automatic: a Pocket 3 first, then a USB webcam, then any camera. RustCam's own virtual camera is not in the list.

directory:
  crates/proto/: shared message types and named-pipe transport (1 submodule: pipe)
  crates/video/: webcam list, capture, gimbal control and GPU grading (5 submodules: gpu, capture, ptz, lut, grade)
  crates/source/: the virtual camera's COM media source DLL
  crates/panel/: the window: preview, controls, settings, update from GitHub releases
  crates/studio/: the recorder that fills the big window
  crates/app/: executable: tray, engine, virtual camera registration, installer
  docs/: pictures for README.md, the social preview and the release notes
  .github/workflows/: release.yml, builds and tests a version tag and publishes rustcam.exe
  .github/ISSUE_TEMPLATE/: forms for a problem and for a camera report
  tools/: meter.py, processor time and private memory of any running program

config:
  Cargo.toml: workspace members, shared dependency versions, release profile
  Cargo.lock: exact version of every dependency
  .cargo/config.toml: C runtime linked into the exe and the DLL
  .gitattributes: LF line ends, icons as binary
  .gitignore: target/ and dist/ stay out of the repository

documents:
  README.md: what the app does, install, use, build, limits
  CONTRIBUTING.md: how to report a camera and how to send code
  SECURITY.md: how to report a security problem, and the three places where one matters
  LICENSE: MIT
  THIRD-PARTY.md: credits and licences of the samples, crates and fonts that RustCam builds on

runtime files:
  %USERPROFILE%\.rustcam\settings.json: saved Settings; a damaged one is kept as settings.bad.json
  %USERPROFILE%\.rustcam\luts\: the user's .cube files
  %USERPROFILE%\.rustcam\rustcam.log: errors and state changes, with one older file beside it
  C:\Program Files\RustCam\: installed exe and DLL (the camera service must be able to read the DLL)

device facts (Osmo Pocket 3, USB 2CA3:0023, measured through IAMCameraControl):
  pan -35..215, tilt -90..90, roll -30..30, zoom 100..400, step 1, manual only
  exposure, iris, focus and IAMVideoProcAmp do not exist, so colour is done in the shader
  H.264 1920x1080 and 1080x1920 at 24-30 fps, 1280x720 and 720x1280 at 25-30 fps, 3840x2160 at 24-60 fps
  MJPEG offers the same sizes, 3840x2160 up to 30 fps
  the H.264 headers come only after a change of format, also across programs
  a change of picture size sets the zoom back to 1x

[PROTOCOL]: Update this header on change, then check AGENTS.md
