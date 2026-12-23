module: crates/app/
level: L2
parent: /AGENTS.md
members:
  Cargo.toml: package manifest, Win32 feature list, embed-resource for the build step, crates/source as a dependency for build order only
  build.rs: compiles assets/app.rc into the exe (needs rc.exe from the Windows SDK), limits DLL loading to System32, tells install.rs where the source DLL is
  src/main.rs: mode switch (tray app with window, tray app silent at sign-in, panel, install, uninstall, ctl), start and stop order of the threads
  src/engine.rs: settings, newest picture, control and frame pipe answers, video thread that holds the webcam only while a frame client asks for pictures and 3 s after
  src/slate.rs: message picture (NV12, GDI text) for a missing, busy or failed camera
  src/store.rs: settings.json (atomic save, damaged file kept aside) and the LUT folder (name check, import, list)
  src/vcam.rs: IMFVirtualCamera registration, session lifetime, current user, own thread, serves the camera pipe; finds MFCreateVirtualCamera at run time, because older Windows lacks it
  src/tray.rs: main thread: hidden window, tray icon, menu, 500 ms save timer
  src/panel.rs: starts, focuses and closes the control window process
  src/install.rs: self-install to Program Files, source DLL embedded in the exe, COM class, Start menu, uninstall entry, HKCU Run value; elevated half has no input
  src/win.rs: wrappers for registry strings, known folders, message boxes and process names
  src/log.rs: rustcam.log, capped at 256 KB plus one old file
  src/base.rs: %USERPROFILE%\.rustcam path and poison-free mutex lock
  assets/app.rc: resource list: icon 1 idle, icon 2 live, manifest, program name
  assets/app.manifest: Common Controls 6, per-monitor v2 DPI, asInvoker
  assets/make_icons.py: source of both icons, drawn per size with Pillow
  assets/idle.ico: icon while the camera is off, output of make_icons.py, 16 to 256 px
  assets/live.ico: icon while the camera is live, output of make_icons.py, 16 to 256 px

threads of the tray app:
  main: Win32 message loop (tray.rs)
  video: sleeps on Engine.wake; sole owner of Camera, Gpu, Grader and the gimbal
  virtual camera: holds the registration until quit
  control pipe, frame pipe: one accept thread each, one thread per client

[PROTOCOL]: Update this header on change, then check AGENTS.md
