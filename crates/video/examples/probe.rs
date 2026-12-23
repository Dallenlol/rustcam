//! [INPUT]: depends on Gpu, Camera, Grader and Lut from rustcam-video; needs a connected webcam
//! [OUTPUT]: provides a console report and one graded picture as a binary PPM file
//! [POS]: the hardware check of the crate; reads the gimbal state and never moves it
//! [PROTOCOL]: Update this header on change, then check AGENTS.md
//!
//! cargo run --release -p rustcam-video --example probe -- out.ppm [--4k] [--lut file.cube]

use anyhow::{anyhow, bail, Context};
use rustcam_proto::{Settings, SourceMode, OUT_BYTES, OUT_HEIGHT, OUT_WIDTH};
use rustcam_video::{Camera, Codec, Gpu, Grader, Lut};
use std::io::Write;
use std::time::Instant;
use windows::Win32::Graphics::Direct3D11::D3D11_TEXTURE2D_DESC;
use windows::Win32::Media::MediaFoundation::{MFGetSystemTime, MFStartup, MFSTARTUP_FULL, MF_VERSION};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

fn main() -> anyhow::Result<()> {
    let (mut path, mut lut, mut mode, mut only, mut pictures) = (None, None, SourceMode::Hd1080, None, 60);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--4k" => mode = SourceMode::Uhd4k,
            "--lut" => lut = Some(args.next().context("--lut needs a file")?),
            "--h264" => only = Some(Codec::H264),
            "--mjpeg" => only = Some(Codec::Mjpeg),
            "--pictures" => pictures = args.next().context("--pictures needs a number")?.parse()?,
            _ => path = Some(arg),
        }
    }
    let path = path.context("usage: probe out.ppm [--4k] [--h264 | --mjpeg] [--pictures n] [--lut file.cube]")?;

    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
    }
    let gpu = Gpu::new()?;
    let mut grader = Grader::new(&gpu)?;
    if let Some(file) = lut {
        let text = std::fs::read_to_string(&file).with_context(|| file.clone())?;
        grader.set_lut(Some(&Lut::parse(&text).map_err(anyhow::Error::msg)?))?;
    }

    let opening = Instant::now();
    let mut camera = Camera::open_as(&gpu, mode, None, only).map_err(|e| anyhow!("open failed: {e:?}"))?;
    println!("opened in {:.2} s: {}", opening.elapsed().as_secs_f32(), camera.format());
    println!("ptz: {:?}", camera.ptz().map(|p| p.state()));

    let mut last = camera.next_frame()?;
    let (mut nv12, mut ages) = (Vec::new(), Vec::new());
    let (start, mut count, mut gaps) = (Instant::now(), 0, 0);
    while count < pictures {
        match camera.next_frame()? {
            Some(frame) => {
                grader.render(&frame, &Settings::default(), &mut nv12)?;
                ages.push(unsafe { MFGetSystemTime() } - frame.pts_100ns);
                last = Some(frame);
                count += 1;
            }
            None => gaps += 1,
        }
    }
    ages.sort();
    println!("finished {:.1} ms after the camera delivered it (median)", ages[ages.len() / 2] as f32 / 10_000.0);
    println!("{pictures} pictures at {:.2} fps, {gaps} gaps", pictures as f32 / start.elapsed().as_secs_f32());

    let frame = last.context("no picture")?;
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { frame.texture.GetDesc(&mut desc) };
    println!(
        "picture {}x{} {:?}, texture {}x{} slice {} of {}, bind flags {:#x}",
        frame.width, frame.height, frame.space, desc.Width, desc.Height, frame.subresource, desc.ArraySize, desc.BindFlags
    );

    let rendering = Instant::now();
    grader.render(&frame, &Settings::default(), &mut nv12)?;
    println!("graded in {:.1} ms", rendering.elapsed().as_secs_f32() * 1000.0);
    if nv12.len() != OUT_BYTES {
        bail!("the grader wrote {} bytes instead of {OUT_BYTES}", nv12.len());
    }
    write_ppm(&path, &nv12)?;
    println!("wrote {path}");
    Ok(())
}

/// Converts BT.709 limited-range NV12 to 8-bit RGB.
fn write_ppm(path: &str, nv12: &[u8]) -> std::io::Result<()> {
    let (width, height) = (OUT_WIDTH as usize, OUT_HEIGHT as usize);
    let (luma, chroma) = nv12.split_at(width * height);
    let mut rgb = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        for x in 0..width {
            let uv = y / 2 * width + x / 2 * 2;
            let l = 1.164384 * (luma[y * width + x] as f32 - 16.0);
            let (u, v) = (chroma[uv] as f32 - 128.0, chroma[uv + 1] as f32 - 128.0);
            // A float to u8 cast saturates, so no clamp is needed.
            rgb.extend([l + 1.792741 * v, l - 0.213249 * u - 0.532909 * v, l + 2.112402 * u].map(|c| c.round() as u8));
        }
    }
    let mut file = std::fs::File::create(path)?;
    write!(file, "P6\n{width} {height}\n255\n")?;
    file.write_all(&rgb)
}
