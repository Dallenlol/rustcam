module: crates/source/
level: L2
parent: /AGENTS.md
members:
  Cargo.toml: package manifest, builds rustcam_source.dll and a plain library for the test
  src/lib.rs: DLL exports and class factory, live-object count for unloading, helpers shared by the modules
  src/activator.rs: IMFActivate over an inner attribute store, builds one new source per ActivateObject
  src/source.rs: IMFMediaSourceEx with sample allocator control, announces the stream and orders its events, exposes no camera controls
  src/stream.rs: IMFMediaStream2, stream states, device-stream attributes and the single NV12 1920x1080 30 fps media type
  src/session.rs: worker thread of a running stream, answers sample requests at 30 fps pace, locks to the camera's rhythm, writes at the buffer's pitch
  src/feed.rs: frame-pipe thread of a running stream, newest picture with black as the first one, one reconnect per second
  tests/in_process.rs: reads 15 samples through IMFSourceReader without registry, admin rights or the app
threads:
  A running stream has two: the worker owns the feed thread and cancels its pipe read when the stream stops.
  Service callbacks signal both threads and never wait for them.
[PROTOCOL]: Update this header on change, then check AGENTS.md
