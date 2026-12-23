//! [INPUT]: depends on Gpu, GpuFrame and Lut from this crate; depends on Settings and OUT_* from rustcam-proto; embeds grade.hlsl
//! [OUTPUT]: provides Grader: decoded GPU picture in, finished NV12 bytes out
//! [POS]: the last stage of crates/video and the sole owner of the 3D pipeline state on the shared D3D11 context
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::{Gpu, GpuFrame, Lut};
use anyhow::{bail, ensure, Context};
use rustcam_proto::{Grade, Settings, OUT_BYTES, OUT_HEIGHT, OUT_WIDTH};
use windows::core::{s, PCSTR};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_ENABLE_STRICTNESS};
use windows::Win32::Graphics::Direct3D::{
    ID3DBlob, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D_SRV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// BT.709 luma weights, for the colour maths. The shader holds its own copy for encoding.
const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];
/// Middle grey (18 % reflectance) on the BT.709 camera curve.
const MIDDLE_GREY: f32 = 0.409;

// ------------------------------------------------------------- shader input
/// Mirrors `cbuffer Params` in grade.hlsl, field by field.
#[repr(C)]
struct Params {
    uv_map: [f32; 4],
    taps: [f32; 4],
    yuv_range: [f32; 4],
    yuv_matrix: [f32; 4],
    lut_min: [f32; 4],
    lut_scale: [f32; 4],
    grade: [[f32; 4]; 3],
}

/// Shader-readable copy of the camera picture, at exactly its visible size.
struct Input {
    width: u32,
    height: u32,
    texture: ID3D11Texture2D,
    luma: ID3D11ShaderResourceView,
    chroma: ID3D11ShaderResourceView,
}

struct LoadedLut {
    view: ID3D11ShaderResourceView,
    size: f32,
    min: [f32; 3],
    scale: [f32; 3],
}

/// GPU pass: NV12 in, colour + LUT, aspect-fit into OUT_WIDTH x OUT_HEIGHT, NV12 out.
pub struct Grader {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    fullscreen: ID3D11VertexShader,
    picture: ID3D11PixelShader,
    encode: ID3D11PixelShader,
    params: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    graded_target: ID3D11RenderTargetView,
    graded_view: ID3D11ShaderResourceView,
    nv12: ID3D11Texture2D,
    nv12_target: ID3D11RenderTargetView,
    staging: ID3D11Texture2D,
    input: Option<Input>,
    lut: Option<LoadedLut>,
}

impl Grader {
    pub fn new(gpu: &Gpu) -> anyhow::Result<Self> {
        let device = &gpu.device;
        let vs = compile(s!("fullscreen"), s!("vs_5_0"))?;
        let picture = compile(s!("picture"), s!("ps_5_0"))?;
        let encode = compile(s!("encode"), s!("ps_5_0"))?;

        // 10 bits hold every 8-bit video level; UNORM also clips to what a screen can show.
        let graded = texture(
            device, OUT_WIDTH, OUT_HEIGHT, DXGI_FORMAT_R10G10B10A2_UNORM, D3D11_USAGE_DEFAULT,
            D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0, 0,
        )?;
        // NV12 as plain bytes: one target, one copy and one Map for both planes.
        let rows = OUT_HEIGHT * 3 / 2;
        let nv12 = texture(
            device, OUT_WIDTH, rows, DXGI_FORMAT_R8_UNORM, D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0, 0,
        )?;
        let staging = texture(
            device, OUT_WIDTH, rows, DXGI_FORMAT_R8_UNORM, D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0,
        )?;
        let params = D3D11_BUFFER_DESC {
            ByteWidth: std::mem::size_of::<Params>() as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let sampler = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            ComparisonFunc: D3D11_COMPARISON_NEVER,
            MaxLOD: D3D11_FLOAT32_MAX,
            ..Default::default()
        };
        unsafe {
            Ok(Self {
                fullscreen: create(|out| device.CreateVertexShader(bytecode(&vs), None, out))?,
                picture: create(|out| device.CreatePixelShader(bytecode(&picture), None, out))?,
                encode: create(|out| device.CreatePixelShader(bytecode(&encode), None, out))?,
                params: create(|out| device.CreateBuffer(&params, None, out))?,
                sampler: create(|out| device.CreateSamplerState(&sampler, out))?,
                graded_target: create(|out| device.CreateRenderTargetView(&graded, None, out))?,
                graded_view: create(|out| device.CreateShaderResourceView(&graded, None, out))?,
                nv12_target: create(|out| device.CreateRenderTargetView(&nv12, None, out))?,
                nv12,
                staging,
                input: None,
                lut: None,
                device: device.clone(),
                context: gpu.context.clone(),
            })
        }
    }

