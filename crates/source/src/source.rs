//! [INPUT]: depends on Stream from stream.rs; depends on guarded, post, new_attributes, ModuleRef and Shared from lib.rs
//! [OUTPUT]: provides create, which builds the camera as an IMFMediaSourceEx
//! [POS]: the media source the camera service drives; it announces the stream and forwards start, stop and the sample allocator to it
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::stream::{Stream, STREAM_ID};
use crate::{guarded, new_attributes, post, ModuleRef, Shared};
use rustcam_proto::pipe::camera_pipe;
use rustcam_proto::CAMERA_SECRET;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::{implement, w, ComObject, IUnknown, Interface, Ref, Result, BOOL, GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::{ERROR_SET_NOT_FOUND, E_INVALIDARG, E_NOTIMPL, E_POINTER, S_OK};
use windows::Win32::Media::KernelStreaming::{IKsControl, IKsControl_Impl, KSCAMERAPROFILE_Legacy, KSIDENTIFIER};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;

#[implement(IMFMediaSourceEx, IMFGetService, IKsControl, IMFSampleAllocatorControl)]
struct Source {
    attributes: Shared<IMFAttributes>,
    presentation: Shared<IMFPresentationDescriptor>,
    events: Shared<IMFMediaEventQueue>,
    stream: ComObject<Stream>,
    shut_down: AtomicBool,
    _module: ModuleRef,
}

/// `activator` carries the attributes the camera service set before activation.
pub fn create(activator: &IMFAttributes) -> Result<IMFMediaSourceEx> {
    let attributes = new_attributes()?;
    unsafe {
        activator.CopyAllItems(&attributes)?;
        // The legacy profile is mandatory: it serves every app that does not ask for profiles.
        let profile = MFCreateSensorProfile(&KSCAMERAPROFILE_Legacy, 0, PCWSTR::null())?;
        profile.AddProfileFilter(STREAM_ID, w!("((RES==;FRT<=30,1;SUT==))"))?;
        let profiles = MFCreateSensorProfileCollection()?;
        profiles.AddProfile(&profile)?;
        attributes.SetUnknown(&MF_DEVICEMFT_SENSORPROFILE_COLLECTION, &profiles)?;

        let stream = ComObject::new(Stream::new(picture_pipe(activator)?)?);
        let source: IMFMediaSourceEx = Source {
            attributes: Shared(attributes),
            presentation: Shared(MFCreatePresentationDescriptor(Some(&[Some(stream.descriptor())]))?),
            events: Shared(MFCreateEventQueue()?),
            stream: stream.clone(),
            shut_down: AtomicBool::new(false),
            _module: ModuleRef::new(),
        }
        .into();
        stream.attach(&source)?;
        Ok(source)
    }
}

/// Windows hands us what the app put on its camera. Only that app listens on this pipe.
fn picture_pipe(activator: &IMFAttributes) -> Result<String> {
    let secret = GUID::from_u128(CAMERA_SECRET);
    let mut text = vec![0; unsafe { activator.GetStringLength(&secret)? } as usize + 1];
    unsafe { activator.GetString(&secret, &mut text, None)? };
    text.pop();
    Ok(camera_pipe(&String::from_utf16_lossy(&text))?)
}

impl Source {
    fn check_open(&self) -> Result<()> {
        if self.shut_down.load(Ordering::Acquire) {
            return Err(MF_E_SHUTDOWN.into());
        }
        Ok(())
    }

    fn check_stream(&self, id: u32) -> Result<()> {
        self.check_open()?;
        if id != STREAM_ID {
            return Err(MF_E_INVALIDSTREAMNUMBER.into());
        }
        Ok(())
    }
}

/// The queue is thread-safe and answers MF_E_SHUTDOWN after its own shutdown.
impl IMFMediaEventGenerator_Impl for Source_Impl {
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

impl IMFMediaSource_Impl for Source_Impl {
    fn GetCharacteristics(&self) -> Result<u32> {
        self.check_open()?;
        Ok(MFMEDIASOURCE_IS_LIVE.0 as u32)
    }

    fn CreatePresentationDescriptor(&self) -> Result<IMFPresentationDescriptor> {
        self.check_open()?;
        // Named call: `.Clone()` is the descriptor's own method, not Rust's Clone.
        unsafe { IMFPresentationDescriptor::Clone(&self.presentation) }
    }

    /// Event order: MENewStream or MEUpdatedStream, MEStreamStarted, MESourceStarted.
    fn Start(&self, presentation: Ref<IMFPresentationDescriptor>, time_format: *const GUID, position: *const PROPVARIANT) -> Result<()> {
        guarded(|| unsafe {
            self.check_open()?;
            let presentation = presentation.ok()?;
            if position.is_null() {
                return Err(E_POINTER.into());
            }
            if !time_format.is_null() && *time_format != GUID::zeroed() {
                return Err(MF_E_UNSUPPORTED_TIME_FORMAT.into());
            }
            if presentation.GetStreamDescriptorCount()? != 1 {
                return Err(E_INVALIDARG.into());
            }
            let (mut selected, mut descriptor) = (BOOL(0), None);
            presentation.GetStreamDescriptorByIndex(0, &mut selected, &mut descriptor)?;
            self.check_stream(descriptor.ok_or(E_INVALIDARG)?.GetStreamIdentifier()?)?;

            let time = PROPVARIANT::from(MFGetSystemTime());
            let was_active = self.stream.is_active();
            if selected.as_bool() {
                self.presentation.SelectStream(0)?;
                let news = if was_active { MEUpdatedStream } else { MENewStream };
                let stream = self.stream.to_interface::<IUnknown>();
                self.events.QueueEventParamUnk(news.0 as u32, &GUID::zeroed(), S_OK, &stream)?;
                self.stream.start()?;
            } else if was_active {
                self.presentation.DeselectStream(0)?;
                self.stream.stop()?;
            }
            post(&self.events, MESourceStarted, S_OK, &time)
        })
    }

    fn Stop(&self) -> Result<()> {
        guarded(|| {
            self.check_open()?;
            let time = PROPVARIANT::from(unsafe { MFGetSystemTime() });
            self.stream.stop()?;
            unsafe { self.presentation.DeselectStream(0)? };
            post(&self.events, MESourceStopped, S_OK, &time)
        })
    }

    /// A live camera has no pause.
    fn Pause(&self) -> Result<()> {
        Err(MF_E_INVALID_STATE_TRANSITION.into())
    }

    fn Shutdown(&self) -> Result<()> {
        guarded(|| {
            if !self.shut_down.swap(true, Ordering::AcqRel) {
                self.stream.shut_down();
                let _ = unsafe { self.events.Shutdown() };
            }
            Ok(())
        })
    }
}

impl IMFMediaSourceEx_Impl for Source_Impl {
    /// The service needs the live store, not a copy.
    fn GetSourceAttributes(&self) -> Result<IMFAttributes> {
        self.check_open()?;
        Ok(self.attributes.clone())
    }

    fn GetStreamAttributes(&self, id: u32) -> Result<IMFAttributes> {
        self.check_stream(id)?;
        Ok(self.stream.attributes())
    }

    /// Pictures arrive in system memory, so a device has no use here. The service ignores the
    /// result and uploads the samples itself.
    fn SetD3DManager(&self, _manager: Ref<IUnknown>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IMFSampleAllocatorControl_Impl for Source_Impl {
    fn SetDefaultAllocator(&self, stream: u32, allocator: Ref<IUnknown>) -> Result<()> {
        guarded(|| {
            self.check_stream(stream)?;
            self.stream.set_allocator(allocator.ok()?.cast()?)
        })
    }

    fn GetAllocatorUsage(&self, stream: u32, input: *mut u32, usage: *mut MFSampleAllocatorUsage) -> Result<()> {
        self.check_stream(stream)?;
        if input.is_null() || usage.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            *input = stream;
            *usage = MFSampleAllocatorUsage_UsesProvidedAllocator;
        }
        Ok(())
    }
}

impl IMFGetService_Impl for Source_Impl {
    fn GetService(&self, _service: *const GUID, _iid: *const GUID, object: *mut *mut c_void) -> Result<()> {
        if object.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *object = std::ptr::null_mut() };
        Err(MF_E_UNSUPPORTED_SERVICE.into())
    }
}

/// The answer a camera driver gives for a control it does not have.
impl IKsControl_Impl for Source_Impl {
    fn KsProperty(&self, _property: *const KSIDENTIFIER, _length: u32, _data: *mut c_void, _size: u32, _returned: *mut u32) -> Result<()> {
        ERROR_SET_NOT_FOUND.ok()
    }
    fn KsMethod(&self, _method: *const KSIDENTIFIER, _length: u32, _data: *mut c_void, _size: u32, _returned: *mut u32) -> Result<()> {
        ERROR_SET_NOT_FOUND.ok()
    }
    fn KsEvent(&self, _event: *const KSIDENTIFIER, _length: u32, _data: *mut c_void, _size: u32, _returned: *mut u32) -> Result<()> {
        ERROR_SET_NOT_FOUND.ok()
    }
}
