//! [INPUT]: depends on Gpu from gpu.rs, Ptz from ptz.rs, SourceMode and CameraInfo from rustcam-proto and the Media Foundation source reader
//! [OUTPUT]: provides Camera, cameras, OpenError, GpuFrame, YuvSpace
//! [POS]: the only owner of the webcam; hands decoded NV12 textures to grade.rs and releases the device on drop
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::{Gpu, Ptz};
use anyhow::{bail, ensure, Context};
use rustcam_proto::{CameraInfo, SourceMode, CAMERA_NAME};
use std::ffi::c_void;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use windows::core::{implement, Interface, Ref, GUID, HRESULT, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;

/// USB id of the Osmo Pocket 3 as it appears in the lower-case symbolic link.
const POCKET3_USB_ID: &str = "vid_2ca3&pid_0023";
/// The first picture waits for the USB stream to start and for an H.264 key frame.
const FIRST_PICTURE_TIMEOUT: Duration = Duration::from_secs(5);
/// A running camera that stays silent this long is gone.
const PICTURE_TIMEOUT: Duration = Duration::from_secs(3);
/// How often a wait for a picture checks that somebody still wants it.
const WAIT_STEP: Duration = Duration::from_millis(100);
/// Slower formats exist for still pictures; they lose against any smooth one.
const SMOOTH_FPS: f32 = 23.9;
/// Longest side of the picture that only wakes the camera.
const WAKE_SIDE: u32 = 1280;
/// 30 fps with room for UVC rounding (333333 x 100 ns is 30.00003 fps).
const MAX_FPS: f32 = 30.5;

// ------------------------------------------------------------------- errors
#[derive(Debug)]
pub enum OpenError { NotConnected, Busy, Other(anyhow::Error) }

const GONE_CODES: [HRESULT; 6] = [
    MF_E_NO_CAPTURE_DEVICES_AVAILABLE,
    MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED,
    ERROR_FILE_NOT_FOUND.to_hresult(),
    ERROR_NO_SUCH_DEVICE.to_hresult(),
    ERROR_DEVICE_NOT_CONNECTED.to_hresult(),
    ERROR_DEVICE_REMOVED.to_hresult(),
];
const BUSY_CODES: [HRESULT; 6] = [
    MF_E_HW_MFT_FAILED_START_STREAMING,
    MF_E_VIDEO_RECORDING_DEVICE_PREEMPTED,
    ERROR_SHARING_VIOLATION.to_hresult(),
    ERROR_BUSY.to_hresult(),
    ERROR_DEVICE_IN_USE.to_hresult(),
    // The USB video driver reports this when another program holds the stream.
    ERROR_NO_SYSTEM_RESOURCES.to_hresult(),
];

impl From<anyhow::Error> for OpenError {
    fn from(error: anyhow::Error) -> Self {
        match error.downcast_ref::<windows::core::Error>().map(|e| e.code()) {
            Some(code) if GONE_CODES.contains(&code) => Self::NotConnected,
            Some(code) if BUSY_CODES.contains(&code) => Self::Busy,
            Some(E_ACCESSDENIED) => Self::Other(error.context(
                "Windows is blocking the camera. Allow desktop apps in Settings > Privacy & security > Camera.",
            )),
            _ => Self::Other(error),
        }
    }
}

// ------------------------------------------------------------------- frames
/// How to turn the decoded YUV into RGB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct YuvSpace { pub bt709: bool, pub full_range: bool }

/// One decoded NV12 picture that still lives on the GPU.
pub struct GpuFrame {
    /// Decoder textures usually have only D3D11_BIND_DECODER, so a shader needs a copy.
    pub texture: ID3D11Texture2D,
    /// Array slice inside the decoder's texture array.
    pub subresource: u32,
    /// Visible size; the texture itself can be taller (1088 for 1080).
    pub width: u32,
    pub height: u32,
    pub pts_100ns: i64,
    pub space: YuvSpace,
    /// Keeps the decoder from reusing the surface while the picture is read.
    pub _sample: IMFSample,
}

// ------------------------------------------------------------------- camera
/// Fields drop in this order: the reader lets go of the source before Source shuts it down.
pub struct Camera {
    /// The picture open() read to prove that the camera works.
    first: Option<GpuFrame>,
    ptz: Option<Ptz>,
    reader: IMFSourceReaderEx,
    readings: Receiver<Reading>,
    stream: u32,
    native: NativeType,
    output: OutputType,
    device: ID3D11Device,
    _source: Source,
}

impl Camera {
    /// `wanted` is a CameraInfo::id; None picks the Pocket 3 first, then any webcam.
    /// Opening takes seconds; it fails early when `watched` turns false.
    pub fn open(gpu: &Gpu, mode: SourceMode, wanted: Option<&str>, watched: &dyn Fn() -> bool) -> Result<Self, OpenError> {
        Self::find(gpu, mode, wanted, None, watched)
    }

    /// Like open, but with one codec only: for measuring them against each other.
    pub fn open_as(gpu: &Gpu, mode: SourceMode, wanted: Option<&str>, only: Option<Codec>) -> Result<Self, OpenError> {
        Self::find(gpu, mode, wanted, only, &|| true)
    }

    fn find(gpu: &Gpu, mode: SourceMode, wanted: Option<&str>, only: Option<Codec>, watched: &dyn Fn() -> bool) -> Result<Self, OpenError> {
        let mut found = devices()?;
        let infos: Vec<CameraInfo> = found.iter().map(|(_, info)| info.clone()).collect();
        let chosen = pick(&infos, wanted).ok_or(OpenError::NotConnected)?;
        let (device, info) = found.swap_remove(chosen);
        let side = match mode {
            SourceMode::Hd1080 => 1920,
            SourceMode::Uhd4k => 3840,
        };
        if only.is_none_or(|codec| codec == Codec::H264) && mode == SourceMode::Uhd4k && is_pocket3(&info.id) {
            // Unpacking a 4K JPEG takes a third of a processor core, and no graphics chip can help.
            // H.264 takes a thirtieth. In 1080p the difference is small, and MJPEG needs less memory.
            // The camera sends the H.264 headers only after a change of format, and it remembers the
            // last format of the last program. One small picture makes the next format a change.
            let done = Self::start(gpu, WAKE_SIDE, &device, Some(Codec::Mjpeg), watched)
                .map(drop)
                .and_then(|()| Self::start(gpu, side, &device, Some(Codec::H264), watched));
            match done {
                Err(_) if watched() => {}
                done => return Ok(done?),
            }
        }
        Ok(Self::start(gpu, side, &device, only, watched)?)
    }

    /// Blocks for the next picture. Ok(None) means a stream gap; Err means the camera is gone.
    pub fn next_frame(&mut self) -> anyhow::Result<Option<GpuFrame>> {
        match self.first.take() {
            Some(frame) => Ok(Some(frame)),
            None => self.read(PICTURE_TIMEOUT, &|| true),
        }
    }

    /// None when the camera has no gimbal control interface.
    pub fn ptz(&self) -> Option<&Ptz> {
        self.ptz.as_ref()
    }

    /// What the camera sends over USB, for example "H.264 1920x1080 30.0 fps".
    pub fn format(&self) -> String {
        let n = &self.native;
        format!("{:?} {}x{} {:.1} fps", n.codec, n.width, n.height, n.fps)
    }

    /// `side` is the longest side a picture may have.
    fn start(gpu: &Gpu, side: u32, device: &IMFActivate, only: Option<Codec>, watched: &dyn Fn() -> bool) -> anyhow::Result<Self> {
        unsafe {
            let source = Source { media: device.ActivateObject()?, device: device.clone() };
            let (sender, readings) = channel();
            let callback: IMFSourceReaderCallback = ReaderCallback { sender }.into();

            let attributes = new_attributes()?;
            attributes.SetUnknown(&MF_SOURCE_READER_ASYNC_CALLBACK, &callback)?;
            attributes.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &gpu.manager)?;
            attributes.SetUINT32(&MF_LOW_LATENCY, 1)?;
            // MJPEG decoders and raw webcams do not all offer NV12; this lets the reader convert on the GPU.
            attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
            let reader: IMFSourceReaderEx = MFCreateSourceReaderFromMediaSource(&source.media, &attributes)?.cast()?;

            let mut types = native_types(&reader)?;
            types.retain(|t| only.is_none_or(|codec| t.codec == codec));
            let native = choose(&types, side).context("the camera offers no usable video format")?;
            let stream = native.stream;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(stream, true)?;
            reader.SetNativeMediaType(stream, &reader.GetNativeMediaType(stream, native.index)?)?;
            let nv12 = MFCreateMediaType()?;
            nv12.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            nv12.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            reader.SetCurrentMediaType(stream, None, &nv12)?;

            let mut camera = Self {
                first: None,
                ptz: Ptz::new(&source.media),
                output: OutputType::read(&reader, &native)?,
                reader,
                readings,
                stream,
                native,
                device: gpu.device.clone(),
                _source: source,
            };
            // A camera held by another program often fails only here, not on activation.
            let deadline = Instant::now() + FIRST_PICTURE_TIMEOUT;
            while camera.first.is_none() {
                camera.first = camera.read(deadline.saturating_duration_since(Instant::now()), watched)?;
            }
            Ok(camera)
        }
    }

    fn read(&mut self, timeout: Duration, watched: &dyn Fn() -> bool) -> anyhow::Result<Option<GpuFrame>> {
        unsafe { self.reader.ReadSample(self.stream, 0, None, None, None, None)? };
        let deadline = Instant::now() + timeout;
        let reading = loop {
            match self.readings.recv_timeout(WAIT_STEP) {
                Ok(reading) => break reading,
                Err(RecvTimeoutError::Timeout) if Instant::now() < deadline && watched() => {}
                Err(_) => bail!("the camera stopped sending pictures"),
            }
        };
        reading.status.ok()?;
        let has = |flag: MF_SOURCE_READER_FLAG| reading.flags & flag.0 as u32 != 0;
        if has(MF_SOURCE_READERF_ERROR) || has(MF_SOURCE_READERF_ENDOFSTREAM) {
            bail!("the camera ended its video stream");
        }
        if has(MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED) {
            self.output = OutputType::read(&self.reader, &self.native)?;
        }
        let Some(sample) = reading.sample else { return Ok(None) };
        let (texture, subresource) = self.texture_of(&sample)?;
        let OutputType { width, height, space, .. } = self.output;
        Ok(Some(GpuFrame { texture, subresource, width, height, pts_100ns: reading.pts_100ns, space, _sample: sample }))
    }

    fn texture_of(&self, sample: &IMFSample) -> anyhow::Result<(ID3D11Texture2D, u32)> {
        unsafe {
            if let Ok(buffer) = sample.GetBufferByIndex(0)?.cast::<IMFDXGIBuffer>() {
                let mut raw = std::ptr::null_mut();
                buffer.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
                return Ok((ID3D11Texture2D::from_raw(raw), buffer.GetSubresourceIndex()?));
            }
            // A software decoder leaves the picture in system memory.
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut len) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut data, None, Some(&mut len))?;
            let texture = self.upload(std::slice::from_raw_parts(data, len as usize));
            buffer.Unlock()?;
            Ok((texture?, 0))
        }
    }

    fn upload(&self, nv12: &[u8]) -> anyhow::Result<ID3D11Texture2D> {
        let OutputType { width, height, stride, .. } = self.output;
        let rows = coded_rows(nv12.len(), stride);
        ensure!(stride >= width && rows >= height, "the decoder returned an incomplete picture");
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: rows,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let pixels = D3D11_SUBRESOURCE_DATA { pSysMem: nv12.as_ptr().cast(), SysMemPitch: stride, SysMemSlicePitch: 0 };
        let mut texture = None;
        unsafe { self.device.CreateTexture2D(&desc, Some(&pixels), Some(&mut texture))? };
        texture.context("no texture for the picture")
    }
}