    pub fn set_lut(&mut self, lut: Option<&Lut>) -> anyhow::Result<()> {
        let Some(lut) = lut else {
            self.lut = None;
            return Ok(());
        };
        let n = lut.size;
        // Direct3D reads n^3 texels from the pointer below, whatever the Vec holds.
        ensure!((2..=65).contains(&n) && lut.data.len() == (n * n * n) as usize, "the LUT table is incomplete");
        let texels: Vec<[f32; 4]> = lut.data.iter().map(|&[r, g, b]| [r, g, b, 1.0]).collect();
        let texel = std::mem::size_of::<[f32; 4]>() as u32;
        let desc = D3D11_TEXTURE3D_DESC {
            Width: n,
            Height: n,
            Depth: n,
            MipLevels: 1,
            Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: texels.as_ptr().cast(),
            SysMemPitch: n * texel,
            SysMemSlicePitch: n * n * texel,
        };
        let view = unsafe {
            let texture: ID3D11Texture3D = create(|out| self.device.CreateTexture3D(&desc, Some(&data), out))?;
            create(|out| self.device.CreateShaderResourceView(&texture, None, out))?
        };
        self.lut = Some(LoadedLut {
            view,
            size: n as f32,
            min: lut.domain_min,
            scale: std::array::from_fn(|c| 1.0 / (lut.domain_max[c] - lut.domain_min[c])),
        });
        Ok(())
    }

    /// Writes OUT_BYTES of tight BT.709 limited-range NV12 into `out`.
    /// Uses settings.grade, lut_strength and mirror; the LUT itself comes from set_lut.
    pub fn render(&mut self, frame: &GpuFrame, settings: &Settings, out: &mut Vec<u8>) -> anyhow::Result<()> {
        // NV12 has one chroma sample per 2x2 pixels, so only even sizes exist.
        let (width, height) = (frame.width & !1, frame.height & !1);
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { frame.texture.GetDesc(&mut desc) };
        // CopySubresourceRegion reports nothing when formats or bounds do not match.
        ensure!(desc.Format == DXGI_FORMAT_NV12, "the camera picture is not NV12");
        ensure!(
            width > 0 && height > 0 && width <= desc.Width && height <= desc.Height,
            "the camera picture has a wrong size"
        );
        if self.input.as_ref().is_none_or(|i| (i.width, i.height) != (width, height)) {
            self.input = Some(Input::new(&self.device, width, height)?);
        }
        let input = self.input.as_ref().context("no input texture")?;
        let area = fit(width, height);
        let params = params(frame, area, settings, self.lut.as_ref());
        let context = &self.context;

        unsafe {
            // Decoder surfaces are often not shader-readable, so the picture is copied first.
            let visible = D3D11_BOX { left: 0, top: 0, front: 0, right: width, bottom: height, back: 1 };
            context.CopySubresourceRegion(&input.texture, 0, 0, 0, 0, &frame.texture, frame.subresource, Some(&visible));
            context.UpdateSubresource(&self.params, 0, None, (&raw const params).cast(), 0, 0);

            context.IASetInputLayout(None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.fullscreen, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.params.clone())]));
            context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));

            // Pass 1: the graded picture. The cleared area around it is the black bars.
            context.OMSetRenderTargets(Some(&[Some(self.graded_target.clone())]), None);
            context.ClearRenderTargetView(&self.graded_target, &[0.0, 0.0, 0.0, 1.0]);
            context.RSSetViewports(Some(&[viewport(area)]));
            context.PSSetShaderResources(
                0,
                Some(&[Some(input.luma.clone()), Some(input.chroma.clone()), self.lut.as_ref().map(|l| l.view.clone())]),
            );
            context.PSSetShader(&self.picture, None);
            context.Draw(3, 0);

            // Pass 2: the same picture as NV12 bytes.
            context.OMSetRenderTargets(Some(&[Some(self.nv12_target.clone())]), None);
            context.RSSetViewports(Some(&[viewport([0, 0, OUT_WIDTH, OUT_HEIGHT * 3 / 2])]));
            context.PSSetShaderResources(3, Some(&[Some(self.graded_view.clone())]));
            context.PSSetShader(&self.encode, None);
            context.Draw(3, 0);

            context.PSSetShaderResources(0, Some(&[None, None, None, None]));
            context.OMSetRenderTargets(None, None);
            context.CopyResource(&self.staging, &self.nv12);
        }
        self.read_back(out)
    }

    /// One staging texture and a blocking Map, not a ring. The GPU needs a millisecond or
    /// two of the 33 ms budget, so a ring saves nothing here and would add a whole frame of
    /// delay to a live call. Waiting also proves that the decoder surface has been read
    /// before the caller hands its sample back.
    fn read_back(&self, out: &mut Vec<u8>) -> anyhow::Result<()> {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        out.clear();
        out.reserve(OUT_BYTES);
        unsafe {
            self.context.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            for row in 0..(OUT_HEIGHT * 3 / 2) as usize {
                let start = mapped.pData.cast::<u8>().add(row * mapped.RowPitch as usize);
                out.extend_from_slice(std::slice::from_raw_parts(start, OUT_WIDTH as usize));
            }
            self.context.Unmap(&self.staging, 0);
        }
        Ok(())
    }
}

