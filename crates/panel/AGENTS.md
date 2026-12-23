module: crates/panel/
level: L2
parent: /AGENTS.md
members:
  Cargo.toml: package manifest, eframe with the glow renderer, rfd for the file dialog, Win32 features for the title bar
  src/lib.rs: run, the small and the big window size, position above the taskbar, window icon
  src/app.rs: picture on top, then the Aim, Look, Camera and Settings pages, LUT drop and the close question; holds the edited Settings and sends them when they differ
  src/picture.rs: live picture with status capsule and zoom chips; drag aims, scroll zooms
  src/stage.rs: Stage trait, the seam through which crates/studio fills the big window
  src/sight.rs: questions to Windows about our window: seen, in use, which screen; busy mark, title bar colour, saving before sleep and shutdown
  src/mapped.rs: how theme.rs reads the Windows fonts, which other programs have in memory already
  src/update.rs: newest GitHub release over WinHTTP, size and SHA-256 check, hands the file to its own installer
  src/preview.rs: frame-pipe reader thread, NV12 BT.709 to RGB at about preview size, at most one picture per 25 ms, pipe closed while the window is hidden
  src/gimbal.rs: pose the panel shows, drag, stick, nudge, face, centre and zoom; aim decides every movement sign
  src/remote.rs: control-pipe worker thread, latest value per control, about 15 rounds a second, State poll every 500 ms
  src/notice.rs: engine state to words: tone, short label, hint and warning
  src/motion.rs: critically damped springs for every in-between value, still when Windows animation effects are off
  src/theme.rs: the dark and the light palette, Segoe UI with egui's fonts as fallback, spacing and type sizes
  src/widgets.rs: card, button, segmented choice, switch, slider that resets on double-click, joystick, caption
  examples/demo.rs: make-believe engine on the real pipes, test picture or a raw NV12 file, obedient gimbal, no camera
[PROTOCOL]: Update this header on change, then check AGENTS.md