/// Luma rows of an NV12 buffer. The decoder pads 1080 to 1088, and the UV plane follows the padding.
fn coded_rows(len: usize, stride: u32) -> u32 {
    (len / stride.max(1) as usize * 2 / 3) as u32
}

/// Releasing the last reference does not release the device; only Shutdown does.
struct Source {
    media: IMFMediaSource,
    device: IMFActivate,
}

impl Drop for Source {
    fn drop(&mut self) {
        unsafe {
            let _ = self.media.Shutdown();
            // Without this the next ActivateObject gives the same dead source again.
            let _ = self.device.ShutdownObject();
        }
    }
}

// ----------------------------------------------------------- reader callback
/// The answer to one ReadSample request.
struct Reading {
    status: HRESULT,
    flags: u32,
    pts_100ns: i64,
    sample: Option<IMFSample>,
}
// SAFETY: Media Foundation samples are free-threaded; the reader itself hands them over on its work queue.
unsafe impl Send for Reading {}

/// Asynchronous mode exists for the timeout: a synchronous ReadSample can block forever.
#[implement(IMFSourceReaderCallback)]
struct ReaderCallback {
    sender: Sender<Reading>,
}

impl IMFSourceReaderCallback_Impl for ReaderCallback_Impl {
    fn OnReadSample(&self, status: HRESULT, _stream: u32, flags: u32, pts_100ns: i64, sample: Ref<'_, IMFSample>) -> windows::core::Result<()> {
        // A failed send means the Camera is already dropped.
        let _ = self.sender.send(Reading { status, flags, pts_100ns, sample: sample.cloned() });
        Ok(())
    }
    fn OnFlush(&self, _stream: u32) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnEvent(&self, _stream: u32, _event: Ref<'_, IMFMediaEvent>) -> windows::core::Result<()> {
        Ok(())
    }
}