impl Input {
    fn new(device: &ID3D11Device, width: u32, height: u32) -> anyhow::Result<Self> {
        let texture = texture(
            device, width, height, DXGI_FORMAT_NV12, D3D11_USAGE_DEFAULT, D3D11_BIND_SHADER_RESOURCE.0, 0,
        )?;
        // The view format selects the plane: R8 is luma, R8G8 is chroma.
        let plane = |format| {
            let desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D_SRV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1 },
                },
            };
            create(|out| unsafe { device.CreateShaderResourceView(&texture, Some(&desc), out) })
        };
        let (luma, chroma) = (plane(DXGI_FORMAT_R8_UNORM)?, plane(DXGI_FORMAT_R8G8_UNORM)?);
        Ok(Self { width, height, texture, luma, chroma })
    }
}

// ------------------------------------------------------------------- maths
/// Largest centred [x, y, width, height] with the picture's shape. Even numbers keep
/// the edge of the black bars off the middle of a chroma sample.
fn fit(width: u32, height: u32) -> [u32; 4] {
    let scale = (OUT_WIDTH as f64 / width as f64).min(OUT_HEIGHT as f64 / height as f64);
    let even = |v: u32, max: u32| ((v as f64 * scale / 2.0).round() as u32 * 2).clamp(2, max);
    let (w, h) = (even(width, OUT_WIDTH), even(height, OUT_HEIGHT));
    [((OUT_WIDTH - w) / 2) & !1, ((OUT_HEIGHT - h) / 2) & !1, w, h]
}

fn params(frame: &GpuFrame, area: [u32; 4], settings: &Settings, lut: Option<&LoadedLut>) -> Params {
    let source = [(frame.width & !1) as f32, (frame.height & !1) as f32];
    let [x, y, w, h] = area.map(|v| v as f32);
    let (scale_x, offset_x) = if settings.mirror { (-1.0 / w, 1.0 + x / w) } else { (1.0 / w, -x / w) };
    let (kr, kb) = if frame.space.bt709 { (0.2126, 0.0722) } else { (0.299, 0.114) };
    let pad = |v: [f32; 3]| [v[0], v[1], v[2], 0.0];
    Params {
        uv_map: [scale_x, 1.0 / h, offset_x, -y / h],
        taps: [
            (source[0] / w).ceil(),
            (source[1] / h).ceil(),
            0.5 / source[0],
            if lut.is_some() { settings.lut_strength } else { 0.0 },
        ],
        yuv_range: if frame.space.full_range {
            [1.0, 0.0, 1.0, -128.0 / 255.0]
        } else {
            [255.0 / 219.0, -16.0 / 219.0, 255.0 / 224.0, -128.0 / 224.0]
        },
        yuv_matrix: [kr, kb, lut.map_or(0.0, |l| l.size), 0.0],
        lut_min: pad(lut.map_or([0.0; 3], |l| l.min)),
        lut_scale: pad(lut.map_or([0.0; 3], |l| l.scale)),
        grade: grade_matrix(&settings.grade),
    }
}

