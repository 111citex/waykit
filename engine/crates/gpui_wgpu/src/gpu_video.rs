//! Video pictures drawn straight from a hardware decoder's memory. Each picture's planes
//! (DMA-BUF) are imported as Vulkan images wrapped as wgpu textures, and converted from YUV into
//! the video's own texture on the GPU, so the picture never comes back through the CPU. From
//! there it's drawn like any other video frame, with rounded corners and clipping.
//!
//! The import, and the colour conversion, are adapted from the zero-copy video drawing written
//! for rustcord's copy of gpui-fast.

use gpui::{FOURCC_NV12, FOURCC_P010, GpuVideoFrame};
use std::{collections::VecDeque, sync::Arc};

/// How many converted pictures are kept alive after they're converted: the GPU may still be
/// reading the last few when the next is converted, and the decoder mustn't write over them.
const KEEP: usize = 4;

/// The device extensions an import needs, besides what Vulkan 1.1 has already.
pub(crate) fn extensions() -> [&'static std::ffi::CStr; 3] {
    [
        ash::khr::external_memory_fd::NAME,
        ash::ext::external_memory_dma_buf::NAME,
        ash::ext::image_drm_format_modifier::NAME,
    ]
}

/// The device, opened with the import extensions on, when it's Vulkan and has them all. `None`
/// otherwise, or when `WAYKIT_NO_ZERO_COPY` is set, and video frames are then copied.
pub(crate) fn open_with_import(
    adapter: &wgpu::Adapter,
    descriptor: &wgpu::DeviceDescriptor<'_>,
) -> Option<(wgpu::Device, wgpu::Queue)> {
    use wgpu::hal::api::Vulkan;
    if std::env::var_os("WAYKIT_NO_ZERO_COPY").is_some() {
        log::info!("video: frames are copied (WAYKIT_NO_ZERO_COPY is set)");
        return None;
    }
    let extensions = extensions();
    let open = {
        let hal = unsafe { adapter.as_hal::<Vulkan>() }?;
        if !extensions
            .iter()
            .all(|name| hal.physical_device_capabilities().supports_extension(name))
        {
            log::info!("video: frames are copied (this GPU can't import DMA-BUF)");
            return None;
        }
        let callback: Box<wgpu::hal::vulkan::CreateDeviceCallback<'_>> =
            Box::new(move |args| {
                for name in extensions {
                    if !args.extensions.contains(&name) {
                        args.extensions.push(name);
                    }
                }
            });
        unsafe {
            hal.open_with_callback(
                descriptor.required_features,
                &descriptor.required_limits,
                &descriptor.memory_hints,
                Some(callback),
            )
        }
        .ok()?
    };
    let opened = unsafe { adapter.create_device_from_hal::<Vulkan>(open, descriptor) }.ok()?;
    gpui::set_gpu_video_frames_supported(true);
    log::info!("video: frames are drawn from the decoder's memory, without copies");
    Some(opened)
}

/// A picture converted lately, kept until the GPU is surely done with it.
struct Kept {
    _planes: (wgpu::Texture, wgpu::Texture),
    _frame: Arc<GpuVideoFrame>,
}

/// Converts decoders' pictures into video textures, on one device.
pub(crate) struct GpuVideoConverter {
    device: Arc<wgpu::Device>,
    layout: wgpu::BindGroupLayout,
    shader: wgpu::ShaderModule,
    sampler: wgpu::Sampler,
    /// One for each texture format converted into.
    pipelines: Vec<(wgpu::TextureFormat, wgpu::RenderPipeline)>,
    kept: VecDeque<Kept>,
    failed: bool,
}

/// What the shader reads for a picture: x is 1 for BT.709 (else BT.601), y is 1 for the full
/// range (else limited).
#[derive(Clone, Copy)]
struct Params {
    color: [f32; 4],
}

const SHADER: &str = r#"
struct Params { color: vec4<f32> }

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var t_y: texture_2d<f32>;
@group(0) @binding(2) var t_cb_cr: texture_2d<f32>;
@group(0) @binding(3) var s: sampler;

struct Varying {
    @builtin(position) position: vec4<f32>,
    @location(0) at: vec2<f32>,
}

// One triangle over the whole target.
@vertex
fn vs(@builtin(vertex_index) index: u32) -> Varying {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: Varying;
    out.position = vec4<f32>(corner.x * 2.0 - 1.0, 1.0 - corner.y * 2.0, 0.0, 1.0);
    out.at = corner;
    return out;
}