// ------------------------------------------------------------------- device
fn new_attributes() -> anyhow::Result<IMFAttributes> {
    let mut attributes = None;
    unsafe { MFCreateAttributes(&mut attributes, 5)? };
    attributes.context("no attribute store")
}

/// Every webcam that is plugged in. Needs MFStartup in this process.
pub fn cameras() -> anyhow::Result<Vec<CameraInfo>> {
    Ok(devices()?.into_iter().map(|(_, info)| info).collect())
}

/// RustCam's own virtual camera is left out: filming it would show our own output.
fn devices() -> anyhow::Result<Vec<(IMFActivate, CameraInfo)>> {
    let devices: Vec<IMFActivate> = unsafe {
        let attributes = new_attributes()?;
        attributes.SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)?;
        let (mut list, mut count) = (std::ptr::null_mut::<Option<IMFActivate>>(), 0u32);
        MFEnumDeviceSources(&attributes, &mut list, &mut count)?;
        // Moves every reference out of the array, so only the array itself is left to free.
        let devices = (0..count as usize).filter_map(|i| list.add(i).read()).collect();
        CoTaskMemFree(Some(list as *const c_void));
        devices
    };
    Ok(devices
        .into_iter()
        .filter_map(|device| {
            let id = text_of(&device, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK)?;
            let name = text_of(&device, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME).unwrap_or_else(|| "Camera".to_owned());
            (!name.starts_with(CAMERA_NAME)).then_some((device, CameraInfo { id, name }))
        })
        .collect())
}

