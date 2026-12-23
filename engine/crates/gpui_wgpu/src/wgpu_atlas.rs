use anyhow::{Context as _, Result};
use collections::FxHashMap;
use etagere::{BucketedAtlasAllocator, size2};
use gpui::{
    AtlasKey, AtlasTextureId, AtlasTextureKind, AtlasTextureList, AtlasTile, Bounds, DevicePixels,
    GlyphAtlasCache, GlyphAtlasEntry, PlatformAtlas, Point, RenderGlyphParams, Size,
    ValidatedRasterizedGlyph,
};
use parking_lot::Mutex;
use std::{borrow::Cow, ops, sync::Arc};

use crate::WgpuContext;

fn device_size_to_etagere(size: Size<DevicePixels>) -> etagere::Size {
    size2(size.width.0, size.height.0)
}

fn etagere_point_to_device(point: etagere::Point) -> Point<DevicePixels> {
    Point {
        x: DevicePixels(point.x),
        y: DevicePixels(point.y),
    }
}

pub struct WgpuAtlas(Mutex<WgpuAtlasState>);

/// Identity of a backing atlas texture, distinct from its reusable slot ID.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct WgpuTextureIdentity(u64);

struct PendingUpload {
    id: AtlasTextureId,
    texture: wgpu::Texture,
    bytes_per_pixel: u32,
    bounds: Bounds<DevicePixels>,
    data: UploadBytes,
}

enum UploadBytes {
    Owned(Vec<u8>),
    Shared(Arc<[u8]>),
    /// A decoder's picture in GPU memory, converted into the texture on the GPU.
    #[cfg(target_os = "linux")]
    Gpu {
        frame: Arc<gpui::GpuVideoFrame>,
        converter: Arc<Mutex<crate::gpu_video::GpuVideoConverter>>,
    },
}

impl ops::Deref for UploadBytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Self::Owned(bytes) => bytes,
            Self::Shared(bytes) => bytes,
            #[cfg(target_os = "linux")]
            Self::Gpu { .. } => &[],
        }
    }
}

/// A video's own texture, and the frame last written to it.
#[derive(Clone, Copy)]
struct VideoTexture {
    id: AtlasTextureId,
    size: Size<DevicePixels>,
    number: u64,
}

/// The atlas as one frame needs it. Painting the next frame can reuse a tile's space or a
/// texture's id before this frame is drawn, so it keeps its own uploads and textures.
#[derive(Default)]
pub(crate) struct AtlasFrame {
    uploads: Vec<PendingUpload>,
    textures: FxHashMap<AtlasTextureId, WgpuTextureInfo>,
}

/// Memory that pictures go through on their way to the graphics chip, used again and again. The
/// queue's own way takes fresh memory for each, which is slow on phones: several milliseconds.
pub(crate) struct UploadBelt {
    device: wgpu::Device,
    belt: wgpu::util::StagingBelt,
}

impl UploadBelt {
    /// Less than this at once isn't worth it.
    const LEAST: usize = 64 * 1024;

    pub(crate) fn new(device: &wgpu::Device) -> Self {
        Self { device: device.clone(), belt: wgpu::util::StagingBelt::new(device.clone(), 2 << 20) }
    }

    fn write(&mut self, encoder: &mut wgpu::CommandEncoder, upload: &PendingUpload) {
        let (width, height) = (upload.bounds.size.width.0 as usize, upload.bounds.size.height.0 as usize);
        let row = width * upload.bytes_per_pixel as usize;
        let step = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize);
        let Some(size) = wgpu::BufferSize::new((step * height) as u64) else { return };
        let alignment = wgpu::BufferSize::new(256).expect("256 isn't 0");
        let slice = self.belt.allocate(size, alignment);
        let mut memory = slice.get_mapped_range_mut();
        if step == row {
            memory.copy_from_slice(&upload.data[..row * height]);
        } else {
            for (at, line) in upload.data.chunks_exact(row).take(height).enumerate() {
                memory.slice(at * step..at * step + row).copy_from_slice(line);
            }
        }
        drop(memory);
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo { buffer: slice.buffer(), layout: wgpu::TexelCopyBufferLayout { offset: slice.offset(), bytes_per_row: Some(step as u32), rows_per_image: None } },
            wgpu::TexelCopyTextureInfo {
                texture: &upload.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: upload.bounds.origin.x.0 as u32, y: upload.bounds.origin.y.0 as u32, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d { width: width as u32, height: height as u32, depth_or_array_layers: 1 },
        );
    }
}

