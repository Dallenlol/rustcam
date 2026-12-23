//! [INPUT]: depends on the Media Foundation Sink Writer; depends on Shape from shape.rs and the sound format from timeline.rs
//! [OUTPUT]: provides Writer
//! [POS]: the MP4 file being written: H.264 and AAC; take.rs decides what goes in and when
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::shape::Shape;
use crate::timeline::{time_of, CHANNELS, RATE};
use rustcam_proto::OUT_FPS;
use std::path::Path;
use std::ptr::null_mut;
use windows::core::{Interface, Result, GUID, HSTRING};
use windows::Win32::Foundation::E_UNEXPECTED;
use windows::Win32::Media::MediaFoundation::*;

/// Clean 1080p for later editing, about 125 MB a minute.
const VIDEO_BITS: u32 = 16_000_000;
/// 192 kbit/s, the most the Windows AAC encoder offers for stereo.
const SOUND_BYTES: u32 = 24_000;
/// A picture an editor can jump to, every second.
const KEYFRAMES: u32 = OUT_FPS;
/// Pictures the encoder may work on at once, 3 MB each. When all are in use it has fallen behind.
const SAMPLES: u32 = 12;

pub struct Writer {
    sink: IMFSinkWriter,
    video: u32,
    sound: u32,
    samples: IMFVideoSampleAllocatorEx,
    shape: Shape,
}

impl Writer {
    /// The caller's thread has run CoInitializeEx(MTA) and MFStartup. Replaces an existing file.
    pub fn create(path: &Path, shape: Shape, hardware: bool) -> Result<Self> {
        unsafe {
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 3)?;
            let attributes = attributes.ok_or(E_UNEXPECTED)?;
            attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, hardware as u32)?;
            attributes.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
            // Throttling blocks WriteSample while one stream waits for the other. Both come from
            // one thread here, so that would never end. SAMPLES limits the memory instead.
            attributes.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            let sink = MFCreateSinkWriterFromURL(&HSTRING::from(path), None, &attributes)?;

            let coded = video_type(&MFVideoFormat_H264, shape)?;
            coded.SetUINT32(&MF_MT_AVG_BITRATE, VIDEO_BITS)?;
            coded.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            coded.SetUINT32(&MF_MT_MAX_KEYFRAME_SPACING, KEYFRAMES)?;
            let video = sink.AddStream(&coded)?;
            let raw = video_type(&MFVideoFormat_NV12, shape)?;
            raw.SetUINT32(&MF_MT_DEFAULT_STRIDE, shape.size().0 as u32)?;
            raw.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
            sink.SetInputMediaType(video, &raw, None)?;

