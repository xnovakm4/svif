//! Metal device, pipelines, uploads and drawing of one picture into a texture.

use crate::develop::Kernels;
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_core_graphics::CGColorConversionInfo;
use objc2_foundation::NSString;
use objc2_metal::*;
use objc2_metal_performance_shaders::*;
use std::ptr::NonNull;
use std::sync::{Arc, OnceLock};
use svif_core::draw::{PixelRect, Resample, mapping, resample, visible_pixels};
use svif_core::geom::{Rect, Size};
use svif_core::orientation::Orientation;

pub type Device = ProtocolObject<dyn MTLDevice>;
pub type Texture = Retained<ProtocolObject<dyn MTLTexture>>;
pub type Buffer = Retained<ProtocolObject<dyn MTLBuffer>>;
type Pipeline = Retained<ProtocolObject<dyn MTLRenderPipelineState>>;
type Queue = Retained<ProtocolObject<dyn MTLCommandQueue>>;
type Commands = ProtocolObject<dyn MTLCommandBuffer>;

/// Larger textures abort the process.
pub const MAX_SIDE: usize = 16384;
pub const TARGET: MTLPixelFormat = MTLPixelFormat::BGRA8Unorm_sRGB;

/// Odd texture sizes make the generated mipmaps skip source columns, so sides are padded.
pub fn padded(n: usize) -> usize {
    n.next_multiple_of(16)
}

struct Pipelines {
    linear: Pipeline,
    nearest: Pipeline,
    bicubic: Pipeline,
    buffer: Pipeline,
    over: Pipeline,
    fill: Pipeline,
}

pub struct Gpu {
    pub device: Retained<Device>,
    /// Frames and uploads use separate queues, so that a large upload cannot delay a frame.
    frames: Queue,
    uploads: Queue,
    pipelines: OnceLock<Pipelines>,
    kernels: OnceLock<Kernels>,
}

/// Pixels ready for drawing, in Display P3 with the sRGB curve.
pub enum Content {
    /// sRGB view of a private, mipmapped texture.
    Texture(Texture),
    /// The image is larger than a texture may be: decoded pixels plus a reduced overview.
    Huge {
        pixels: Buffer,
        row: usize,
        overview: Texture,
        factor: usize,
    },
}

pub struct Picture {
    pub content: Content,
    /// Pixels in `content`, without padding, in the stored orientation.
    pub pixels: Size,
    /// Size of the original file, in the stored orientation.
    pub stored: Size,
    pub orientation: Orientation,
    pub bytes: u64,
    /// The last channel means nothing.
    pub opaque: bool,
}

// Metal resources may be used from any thread; the pixels are written before the picture is
// published and never again. Only retouching changes its own copy, see `retouch`.
unsafe impl Send for Picture {}
unsafe impl Sync for Picture {}

/// High quality version of the visible part, valid for exactly one placement.
pub struct Refined {
    pub texture: Texture,
    plan: Resample,
    image: Rect,
    orientation: Orientation,
    screen: Size,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct View {
    o: [f32; 2],
    dx: [f32; 2],
    dy: [f32; 2],
    size: [i32; 2],
    lod: f32,
    row: u32,
    taps: u32,
    pad: u32,
}

/// Everything needed for one frame.
pub struct Scene<'a> {
    pub picture: &'a Picture,
    /// Where the image goes, physical pixels, whole numbers.
    pub image: Rect,
    /// The part of it that remains after cropping, whole numbers as well.
    pub clip: Rect,
    pub orientation: Orientation,
    pub refined: Option<&'a Refined>,
    /// From this zoom up pixels are shown as squares.
    pub pixel_zoom: f64,
    /// The view is still moving; huge images then use fewer samples.
    pub moving: bool,
    /// What `clip` has where the image does not reach, in linear light.
    pub canvas: Option<[f32; 4]>,
    /// Drawn over the image, and where it goes.
    pub over: Option<(&'a Texture, Rect)>,
}

impl Gpu {
    pub fn new() -> Option<Arc<Gpu>> {
        let device = MTLCreateSystemDefaultDevice()?;
        let (frames, uploads) = (device.newCommandQueue()?, device.newCommandQueue()?);
        let gpu = Arc::new(Gpu {
            device,
            frames,
            uploads,
            pipelines: OnceLock::new(),
            kernels: OnceLock::new(),
        });
        // The first compilation after a change takes about a quarter of a second.
        let g = gpu.clone();
        std::thread::spawn(move || {
            g.pipelines();
            g.kernels();
        });
        Some(gpu)
    }

