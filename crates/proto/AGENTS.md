module: crates/proto/
level: L2
parent: /AGENTS.md
members:
  Cargo.toml: package manifest, serde and the Win32 features for pipes and access lists
  src/lib.rs: settings, camera, gimbal and message types plus product constants, serde JSON, zero Win32
  src/pipe.rs: named-pipe server and clients, pull-based frame protocol, frame and control pipe per Windows session for the owner, camera pipe per virtual camera also for LocalService
[PROTOCOL]: Update this header on change, then check AGENTS.md
