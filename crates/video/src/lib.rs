//! [INPUT]: depends on gpu, capture, ptz, lut and grade submodules
//! [OUTPUT]: provides Gpu, Camera, OpenError, GpuFrame, YuvSpace, Ptz, Lut, Grader
//! [POS]: turns a webcam into graded NV12 pictures; knows nothing about processes, trays or virtual cameras
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

pub mod capture;
pub mod gpu;
pub mod grade;
pub mod lut;
pub mod ptz;

pub use capture::{cameras, Camera, Codec, GpuFrame, OpenError, YuvSpace};
pub use gpu::Gpu;
pub use grade::Grader;
pub use lut::Lut;
pub use ptz::Ptz;
