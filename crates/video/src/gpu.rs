//! [INPUT]: depends on DXGI and D3D11 for the device and Media Foundation for the DXGI device manager
//! [OUTPUT]: provides Gpu
//! [POS]: the one graphics device of the crate; capture.rs decodes on it and grade.rs renders on it
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use anyhow::Context;
use windows::core::Interface;
use windows::Win32::Foundation::{E_FAIL, HMODULE};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory6, DXGI_GPU_PREFERENCE_MINIMUM_POWER};
use windows::Win32::Media::MediaFoundation::{IMFDXGIDeviceManager, MFCreateDXGIDeviceManager};

/// One D3D11 device shared by the video decoder and the grading shader: the graphics chip that uses
/// the least power, so a big graphics card stays free, and the system's default when that one fails.
pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub manager: IMFDXGIDeviceManager,
}

impl Gpu {
    /// Caller has already run CoInitializeEx(MTA) and MFStartup on this process.
    pub fn new() -> anyhow::Result<Self> {
        unsafe {
            let (device, context) = low_power_adapter()
                .and_then(|adapter| create_device(Some(&adapter)))
                .or_else(|_| create_device(None))
                .context("cannot start the graphics card")?;
            // The decoder uses the device from Media Foundation's own threads.
            let _ = context.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);

            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager: IMFDXGIDeviceManager = manager.context("no DXGI device manager")?;
            manager.ResetDevice(&device, token)?;
            Ok(Self { device, context, manager })
        }
    }
}

fn low_power_adapter() -> windows::core::Result<IDXGIAdapter> {
    unsafe { CreateDXGIFactory1::<IDXGIFactory6>()?.EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_MINIMUM_POWER) }
}

/// None means the system's default graphics card.
fn create_device(adapter: Option<&IDXGIAdapter>) -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut device, mut context) = (None, None);
    unsafe {
        D3D11CreateDevice(
            adapter,
            if adapter.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_HARDWARE },
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
            Some(&[D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    device.zip(context).ok_or_else(|| E_FAIL.into())
}