            let coded = sound_type(&MFAudioFormat_AAC, SOUND_BYTES)?;
            let sound = sink.AddStream(&coded)?;
            let block = (CHANNELS * size_of::<i16>()) as u32;
            let pcm = sound_type(&MFAudioFormat_PCM, RATE as u32 * block)?;
            pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, block)?;
            pcm.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
            sink.SetInputMediaType(sound, &pcm, None)?;

            let mut samples: Option<IMFVideoSampleAllocatorEx> = None;
            MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, &mut samples as *mut _ as *mut _)?;
            let samples = samples.ok_or(E_UNEXPECTED)?;
            // Starts with one and grows only while the encoder falls behind.
            samples.InitializeSampleAllocatorEx(1, SAMPLES, None, &raw)?;
            sink.BeginWriting()?;
            Ok(Self { sink, video, sound, samples, shape })
        }
    }

    /// `draw` fills an NV12 picture whose rows start the given number of bytes apart.
    /// False: the encoder is behind and this picture is left out.
    pub fn picture(&self, at: i64, duration: i64, draw: impl FnOnce(&mut [u8], usize)) -> Result<bool> {
        unsafe {
            let sample = match self.samples.AllocateSample() {
                Err(e) if e.code() == MF_E_SAMPLEALLOCATOR_EMPTY => return Ok(false),
                sample => sample?,
            };
            self.fill(&sample.GetBufferByIndex(0)?, draw)?;
            sample.SetSampleTime(at)?;
            sample.SetSampleDuration(duration)?;
            self.sink.WriteSample(self.video, &sample)?;
        }
        Ok(true)
    }

    fn fill(&self, buffer: &IMFMediaBuffer, draw: impl FnOnce(&mut [u8], usize)) -> Result<()> {
        let image: IMF2DBuffer2 = buffer.cast()?;
        let (mut top, mut pitch, mut start, mut length) = (null_mut(), 0, null_mut(), 0);
        unsafe {
            image.Lock2DSize(MF2DBuffer_LockFlags_Write, &mut top, &mut pitch, &mut start, &mut length)?;
            let span = nv12_span(self.shape, pitch, length);
            if let Some(span) = span {
                draw(std::slice::from_raw_parts_mut(top, span), pitch as usize);
            }
            image.Unlock2D()?;
            if span.is_none() {
                return Err(MF_E_BUFFERTOOSMALL.into());
            }
            // An encoder that uses the plain IMFMediaBuffer view sees an empty buffer without this.
            buffer.SetCurrentLength(image.GetContiguousLength()?)
        }
    }

    /// `first` is the number of sound frames in the file before these.
    pub fn sound(&self, first: i64, samples: &[i16]) -> Result<()> {
        if samples.is_empty() {
            return Ok(());
        }
        let bytes = size_of_val(samples);
        let size = u32::try_from(bytes).map_err(|_| E_UNEXPECTED)?;
        unsafe {
            let buffer = MFCreateMemoryBuffer(size)?;
            let mut data = null_mut();
            buffer.Lock(&mut data, None, None)?;
            std::ptr::copy_nonoverlapping(samples.as_ptr().cast::<u8>(), data, bytes);
            buffer.Unlock()?;
            buffer.SetCurrentLength(size)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            let at = time_of(first);
            sample.SetSampleTime(at)?;
            sample.SetSampleDuration(time_of(first + (samples.len() / CHANNELS) as i64) - at)?;
            self.sink.WriteSample(self.sound, &sample)
        }
    }

    /// Waits for the encoders and writes the index. Without it no player opens the file.
    pub fn finish(self) -> Result<()> {
        unsafe { self.sink.Finalize() }
    }
}

/// Bytes from the first luma row to the end of the last chroma row, if the buffer holds them.
fn nv12_span(shape: Shape, pitch: i32, length: u32) -> Option<usize> {
    let (width, height) = shape.size();
    let pitch = usize::try_from(pitch).ok().filter(|&pitch| pitch >= width)?;
    let span = pitch * (height * 3 / 2 - 1) + width;
    (span <= length as usize).then_some(span)
}

/// Progressive, square pixels, BT.709, limited range: what the engine's grader makes.
fn video_type(format: &GUID, shape: Shape) -> Result<IMFMediaType> {
    let pair = |high: u32, low: u32| (high as u64) << 32 | low as u64;
    let (width, height) = shape.size();
    unsafe {
        let video = MFCreateMediaType()?;
        video.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        video.SetGUID(&MF_MT_SUBTYPE, format)?;
        video.SetUINT64(&MF_MT_FRAME_SIZE, pair(width as u32, height as u32))?;
        // Only a hint for the bit rate: every picture carries its own time.
        video.SetUINT64(&MF_MT_FRAME_RATE, pair(OUT_FPS, 1))?;
        video.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        video.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        video.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        video.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        video.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        video.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(video)
    }
}

fn sound_type(format: &GUID, bytes_per_second: u32) -> Result<IMFMediaType> {
    unsafe {
        let sound = MFCreateMediaType()?;
        sound.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        sound.SetGUID(&MF_MT_SUBTYPE, format)?;
        sound.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        sound.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
        sound.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS as u32)?;
        sound.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes_per_second)?;
        Ok(sound)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_buffers_that_hold_a_whole_picture_are_written() {
        assert_eq!(nv12_span(Shape::Wide, 1920, 1920 * 1620), Some(1920 * 1620));
        assert_eq!(nv12_span(Shape::Tall, 1088, 1088 * 2880), Some(1088 * 2879 + 1080));
        assert_eq!(nv12_span(Shape::Tall, 1080, 1080 * 2880 - 1), None);
        assert_eq!(nv12_span(Shape::Wide, 1280, 1920 * 1620), None);
        assert_eq!(nv12_span(Shape::Wide, -1920, 1920 * 1620), None);
    }
}
