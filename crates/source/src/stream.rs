//! [INPUT]: depends on Session from session.rs while running; depends on the output format from rustcam_proto; depends on guarded, lock, post, new_attributes, ModuleRef and Shared from lib.rs
//! [OUTPUT]: provides Stream, the only video stream, with its descriptor and media type; provides STREAM_ID
//! [POS]: owns the running, paused and stopped states; source.rs starts and stops it, session.rs produces its samples
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::session::Session;
use crate::{guarded, lock, new_attributes, post, ModuleRef, Shared};
use rustcam_proto::{OUT_BYTES, OUT_FPS, OUT_HEIGHT, OUT_WIDTH};
use std::ptr::null;
use std::sync::{Mutex, MutexGuard, OnceLock};
use windows::core::{implement, IUnknown, Interface, Ref, Result, Weak, GUID, HRESULT};
use windows::Win32::Foundation::{E_UNEXPECTED, S_OK};
use windows::Win32::Media::KernelStreaming::PINNAME_VIDEO_CAPTURE;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;

pub const STREAM_ID: u32 = 0;
/// Samples the reader can hold at the same time.
const SAMPLES: u32 = 10;

#[implement(IMFMediaStream2)]
pub struct Stream {
    attributes: Shared<IMFAttributes>,
    descriptor: Shared<IMFStreamDescriptor>,
    media_type: Shared<IMFMediaType>,
    events: Shared<IMFMediaEventQueue>,
    /// Weak: the source owns the stream, and a cycle would keep the DLL loaded.
    source: OnceLock<Shared<Weak<IMFMediaSourceEx>>>,
    state: Mutex<State>,
    pipe: String,
    _module: ModuleRef,
}

struct State {
    value: MF_STREAM_STATE,
    allocator: Option<Shared<IMFVideoSampleAllocator>>,
    /// Some exactly while `value` is RUNNING.
    session: Option<Session>,
    shut_down: bool,
}

// ------------------------------------------------------- used by the source
impl Stream {
    /// `pipe` is where the pictures come from.
    pub fn new(pipe: String) -> Result<Self> {
        let attributes = new_attributes()?;
        describe(&attributes)?;
        let media_type = media_type()?;
        unsafe {
            let descriptor = MFCreateStreamDescriptor(STREAM_ID, &[Some(media_type.clone())])?;
            descriptor.GetMediaTypeHandler()?.SetCurrentMediaType(&media_type)?;
            describe(&descriptor)?;
            Ok(Self {
                attributes: Shared(attributes),
                descriptor: Shared(descriptor),
                media_type: Shared(media_type),
                events: Shared(MFCreateEventQueue()?),
                source: OnceLock::new(),
                state: Mutex::new(State { value: MF_STREAM_STATE_STOPPED, allocator: None, session: None, shut_down: false }),
                pipe,
                _module: ModuleRef::new(),
            })
        }
    }

    pub fn attach(&self, source: &IMFMediaSourceEx) -> Result<()> {
        self.source.set(Shared(source.downgrade()?)).map_err(|_| E_UNEXPECTED.into())
    }

    pub fn attributes(&self) -> IMFAttributes {
        self.attributes.clone()
    }

    pub fn descriptor(&self) -> IMFStreamDescriptor {
        self.descriptor.clone()
    }

    pub fn is_active(&self) -> bool {
        lock(&self.state).value != MF_STREAM_STATE_STOPPED
    }

    pub fn set_allocator(&self, allocator: IMFVideoSampleAllocator) -> Result<()> {
        let mut state = self.state()?;
        if state.session.is_some() {
            return Err(MF_E_INVALIDREQUEST.into());
        }
        state.allocator = Some(Shared(allocator));
        Ok(())
    }

    pub fn start(&self) -> Result<()> {
        self.run(&mut *self.state()?)?;
        post(&self.events, MEStreamStarted, S_OK, null())
    }

    pub fn stop(&self) -> Result<()> {
        self.state()?.halt(MF_STREAM_STATE_STOPPED);
        post(&self.events, MEStreamStopped, S_OK, null())
    }

    pub fn shut_down(&self) {
        {
            let mut state = lock(&self.state);
            state.halt(MF_STREAM_STATE_STOPPED);
            state.allocator = None;
            state.shut_down = true;
        }
        let _ = unsafe { self.events.Shutdown() };
    }

    fn state(&self) -> Result<MutexGuard<'_, State>> {
        let state = lock(&self.state);
        if state.shut_down {
            return Err(MF_E_SHUTDOWN.into());
        }
        Ok(state)
    }

    fn run(&self, state: &mut State) -> Result<()> {
        if state.session.is_none() {
            let allocator = match &state.allocator {
                Some(given) => (**given).clone(),
                // The camera service always gives one; a reader inside an app does not.
                None => new_allocator()?,
            };
            unsafe { allocator.InitializeSampleAllocator(SAMPLES, &*self.media_type)? };
            state.session = Some(Session::start(allocator.clone(), self.events.clone(), self.pipe.clone())?);
            state.allocator = Some(Shared(allocator));
        }
        state.value = MF_STREAM_STATE_RUNNING;
        Ok(())
    }
}

