use std::ptr::NonNull;

use neovim_gui_core::ui::Ui;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_core_foundation::CGSize;
use objc2_core_graphics::CGColor;
use objc2_foundation::NSString;
use objc2_metal::{
    MTLBlendFactor, MTLBuffer, MTLClearColor, MTLCommandBuffer, MTLCommandEncoder, MTLCommandQueue,
    MTLCreateSystemDefaultDevice, MTLDevice, MTLDrawable, MTLLibrary, MTLLoadAction,
    MTLPixelFormat, MTLPrimitiveType, MTLRenderCommandEncoder, MTLRenderPassDescriptor,
    MTLRenderPipelineDescriptor, MTLRenderPipelineState, MTLResourceOptions, MTLStoreAction,
};
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer, CATransaction};

use crate::atlas::{self, Atlas};
use crate::font::Font;
use crate::frame::{self, Instance};
use crate::preedit::{self, Anchor, Preedit};

const SHADER: &str = r#"
#include <metal_stdlib>
using namespace metal;

struct Instance {
	float4 rect;
	float4 atlas;
	float4 color;
	uint kind;
};

struct Uniforms {
	float2 viewport;
	float2 atlas;
};

struct Fragment {
	float4 position [[position]];
	float2 uv;
	float4 color;
	uint kind [[flat]];
};

vertex Fragment vertex_main(uint vertex_id [[vertex_id]], uint instance_id [[instance_id]],
		const device Instance *instances [[buffer(0)]], constant Uniforms &u [[buffer(1)]]) {
	Instance i = instances[instance_id];
	float2 corner = float2(vertex_id & 1, vertex_id >> 1);
	float2 pixel = i.rect.xy + corner * i.rect.zw;
	Fragment f;
	f.position = float4(pixel / u.viewport * float2(2, -2) + float2(-1, 1), 0, 1);
	f.uv = (i.atlas.xy + corner * i.atlas.zw) / u.atlas;
	f.color = i.color;
	f.kind = i.kind;
	return f;
}

fragment float4 fragment_main(Fragment f [[stage_in]], texture2d<float> atlas [[texture(0)]]) {
	constexpr sampler linear(filter::linear);
	if (f.kind == 0) {
		return f.color;
	}
	float4 texel = atlas.sample(linear, f.uv);
	return f.kind == 1 ? f.color * texel.a : texel;
}
"#;

/// The Metal objects that take time to make. The GPU thread makes them while nvim starts (R7.1).
pub struct Gpu {
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    pipeline: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
}

impl Gpu {
    pub fn new() -> Gpu {
        let device = MTLCreateSystemDefaultDevice().expect("the Mac has a Metal device");
        let queue = device
            .newCommandQueue()
            .expect("Metal makes a command queue");
        let library = device
            .newLibraryWithSource_options_error(&NSString::from_str(SHADER), None)
            .unwrap_or_else(|err| panic!("the shader compiles: {err}"));
        let function = |name: &str| library.newFunctionWithName(&NSString::from_str(name));
        let descriptor = MTLRenderPipelineDescriptor::new();
        descriptor.setVertexFunction(function("vertex_main").as_deref());
        descriptor.setFragmentFunction(function("fragment_main").as_deref());
        // SAFETY: a render pipeline has color attachment 0.
        let color = unsafe { descriptor.colorAttachments().objectAtIndexedSubscript(0) };
        color.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
        // The shader returns premultiplied colors.
        color.setBlendingEnabled(true);
        color.setSourceRGBBlendFactor(MTLBlendFactor::One);
        color.setSourceAlphaBlendFactor(MTLBlendFactor::One);
        color.setDestinationRGBBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
        color.setDestinationAlphaBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
        let pipeline = device
            .newRenderPipelineStateWithDescriptor_error(&descriptor)
            .unwrap_or_else(|err| panic!("the pipeline builds: {err}"));
        Gpu {
            device,
            queue,
            pipeline,
        }
    }
}

pub struct Renderer {
    gpu: Gpu,
    layer: Retained<CAMetalLayer>,
    atlas: Atlas,
    /// The instances of the last frame built from a flush, and what the preedit takes from it.
    /// None from a change of font or scale until the next frame, because the atlas has changed.
    frame: Option<(Vec<Instance>, Anchor)>,
    /// The default background, which fills the frame and the layer outside it (R4.6).
    background: u32,
    /// The last frame's commands, which must finish before the atlas reuses its pixels.
    last: Option<Retained<ProtocolObject<dyn MTLCommandBuffer>>>,
}