/// All five controls as one 3x4 matrix on the Rec.709 signal.
///
/// Exposure and white balance are gains in linear light. The BT.709 camera curve is a
/// square root to within a few percent, so a light gain g is a signal gain sqrt(g).
/// That keeps black exactly black, neutral exactly neutral, and needs no pow per pixel.
fn grade_matrix(g: &Grade) -> [[f32; 4]; 3] {
    let tint = [g.temperature * 0.5, g.tint * -0.4, g.temperature * -0.5].map(f32::exp2);
    // White balance changes the colour of a grey, not its brightness.
    let brightness: f32 = (0..3).map(|c| LUMA[c] * tint[c]).sum();
    let light = (g.exposure * 2.0).exp2() / brightness;
    let gain = tint.map(|t| (t * light).sqrt());

    let contrast = g.contrast.exp2();
    let lift = MIDDLE_GREY * (1.0 - contrast);
    let saturation = 1.0 + g.saturation;
    std::array::from_fn(|row| {
        let mix = |c: usize| {
            let own = if row == c { saturation } else { 0.0 };
            contrast * gain[c] * (own + (1.0 - saturation) * LUMA[c])
        };
        [mix(0), mix(1), mix(2), lift]
    })
}

fn viewport([x, y, w, h]: [u32; 4]) -> D3D11_VIEWPORT {
    D3D11_VIEWPORT {
        TopLeftX: x as f32,
        TopLeftY: y as f32,
        Width: w as f32,
        Height: h as f32,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    }
}

// --------------------------------------------------------- Direct3D helpers
fn create<T>(call: impl FnOnce(Option<*mut Option<T>>) -> windows::core::Result<()>) -> anyhow::Result<T> {
    let mut out = None;
    call(Some(&mut out))?;
    out.context("Direct3D returned no object")
}

fn texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    usage: D3D11_USAGE,
    bind: i32,
    cpu: i32,
) -> anyhow::Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: usage,
        BindFlags: bind as u32,
        CPUAccessFlags: cpu as u32,
        MiscFlags: 0,
    };
    create(|out| unsafe { device.CreateTexture2D(&desc, None, out) })
}

fn compile(entry: PCSTR, target: PCSTR) -> anyhow::Result<ID3DBlob> {
    let source = include_str!("grade.hlsl");
    let (mut code, mut errors) = (None, None);
    let result = unsafe {
        D3DCompile(
            source.as_ptr().cast(), source.len(), s!("grade.hlsl"), None, None, entry, target,
            D3DCOMPILE_ENABLE_STRICTNESS, 0, &mut code, Some(&mut errors),
        )
    };
    if let Err(error) = result {
        let detail = errors.as_ref().map(|e| String::from_utf8_lossy(unsafe { bytecode(e) }).into_owned());
        bail!("the colour shader did not compile: {error} {}", detail.unwrap_or_default());
    }
    code.context("the shader compiler returned nothing")
}