impl AtlasFrame {
    /// The same as [`Self::flush_uploads`], through `belt` if there's much.
    pub(crate) fn flush_uploads_with(&mut self, queue: &wgpu::Queue, belt: &mut UploadBelt) {
        #[cfg(target_os = "linux")]
        let is_plain = self.uploads.iter().all(|upload| !matches!(upload.data, UploadBytes::Gpu { .. }));
        #[cfg(not(target_os = "linux"))]
        let is_plain = true;
        if !is_plain || self.uploads.iter().map(|upload| upload.data.len()).sum::<usize>() < UploadBelt::LEAST {
            self.flush_uploads(queue);
            return;
        }
        // All of them, or a later one could go before an earlier one in the same place.
        let mut encoder = belt.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("pictures") });
        for upload in self.uploads.drain(..) {
            belt.write(&mut encoder, &upload);
        }
        belt.belt.finish();
        queue.submit([encoder.finish()]);
        belt.belt.recall();
    }

    /// Writes this frame's uploads to the queue. Doing it again does nothing.
    pub(crate) fn flush_uploads(&mut self, queue: &wgpu::Queue) {
        for upload in self.uploads.drain(..) {
            #[cfg(target_os = "linux")]
            if let UploadBytes::Gpu { frame, converter } = &upload.data {
                converter.lock().convert(queue, frame, &upload.texture);
                continue;
            }
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &upload.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: upload.bounds.origin.x.0 as u32,
                        y: upload.bounds.origin.y.0 as u32,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &upload.data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(upload.bounds.size.width.0 as u32 * upload.bytes_per_pixel),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: upload.bounds.size.width.0 as u32,
                    height: upload.bounds.size.height.0 as u32,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    /// The texture behind `id` when this frame was painted, or `None` if it was gone by then.
    pub(crate) fn texture_info(&self, id: AtlasTextureId) -> Option<&WgpuTextureInfo> {
        self.textures.get(&id)
    }

    /// Takes over from `older`, which will never be drawn. Its uploads go first, since a later
    /// one may reuse the same space.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn take_uploads_from(&mut self, older: &mut AtlasFrame) {
        older.uploads.append(&mut self.uploads);
        std::mem::swap(&mut self.uploads, &mut older.uploads);
    }

    /// Lets go of the textures, keeping the buffers for another frame.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn reset(&mut self) {
        self.uploads.clear();
        self.textures.clear();
    }
}

struct WgpuAtlasState {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    max_texture_size: u32,
    color_texture_format: wgpu::TextureFormat,
    storage: WgpuAtlasStorage,
    tiles_by_key: FxHashMap<AtlasKey, AtlasTile>,
    glyph_cache: GlyphAtlasCache,
    pending_uploads: Vec<PendingUpload>,
    next_texture_identity: u64,
    videos: FxHashMap<u64, VideoTexture>,
    /// Converts decoders' pictures into video textures, made when the first one comes.
    #[cfg(target_os = "linux")]
    gpu_video: Option<Arc<Mutex<crate::gpu_video::GpuVideoConverter>>>,
}

#[derive(Clone)]
pub struct WgpuTextureInfo {
    pub view: wgpu::TextureView,
    /// Distinguishes backing textures even when their AtlasTextureId slot is reused.
    pub identity: WgpuTextureIdentity,
}

impl WgpuAtlas {
    pub fn new(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        color_texture_format: wgpu::TextureFormat,
    ) -> Self {
        let max_texture_size = device.limits().max_texture_dimension_2d;
        WgpuAtlas(Mutex::new(WgpuAtlasState {
            device,
            queue,
            max_texture_size,
            color_texture_format,
            storage: WgpuAtlasStorage::default(),
            tiles_by_key: Default::default(),
            glyph_cache: Default::default(),
            pending_uploads: Vec::new(),
            next_texture_identity: 0,
            videos: FxHashMap::default(),
            #[cfg(target_os = "linux")]
            gpu_video: None,
        }))
    }

