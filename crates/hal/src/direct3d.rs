use std::sync::Arc;

use windows::{
    Win32::{
        Foundation::{CloseHandle, HMODULE},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::{
                D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX, D3D11_RESOURCE_MISC_SHARED_NTHANDLE,
                D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11CreateDevice, ID3D11Device,
                ID3D11Device1,
            },
            Dxgi::{
                Common::DXGI_FORMAT_NV12, CreateDXGIFactory1, DXGI_ERROR_NOT_FOUND,
                DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE, IDXGIFactory1,
                IDXGIKeyedMutex, IDXGIResource1,
            },
        },
    },
    core::{Interface, PCWSTR},
};

use crate::{
    EncoderHardware, HardwareBackend, HardwareDevice, HardwareError, ImportedTexture, Texture,
    TextureLease,
};

const NVIDIA_VENDOR_ID: u32 = 0x10DE;
const INTEL_VENDOR_ID: u32 = 0x8086;
const CONSUMER_KEY: u64 = 1;
const PRODUCER_KEY: u64 = 0;
const ACQUIRE_TIMEOUT_MS: u32 = 1_000;

impl HardwareDevice {
    fn new(backend: HardwareBackend) -> Result<Self, HardwareError> {
        let vendor = match backend {
            HardwareBackend::Nvidia => NVIDIA_VENDOR_ID,
            HardwareBackend::Intel => INTEL_VENDOR_ID,
        };

        let mut index = 0;
        let factory: IDXGIFactory1 =
            unsafe { CreateDXGIFactory1() }.map_err(|_| HardwareError::CreateDevice)?;

        loop {
            let adapter = match unsafe { factory.EnumAdapters1(index) } {
                Ok(adapter) => adapter,
                Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => {
                    return Err(HardwareError::AdapterUnavailable);
                }
                Err(_) => return Err(HardwareError::CreateDevice),
            };

            let description =
                unsafe { adapter.GetDesc1() }.map_err(|_| HardwareError::CreateDevice)?;

            index += 1;

            if description.VendorId != vendor {
                continue;
            }

            let mut device = None;
            unsafe {
                D3D11CreateDevice(
                    &adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                    Some(&[windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0]),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    None,
                )
            }
            .map_err(|_| HardwareError::CreateDevice)?;

            return device
                .map(|device| Self { device })
                .ok_or(HardwareError::CreateDevice);
        }
    }
}

impl EncoderHardware {
    pub(super) fn create(backend: HardwareBackend) -> Result<Self, HardwareError> {
        Ok(Self {
            device: HardwareDevice::new(backend)?,
            imported: Default::default(),
        })
    }

    pub(super) fn import_texture(
        &mut self,
        producer: Arc<Texture>,
        array_index: u32,
        width: u32,
        height: u32,
    ) -> Result<Arc<TextureLease>, HardwareError> {
        let description = validate_frame(&producer, array_index, width, height)?;

        let key = producer.as_raw() as usize;
        if self
            .imported
            .get(&key)
            .is_none_or(|texture| texture.producer.strong_count() == 0)
        {
            self.imported.insert(
                key,
                import_texture(&self.device.device, &producer, &description)?,
            );
        }

        let imported = self
            .imported
            .get(&key)
            .expect("imported texture was inserted");

        let keyed_mutex = imported.keyed_mutex.clone();
        if let Some(mutex) = &keyed_mutex {
            unsafe {
                mutex
                    .AcquireSync(CONSUMER_KEY, ACQUIRE_TIMEOUT_MS)
                    .map_err(|_| HardwareError::AcquireTexture)?;
            }
        }

        Ok(Arc::new(TextureLease {
            _producer: producer,
            texture: imported.texture.clone(),
            keyed_mutex,
        }))
    }
}

impl Drop for TextureLease {
    fn drop(&mut self) {
        if let Some(mutex) = &self.keyed_mutex {
            unsafe {
                let _ = mutex.ReleaseSync(PRODUCER_KEY);
            }
        }
    }
}

fn validate_frame(
    texture: &Texture,
    array_index: u32,
    width: u32,
    height: u32,
) -> Result<D3D11_TEXTURE2D_DESC, HardwareError> {
    let mut description = D3D11_TEXTURE2D_DESC::default();
    unsafe {
        texture.GetDesc(&mut description);
    }

    if description.Format != DXGI_FORMAT_NV12 {
        return Err(HardwareError::UnsupportedTextureFormat);
    }

    if description.Width != width
        || description.Height != height
        || array_index >= description.ArraySize
    {
        return Err(HardwareError::TextureMismatch);
    }

    Ok(description)
}

fn import_texture(
    device: &ID3D11Device,
    producer: &Arc<Texture>,
    description: &D3D11_TEXTURE2D_DESC,
) -> Result<ImportedTexture, HardwareError> {
    let producer_device =
        unsafe { producer.GetDevice() }.map_err(|_| HardwareError::OpenSharedTexture)?;

    if producer_device.as_raw() == device.as_raw() {
        let keyed_mutex = keyed_mutex(producer, description)?;

        return Ok(ImportedTexture {
            producer: Arc::downgrade(producer),
            texture: producer.as_ref().clone(),
            keyed_mutex,
        });
    }

    if description.MiscFlags & D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0 as u32 == 0 {
        return Err(HardwareError::OpenSharedTexture);
    }

    let resource = producer
        .cast::<IDXGIResource1>()
        .map_err(|_| HardwareError::OpenSharedTexture)?;

    let handle = unsafe {
        resource.CreateSharedHandle(
            None,
            DXGI_SHARED_RESOURCE_READ.0 | DXGI_SHARED_RESOURCE_WRITE.0,
            PCWSTR::null(),
        )
    }
    .map_err(|_| HardwareError::OpenSharedTexture)?;

    let device1 = device
        .cast::<ID3D11Device1>()
        .map_err(|_| HardwareError::OpenSharedTexture)?;

    let texture = unsafe { device1.OpenSharedResource1::<Texture>(handle) };
    unsafe {
        let _ = CloseHandle(handle);
    }

    let texture = texture.map_err(|_| HardwareError::OpenSharedTexture)?;
    let keyed_mutex = if description.MiscFlags & D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0 as u32 != 0
    {
        Some(
            texture
                .cast::<IDXGIKeyedMutex>()
                .map_err(|_| HardwareError::OpenSharedTexture)?,
        )
    } else {
        None
    };

    Ok(ImportedTexture {
        producer: Arc::downgrade(producer),
        texture,
        keyed_mutex,
    })
}

fn keyed_mutex(
    texture: &Texture,
    description: &D3D11_TEXTURE2D_DESC,
) -> Result<Option<IDXGIKeyedMutex>, HardwareError> {
    if description.MiscFlags & D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0 as u32 == 0 {
        return Ok(None);
    }

    texture
        .cast::<IDXGIKeyedMutex>()
        .map(Some)
        .map_err(|_| HardwareError::OpenSharedTexture)
}