/// Safety: `blob` must come from D3DCompile, which fills the whole buffer.
unsafe fn bytecode(blob: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::YuvSpace;
    use windows::Win32::Media::MediaFoundation::{MFCreateSample, MFStartup, MFSTARTUP_LITE, MF_VERSION};
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    const W: usize = OUT_WIDTH as usize;
    const H: usize = OUT_HEIGHT as usize;
    const CAMERA: YuvSpace = YuvSpace { bt709: true, full_range: false };

    fn gpu() -> Option<Gpu> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let _ = MFStartup(MF_VERSION, MFSTARTUP_LITE);
        }
        Gpu::new().inspect_err(|e| eprintln!("skipped, no usable GPU: {e:#}")).ok()
    }

    /// Like a decoder surface: slice 1 of an array, 8 white rows below the visible picture.
    fn frame(
        gpu: &Gpu, (w, h): (usize, usize), space: YuvSpace,
        luma: impl Fn(usize, usize) -> u8, chroma: impl Fn(usize, usize) -> [u8; 2],
    ) -> GpuFrame {
        let tall = h + 8;
        let other = vec![255u8; w * tall * 3 / 2];
        let mut data = other.clone();
        for y in 0..h {
            for x in 0..w {
                data[y * w + x] = luma(x, y);
            }
        }
        for y in 0..h / 2 {
            for x in 0..w / 2 {
                let at = (tall + y) * w + x * 2;
                data[at..at + 2].copy_from_slice(&chroma(x, y));
            }
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w as u32,
            Height: tall as u32,
            MipLevels: 1,
            ArraySize: 2,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let slices = [&other, &data].map(|d| D3D11_SUBRESOURCE_DATA {
            pSysMem: d.as_ptr().cast(),
            SysMemPitch: w as u32,
            SysMemSlicePitch: d.len() as u32,
        });
        let texture = create(|out| unsafe { gpu.device.CreateTexture2D(&desc, Some(slices.as_ptr()), out) }).unwrap();
        GpuFrame {
            texture,
            subresource: 1,
            width: w as u32,
            height: h as u32,
            pts_100ns: 0,
            space,
            _sample: unsafe { MFCreateSample() }.unwrap(),
        }
    }

    fn render(grader: &mut Grader, frame: &GpuFrame, settings: &Settings) -> Vec<u8> {
        let mut out = Vec::new();
        grader.render(frame, settings, &mut out).unwrap();
        assert_eq!(out.len(), OUT_BYTES);
        out
    }

    /// Y, Cb and Cr of one output pixel.
    fn pixel(out: &[u8], x: usize, y: usize) -> [u8; 3] {
        let uv = (H + y / 2) * W + (x & !1);
        [out[y * W + x], out[uv], out[uv + 1]]
    }

    fn near(got: [u8; 3], want: [u8; 3]) -> bool {
        got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1)
    }

    fn assert_near(got: [u8; 3], want: [u8; 3], what: &str) {
        assert!(near(got, want), "{what}: got {got:?}, want {want:?}");
    }

    /// Smooth gradients in both directions, every colour inside the RGB range.
    fn ramp_luma(x: usize, y: usize) -> u8 {
        (60 + x * 120 / W + y * 20 / H) as u8
    }

    fn ramp_chroma(x: usize, y: usize) -> [u8; 2] {
        [(118 + x * 40 / W) as u8, (118 + y * 40 / H) as u8]
    }

    fn assert_ramp(out: &[u8], mirror: bool, what: &str) {
        for y in 0..H {
            for x in 0..W {
                let from = if mirror { W - 1 - x } else { x };
                let [cb, cr] = ramp_chroma(from / 2, y / 2);
                let (got, want) = (pixel(out, x, y), [ramp_luma(from, y), cb, cr]);
                assert!(near(got, want), "{what} at {x},{y}: got {got:?}, want {want:?}");
            }
        }
    }

    fn table(size: u32, color: impl Fn([f32; 3]) -> [f32; 3]) -> Lut {
        let at = |i: u32| i as f32 / (size - 1) as f32;
        let data = (0..size.pow(3)).map(|i| color([at(i % size), at(i / size % size), at(i / size / size)])).collect();
        Lut { size, domain_min: [0.0; 3], domain_max: [1.0; 3], data }
    }

    // --------------------------------------------------------- pure maths
    #[test]
    fn fits_every_camera_size() {
        assert_eq!(fit(1920, 1080), [0, 0, 1920, 1080]);
        assert_eq!(fit(3840, 2160), [0, 0, 1920, 1080]);
        assert_eq!(fit(1280, 720), [0, 0, 1920, 1080]);
        assert_eq!(fit(1080, 1920), [656, 0, 608, 1080]);
        assert_eq!(fit(720, 1280), [656, 0, 608, 1080]);
    }

    #[test]
    fn grade_controls_act_as_documented() {
        let apply = |g: Grade, v: [f32; 3]| {
            grade_matrix(&g).map(|m| m[0] * v[0] + m[1] * v[1] + m[2] * v[2] + m[3])
        };
        let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3);
        let color = [0.2, 0.5, 0.7];
        assert!(close(apply(Grade::default(), color), color));
        assert!(close(apply(Grade { exposure: 1.0, ..Default::default() }, color), color.map(|v| v * 2.0)));
        assert!(close(apply(Grade { contrast: 1.0, ..Default::default() }, [MIDDLE_GREY; 3]), [MIDDLE_GREY; 3]));
        let grey = apply(Grade { saturation: -1.0, ..Default::default() }, color);
        assert!(close(grey, [grey[0]; 3]));
        let warm = apply(Grade { temperature: 1.0, ..Default::default() }, [0.5; 3]);
        assert!(warm[0] > warm[1] && warm[1] > warm[2]);
        let magenta = apply(Grade { tint: 1.0, ..Default::default() }, [0.5; 3]);
        assert!(magenta[1] < magenta[0] && magenta[0] == magenta[2]);
    }

    // ------------------------------------------------------------ on a GPU
    #[test]
    fn neutral_identity_lut_and_mirror_keep_the_picture() {
        let Some(gpu) = gpu() else { return };
        let mut grader = Grader::new(&gpu).unwrap();
        let input = frame(&gpu, (W, H), CAMERA, ramp_luma, ramp_chroma);
        let mut settings = Settings::default();
        assert_ramp(&render(&mut grader, &input, &settings), false, "neutral");
        grader.set_lut(Some(&table(17, |c| c))).unwrap();
        assert_ramp(&render(&mut grader, &input, &settings), false, "identity LUT");
        grader.set_lut(None).unwrap();
        settings.mirror = true;
        assert_ramp(&render(&mut grader, &input, &settings), true, "mirror");
    }

    #[test]
    fn lut_axes_and_strength() {
        let Some(gpu) = gpu() else { return };
        let mut grader = Grader::new(&gpu).unwrap();
        let input = frame(&gpu, (W, H), CAMERA, |_, _| 100, |_, _| [128, 180]);
        let mut settings = Settings::default();
        // Red is (100-16)/219 + 1.5748*(180-128)/224 = 0.749, which is video level 180.
        grader.set_lut(Some(&table(5, |c| [c[0]; 3]))).unwrap();
        assert_near(pixel(&render(&mut grader, &input, &settings), 500, 500), [180, 128, 128], "red only");
        settings.lut_strength = 0.5;
        grader.set_lut(Some(&table(2, |_| [0.0; 3]))).unwrap();
        assert_near(pixel(&render(&mut grader, &input, &settings), 500, 500), [58, 128, 154], "half black");
    }

    #[test]
    fn levels_stay_legal() {
        let Some(gpu) = gpu() else { return };
        let mut grader = Grader::new(&gpu).unwrap();
        let half = |low: u8, high: u8| move |x: usize, _: usize| if x < W / 2 { low } else { high };
        let ends = |out: &[u8]| [pixel(out, 10, 10), pixel(out, W - 10, 10)];
        let legal = [[16, 128, 128], [235, 128, 128]];

        let limited = frame(&gpu, (W, H), CAMERA, half(16, 235), |_, _| [128; 2]);
        assert_eq!(ends(&render(&mut grader, &limited, &Settings::default())), legal);
        let grade = Grade { exposure: 1.0, saturation: 1.0, temperature: 1.0, ..Default::default() };
        let pushed = render(&mut grader, &limited, &Settings { grade, ..Default::default() });
        assert_eq!(pixel(&pushed, 10, 10), legal[0], "exposure must not lift black");

        let full = frame(&gpu, (W, H), YuvSpace { bt709: true, full_range: true }, half(0, 255), |_, _| [128; 2]);
        assert_eq!(ends(&render(&mut grader, &full, &Settings::default())), legal);
    }

    #[test]
    fn portrait_gets_bars_and_4k_is_averaged() {
        let Some(gpu) = gpu() else { return };
        let mut grader = Grader::new(&gpu).unwrap();
        let settings = Settings::default();
        let tall = frame(&gpu, (1080, 1920), CAMERA, |_, _| 180, |_, _| [100, 150]);
        let out = render(&mut grader, &tall, &settings);
        for (x, want) in [(0, 16), (655, 16), (656, 180), (1263, 180), (1264, 16), (W - 1, 16)] {
            assert_near([out[x]; 3], [want; 3], &format!("luma at column {x}"));
        }
        assert_near(pixel(&out, W / 2, H - 1), [180, 100, 150], "picture");
        assert_eq!(pixel(&out, 100, H - 1), [16, 128, 128], "bar");

        let checker = |x: usize, y: usize| if (x + y) % 2 == 0 { 40u8 } else { 200 };
        let uhd = frame(&gpu, (W * 2, H * 2), CAMERA, checker, |_, _| [128; 2]);
        let out = render(&mut grader, &uhd, &settings);
        assert!(out[..W * H].iter().all(|y| y.abs_diff(120) <= 1), "one-pixel detail must not alias");
    }
}