    pub fn from_context(context: &WgpuContext) -> Self {
        Self::new(
            context.device.clone(),
            context.queue.clone(),
            context.color_texture_format(),
        )
    }

    pub fn before_frame(&self) {
        let mut frame = AtlasFrame::default();
        self.capture_frame(&mut frame);
        frame.flush_uploads(&self.0.lock().queue);
    }

    /// Adds the uploads made since the last call to `frame`, and gives it the textures alive now.
    pub(crate) fn capture_frame(&self, frame: &mut AtlasFrame) {
        let mut lock = self.0.lock();
        frame.uploads.append(&mut lock.pending_uploads);
        frame.textures.clear();
        for textures in [
            &lock.storage.monochrome_textures,
            &lock.storage.subpixel_textures,
            &lock.storage.polychrome_textures,
        ] {
            for texture in textures.textures.iter().flatten() {
                let info = WgpuTextureInfo {
                    view: texture.view.clone(),
                    identity: texture.identity,
                };
                frame.textures.insert(texture.id, info);
            }
        }
    }

    pub fn get_texture_info(&self, id: AtlasTextureId) -> WgpuTextureInfo {
        let lock = self.0.lock();
        let texture = &lock.storage[id];
        WgpuTextureInfo {
            view: texture.view.clone(),
            identity: texture.identity,
        }
    }

    /// Clears all cached textures and tiles, forcing them to be recreated.
    /// Use this for incremental recovery when the device is still valid.
    pub fn clear(&self) {
        let mut lock = self.0.lock();
        lock.storage = WgpuAtlasStorage::default();
        lock.tiles_by_key.clear();
        lock.glyph_cache.clear();
        lock.pending_uploads.clear();
        lock.videos.clear();
    }

    /// Handles device lost by clearing all textures and cached tiles.
    /// The atlas will lazily recreate textures as needed on subsequent frames.
    pub fn handle_device_lost(&self, context: &WgpuContext) {
        let mut lock = self.0.lock();
        lock.device = context.device.clone();
        lock.queue = context.queue.clone();
        lock.color_texture_format = context.color_texture_format();
        #[cfg(target_os = "linux")]
        {
            lock.gpu_video = None;
        }
        lock.storage = WgpuAtlasStorage::default();
        lock.tiles_by_key.clear();
        lock.glyph_cache.clear();
        lock.pending_uploads.clear();
        lock.videos.clear();
    }
}

impl PlatformAtlas for WgpuAtlas {
    fn get_or_insert_with<'a>(
        &self,
        key: &AtlasKey,
        build: &mut dyn FnMut() -> Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> Result<Option<AtlasTile>> {
        let mut lock = self.0.lock();
        if let Some(tile) = lock.tiles_by_key.get(key) {
            return Ok(Some(*tile));
        }

        profiling::scope!("new tile");
        let Some((size, bytes)) = build()? else {
            return Ok(None);
        };
        key.texture_kind().validate_upload(size, &bytes)?;
        let tile = lock.insert_tile(key.clone(), size, &bytes)?;

        Ok(Some(tile))
    }

    fn get_or_insert_glyph_with(
        &self,
        params: &RenderGlyphParams,
        build: &mut dyn FnMut() -> Result<ValidatedRasterizedGlyph>,
    ) -> Result<GlyphAtlasEntry> {
        let mut lock = self.0.lock();
        if let Some(entry) = lock.glyph_cache.get(params) {
            return Ok(entry);
        }

        let glyph = build()?;
        let tile = if glyph.size == Size::default() {
            None
        } else {
            let key = AtlasKey::from((params.clone(), glyph.format));
            Some(lock.insert_tile(key, glyph.size, &glyph.pixels)?)
        };
        Ok(lock.glyph_cache.insert(params, &glyph, tile))
    }

    fn video_frame(
        &self,
        video: u64,
        size: Size<DevicePixels>,
        number: u64,
        pixels: gpui::VideoPixels<'_>,
    ) -> Option<AtlasTile> {
        self.0.lock().video_frame(video, size, number, pixels)
    }