/// A chosen camera that is unplugged is not replaced: another picture would surprise the user.
fn pick(cameras: &[CameraInfo], wanted: Option<&str>) -> Option<usize> {
    if let Some(id) = wanted {
        return cameras.iter().position(|c| c.id.eq_ignore_ascii_case(id));
    }
    let on_usb = |c: &CameraInfo| c.id.to_ascii_lowercase().contains("usb#");
    cameras
        .iter()
        .position(|c| is_pocket3(&c.id))
        .or_else(|| cameras.iter().position(on_usb))
        .or((!cameras.is_empty()).then_some(0))
}

fn text_of(device: &IMFActivate, key: &GUID) -> Option<String> {
    unsafe {
        let (mut text, mut len) = (PWSTR::null(), 0);
        device.GetAllocatedString(key, &mut text, &mut len).ok()?;
        let value = text.to_string().ok();
        CoTaskMemFree(Some(text.0 as *const c_void));
        value
    }
}

fn is_pocket3(symbolic_link: &str) -> bool {
    symbolic_link.to_ascii_lowercase().contains(POCKET3_USB_ID)
}

// ------------------------------------------------------------------ formats
/// From least to most preferred at the same size: a compressed picture leaves the USB cable free, and
/// every MJPEG picture stands alone. The Pocket 3 in 4K is the exception, see `find`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Codec { Raw, H264, Mjpeg }

/// One format the camera can send.
#[derive(Clone, Copy, Debug, PartialEq)]
struct NativeType {
    stream: u32,
    index: u32,
    codec: Codec,
    width: u32,
    height: u32,
    fps: f32,
}

impl NativeType {
    /// None for formats that are not a colour picture the reader can turn into NV12.
    fn read(stream: u32, index: u32, media: &IMFMediaType) -> Option<Self> {
        let (subtype, size, rate) = unsafe {
            (media.GetGUID(&MF_MT_SUBTYPE).ok()?, media.GetUINT64(&MF_MT_FRAME_SIZE).ok()?, media.GetUINT64(&MF_MT_FRAME_RATE).ok()?)
        };
        let codec = match subtype {
            t if t == MFVideoFormat_H264 || t == MFVideoFormat_H264_ES => Codec::H264,
            t if t == MFVideoFormat_MJPG => Codec::Mjpeg,
            t if t == MFVideoFormat_NV12 || t == MFVideoFormat_YUY2 => Codec::Raw,
            _ => return None,
        };
        let (width, height) = halves(size);
        let (frames, seconds) = halves(rate);
        Some(Self { stream, index, codec, width, height, fps: frames as f32 / seconds.max(1) as f32 })
    }
}