    fn pipelines(&self) -> &Pipelines {
        self.pipelines.get_or_init(|| {
            self.build()
                .expect("the embedded shader compiles, a test checks it")
        })
    }

    pub fn kernels(&self) -> &Kernels {
        self.kernels
            .get_or_init(|| Kernels::new(self).expect("the embedded shader compiles, a test checks it"))
    }

    fn build(&self) -> Result<Pipelines, String> {
        let src = NSString::from_str(include_str!("shader.metal"));
        let lib = self
            .device
            .newLibraryWithSource_options_error(&src, None)
            .map_err(|e| e.localizedDescription().to_string())?;
        let make = |name: &str| -> Result<Pipeline, String> {
            let d = MTLRenderPipelineDescriptor::new();
            d.setVertexFunction(lib.newFunctionWithName(&NSString::from_str("vs")).as_deref());
            d.setFragmentFunction(lib.newFunctionWithName(&NSString::from_str(name)).as_deref());
            let a = unsafe { d.colorAttachments().objectAtIndexedSubscript(0) };
            a.setPixelFormat(TARGET);
            if name == "fs_over" {
                a.setBlendingEnabled(true);
                a.setSourceRGBBlendFactor(MTLBlendFactor::One);
                a.setSourceAlphaBlendFactor(MTLBlendFactor::One);
                a.setDestinationRGBBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
                a.setDestinationAlphaBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
            }
            self.device
                .newRenderPipelineStateWithDescriptor_error(&d)
                .map_err(|e| e.localizedDescription().to_string())
        };
        Ok(Pipelines {
            linear: make("fs_linear")?,
            nearest: make("fs_nearest")?,
            bicubic: make("fs_bicubic")?,
            buffer: make("fs_buffer")?,
            over: make("fs_over")?,
            fill: make("fs_fill")?,
        })
    }

    pub fn buffer(&self, len: usize) -> Option<Buffer> {
        if len == 0 || len > self.device.maxBufferLength() {
            return None;
        }
        self.device
            .newBufferWithLength_options(len, MTLResourceOptions::StorageModeShared)
    }