    fn drop_video(&self, video: u64) {
        self.0.lock().drop_video(video);
    }

    fn remove(&self, key: &AtlasKey) {
        let mut lock = self.0.lock();

        lock.glyph_cache.remove(key);

        let Some(tile) = lock.tiles_by_key.remove(key) else {
            return;
        };
        let id = tile.texture_id;

        let Some(texture_slot) = lock.storage[id.kind].textures.get_mut(id.index as usize) else {
            return;
        };

        if let Some(mut texture) = texture_slot.take() {
            texture.allocator.deallocate(tile.tile_id.into());
            texture.decrement_ref_count();
            if texture.is_unreferenced() {
                lock.pending_uploads
                    .retain(|upload| upload.id != texture.id);
                lock.storage[id.kind]
                    .free_list
                    .push(texture.id.index as usize);
            } else {
                *texture_slot = Some(texture);
            }
        }
    }
}

/// Whether a picture gets a texture of its own, just as large as itself. On phones putting one into
/// a larger texture costs as much as writing all of that: Adreno's driver takes that much memory
/// for each copy.
fn is_alone(size: Size<DevicePixels>, kind: AtlasTextureKind) -> bool {
    const LEAST: i64 = 160 * 160;
    cfg!(target_os = "android") && matches!(kind, AtlasTextureKind::Polychrome) && i64::from(size.width.0) * i64::from(size.height.0) >= LEAST
}

impl WgpuAtlasState {
    fn insert_tile(
        &mut self,
        key: AtlasKey,
        size: Size<DevicePixels>,
        bytes: &[u8],
    ) -> Result<AtlasTile> {
        anyhow::ensure!(
            size.width.0 as u32 <= self.max_texture_size
                && size.height.0 as u32 <= self.max_texture_size,
            "atlas tile {size:?} exceeds the device texture limit {}",
            self.max_texture_size
        );
        let tile = self
            .allocate(size, key.texture_kind())
            .context("failed to allocate")?;
        self.upload_texture(tile.texture_id, tile.bounds, bytes);
        self.tiles_by_key.insert(key, tile);

        Ok(tile)
    }

    fn allocate(
        &mut self,
        size: Size<DevicePixels>,
        texture_kind: AtlasTextureKind,
    ) -> Option<AtlasTile> {
        let is_alone = is_alone(size, texture_kind);
        if !is_alone {
            let textures = &mut self.storage[texture_kind];

            if let Some(tile) = textures
                .iter_mut()
                .rev()
                .filter(|texture| !texture.is_video)
                .find_map(|texture| texture.allocate(size))
            {
                return Some(tile);
            }
        }

        let texture = self.push_texture(size, texture_kind);
        texture.allocate(size)
    }