impl Renderer {
    pub fn new(gpu: Gpu, layer: Retained<CAMetalLayer>, font: &Font, scale: f64) -> Renderer {
        layer.setDevice(Some(&gpu.device));
        layer.setContentsScale(scale);
        let atlas = Atlas::new(&gpu.device, font, scale);
        Renderer {
            gpu,
            layer,
            atlas,
            frame: None,
            background: 0,
            last: None,
        }
    }

    /// Rasterizes glyphs for the new font from the next frame on (R5.3).
    pub fn set_font(&mut self, font: &Font) {
        self.wait();
        let scale = self.atlas.scale();
        self.atlas.reset(font, scale);
        self.frame = None;
    }

    /// Returns false when `scale` is the one in use already (R5.6).
    pub fn set_scale(&mut self, font: &Font, scale: f64) -> bool {
        if scale == self.atlas.scale() {
            return false;
        }
        self.wait();
        self.layer.setContentsScale(scale);
        self.atlas.reset(font, scale);
        self.frame = None;
        true
    }

    /// Builds a frame from the flushed `ui` and shows it with `preedit` on top. If the atlas is
    /// full afterwards, both are built again on a cleared one (spec.md 「atlas」).
    pub fn draw(&mut self, ui: &Ui, preedit: Option<&Preedit>) {
        let background = ui.default_colors().1;
        if background != self.background || self.last.is_none() {
            self.background = background;
            let [r, g, b, _] = frame::rgba(background).map(f64::from);
            self.layer
                .setBackgroundColor(Some(&CGColor::new_srgb(r, g, b, 1.0)));
        }
        let metrics = self.atlas.metrics;
        let anchor = Anchor::of(ui);
        let mut instances = frame::build(ui, &metrics, &mut self.atlas);
        let mut overlay = self.overlay(preedit, &anchor);
        if self.atlas.full() {
            self.wait();
            self.atlas.clear();
            instances = frame::build(ui, &metrics, &mut self.atlas);
            overlay = self.overlay(preedit, &anchor);
        }
        self.frame = Some((instances, anchor));
        self.present(&overlay);
    }

    /// The cursor's cell in the last frame, where the preedit starts.
    pub fn preedit_start(&self) -> Option<(u16, u16)> {
        self.frame.as_ref().map(|(_, anchor)| anchor.cursor)
    }

    /// Shows the last frame again with `preedit` on top. If the atlas is full afterwards, the frame
    /// is built again from `ui`. The caller passes None for a Ui that may be in the middle of a
    /// batch, and then the preedit goes without the glyphs that found no room (R2.2).
    pub fn show(&mut self, preedit: Option<&Preedit>, ui: Option<&Ui>) {
        let Some(&(_, anchor)) = self.frame.as_ref() else {
            return;
        };
        let overlay = self.overlay(preedit, &anchor);
        match ui {
            Some(ui) if self.atlas.full() => self.draw(ui, preedit),
            _ => self.present(&overlay),
        }
    }

    fn overlay(&mut self, preedit: Option<&Preedit>, anchor: &Anchor) -> Vec<Instance> {
        let metrics = self.atlas.metrics;
        preedit.map_or_else(Vec::new, |preedit| {
            preedit::overlay(preedit, anchor, &metrics, &mut self.atlas)
        })
    }