@fragment
fn fs(input: Varying) -> @location(0) vec4<f32> {
    var y = textureSampleLevel(t_y, s, input.at, 0.0).r;
    var cb_cr = textureSampleLevel(t_cb_cr, s, input.at, 0.0).rg - vec2<f32>(0.5);
    // Decoders mostly hand out the limited range: 16 to 235 for luma, 16 to 240 for chroma.
    if (params.color.y < 0.5) {
        y = (y - 16.0 / 255.0) * (255.0 / 219.0);
        cb_cr = cb_cr * (255.0 / 224.0);
    }
    var rgb: vec3<f32>;
    if (params.color.x > 0.5) {
        rgb = vec3<f32>(y + 1.5748 * cb_cr.y, y - 0.1873 * cb_cr.x - 0.4681 * cb_cr.y, y + 1.8556 * cb_cr.x);
    } else {
        rgb = vec3<f32>(y + 1.4020 * cb_cr.y, y - 0.3441 * cb_cr.x - 0.7141 * cb_cr.y, y + 1.7720 * cb_cr.x);
    }
    return vec4<f32>(saturate(rgb), 1.0);
}
"#;

impl GpuVideoConverter {
    pub(crate) fn new(device: Arc<wgpu::Device>) -> Self {
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gpu_video"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture(1),
                texture(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gpu_video"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("gpu_video"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            device,
            layout,
            shader,
            sampler,
            pipelines: Vec::new(),
            kept: VecDeque::new(),
            failed: false,
        }
    }

