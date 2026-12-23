module: crates/studio/
level: L2
parent: /AGENTS.md
members:
  lib.rs: recorder, the recorder as the Stage of the big window
  app.rs: picture and control row of the big window; crops the preview to the chosen shape on the graphics card
  recorder.rs: worker thread that pulls pictures, shows them and runs at most one Take; carries orders and results between window and thread
  take.rs: one recording from first picture to finished file; frozen pictures and silence fill what is missing
  encode.rs: Media Foundation Sink Writer, H.264 High 16 Mbit/s and AAC 192 kbit/s in MP4, graphics card or software, up to 12 picture buffers, made as the encoder needs them
  timeline.rs: places sound by its time stamps, bends it by one frame per packet against crystal drift; keeps picture times rising
  relay.rs: holds each picture until the next one, so the engine's message picture never counts as a view
  source.rs: PictureSource trait, any size with a time; CameraSource, client of the engine's frame and control pipes
  mic.rs: WASAPI capture thread, 48 kHz 16-bit stereo, device list, level, packets with QPC times
  scale.rs: NV12 crop and bilinear resize to the recording size, plain copy when the size already fits
  shape.rs: 16:9 and 9:16, recording sizes, centred crop
  clock.rs: performance counter in 100 ns units; converts Media Foundation time to it
  save.rs: Videos\RustCam, file names, free disk space, Explorer
  base.rs: lock without poisoning, strings that Windows allocated
[PROTOCOL]: Update this header on change, then check AGENTS.md