    fn present(&mut self, overlay: &[Instance]) {
        let bounds = self.layer.bounds().size;
        let scale = self.atlas.scale();
        let size = CGSize::new(
            (bounds.width * scale).round(),
            (bounds.height * scale).round(),
        );
        if size.width < 1.0 || size.height < 1.0 {
            return;
        }
        if self.layer.drawableSize() != size {
            self.layer.setDrawableSize(size);
        }
        let Some(drawable) = self.layer.nextDrawable() else {
            return;
        };
        let pass = MTLRenderPassDescriptor::new();
        // SAFETY: a render pass has color attachment 0.
        let color = unsafe { pass.colorAttachments().objectAtIndexedSubscript(0) };
        color.setTexture(Some(&drawable.texture()));
        color.setLoadAction(MTLLoadAction::Clear);
        color.setStoreAction(MTLStoreAction::Store);
        let [red, green, blue, alpha] = frame::rgba(self.background).map(f64::from);
        color.setClearColor(MTLClearColor {
            red,
            green,
            blue,
            alpha,
        });
        let commands = self
            .gpu
            .queue
            .commandBuffer()
            .expect("Metal makes a command buffer");
        let encoder = commands
            .renderCommandEncoderWithDescriptor(&pass)
            .expect("Metal makes a render encoder");
        let frame = self
            .frame
            .as_ref()
            .map_or(&[][..], |(instances, _)| instances);
        let count = frame.len() + overlay.len();
        if count > 0 {
            let length = count * size_of::<Instance>();
            let buffer = self
                .gpu
                .device
                .newBufferWithLength_options(length, MTLResourceOptions::StorageModeShared)
                .expect("Metal makes the instance buffer");
            // SAFETY: the buffer holds `count` instances, and Instance is plain data.
            unsafe {
                let instances = buffer.contents().cast::<Instance>().as_ptr();
                instances.copy_from_nonoverlapping(frame.as_ptr(), frame.len());
                instances
                    .add(frame.len())
                    .copy_from_nonoverlapping(overlay.as_ptr(), overlay.len());
            }
            let atlas = atlas::SIZE as f32;
            let uniforms = [size.width as f32, size.height as f32, atlas, atlas];
            encoder.setRenderPipelineState(&self.gpu.pipeline);
            // SAFETY: the buffer and the uniforms match the shader's arguments, and the shader
            // reads `count` instances.
            unsafe {
                encoder.setVertexBuffer_offset_atIndex(Some(&buffer), 0, 0);
                encoder.setVertexBytes_length_atIndex(
                    NonNull::from(&uniforms).cast(),
                    size_of_val(&uniforms),
                    1,
                );
                encoder.setFragmentTexture_atIndex(Some(self.atlas.texture()), 0);
                encoder.drawPrimitives_vertexStart_vertexCount_instanceCount(
                    MTLPrimitiveType::TriangleStrip,
                    0,
                    4,
                    count,
                );
            }
        }
        encoder.endEncoding();
        commands.commit();
        // The layer presents with the Core Animation transaction, so the first frame is in place
        // before the window appears. A transaction shows only the first drawable presented in it,
        // so each frame commits its own (D19).
        commands.waitUntilScheduled();
        drawable.present();
        CATransaction::flush();
        self.last = Some(commands);
    }

    fn wait(&self) {
        if let Some(commands) = &self.last {
            commands.waitUntilCompleted();
        }
    }
}

#[cfg(test)]
mod tests {
    use neovim_gui_core::rpc::{Message, Value};

    use super::*;
    use crate::frame::Glyphs;

    /// A flushed grid 100 columns wide, with the cursor at the top left.
    fn ui() -> Ui {
        let event = |name: &str, args: &[i64]| {
            let args = args.iter().map(|&n| Value::Int(n)).collect();
            Value::Array(vec![Value::Str(name.to_owned()), Value::Array(args)])
        };
        let mut ui = Ui::new();
        ui.handle(&Message::Notification {
            method: "redraw".to_owned(),
            params: vec![
                event("grid_resize", &[1, 100, 2]),
                event("grid_cursor_goto", &[1, 0, 0]),
                event("flush", &[]),
            ],
        });
        ui
    }

    #[test]
    fn a_preedit_that_fills_the_atlas_is_drawn_whole() {
        // At 200 points and scale 1, the atlas holds 123 kanji, so the fourth of these preedits of
        // 40 new kanji fills it. The layer has no size, so nothing reaches the screen.
        let font = Font::load("Menlo:h200", 0);
        let mut renderer = Renderer::new(Gpu::new(), CAMetalLayer::new(), &font, 1.0);
        let ui = ui();
        renderer.draw(&ui, None);
        let kanji: Vec<String> = ('\u{4E00}'..).take(240).map(String::from).collect();
        for text in kanji.chunks(40) {
            let preedit = Preedit {
                text: text.concat(),
                cursor_utf16: 0,
            };
            renderer.show(Some(&preedit), Some(&ui));
        }
        assert!(!renderer.atlas.full());
        let last = &kanji[200..];
        assert!(
            last.iter()
                .all(|k| renderer.atlas.glyph(k, false, false).is_some()),
            "the last preedit's kanji are all in the atlas"
        );
    }
}