impl State {
    /// Dropping the session closes the frame pipe, which releases the real camera.
    fn halt(&mut self, value: MF_STREAM_STATE) {
        self.value = value;
        if self.session.take().is_some() {
            if let Some(allocator) = &self.allocator {
                let _ = unsafe { allocator.UninitializeSampleAllocator() };
            }
        }
    }
}

// ------------------------------------------------------------- descriptions
/// The camera service reads these from the stream and from its descriptor.
fn describe(attributes: &IMFAttributes) -> Result<()> {
    unsafe {
        attributes.SetGUID(&MF_DEVICESTREAM_STREAM_CATEGORY, &PINNAME_VIDEO_CAPTURE)?;
        attributes.SetUINT32(&MF_DEVICESTREAM_STREAM_ID, STREAM_ID)?;
        attributes.SetUINT32(&MF_DEVICESTREAM_FRAMESERVER_SHARED, 1)?;
        attributes.SetUINT32(&MF_DEVICESTREAM_ATTRIBUTE_FRAMESOURCE_TYPES, MFFrameSourceTypes_Color.0 as u32)
    }
}

/// NV12, progressive, square pixels, BT.709, limited range.
fn media_type() -> Result<IMFMediaType> {
    let pair = |high: u32, low: u32| (high as u64) << 32 | low as u64;
    unsafe {
        let video = MFCreateMediaType()?;
        video.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        video.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        video.SetUINT64(&MF_MT_FRAME_SIZE, pair(OUT_WIDTH, OUT_HEIGHT))?;
        video.SetUINT64(&MF_MT_FRAME_RATE, pair(OUT_FPS, 1))?;
        video.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        video.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        video.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
        video.SetUINT32(&MF_MT_FIXED_SIZE_SAMPLES, 1)?;
        video.SetUINT32(&MF_MT_SAMPLE_SIZE, OUT_BYTES as u32)?;
        video.SetUINT32(&MF_MT_DEFAULT_STRIDE, OUT_WIDTH)?;
        video.SetUINT32(&MF_MT_AVG_BITRATE, OUT_BYTES as u32 * 8 * OUT_FPS)?;
        video.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        video.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        video.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        video.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(video)
    }
}

fn new_allocator() -> Result<IMFVideoSampleAllocator> {
    let mut allocator: Option<IMFVideoSampleAllocator> = None;
    unsafe { MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocator::IID, &mut allocator as *mut _ as *mut _)? };
    allocator.ok_or_else(|| E_UNEXPECTED.into())
}

// --------------------------------------------------------------------- COM
/// The queue is thread-safe and answers MF_E_SHUTDOWN after its own shutdown.
impl IMFMediaEventGenerator_Impl for Stream_Impl {
    fn GetEvent(&self, flags: MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS) -> Result<IMFMediaEvent> {
        unsafe { self.events.GetEvent(flags.0) }
    }
    fn BeginGetEvent(&self, callback: Ref<IMFAsyncCallback>, state: Ref<IUnknown>) -> Result<()> {
        unsafe { self.events.BeginGetEvent(callback.as_ref(), state.as_ref()) }
    }
    fn EndGetEvent(&self, result: Ref<IMFAsyncResult>) -> Result<IMFMediaEvent> {
        unsafe { self.events.EndGetEvent(result.as_ref()) }
    }
    fn QueueEvent(&self, kind: u32, extended: *const GUID, status: HRESULT, value: *const PROPVARIANT) -> Result<()> {
        unsafe { self.events.QueueEventParamVar(kind, extended, status, value) }
    }
}

impl IMFMediaStream_Impl for Stream_Impl {
    fn GetMediaSource(&self) -> Result<IMFMediaSource> {
        guarded(|| {
            drop(self.state()?);
            let source = self.source.get().and_then(|source| source.upgrade());
            source.ok_or(MF_E_SHUTDOWN)?.cast()
        })
    }

    fn GetStreamDescriptor(&self) -> Result<IMFStreamDescriptor> {
        guarded(|| {
            drop(self.state()?);
            Ok(self.descriptor())
        })
    }

    fn RequestSample(&self, token: Ref<IUnknown>) -> Result<()> {
        guarded(|| {
            let state = self.state()?;
            state.session.as_ref().ok_or(MF_E_INVALIDREQUEST)?.request(token.cloned())
        })
    }
}

/// These transitions send no events; only the source's Start and Stop do.
impl IMFMediaStream2_Impl for Stream_Impl {
    fn SetStreamState(&self, value: MF_STREAM_STATE) -> Result<()> {
        guarded(|| {
            let mut state = self.state()?;
            match value {
                MF_STREAM_STATE_RUNNING => self.run(&mut state)?,
                MF_STREAM_STATE_STOPPED => state.halt(value),
                MF_STREAM_STATE_PAUSED if state.value != MF_STREAM_STATE_STOPPED => state.halt(value),
                _ => return Err(MF_E_INVALID_STATE_TRANSITION.into()),
            }
            Ok(())
        })
    }

    fn GetStreamState(&self) -> Result<MF_STREAM_STATE> {
        guarded(|| Ok(self.state()?.value))
    }
}
