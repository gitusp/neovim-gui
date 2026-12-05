use std::collections::HashMap;
use std::ptr::NonNull;

use neovim_gui_core::scale;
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
    MTLTexture,
};
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer, CATransaction};

use crate::atlas::{self, Atlas};
use crate::font::Font;
use crate::frame::{self, Frame, Instance, Kind};
use crate::image::Images;
use crate::preedit::{self, Anchor, Preedit};

const SHADER: &str = r#"
#include <metal_stdlib>
using namespace metal;

struct Instance {
	float4 rect;
	float4 atlas;
	float4 color;
	uint kind;
	uint image;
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
	f.uv = i.atlas.xy + corner * i.atlas.zw;
	if (i.kind != 3) {
		f.uv /= u.atlas;
	}
	f.color = i.color;
	f.kind = i.kind;
	return f;
}

fragment float4 fragment_main(Fragment f [[stage_in]], texture2d<float> atlas [[texture(0)]],
		texture2d<float> image [[texture(1)]]) {
	constexpr sampler linear(filter::linear);
	constexpr sampler mipmapped(mag_filter::linear, min_filter::linear, mip_filter::linear,
		address::clamp_to_edge);
	// Derivatives are defined only where every fragment takes the same path.
	float2 dx = dfdx(f.uv);
	float2 dy = dfdy(f.uv);
	if (f.kind == 0) {
		return f.color;
	}
	if (f.kind == 3) {
		return image.sample(mipmapped, f.uv, gradient2d(dx, dy));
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

type Textures = HashMap<u32, Retained<ProtocolObject<dyn MTLTexture>>>;

/// A frame built from a flush, what the preedit takes from it, and the textures that it draws
/// from. An image that is unloaded after the frame stays until the next frame (spec.md 「読み込み」).
struct Built {
    frame: Frame,
    anchor: Anchor,
    textures: Textures,
}

pub struct Renderer {
    gpu: Gpu,
    layer: Retained<CAMetalLayer>,
    atlas: Atlas,
    /// The last frame built from a flush. None from a change of font or scale until the next
    /// frame, because the atlas has changed.
    frame: Option<Built>,
    /// The default background, which fills the frame and the layer outside it (R4.6).
    background: u32,
    /// The last frame's commands, which must finish before the atlas reuses its pixels.
    last: Option<Retained<ProtocolObject<dyn MTLCommandBuffer>>>,
}

impl Renderer {
    pub fn new(gpu: Gpu, layer: Retained<CAMetalLayer>, font: &Font, scale: f64) -> Renderer {
        layer.setDevice(Some(&gpu.device));
        layer.setContentsScale(scale);
        // `background` starts as black, so the layer does too.
        layer.setBackgroundColor(Some(&CGColor::new_srgb(0.0, 0.0, 0.0, 1.0)));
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
        self.atlas = Atlas::new(&self.gpu.device, font, self.atlas.scale());
        self.frame = None;
    }

    /// Returns false when `scale` is the one in use already (R5.6).
    pub fn set_scale(&mut self, scale: f64) -> bool {
        if scale == self.atlas.scale() {
            return false;
        }
        self.layer.setContentsScale(scale);
        self.atlas = Atlas::new(&self.gpu.device, self.atlas.font(), scale);
        self.frame = None;
        true
    }

    /// Builds a frame from the flushed `ui` and the `images` it shows, and shows it with `preedit`
    /// on top. If the grid fills the atlas, the grid is built again on a cleared one before the
    /// preedit (spec.md 「atlas」).
    pub fn draw(&mut self, ui: &Ui, images: &Images, preedit: Option<&Preedit>) {
        let background = ui.default_colors().1;
        if background != self.background {
            self.background = background;
            let [r, g, b, _] = frame::rgba(background).map(f64::from);
            self.layer
                .setBackgroundColor(Some(&CGColor::new_srgb(r, g, b, 1.0)));
        }
        let metrics = self.atlas.metrics;
        let layout = scale::layout(ui, metrics.cell.0);
        let scale = self.atlas.scale();
        let natural = |id| {
            let (width, height) = images.get(id)?.natural;
            Some((width * scale, height * scale))
        };
        let mut frame = frame::build(ui, &layout, &metrics, &mut self.atlas, natural);
        if self.atlas.full() {
            if let Some(commands) = &self.last {
                commands.waitUntilCompleted();
            }
            self.atlas.clear();
            frame = frame::build(ui, &layout, &metrics, &mut self.atlas, natural);
        }
        let textures = frame.shown(None)[0]
            .iter()
            .filter(|instance| instance.kind == Kind::Image)
            .map(|piece| {
                let image = images.get(piece.image as u16);
                let image = image.expect("the GUI holds the image of each piece");
                (piece.image, image.texture.clone())
            })
            .collect();
        self.frame = Some(Built {
            frame,
            anchor: Anchor::of(ui, &layout),
            textures,
        });
        self.show(preedit, Some((ui, images)));
    }

    /// The rect in pixels that firstRectForCharacterRange reports over the last frame (spec.md
    /// 「NSTextInputClient」).
    pub fn preedit_rect(&self, preedit: Option<&Preedit>) -> Option<[f32; 4]> {
        let metrics = &self.atlas.metrics;
        self.frame
            .as_ref()
            .map(|built| preedit::rect(preedit, &built.anchor, metrics))
    }

    /// Shows the last frame again with `preedit` on top. If the preedit fills the atlas, the frame
    /// is built from `flushed`, the Ui and its images, on a new atlas, which takes over only if it
    /// holds every glyph. The caller passes None for a Ui that may be in the middle of a batch
    /// (R2.2). Otherwise the preedit goes without the glyphs that found no room, and the grid
    /// keeps its own (spec.md 「atlas」).
    pub fn show(&mut self, preedit: Option<&Preedit>, flushed: Option<(&Ui, &Images)>) {
        let Some(anchor) = self.frame.as_ref().map(|built| built.anchor) else {
            return;
        };
        let metrics = self.atlas.metrics;
        let was_full = self.atlas.full();
        let overlay =
            preedit.map(|preedit| preedit::overlay(preedit, &anchor, &metrics, &mut self.atlas));
        if !was_full
            && self.atlas.full()
            && let (Some((ui, images)), Some(preedit)) = (flushed, preedit)
            && let Some(atlas) = self.atlas_for(ui, preedit)
        {
            // The new atlas holds every glyph, so draw finds them all and shows the frame.
            self.atlas = atlas;
            self.draw(ui, images, Some(preedit));
        } else {
            self.present(overlay.as_deref());
        }
    }

    /// A new atlas that holds every glyph of the frame built from `ui` with `preedit` on top, or
    /// None if the frame fills it too. The last frame's atlas stays as it is.
    fn atlas_for(&self, ui: &Ui, preedit: &Preedit) -> Option<Atlas> {
        let mut atlas = Atlas::new(&self.gpu.device, self.atlas.font(), self.atlas.scale());
        let metrics = atlas.metrics;
        let layout = scale::layout(ui, metrics.cell.0);
        frame::build(ui, &layout, &metrics, &mut atlas, |_| None);
        preedit::overlay(preedit, &Anchor::of(ui, &layout), &metrics, &mut atlas);
        (!atlas.full()).then_some(atlas)
    }

    fn present(&mut self, overlay: Option<&[Instance]>) {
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
        let built = self.frame.as_ref().expect("show presents a built frame");
        let parts = built.frame.shown(overlay);
        let count: usize = parts.iter().map(|part| part.len()).sum();
        if count > 0 {
            let length = count * size_of::<Instance>();
            let buffer = self
                .gpu
                .device
                .newBufferWithLength_options(length, MTLResourceOptions::StorageModeShared)
                .expect("Metal makes the instance buffer");
            // SAFETY: the buffer holds `count` instances, the parts' lengths add up to `count`,
            // and Instance is plain data.
            unsafe {
                let mut instances = buffer.contents().cast::<Instance>().as_ptr();
                for part in parts {
                    instances.copy_from_nonoverlapping(part.as_ptr(), part.len());
                    instances = instances.add(part.len());
                }
            }
            let atlas = atlas::SIZE as f32;
            let uniforms = [size.width as f32, size.height as f32, atlas, atlas];
            encoder.setRenderPipelineState(&self.gpu.pipeline);
            // SAFETY: the buffer and the uniforms match the shader's arguments.
            unsafe {
                encoder.setVertexBuffer_offset_atIndex(Some(&buffer), 0, 0);
                encoder.setVertexBytes_length_atIndex(
                    NonNull::from(&uniforms).cast(),
                    size_of_val(&uniforms),
                    1,
                );
                encoder.setFragmentTexture_atIndex(Some(self.atlas.texture()), 0);
            }
            for draw in frame::draws(parts.into_iter().flatten()) {
                let texture = match draw.texture {
                    frame::Texture::Image(id) => &built.textures[&id],
                    frame::Texture::Atlas => self.atlas.texture(),
                };
                let range = draw.instances;
                // SAFETY: the range lies inside the `count` instances of the buffer.
                unsafe {
                    encoder.setFragmentTexture_atIndex(Some(texture), 1);
                    encoder.drawPrimitives_vertexStart_vertexCount_instanceCount_baseInstance(
                        MTLPrimitiveType::TriangleStrip,
                        0,
                        4,
                        range.len(),
                        range.start,
                    );
                }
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
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::mpsc;
    use std::time::Duration;

    use neovim_gui_core::image::Notification;
    use neovim_gui_core::rpc::{self, Decoder, Value};
    use objc2_core_foundation::{CGPoint, CGRect};
    use objc2_metal::MTLResource;

    use super::*;
    use crate::frame::{Glyphs, Kind};
    use crate::image::tests::{dir, red_png};
    use crate::image::{self, Images};

    /// Hands `ui` a redraw notification with `params`.
    fn redraw(ui: &mut Ui, params: Vec<Value>) {
        let redraw = Value::Str("redraw".to_owned());
        let msg = Value::Array(vec![Value::Int(2), redraw, Value::Array(params)]);
        let mut decoder = Decoder::new();
        decoder.push(&rpc::encode_value(&msg));
        for msg in decoder.messages() {
            ui.handle(&msg);
        }
    }

    /// A flushed grid 100 columns wide and 3 rows high, with `texts` one per cell from the top
    /// left, and the cursor there.
    fn ui(texts: &[String]) -> Ui {
        let int = |n: usize| Value::Int(n as i64);
        let event = |name: &str, args: Vec<Value>| {
            Value::Array(vec![Value::Str(name.to_owned()), Value::Array(args)])
        };
        let mut params = vec![event("grid_resize", vec![int(1), int(100), int(3)])];
        for (row, texts) in texts.chunks(100).enumerate() {
            let cells = texts
                .iter()
                .map(|text| Value::Array(vec![Value::Str(text.clone())]))
                .collect();
            params.push(event(
                "grid_line",
                vec![int(1), int(row), int(0), Value::Array(cells)],
            ));
        }
        params.push(event("grid_cursor_goto", vec![int(1), int(0), int(0)]));
        params.push(event("flush", vec![]));
        let mut ui = Ui::new();
        redraw(&mut ui, params);
        ui
    }

    fn no_images() -> Images {
        Images::new(image::spawn(|_| {}))
    }

    /// The glyphs that the last frame built from a flush draws.
    fn grid_glyphs(renderer: &Renderer) -> usize {
        let built = renderer.frame.as_ref().expect("a frame was drawn");
        let instances = built.frame.shown(None).concat();
        instances.iter().filter(|i| i.kind != Kind::Solid).count()
    }

    #[test]
    fn a_preedit_that_fills_the_atlas_costs_the_grid_none_of_its_glyphs() {
        // At 100 points and scale 2, these glyphs fill the atlas. Drawn from the shortest up, the
        // grid fills it up to the glyph the preedit shows, and redrawn in code point order, the
        // grid keeps them all. A cleared atlas holds fewer of them in that order, where tall and
        // short glyphs share shelves. The layer has no size, so nothing reaches the screen.
        let font = Font::load("Menlo:h100", 0);
        let device = MTLCreateSystemDefaultDevice().expect("the Mac has a Metal device");
        let mut texts: Vec<String> = ('!'..='~')
            .chain('\u{A1}'..='\u{17F}')
            .map(String::from)
            .collect();
        texts.sort_by_key(|text| font.rasterize(text, false, false, 2.0).map(|b| b.height));
        let mut atlas = Atlas::new(&device, &font, 2.0);
        let fit = texts
            .iter()
            .position(|text| {
                atlas.glyph(text, false, false, 100);
                atlas.full()
            })
            .expect("the glyphs fill the atlas");
        let shortest_first = ui(&texts[..fit]);
        let mut grid = texts[..fit].to_vec();
        grid.sort();
        let ui = ui(&grid);
        let mut cleared = Atlas::new(&device, &font, 2.0);
        let metrics = cleared.metrics;
        let layout = scale::layout(&ui, metrics.cell.0);
        frame::build(&ui, &layout, &metrics, &mut cleared, |_| None);
        assert!(
            cleared.full(),
            "a cleared atlas holds fewer of the grid's glyphs"
        );

        let preedit = Preedit {
            text: texts[fit].clone(),
            cursor_utf16: 0,
        };
        // A new preedit shows over the last frame, and a flush draws the grid with it.
        for flush in [false, true] {
            let mut renderer = Renderer::new(Gpu::new(), CAMetalLayer::new(), &font, 2.0);
            renderer.draw(&shortest_first, &no_images(), None);
            renderer.draw(&ui, &no_images(), None);
            assert!(!renderer.atlas.full());
            let drawn = grid_glyphs(&renderer);
            if flush {
                renderer.draw(&ui, &no_images(), Some(&preedit));
            } else {
                renderer.show(Some(&preedit), Some((&ui, &no_images())));
            }
            assert_eq!(
                grid_glyphs(&renderer),
                drawn,
                "the preedit costs the grid none of its glyphs, flush {flush}"
            );
        }
    }

    #[test]
    fn a_preedit_that_fills_the_atlas_is_drawn_whole() {
        // At 200 points and scale 1, the atlas holds 123 kanji, so the fourth of these preedits of
        // 40 new kanji fills it. The layer has no size, so nothing reaches the screen.
        let font = Font::load("Menlo:h200", 0);
        let mut renderer = Renderer::new(Gpu::new(), CAMetalLayer::new(), &font, 1.0);
        let ui = ui(&[]);
        renderer.draw(&ui, &no_images(), None);
        let kanji: Vec<String> = ('\u{4E00}'..).take(240).map(String::from).collect();
        for text in kanji.chunks(40) {
            let preedit = Preedit {
                text: text.concat(),
                cursor_utf16: 0,
            };
            renderer.show(Some(&preedit), Some((&ui, &no_images())));
        }
        assert!(!renderer.atlas.full());
        let last = &kanji[200..];
        assert!(
            last.iter()
                .all(|k| renderer.atlas.glyph(k, false, false, 100).is_some()),
            "the last preedit's kanji are all in the atlas"
        );
    }

    #[test]
    fn a_new_font_or_scale_draws_the_next_frame_from_a_new_atlas() {
        // The layer has no size, so nothing reaches the screen.
        let (small, large) = (Font::load("Menlo:h12", 0), Font::load("Menlo:h24", 0));
        let ui = ui(&["a".to_owned()]);
        let device = MTLCreateSystemDefaultDevice().expect("the Mac has a Metal device");
        let from_a_new_atlas = |font: &Font, scale: f64| {
            let mut atlas = Atlas::new(&device, font, scale);
            let metrics = atlas.metrics;
            frame::build(
                &ui,
                &scale::layout(&ui, metrics.cell.0),
                &metrics,
                &mut atlas,
                |_| None,
            )
        };
        let drawn = |renderer: &Renderer| renderer.frame.as_ref().map(|built| built.frame.clone());

        let mut renderer = Renderer::new(Gpu::new(), CAMetalLayer::new(), &small, 1.0);
        renderer.draw(&ui, &no_images(), None);
        assert_eq!(drawn(&renderer), Some(from_a_new_atlas(&small, 1.0)));

        renderer.set_font(&large);
        assert_eq!(drawn(&renderer), None, "the last frame went with its atlas");
        renderer.draw(&ui, &no_images(), None);
        assert_eq!(drawn(&renderer), Some(from_a_new_atlas(&large, 1.0)));

        assert!(!renderer.set_scale(1.0), "the scale in use already");
        assert!(drawn(&renderer).is_some(), "the last frame stays");
        assert!(renderer.set_scale(2.0));
        assert_eq!(drawn(&renderer), None, "the last frame went with its atlas");
        renderer.draw(&ui, &no_images(), None);
        assert_eq!(drawn(&renderer), Some(from_a_new_atlas(&large, 2.0)));
    }

    #[test]
    fn the_layer_has_the_default_background_from_the_first_frame_on() {
        // The layer has no size, so nothing reaches the screen.
        let layer = CAMetalLayer::new();
        let font = Font::load("Menlo:h12", 0);
        let mut renderer = Renderer::new(Gpu::new(), layer.clone(), &font, 1.0);
        let srgb = |r: f64, g: f64, b: f64| CGColor::new_srgb(r, g, b, 1.0);

        // nvim has set no colors, so the default background is black.
        let mut ui = ui(&[]);
        renderer.draw(&ui, &no_images(), None);
        assert_eq!(
            layer.backgroundColor().as_deref(),
            Some(&*srgb(0.0, 0.0, 0.0))
        );

        let event = |name: &str, args: Vec<Value>| {
            Value::Array(vec![Value::Str(name.to_owned()), Value::Array(args)])
        };
        let colors = [0xffffff, 0xff00ff, 0xff0000, 0, 0]
            .map(Value::Int)
            .to_vec();
        redraw(
            &mut ui,
            vec![event("default_colors_set", colors), event("flush", vec![])],
        );
        renderer.draw(&ui, &no_images(), None);
        assert_eq!(
            layer.backgroundColor().as_deref(),
            Some(&*srgb(1.0, 0.0, 1.0))
        );
    }

    /// The image thread gets its own device, and the textures it makes are on the device that
    /// draws (spec.md 「スレッド」).
    #[test]
    fn the_image_threads_textures_are_on_the_renderers_device() {
        let dir = dir("device");
        let path = dir.join("a.png");
        red_png(&path, (4, 3), None);
        let (sender, results) = mpsc::channel();
        let mut images = Images::new(image::spawn(move |loaded| {
            let _ = sender.send(loaded);
        }));
        let path = path.to_str().unwrap().to_owned();
        images.handle(Notification::Load { id: 1, path });
        let gpu = Gpu::new();
        let loaded = results
            .recv_timeout(Duration::from_secs(10))
            .expect("the image thread reads the file");
        assert!(images.loaded(loaded).is_some());
        let texture = &images.get(1).expect("the image loaded").texture;
        assert_eq!(
            Retained::as_ptr(&texture.device()),
            Retained::as_ptr(&gpu.device)
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    fn one_image(name: &str, size: (usize, usize)) -> Images {
        let dir = dir(name);
        let path = dir.join("a.png");
        red_png(&path, size, None);
        let (sender, results) = mpsc::channel();
        let mut images = Images::new(image::spawn(move |loaded| {
            let _ = sender.send(loaded);
        }));
        let path = path.to_str().unwrap().to_owned();
        images.handle(Notification::Load { id: 1, path });
        let loaded = results
            .recv_timeout(Duration::from_secs(10))
            .expect("the image thread reads the file");
        assert!(images.loaded(loaded).is_some());
        fs::remove_dir_all(&dir).unwrap();
        images
    }

    fn image_row(cols: u16) -> Ui {
        let int = |n: i64| Value::Int(n);
        let str = |s: &str| Value::Str(s.to_owned());
        let event =
            |name: &str, args: Vec<Value>| Value::Array(vec![str(name), Value::Array(args)]);
        let digits = |n: u16| [n / 112, n % 112].map(|d| char::from_u32(0x300 + u32::from(d)));
        let cell = |col: u16| {
            let marks = [1, 0, col, cols].into_iter().flat_map(digits).flatten();
            let text: String = std::iter::once(' ').chain(marks).collect();
            Value::Array(vec![str(&text), int(1)])
        };
        let info = Value::Map(vec![
            (str("kind"), str("syntax")),
            (str("hi_name"), str("NeovimGuiImage")),
        ]);
        let bold = Value::Map(vec![(str("bold"), Value::Bool(true))]);
        let params = vec![
            event("grid_resize", vec![int(1), int(10), int(3)]),
            event(
                "hl_attr_define",
                vec![int(1), bold, Value::Map(vec![]), Value::Array(vec![info])],
            ),
            event(
                "grid_line",
                vec![
                    int(1),
                    int(0),
                    int(0),
                    Value::Array((0..cols).map(cell).collect()),
                ],
            ),
            event("flush", vec![]),
        ];
        let mut ui = Ui::new();
        redraw(&mut ui, params);
        ui
    }

    /// The last frame keeps the textures it draws, so an image that is unloaded after it still
    /// draws under a new preedit, and goes at the next frame (spec.md 「読み込み」).
    #[test]
    fn an_unloaded_image_draws_until_the_next_frame() {
        let mut images = one_image("unload", (20, 20));
        let ui = image_row(2);
        let layer = CAMetalLayer::new();
        layer.setBounds(CGRect::new(CGPoint::ZERO, CGSize::new(100.0, 60.0)));
        let font = Font::load("Menlo:h12", 0);
        let mut renderer = Renderer::new(Gpu::new(), layer, &font, 1.0);
        let pieces = |renderer: &Renderer| {
            let built = renderer.frame.as_ref().expect("a frame was drawn");
            let instances = built.frame.shown(None)[0];
            instances.iter().filter(|i| i.kind == Kind::Image).count()
        };
        renderer.draw(&ui, &images, None);
        assert_eq!(pieces(&renderer), 2);

        images.handle(Notification::Unload { id: 1 });
        assert!(images.get(1).is_none());
        let preedit = Preedit {
            text: "a".to_owned(),
            cursor_utf16: 0,
        };
        renderer.show(Some(&preedit), None);
        assert_eq!(pieces(&renderer), 2, "the last frame still draws the image");
        renderer.draw(&ui, &images, None);
        assert_eq!(
            pieces(&renderer),
            0,
            "the next frame draws backgrounds only"
        );
    }
}