    fn pipeline(&mut self, format: wgpu::TextureFormat) -> &wgpu::RenderPipeline {
        if let Some(at) = self.pipelines.iter().position(|(f, _)| *f == format) {
            return &self.pipelines[at].1;
        }
        let layout = self
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("gpu_video"),
                bind_group_layouts: &[Some(&self.layout)],
                immediate_size: 0,
            });
        let pipeline = self
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("gpu_video"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &self.shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.shader,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            });
        self.pipelines.push((format, pipeline));
        &self.pipelines.last().expect("just pushed").1
    }

    /// Converts `frame` into `target`, which it fills. `false` if it couldn't be imported: then
    /// players are told to hand out pixels again.
    pub(crate) fn convert(
        &mut self,
        queue: &wgpu::Queue,
        frame: &Arc<GpuVideoFrame>,
        target: &wgpu::Texture,
    ) -> bool {
        if self.failed {
            return false;
        }
        let Some((y, uv)) = import(&self.device, frame) else {
            log::warn!("video: a frame couldn't be imported from the decoder; copying from now on");
            self.failed = true;
            gpui::set_gpu_video_frames_supported(false);
            return false;
        };
        let params = Params {
            color: [
                f32::from(u8::from(frame.bt709)),
                f32::from(u8::from(frame.full_range)),
                0.,
                0.,
            ],
        };
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gpu_video"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bytes: Vec<u8> = params.color.iter().flat_map(|v| v.to_le_bytes()).collect();
        queue.write_buffer(&buffer, 0, &bytes);
        let (y_view, uv_view) = (
            y.create_view(&Default::default()),
            uv.create_view(&Default::default()),
        );
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gpu_video"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&y_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&uv_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        let target_view = target.create_view(&Default::default());
        let pipeline = self.pipeline(target.format()).clone();
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("gpu_video"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("gpu_video"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        queue.submit([encoder.finish()]);
        self.kept.push_back(Kept {
            _planes: (y, uv),
            _frame: frame.clone(),
        });
        while self.kept.len() > KEEP {
            self.kept.pop_front();
        }
        true
    }
}

/// The picture's luma and chroma planes, as textures over its own memory.
fn import(device: &wgpu::Device, frame: &GpuVideoFrame) -> Option<(wgpu::Texture, wgpu::Texture)> {
    use ash::vk;
    let ten = frame.drm_format == FOURCC_P010;
    if !(frame.drm_format == FOURCC_NV12 || ten) || frame.planes.len() < 2 {
        return None;
    }
    if ten
        && !device
            .features()
            .contains(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM)
    {
        return None;
    }
    let (luma, chroma) = if ten {
        (
            (vk::Format::R16_UNORM, wgpu::TextureFormat::R16Unorm),
            (vk::Format::R16G16_UNORM, wgpu::TextureFormat::Rg16Unorm),
        )
    } else {
        (
            (vk::Format::R8_UNORM, wgpu::TextureFormat::R8Unorm),
            (vk::Format::R8G8_UNORM, wgpu::TextureFormat::Rg8Unorm),
        )
    };
    let (w, h) = (frame.width, frame.height);
    let y = unsafe { import_plane(device, frame, 0, w, h, luma) }?;
    let uv = unsafe { import_plane(device, frame, 1, w.div_ceil(2), h.div_ceil(2), chroma) }?;
    Some((y, uv))
}

unsafe fn import_plane(
    device: &wgpu::Device,
    frame: &GpuVideoFrame,
    plane: usize,
    width: u32,
    height: u32,
    (vk_format, format): (ash::vk::Format, wgpu::TextureFormat),
) -> Option<wgpu::Texture> {
    use ash::vk;
    use std::os::fd::{AsRawFd, IntoRawFd};
    use wgpu::hal::api::Vulkan;

    let (object, offset, pitch) = *frame.planes.get(plane)?;
    let (fd, _size, modifier) = frame.objects.get(object)?;
    let hal = unsafe { device.as_hal::<Vulkan>() }?;
    let raw = hal.raw_device().clone();
    let instance = hal.shared_instance().raw_instance();
    let fd_ext = ash::khr::external_memory_fd::Device::new(instance, &raw);

    let layout = [vk::SubresourceLayout {
        offset,
        size: 0,
        row_pitch: pitch,
        array_pitch: 0,
        depth_pitch: 0,
    }];
    let mut drm = vk::ImageDrmFormatModifierExplicitCreateInfoEXT::default()
        .drm_format_modifier(*modifier)
        .plane_layouts(&layout);
    let mut external = vk::ExternalMemoryImageCreateInfo::default()
        .handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
    let info = vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(vk_format)
        .extent(vk::Extent3D {
            width,
            height,
            depth: 1,
        })
        .mip_levels(1)
        .array_layers(1)
        .samples(vk::SampleCountFlags::TYPE_1)
        .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
        .usage(vk::ImageUsageFlags::SAMPLED)
        .sharing_mode(vk::SharingMode::EXCLUSIVE)
        .initial_layout(vk::ImageLayout::UNDEFINED)
        .push_next(&mut external)
        .push_next(&mut drm);
    let image = unsafe { raw.create_image(&info, None) }.ok()?;
    let fail = |raw: &ash::Device| unsafe { raw.destroy_image(image, None) };

    let needs = unsafe { raw.get_image_memory_requirements(image) };
    let mut fd_props = vk::MemoryFdPropertiesKHR::default();
    if unsafe {
        fd_ext.get_memory_fd_properties(
            vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT,
            fd.as_raw_fd(),
            &mut fd_props,
        )
    }
    .is_err()
    {
        fail(&raw);
        return None;
    }
    let types = needs.memory_type_bits & fd_props.memory_type_bits;
    if types == 0 {
        fail(&raw);
        return None;
    }
    let Ok(dup) = fd.try_clone() else {
        fail(&raw);
        return None;
    };
    let dup = dup.into_raw_fd();
    let mut import = vk::ImportMemoryFdInfoKHR::default()
        .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT)
        .fd(dup);
    let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
    let alloc = vk::MemoryAllocateInfo::default()
        .allocation_size(needs.size)
        .memory_type_index(types.trailing_zeros())
        .push_next(&mut import)
        .push_next(&mut dedicated);
    let memory = match unsafe { raw.allocate_memory(&alloc, None) } {
        Ok(memory) => memory,
        Err(_) => {
            // Not taken over, so it's still ours to close.
            drop(unsafe { <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(dup) });
            fail(&raw);
            return None;
        }
    };
    if unsafe { raw.bind_image_memory(image, memory, 0) }.is_err() {
        unsafe {
            raw.free_memory(memory, None);
            raw.destroy_image(image, None);
        }
        return None;
    }

    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let freed = raw.clone();
    let hal_texture = unsafe {
        hal.texture_from_raw(
            image,
            &wgpu::hal::TextureDescriptor {
                label: Some("gpu_video_plane"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUses::RESOURCE,
                memory_flags: wgpu::hal::MemoryFlags::empty(),
                view_formats: Vec::new(),
            },
            Some(Box::new(move || {
                freed.destroy_image(image, None);
                freed.free_memory(memory, None);
            })),
            wgpu::hal::vulkan::TextureMemory::External,
        )
    };
    drop(hal);
    Some(unsafe {
        device.create_texture_from_hal::<Vulkan>(
            hal_texture,
            &wgpu::TextureDescriptor {
                label: Some("gpu_video_plane"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
        )
    })
}