    fn push_texture(
        &mut self,
        min_size: Size<DevicePixels>,
        kind: AtlasTextureKind,
    ) -> &mut WgpuAtlasTexture {
        let identity = WgpuTextureIdentity(self.next_texture_identity);
        self.next_texture_identity = self.next_texture_identity.wrapping_add(1);
        const DEFAULT_ATLAS_SIZE: Size<DevicePixels> = Size {
            width: DevicePixels(1024),
            height: DevicePixels(1024),
        };
        let max_texture_size = self.max_texture_size as i32;
        let max_atlas_size = Size {
            width: DevicePixels(max_texture_size),
            height: DevicePixels(max_texture_size),
        };

        let size = if is_alone(min_size, kind) { min_size } else { min_size.max(&DEFAULT_ATLAS_SIZE).min(&max_atlas_size) };
        let format = match kind {
            AtlasTextureKind::Monochrome => wgpu::TextureFormat::R8Unorm,
            AtlasTextureKind::Subpixel | AtlasTextureKind::Polychrome => self.color_texture_format,
        };

        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("atlas"),
            size: wgpu::Extent3d {
                width: size.width.0 as u32,
                height: size.height.0 as u32,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let texture_list = &mut self.storage[kind];
        let index = texture_list.free_list.pop();

        let atlas_texture = WgpuAtlasTexture {
            id: AtlasTextureId {
                index: index.unwrap_or(texture_list.textures.len()) as u32,
                kind,
            },
            allocator: BucketedAtlasAllocator::new(device_size_to_etagere(size)),
            format,
            texture,
            view,
            identity,
            live_atlas_keys: 0,
            is_video: false,
        };

        if let Some(ix) = index {
            texture_list.textures[ix] = Some(atlas_texture);
            texture_list
                .textures
                .get_mut(ix)
                .and_then(|t| t.as_mut())
                .expect("texture must exist")
        } else {
            texture_list.textures.push(Some(atlas_texture));
            texture_list
                .textures
                .last_mut()
                .and_then(|t| t.as_mut())
                .expect("texture must exist")
        }
    }

    fn video_frame(
        &mut self,
        video: u64,
        size: Size<DevicePixels>,
        number: u64,
        pixels: gpui::VideoPixels<'_>,
    ) -> Option<AtlasTile> {
        let (width, height) = (
            usize::try_from(size.width.0).ok()?,
            usize::try_from(size.height.0).ok()?,
        );
        let most = self.max_texture_size as usize;
        if !(1..=most).contains(&width) || !(1..=most).contains(&height) {
            return None;
        }
        match pixels {
            gpui::VideoPixels::Bgra(bgra) if bgra.len() != width * height * 4 => return None,
            #[cfg(target_os = "linux")]
            gpui::VideoPixels::Gpu(frame)
                if (frame.width, frame.height) != (width as u32, height as u32) =>
            {
                return None;
            }
            _ => {}
        }
        let known = self
            .videos
            .get(&video)
            .copied()
            .filter(|known| known.size == size);
        let id = match known {
            Some(known) => known.id,
            None => {
                self.drop_video(video);
                self.push_video_texture(size)
            }
        };
        if known.is_none_or(|known| known.number != number) {
            let texture = self.storage.get(id)?;
            let data = match pixels {
                gpui::VideoPixels::Bgra(bgra) => {
                    if texture.format == wgpu::TextureFormat::Rgba8Unorm {
                        UploadBytes::Owned(swizzle_upload_data(bgra, texture.format))
                    } else {
                        UploadBytes::Shared(bgra.clone())
                    }
                }
                #[cfg(target_os = "linux")]
                gpui::VideoPixels::Gpu(frame) => {
                    let device = self.device.clone();
                    let converter = self
                        .gpu_video
                        .get_or_insert_with(|| {
                            Arc::new(Mutex::new(crate::gpu_video::GpuVideoConverter::new(
                                device,
                            )))
                        })
                        .clone();
                    UploadBytes::Gpu {
                        frame: frame.clone(),
                        converter,
                    }
                }
            };
            // A frame that wasn't written yet never will be seen.
            self.pending_uploads.retain(|upload| upload.id != id);
            self.pending_uploads.push(PendingUpload {
                id,
                texture: texture.texture.clone(),
                bytes_per_pixel: 4,
                bounds: Bounds {
                    origin: Point::default(),
                    size,
                },
                data,
            });
            self.videos.insert(video, VideoTexture { id, size, number });
        }
        Some(AtlasTile {
            texture_id: id,
            tile_id: gpui::TileId(0),
            padding: 0,
            bounds: Bounds {
                origin: Point::default(),
                size,
            },
        })
    }

    /// A texture of just this size, that nothing else is put in.
    fn push_video_texture(&mut self, size: Size<DevicePixels>) -> AtlasTextureId {
        let identity = WgpuTextureIdentity(self.next_texture_identity);
        self.next_texture_identity = self.next_texture_identity.wrapping_add(1);
        let format = self.color_texture_format;
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("video"),
            size: wgpu::Extent3d {
                width: size.width.0 as u32,
                height: size.height.0 as u32,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            // Drawn into when a decoder's picture is converted on the GPU.
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let list = &mut self.storage[AtlasTextureKind::Polychrome];
        let index = list.free_list.pop().unwrap_or_else(|| {
            list.textures.push(None);
            list.textures.len() - 1
        });
        let id = AtlasTextureId {
            index: index as u32,
            kind: AtlasTextureKind::Polychrome,
        };
        list.textures[index] = Some(WgpuAtlasTexture {
            id,
            allocator: BucketedAtlasAllocator::new(device_size_to_etagere(size)),
            format,
            texture,
            view,
            identity,
            live_atlas_keys: 0,
            is_video: true,
        });
        id
    }

    fn drop_video(&mut self, video: u64) {
        let Some(VideoTexture { id, .. }) = self.videos.remove(&video) else {
            return;
        };
        self.pending_uploads.retain(|upload| upload.id != id);
        let list = &mut self.storage[id.kind];
        if let Some(texture) = list.textures.get_mut(id.index as usize)
            && texture.take().is_some()
        {
            list.free_list.push(id.index as usize);
        }
    }

    fn upload_texture(&mut self, id: AtlasTextureId, bounds: Bounds<DevicePixels>, bytes: &[u8]) {
        let Some(texture) = self.storage.get(id) else {
            return;
        };
        self.pending_uploads.push(PendingUpload {
            id,
            texture: texture.texture.clone(),
            bytes_per_pixel: u32::from(texture.bytes_per_pixel()),
            bounds,
            data: UploadBytes::Owned(swizzle_upload_data(bytes, texture.format)),
        });
    }
}

#[derive(Default)]
struct WgpuAtlasStorage {
    monochrome_textures: AtlasTextureList<WgpuAtlasTexture>,
    subpixel_textures: AtlasTextureList<WgpuAtlasTexture>,
    polychrome_textures: AtlasTextureList<WgpuAtlasTexture>,
}

impl ops::Index<AtlasTextureKind> for WgpuAtlasStorage {
    type Output = AtlasTextureList<WgpuAtlasTexture>;
    fn index(&self, kind: AtlasTextureKind) -> &Self::Output {
        match kind {
            AtlasTextureKind::Monochrome => &self.monochrome_textures,
            AtlasTextureKind::Subpixel => &self.subpixel_textures,
            AtlasTextureKind::Polychrome => &self.polychrome_textures,
        }
    }
}

impl ops::IndexMut<AtlasTextureKind> for WgpuAtlasStorage {
    fn index_mut(&mut self, kind: AtlasTextureKind) -> &mut Self::Output {
        match kind {
            AtlasTextureKind::Monochrome => &mut self.monochrome_textures,
            AtlasTextureKind::Subpixel => &mut self.subpixel_textures,
            AtlasTextureKind::Polychrome => &mut self.polychrome_textures,
        }
    }
}

impl WgpuAtlasStorage {
    fn get(&self, id: AtlasTextureId) -> Option<&WgpuAtlasTexture> {
        self[id.kind]
            .textures
            .get(id.index as usize)
            .and_then(|t| t.as_ref())
    }
}

impl ops::Index<AtlasTextureId> for WgpuAtlasStorage {
    type Output = WgpuAtlasTexture;

    fn index(&self, id: AtlasTextureId) -> &Self::Output {
        self.get(id).expect("texture must exist")
    }
}

struct WgpuAtlasTexture {
    is_video: bool,
    id: AtlasTextureId,
    allocator: BucketedAtlasAllocator,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    identity: WgpuTextureIdentity,
    format: wgpu::TextureFormat,
    live_atlas_keys: u32,
}

impl WgpuAtlasTexture {
    fn allocate(&mut self, size: Size<DevicePixels>) -> Option<AtlasTile> {
        let allocation = self.allocator.allocate(device_size_to_etagere(size))?;
        let tile = AtlasTile {
            texture_id: self.id,
            tile_id: allocation.id.into(),
            padding: 0,
            bounds: Bounds {
                origin: etagere_point_to_device(allocation.rectangle.min),
                size,
            },
        };
        self.live_atlas_keys += 1;
        Some(tile)
    }

    fn bytes_per_pixel(&self) -> u8 {
        match self.format {
            wgpu::TextureFormat::R8Unorm => 1,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm => 4,
            _ => 4,
        }
    }

    fn decrement_ref_count(&mut self) {
        self.live_atlas_keys -= 1;
    }

    fn is_unreferenced(&self) -> bool {
        self.live_atlas_keys == 0
    }
}

fn swizzle_upload_data(bytes: &[u8], format: wgpu::TextureFormat) -> Vec<u8> {
    match format {
        wgpu::TextureFormat::Rgba8Unorm => {
            let mut data = bytes.to_vec();
            for pixel in data.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
            data
        }
        _ => bytes.to_vec(),
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use gpui::block_on;
    use gpui::{ImageId, RenderImageParams};
    use std::sync::Arc;

    fn test_device_and_queue() -> anyhow::Result<(Arc<wgpu::Device>, Arc<wgpu::Queue>)> {
        block_on(async {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: wgpu::Backends::all(),
                flags: wgpu::InstanceFlags::default(),
                backend_options: wgpu::BackendOptions::default(),
                memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
                display: None,
            });
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    compatible_surface: None,
                    force_fallback_adapter: false,
                })
                .await
                .map_err(|error| anyhow::anyhow!("failed to request adapter: {error}"))?;
            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    label: Some("wgpu_atlas_test_device"),
                    required_features: wgpu::Features::empty(),
                    required_limits: wgpu::Limits::downlevel_defaults()
                        .using_resolution(adapter.limits())
                        .using_alignment(adapter.limits()),
                    memory_hints: wgpu::MemoryHints::MemoryUsage,
                    trace: wgpu::Trace::Off,
                    experimental_features: wgpu::ExperimentalFeatures::disabled(),
                })
                .await
                .map_err(|error| anyhow::anyhow!("failed to request device: {error}"))?;
            Ok((Arc::new(device), Arc::new(queue)))
        })
    }

    #[test]
    fn before_frame_skips_uploads_for_removed_texture() -> anyhow::Result<()> {
        let (device, queue) = test_device_and_queue()?;

        let atlas = WgpuAtlas::new(device, queue, wgpu::TextureFormat::Bgra8Unorm);
        let key = AtlasKey::Image(RenderImageParams {
            image_id: ImageId(1),
            frame_index: 0,
        });
        let size = Size {
            width: DevicePixels(1),
            height: DevicePixels(1),
        };
        let mut build = || Ok(Some((size, Cow::Owned(vec![0, 0, 0, 255]))));

        // Regression test: before the fix, this panicked in flush_uploads
        atlas
            .get_or_insert_with(&key, &mut build)?
            .expect("tile should be created");
        atlas.remove(&key);
        atlas.before_frame();
        Ok(())
    }

    #[test]
    fn a_video_keeps_one_texture_of_its_own() -> anyhow::Result<()> {
        let (device, queue) = test_device_and_queue()?;
        let atlas = WgpuAtlas::new(device, queue, wgpu::TextureFormat::Bgra8Unorm);
        let square = |side| Size {
            width: DevicePixels(side),
            height: DevicePixels(side),
        };
        let frame = |side: i32| -> Arc<[u8]> { vec![7; (side * side * 4) as usize].into() };
        let waiting = || atlas.0.lock().pending_uploads.len();

        let first = atlas.video_frame(1, square(64), 0, gpui::VideoPixels::Bgra(&frame(64))).unwrap();
        for number in 1..5 {
            let next = atlas
                .video_frame(1, square(64), number, gpui::VideoPixels::Bgra(&frame(64)))
                .unwrap();
            assert_eq!(next.texture_id, first.texture_id);
            assert_eq!(waiting(), 1, "only the newest is written");
        }
        atlas.before_frame();
        atlas.video_frame(1, square(64), 4, gpui::VideoPixels::Bgra(&frame(64))).unwrap();
        assert_eq!(waiting(), 0, "it's written once");

        // Neither other videos nor images go in it.
        let other = atlas.video_frame(2, square(64), 0, gpui::VideoPixels::Bgra(&frame(64))).unwrap();
        assert_ne!(other.texture_id, first.texture_id);
        let key = AtlasKey::Image(RenderImageParams {
            image_id: ImageId(1),
            frame_index: 0,
        });
        let mut build = || Ok(Some((square(1), Cow::Owned(vec![0; 4]))));
        let image = atlas.get_or_insert_with(&key, &mut build)?.unwrap();
        assert_ne!(image.texture_id, first.texture_id);
        assert_ne!(image.texture_id, other.texture_id);

        let count = || {
            let lock = atlas.0.lock();
            let list = &lock.storage.polychrome_textures.textures;
            list.iter().flatten().count()
        };
        let before = count();
        atlas.video_frame(1, square(32), 5, gpui::VideoPixels::Bgra(&frame(32))).unwrap();
        assert_eq!(count(), before, "the old size's texture is gone");
        atlas.drop_video(1);
        atlas.drop_video(1);
        assert_eq!(count(), before - 1);
        // What doesn't fit its size isn't a frame.
        assert!(atlas.video_frame(3, square(64), 0, gpui::VideoPixels::Bgra(&frame(32))).is_none());
        assert!(atlas.video_frame(3, square(0), 0, gpui::VideoPixels::Bgra(&frame(0))).is_none());
        assert!(atlas.video_frame(3, square(-1), 0, gpui::VideoPixels::Bgra(&frame(1))).is_none());
        atlas.before_frame();
        Ok(())
    }

    #[test]
    fn remove_deallocates_tile_space_for_reuse() -> anyhow::Result<()> {
        let (device, queue) = test_device_and_queue()?;
        let atlas = WgpuAtlas::new(device, queue, wgpu::TextureFormat::Bgra8Unorm);

        let small = Size {
            width: DevicePixels(64),
            height: DevicePixels(64),
        };
        let big = Size {
            width: DevicePixels(700),
            height: DevicePixels(700),
        };

        let make_key = |image_id: usize| {
            AtlasKey::Image(RenderImageParams {
                image_id: ImageId(image_id),
                frame_index: 0,
            })
        };
        let insert = |key: &AtlasKey, size: Size<DevicePixels>| {
            let byte_count = (size.width.0 as usize) * (size.height.0 as usize) * 4;
            atlas
                .get_or_insert_with(key, &mut || {
                    Ok(Some((size, Cow::Owned(vec![0u8; byte_count]))))
                })
                .expect("allocation should succeed")
                .expect("callback returns Some")
        };

        let keeper_key = make_key(1);
        let big_key_a = make_key(2);
        let big_key_b = make_key(3);

        let keeper_tile = insert(&keeper_key, small);
        let tile_a = insert(&big_key_a, big);
        assert_eq!(keeper_tile.texture_id, tile_a.texture_id);

        atlas.remove(&big_key_a);
        let tile_b = insert(&big_key_b, big);
        assert_eq!(tile_b.texture_id, keeper_tile.texture_id);
        Ok(())
    }

    #[test]
    fn reusing_an_atlas_texture_slot_changes_its_identity() -> anyhow::Result<()> {
        let (device, queue) = test_device_and_queue()?;
        let atlas = WgpuAtlas::new(device, queue, wgpu::TextureFormat::Bgra8Unorm);
        let size = Size {
            width: DevicePixels(1),
            height: DevicePixels(1),
        };
        let key = |image_id| {
            AtlasKey::Image(RenderImageParams {
                image_id: ImageId(image_id),
                frame_index: 0,
            })
        };
        let insert = |key: &AtlasKey| {
            atlas
                .get_or_insert_with(key, &mut || {
                    Ok(Some((size, Cow::Owned(vec![0, 0, 0, 255]))))
                })
                .expect("allocation should succeed")
                .expect("callback returns Some")
        };

        let first = insert(&key(1));
        let identity = atlas.get_texture_info(first.texture_id).identity;
        atlas.remove(&key(1));
        let second = insert(&key(2));

        assert_eq!(first.texture_id, second.texture_id);
        assert_ne!(atlas.get_texture_info(second.texture_id).identity, identity);
        Ok(())
    }

    #[test]
    fn swizzle_upload_data_preserves_bgra_uploads() {
        let input = vec![0x10, 0x20, 0x30, 0x40];
        assert_eq!(
            swizzle_upload_data(&input, wgpu::TextureFormat::Bgra8Unorm),
            input
        );
    }

    #[test]
    fn swizzle_upload_data_converts_bgra_to_rgba() {
        let input = vec![0x10, 0x20, 0x30, 0x40, 0xAA, 0xBB, 0xCC, 0xDD];
        assert_eq!(
            swizzle_upload_data(&input, wgpu::TextureFormat::Rgba8Unorm),
            vec![0x30, 0x20, 0x10, 0x40, 0xCC, 0xBB, 0xAA, 0xDD]
        );
    }
}
