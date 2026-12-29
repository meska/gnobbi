//! Windows Graphics Capture: the system picker, then a frame pool of the chosen screen or window.
//! The yellow border around it is the system's own indicator.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCapturePicker, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::Win32::UI::Shell::IInitializeWithWindow;
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::{Interface, Result};

use super::{Bgra, Grab};

const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;

pub(super) fn available() -> bool {
    GraphicsCaptureSession::IsSupported().unwrap_or(false)
}

struct Capturing {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    d3d: IDirect3DDevice,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: SizeInt32,
    closed: Arc<AtomicBool>,
}

pub(crate) fn open() -> Option<Box<dyn Grab>> {
    match pick() {
        Ok(capturing) => Some(Box::new(capturing)),
        // A cancelled picker ends here too.
        Err(error) => {
            tracing::warn!(%error, "screen not shared");
            None
        }
    }
}

fn item() -> Result<GraphicsCaptureItem> {
    let picker = GraphicsCapturePicker::new()?;
    // shortcut: the window in front owns the picker, ours since its button was just pressed;
    // pass the handle from the UI if the picker ever opens behind.
    // SAFETY: a plain window handle, only used to place the picker.
    unsafe {
        picker
            .cast::<IInitializeWithWindow>()?
            .Initialize(GetForegroundWindow())?
    };
    picker.PickSingleItemAsync()?.join()
}

fn pick() -> Result<Capturing> {
    // SAFETY: this thread is ours; an already initialised apartment only says so.
    let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
    let item = item()?;
    let (mut device, mut context) = (None, None);
    // SAFETY: both out pointers live until the call returns.
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    let (Some(device), Some(context)) = (device, context) else {
        return Err(windows::core::Error::empty());
    };
    // SAFETY: a live DXGI device.
    let d3d: IDirect3DDevice =
        unsafe { CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)? }.cast()?;
    let size = item.Size()?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&d3d, FORMAT, 2, size)?;
    let session = pool.CreateCaptureSession(&item)?;
    let closed = Arc::new(AtomicBool::new(false));
    let gone = closed.clone();
    item.Closed(&TypedEventHandler::new(move |_, _| {
        gone.store(true, Ordering::Relaxed);
        Ok(())
    }))?;
    session.StartCapture()?;
    Ok(Capturing {
        device,
        context,
        d3d,
        pool,
        session,
        size,
        closed,
    })
}

impl Capturing {
    fn frame(&mut self, put: &mut dyn FnMut(Bgra)) -> Result<()> {
        // No new frame is an error here.
        let frame = self.pool.TryGetNextFrame()?;
        let content = frame.ContentSize()?;
        // SAFETY: the surface of a capture frame is a D3D11 texture; the copy is read only
        // between `Map` and `Unmap`, within the rows the map reports.
        unsafe {
            let texture: ID3D11Texture2D = frame
                .Surface()?
                .cast::<IDirect3DDxgiInterfaceAccess>()?
                .GetInterface()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            desc.MiscFlags = 0;
            let mut staging = None;
            self.device
                .CreateTexture2D(&desc, None, Some(&mut staging))?;
            let Some(staging) = staging else {
                return Ok(());
            };
            self.context.CopyResource(&staging, &texture);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let data = std::slice::from_raw_parts(
                map.pData.cast::<u8>(),
                map.RowPitch as usize * desc.Height as usize,
            );
            put(Bgra {
                data,
                stride: map.RowPitch,
                width: desc.Width.min(content.Width.max(0) as u32),
                height: desc.Height.min(content.Height.max(0) as u32),
            });
            self.context.Unmap(&staging, 0);
        }
        // The window was resized.
        if (content.Width, content.Height) != (self.size.Width, self.size.Height) {
            self.size = content;
            self.pool.Recreate(&self.d3d, FORMAT, 2, content)?;
        }
        Ok(())
    }
}

impl Grab for Capturing {
    fn grab(&mut self, put: &mut dyn FnMut(Bgra)) -> bool {
        let _ = self.frame(put);
        !self.closed.load(Ordering::Relaxed)
    }
}

impl Drop for Capturing {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