    pub fn texture(
        &self,
        format: MTLPixelFormat,
        w: usize,
        h: usize,
        mips: bool,
        usage: MTLTextureUsage,
    ) -> Option<Texture> {
        if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
            return None;
        }
        let d = unsafe {
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                format, w, h, mips,
            )
        };
        d.setStorageMode(MTLStorageMode::Private);
        d.setUsage(usage);
        self.device.newTextureWithDescriptor(&d)
    }

    /// Runs GPU work on the upload queue and waits for it. Worker threads only.
    pub fn upload(&self, f: impl FnOnce(&Commands) -> Option<()>) -> Option<()> {
        let cb = self.uploads.commandBuffer()?;
        f(&cb)?;
        cb.commit();
        cb.waitUntilCompleted();
        cb.error().is_none().then_some(())
    }

    /// Turns decoded RGBA pixels (padded, `row` bytes per line) into a mipmapped texture.
    /// `convert` is the way from the image's colours to Display P3, None when they are equal.
    /// `straight`: alpha is not multiplied in yet.
    pub fn publish(
        &self,
        pixels: &Buffer,
        (w, h, row): (usize, usize, usize),
        convert: Option<&CGColorConversionInfo>,
        alpha: Alpha,
    ) -> Option<Texture> {
        let unorm = MTLPixelFormat::RGBA8Unorm;
        let usage =
            MTLTextureUsage::ShaderRead | MTLTextureUsage::ShaderWrite | MTLTextureUsage::PixelFormatView;
        let tex = self.texture(unorm, w, h, true, usage)?;
        // Averaging through this view happens in linear light.
        let view = tex.newTextureViewWithPixelFormat(MTLPixelFormat::RGBA8Unorm_sRGB)?;
        let plain = convert.is_none() && alpha != Alpha::Straight;
        self.upload(|cb| {
            if plain {
                let e = cb.blitCommandEncoder()?;
                unsafe {
                    e.copyFromBuffer_sourceOffset_sourceBytesPerRow_sourceBytesPerImage_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
                        pixels, 0, row, row * h, MTLSize { width: w, height: h, depth: 1 }, &tex, 0, 0, MTLOrigin { x: 0, y: 0, z: 0 },
                    )
                };
                e.endEncoding();
            } else {
                let d = unsafe {
                    MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(unorm, w, h, false)
                };
                d.setStorageMode(MTLStorageMode::Shared);
                d.setUsage(MTLTextureUsage::ShaderRead);
                let source = pixels.newTextureWithDescriptor_offset_bytesPerRow(&d, 0, row)?;
                let (from, to) = match alpha {
                    Alpha::Opaque => (MPSAlphaType::AlphaIsOne, MPSAlphaType::AlphaIsOne),
                    Alpha::Premultiplied => (MPSAlphaType::Premultiplied, MPSAlphaType::Premultiplied),
                    Alpha::Straight => (MPSAlphaType::NonPremultiplied, MPSAlphaType::Premultiplied),
                };
                unsafe {
                    let k = MPSImageConversion::initWithDevice_srcAlpha_destAlpha_backgroundColor_conversionInfo(
                        MPSImageConversion::alloc(), &self.device, from, to, std::ptr::null_mut(), convert,
                    );
                    k.encodeToCommandBuffer_sourceTexture_destinationTexture(cb, &source, &tex);
                }
            }
            let e = cb.blitCommandEncoder()?;
            e.generateMipmapsForTexture(&view);
            e.endEncoding();
            Some(())
        })?;
        Some(view)
    }

    /// Reduced version of an image that is too large for one texture.
    pub fn overview(&self, pixels: &Buffer, w: usize, h: usize, row: usize) -> Option<(Texture, usize)> {
        let factor = (2..).find(|k| padded(w.div_ceil(*k)).max(padded(h.div_ceil(*k))) <= MAX_SIDE)?;
        let (ow, oh) = (padded(w.div_ceil(factor)), padded(h.div_ceil(factor)));
        let usage = MTLTextureUsage::ShaderRead | MTLTextureUsage::RenderTarget;
        let tex = self.texture(TARGET, ow, oh, true, usage)?;
        let k = factor as f32;
        let view = View {
            o: [0.0; 2],
            dx: [k, 0.0],
            dy: [0.0, k],
            size: [w as i32, h as i32],
            lod: 0.0,
            row: (row / 4) as u32,
            taps: factor.min(16) as u32,
            pad: 0,
        };
        self.upload(|cb| {
            let pass = clear_pass(&tex);
            let e = cb.renderCommandEncoderWithDescriptor(&pass)?;
            e.setRenderPipelineState(&self.pipelines().buffer);
            set_view(&e, &view);
            unsafe { e.setFragmentBuffer_offset_atIndex(Some(pixels), 0, 1) };
            triangle(&e);
            e.endEncoding();
            let e = cb.blitCommandEncoder()?;
            e.generateMipmapsForTexture(&tex);
            e.endEncoding();
            Some(())
        })?;
        Some((tex, factor))
    }

    pub fn frame(&self) -> Option<Retained<Commands>> {
        self.frames.commandBuffer()
    }

    /// Draws a scene over black. `None` clears the target.
    pub fn draw(&self, cb: &Commands, target: &ProtocolObject<dyn MTLTexture>, scene: Option<&Scene>) {
        let screen = Size::new(target.width() as f64, target.height() as f64);
        let Some(e) = cb.renderCommandEncoderWithDescriptor(&clear_pass(target)) else {
            return;
        };
        // Inside the target by construction; a rectangle reaching out would be invalid.
        let only = |c: PixelRect| {
            e.setScissorRect(MTLScissorRect {
                x: c.x as usize,
                y: c.y as usize,
                width: c.w as usize,
                height: c.h as usize,
            })
        };
        let whole = scene.and_then(|s| visible_pixels(s.clip, screen));
        if let Some(s) = scene
            && let Some(color) = &s.canvas
            && let Some(c) = whole
        {
            only(c);
            e.setRenderPipelineState(&self.pipelines().fill);
            unsafe { e.setFragmentBytes_length_atIndex(NonNull::from(color).cast(), size_of_val(color), 0) };
            triangle(&e);
        }
        if let Some(s) = scene
            && let Some(v) = visible_pixels(s.image, screen)
            && let Some(c) = v.within(s.clip)
        {
            only(c);
            self.draw_picture(
                &e,
                s,
                screen,
                Rect::new(v.x as f64, v.y as f64, v.w as f64, v.h as f64),
            );
        }
        if let Some((t, r)) = scene.and_then(|s| s.over)
            && let Some(c) = whole
            // Whole pixels around, half covered ones at the border are drawn too.
            && let Some(c) = c.within(Rect::new(r.x.floor(), r.y.floor(), r.w.ceil() + 1.0, r.h.ceil() + 1.0))
        {
            only(c);
            let size = Size::new(t.width() as f64, t.height() as f64);
            e.setRenderPipelineState(&self.pipelines().over);
            set_view(&e, &view(r, Orientation::default(), size, 0));
            unsafe { e.setFragmentTexture_atIndex(Some(t), 0) };
            triangle(&e);
        }
        e.endEncoding();
    }

    fn draw_picture(
        &self,
        e: &ProtocolObject<dyn MTLRenderCommandEncoder>,
        s: &Scene,
        screen: Size,
        visible: Rect,
    ) {
        let p = self.pipelines();
        let refined = s
            .refined
            .filter(|r| r.image == s.image && r.orientation == s.orientation && r.screen == screen);
        if let Some(r) = refined {
            let size = Size::new(r.plan.width as f64, r.plan.height as f64);
            e.setRenderPipelineState(&p.nearest);
            set_view(e, &view(visible, s.orientation, size, 0));
            unsafe { e.setFragmentTexture_atIndex(Some(&r.texture), 0) };
            return triangle(e);
        }
        let texels = mapping(s.image, s.orientation, s.picture.pixels).scale;
        // Zoom against the original file, a reduced picture must not show its own pixels.
        let zoom = 1.0 / mapping(s.image, s.orientation, s.picture.stored).scale;
        match &s.picture.content {
            Content::Texture(t) => {
                let v = view(s.image, s.orientation, s.picture.pixels, 0);
                let pipeline = if texels > 1.001 {
                    &p.linear
                } else if texels > 0.999 || zoom >= s.pixel_zoom {
                    &p.nearest
                } else {
                    &p.bicubic
                };
                e.setRenderPipelineState(pipeline);
                set_view(e, &v);
                unsafe { e.setFragmentTexture_atIndex(Some(t), 0) };
            }
            Content::Huge { overview, factor, .. } if texels >= *factor as f64 => {
                let k = *factor as f64;
                let size = Size::new(s.picture.pixels.w / k, s.picture.pixels.h / k);
                e.setRenderPipelineState(&p.linear);
                set_view(e, &view(s.image, s.orientation, size, 0));
                unsafe { e.setFragmentTexture_atIndex(Some(overview), 0) };
            }
            Content::Huge { pixels, row, .. } => {
                let mut v = view(s.image, s.orientation, s.picture.pixels, row / 4);
                let n = texels.ceil().max(1.0) as u32;
                v.taps = if n > 1 && !s.moving {
                    (n * 2).min(8)
                } else {
                    n.min(8)
                };
                e.setRenderPipelineState(&p.buffer);
                set_view(e, &v);
                unsafe { e.setFragmentBuffer_offset_atIndex(Some(pixels), 0, 1) };
            }
        }
        triangle(e);
    }

    /// Resamples the visible part in full quality. None when there is nothing to gain.
    pub fn refine(
        &self,
        cb: &Commands,
        picture: &Picture,
        image: Rect,
        orientation: Orientation,
        screen: Size,
    ) -> Option<Refined> {
        let Content::Texture(source) = &picture.content else {
            return None;
        };
        let plan = resample(image, orientation, picture.pixels, screen)?;
        let usage = MTLTextureUsage::ShaderRead | MTLTextureUsage::ShaderWrite;
        let texture = self.texture(TARGET, plan.width, plan.height, false, usage)?;
        let t = MPSScaleTransform {
            scaleX: plan.scale[0],
            scaleY: plan.scale[1],
            translateX: plan.translate[0],
            translateY: plan.translate[1],
        };
        unsafe {
            let k = MPSImageLanczosScale::initWithDevice(MPSImageLanczosScale::alloc(), &self.device);
            // The default treats everything outside as black and darkens the border.
            k.setEdgeMode(MPSImageEdgeMode::Clamp);
            k.setScaleTransform(&t);
            k.encodeToCommandBuffer_sourceTexture_destinationTexture(cb, source, &texture);
        }
        Some(Refined {
            texture,
            plan,
            image,
            orientation,
            screen,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alpha {
    Opaque,
    Premultiplied,
    Straight,
}

fn view(image: Rect, orientation: Orientation, size: Size, row: usize) -> View {
    let m = mapping(image, orientation, size);
    let f = |v: [f64; 2]| [v[0] as f32, v[1] as f32];
    View {
        o: f(m.o),
        dx: f(m.dx),
        dy: f(m.dy),
        size: [size.w.ceil() as i32, size.h.ceil() as i32],
        // Half a level sharper than the exact value: closer to the resampled result.
        lod: (m.scale.log2() - 0.5).max(0.0) as f32,
        row: row as u32,
        taps: 1,
        pad: 0,
    }
}

fn clear_pass(target: &ProtocolObject<dyn MTLTexture>) -> Retained<MTLRenderPassDescriptor> {
    let pass = MTLRenderPassDescriptor::new();
    let a = unsafe { pass.colorAttachments().objectAtIndexedSubscript(0) };
    a.setTexture(Some(target));
    a.setLoadAction(MTLLoadAction::Clear);
    a.setClearColor(MTLClearColor {
        red: 0.0,
        green: 0.0,
        blue: 0.0,
        alpha: 1.0,
    });
    a.setStoreAction(MTLStoreAction::Store);
    pass
}

fn set_view(e: &ProtocolObject<dyn MTLRenderCommandEncoder>, v: &View) {
    unsafe { e.setFragmentBytes_length_atIndex(NonNull::from(v).cast(), size_of::<View>(), 0) };
}

pub fn set_bytes<T: Copy>(e: &ProtocolObject<dyn MTLComputeCommandEncoder>, v: &T) {
    unsafe { e.setBytes_length_atIndex(NonNull::from(v).cast(), size_of::<T>(), 0) };
}

pub fn compute(
    device: &Device,
    source: &str,
    name: &str,
) -> Result<Retained<ProtocolObject<dyn MTLComputePipelineState>>, String> {
    let text = |e: Retained<objc2_foundation::NSError>| e.localizedDescription().to_string();
    let lib = device
        .newLibraryWithSource_options_error(&NSString::from_str(source), None)
        .map_err(text)?;
    let f = lib.newFunctionWithName(&NSString::from_str(name)).ok_or(name)?;
    device.newComputePipelineStateWithFunction_error(&f).map_err(text)
}

fn triangle(e: &ProtocolObject<dyn MTLRenderCommandEncoder>) {
    unsafe { e.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::Triangle, 0, 3) };
}

/// Reads a drawn texture back. For tests.
#[cfg(test)]
pub fn read_back(gpu: &Gpu, t: &ProtocolObject<dyn MTLTexture>) -> Vec<[u8; 4]> {
    let (w, h) = (t.width(), t.height());
    let row = (w * 4).next_multiple_of(256);
    let b = gpu.buffer(row * h).unwrap();
    gpu.upload(|cb| {
        let e = cb.blitCommandEncoder()?;
        unsafe {
            e.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toBuffer_destinationOffset_destinationBytesPerRow_destinationBytesPerImage(
                t, 0, 0, MTLOrigin { x: 0, y: 0, z: 0 }, MTLSize { width: w, height: h, depth: 1 }, &b, 0, row, row * h,
            )
        };
        e.endEncoding();
        Some(())
    })
    .unwrap();
    let p = b.contents().as_ptr() as *const u8;
    (0..w * h)
        .map(|i| {
            let o = (i / w) * row + (i % w) * 4;
            let q = |k| unsafe { *p.add(o + k) };
            // The target is BGRA in memory.
            [q(2), q(1), q(0), q(3)]
        })
        .collect()
}
