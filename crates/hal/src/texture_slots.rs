use std::{
    collections::TryReserveError,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use convert::HardwareConverter;
use parking_lot::Mutex;
use windows::Win32::Graphics::{
    Direct3D11::{
        D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC,
        D3D11_USAGE_DEFAULT, ID3D11Texture2D,
    },
    Dxgi::Common::DXGI_SAMPLE_DESC,
};

use super::{Graphics, GraphicsError, Texture, TextureFormat};

/// Default number of reusable NV12 textures in one capture pipeline.
pub const DEFAULT_VIDEO_SLOT_COUNT: usize = 8;

pub(crate) struct Slot {
    pub graphics: Arc<Graphics>,
    pub converter: Arc<Mutex<HardwareConverter>>,
    pub texture: ID3D11Texture2D,
    pub description: D3D11_TEXTURE2D_DESC,
    pub occupied: AtomicBool,
}

impl Texture {
    pub(crate) fn from_slot(slot: Arc<Slot>) -> Self {
        Self { slot }
    }
}

/// A fixed-size pool of reusable conversion targets.
///
/// [`TextureSlots::prepare`] reserves a slot before conversion. The returned
/// [`Texture`] owns that slot reservation until its final `Arc` is dropped.
pub struct TextureSlots {
    converter: Arc<Mutex<HardwareConverter>>,
    graphics: Arc<Graphics>,
    width: u32,
    height: u32,
    format: TextureFormat,
    slots: Vec<Arc<Slot>>,
}

impl std::fmt::Debug for TextureSlots {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TextureSlots")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("format", &self.format)
            .field("capacity", &self.slots.len())
            .field("available", &self.available())
            .finish()
    }
}

impl TextureSlots {
    /// Preallocates `count` reusable textures.
    pub fn new(
        graphics: Arc<Graphics>,
        width: u32,
        height: u32,
        format: TextureFormat,
        count: usize,
    ) -> Result<Self, GraphicsError> {
        if width == 0 || height == 0 || count == 0 {
            return Err(GraphicsError::InvalidTextureSlotConfiguration);
        }
        if format == TextureFormat::NV12 && (!width.is_multiple_of(2) || !height.is_multiple_of(2))
        {
            return Err(GraphicsError::InvalidTextureSlotConfiguration);
        }

        let description = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };

        let converter = Arc::new(Mutex::new(HardwareConverter::new(&graphics.device)?));

        let mut slots = Vec::new();
        slots
            .try_reserve_exact(count)
            .map_err(|_: TryReserveError| GraphicsError::TextureCreationFailed)?;

        for _ in 0..count {
            let mut texture = None;
            unsafe {
                graphics
                    .device()
                    .CreateTexture2D(&description, None, Some(&mut texture))?;
            }

            let texture = texture.ok_or(GraphicsError::TextureCreationFailed)?;
            slots.push(Arc::new(Slot {
                graphics: graphics.clone(),
                converter: converter.clone(),
                occupied: AtomicBool::new(false),
                description,
                texture,
            }));
        }

        Ok(Self {
            converter,
            graphics,
            width,
            height,
            format,
            slots,
        })
    }

    /// Returns the shared graphics device used by all slots.
    pub fn graphics(&self) -> &Arc<Graphics> {
        &self.graphics
    }

    /// Returns the target width.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Returns the target height.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Returns the target format.
    pub fn format(&self) -> TextureFormat {
        self.format
    }

    /// Returns the total number of slots.
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    /// Returns the number of slots not currently owned by a texture.
    pub fn available(&self) -> usize {
        self.slots
            .iter()
            .filter(|slot| !slot.occupied.load(Ordering::Acquire))
            .count()
    }

    /// Reserves a slot and renders `source` into it.
    ///
    /// `Ok(None)` means every slot is owned by a live texture. The caller
    /// should drop the source frame instead of waiting.
    pub fn prepare(&self, source: &ID3D11Texture2D) -> Result<Option<Arc<Texture>>, GraphicsError> {
        let Some(slot) = self.reserve() else {
            return Ok(None);
        };

        let texture = Texture::from_slot(slot);
        self.converter.lock().convert(source, texture.as_raw())?;

        unsafe {
            self.graphics.context().Flush();
        }

        Ok(Some(Arc::new(texture)))
    }

    fn reserve(&self) -> Option<Arc<Slot>> {
        for slot in &self.slots {
            if slot
                .occupied
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                return Some(slot.clone());
            }
        }

        None
    }
}