/// Media Foundation packs sizes and ratios as two 32-bit halves, first value on top.
fn halves(packed: u64) -> (u32, u32) {
    ((packed >> 32) as u32, packed as u32)
}

fn native_types(reader: &IMFSourceReader) -> anyhow::Result<Vec<NativeType>> {
    let mut types = Vec::new();
    for stream in 0.. {
        for index in 0.. {
            match unsafe { reader.GetNativeMediaType(stream, index) } {
                Ok(media) => types.extend(NativeType::read(stream, index, &media)),
                Err(e) if e.code() == MF_E_NO_MORE_TYPES => break,
                Err(e) if e.code() == MF_E_INVALIDSTREAMNUMBER => return Ok(types),
                Err(e) => return Err(e.into()),
            }
        }
    }
    Ok(types)
}

/// Smooth first, then the largest size within the mode, landscape, the codec, and the highest rate
/// up to 30 fps. Faster formats count only when the camera has nothing else.
fn choose(types: &[NativeType], long_side: u32) -> Option<NativeType> {
    let best = |max_fps: f32| {
        types
            .iter()
            .filter(|t| t.width.max(t.height) <= long_side && t.fps <= max_fps)
            .max_by_key(|t| (t.fps >= SMOOTH_FPS, t.width * t.height, t.width > t.height, t.codec, (t.fps * 100.0) as u32))
            .copied()
    };
    best(MAX_FPS).or_else(|| best(f32::MAX))
}

/// The decoded NV12 pictures the reader currently delivers.
struct OutputType {
    width: u32,
    height: u32,
    /// Bytes per row when the picture is in system memory.
    stride: u32,
    space: YuvSpace,
}

impl OutputType {
    fn read(reader: &IMFSourceReader, native: &NativeType) -> anyhow::Result<Self> {
        unsafe {
            let media = reader.GetCurrentMediaType(native.stream)?;
            ensure!(media.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_NV12, "the decoder stopped delivering NV12");
            let frame = halves(media.GetUINT64(&MF_MT_FRAME_SIZE)?);
            let mut area = [0u8; std::mem::size_of::<MFVideoArea>()];
            let aperture = media.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut area, None).ok().map(|()| area_size(&area));
            let (width, height) = visible(frame, aperture);
            ensure!(width > 0 && height > 0, "the decoder reported an empty picture");
            Ok(Self {
                width,
                height,
                stride: media.GetUINT32(&MF_MT_DEFAULT_STRIDE).unwrap_or(frame.0),
                space: yuv_space(
                    media.GetUINT32(&MF_MT_YUV_MATRIX).ok(),
                    media.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE).ok(),
                    native.codec,
                ),
            })
        }
    }
}

/// Reads MFVideoArea.Area: two i32 after two 4-byte offsets.
fn area_size(area: &[u8; 16]) -> (u32, u32) {
    let at = |i: usize| u32::from_le_bytes([area[i], area[i + 1], area[i + 2], area[i + 3]]);
    (at(8), at(12))
}

fn visible(frame: (u32, u32), aperture: Option<(u32, u32)>) -> (u32, u32) {
    match aperture {
        Some((w, h)) if w > 0 && h > 0 && w <= frame.0 && h <= frame.1 => (w, h),
        _ => frame,
    }
}

/// Without a tag, H.264 is BT.709 limited, JPEG is BT.601 full (the JFIF convention) and raw
/// webcam video is BT.601 limited.
fn yuv_space(matrix: Option<u32>, range: Option<u32>, codec: Codec) -> YuvSpace {
    YuvSpace {
        bt709: match matrix.map(|m| MFVideoTransferMatrix(m as i32)) {
            Some(m) if m == MFVideoTransferMatrix_BT709 => true,
            Some(m) if m == MFVideoTransferMatrix_BT601 => false,
            _ => codec == Codec::H264,
        },
        full_range: match range.map(|r| MFNominalRange(r as i32)) {
            Some(r) if r == MFNominalRange_0_255 => true,
            Some(r) if r == MFNominalRange_16_235 => false,
            _ => codec == Codec::Mjpeg,
        },
    }
}

// -------------------------------------------------------------------- tests
#[cfg(test)]
mod tests {
    use super::*;

    fn t(h264: bool, width: u32, height: u32, fps: f32) -> NativeType {
        NativeType { stream: 0, index: 0, codec: if h264 { Codec::H264 } else { Codec::Mjpeg }, width, height, fps }
    }

    #[test]
    fn chooses_the_best_format_for_the_mode() {
        let all = [
            t(false, 1920, 1080, 30.0),
            t(true, 1280, 720, 30.0),
            t(true, 1920, 1080, 24.0),
            t(true, 1920, 1080, 30.00003),
            t(true, 1080, 1920, 30.0),
            t(true, 3840, 2160, 60.0),
            t(true, 3840, 2160, 30.0),
        ];
        assert_eq!(choose(&all, 1920), Some(all[0]), "MJPEG always starts");
        assert_eq!(choose(&all[1..], 1920), Some(all[3]), "H.264 when there is no MJPEG");
        assert_eq!(choose(&all, 3840), Some(all[6]));
        assert_eq!(choose(&all[4..5], 1920), Some(all[4]), "portrait only");
        assert_eq!(choose(&all[..2], 1920), Some(all[0]), "MJPEG before a lower size");
        assert_eq!(choose(&all[1..2], 3840), Some(all[1]), "lower size");
        assert_eq!(choose(&all[5..6], 3840), Some(all[5]), "60 fps only when there is nothing else");
        let raw = NativeType { codec: Codec::Raw, ..t(false, 1920, 1080, 5.0) };
        assert_eq!(choose(&[raw, all[1]], 1920), Some(all[1]), "smooth before large");
        assert_eq!(choose(&[raw], 1920), Some(raw));
    }

    #[test]
    fn picks_the_pocket_first_and_never_replaces_a_chosen_camera() {
        let camera = |id: &str| CameraInfo { id: id.into(), name: String::new() };
        let all = [camera(r"\\?\root#virtual"), camera(r"\\?\usb#vid_046d&pid_0825#1"), camera(r"\\?\usb#vid_2ca3&pid_0023#1")];
        assert_eq!(pick(&all, None), Some(2));
        assert_eq!(pick(&all[..2], None), Some(1));
        assert_eq!(pick(&all[..1], None), Some(0));
        assert_eq!(pick(&[], None), None);
        assert_eq!(pick(&all, Some(r"\\?\USB#VID_046D&PID_0825#1")), Some(1));
        assert_eq!(pick(&all, Some("unplugged")), None);
    }

    #[test]
    fn matches_the_usb_id_only() {
        assert!(is_pocket3(r"\\?\USB#VID_2CA3&PID_0023&MI_00#7&1&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\global"));
        assert!(!is_pocket3(r"\\?\swd#vcamdevapi#rustcam#{e5323777-f976-4f5b-9b55-b94699c46e44}\global"));
    }

    #[test]
    fn maps_open_errors() {
        let open_error = |code: u32| {
            let error = windows::core::Error::from_hresult(HRESULT(code as i32));
            OpenError::from(anyhow::Error::from(error).context("while opening"))
        };
        for code in [0xC00D3704, 0xC00D3EA3, 0x80070020, 0x800700AA, 0x800705AA] {
            assert!(matches!(open_error(code), OpenError::Busy), "{code:x}");
        }
        for code in [0xC00D3EA2, 0xC00DABE0, 0x8007048F] {
            assert!(matches!(open_error(code), OpenError::NotConnected), "{code:x}");
        }
        assert!(matches!(open_error(0x80004005), OpenError::Other(_)));
        assert!(matches!(open_error(0x80070005), OpenError::Other(e) if e.to_string().contains("Privacy")));
    }

    #[test]
    fn reads_sizes_and_colour() {
        assert_eq!(halves(1920 << 32 | 1080), (1920, 1080));
        let mut area = [0u8; 16];
        area[8..12].copy_from_slice(&1920u32.to_le_bytes());
        area[12..].copy_from_slice(&1080u32.to_le_bytes());
        assert_eq!(visible((1920, 1088), Some(area_size(&area))), (1920, 1080));
        assert_eq!(visible((1920, 1088), None), (1920, 1088));
        assert_eq!(coded_rows(1920 * 1088 * 3 / 2, 1920), 1088);
        assert_eq!(yuv_space(None, None, Codec::H264), YuvSpace { bt709: true, full_range: false });
        assert_eq!(yuv_space(None, None, Codec::Mjpeg), YuvSpace { bt709: false, full_range: true });
        assert_eq!(yuv_space(Some(2), Some(1), Codec::H264), YuvSpace { bt709: false, full_range: true });
        assert_eq!(yuv_space(Some(1), Some(2), Codec::Mjpeg), YuvSpace { bt709: true, full_range: false });
    }
}
