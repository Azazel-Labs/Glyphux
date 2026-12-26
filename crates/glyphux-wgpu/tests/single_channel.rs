//! Text drawn from single channel atlases (`AtlasFormat::R8Unorm`): the same picture as from an
//! RGBA atlas of the same fields, whichever generator fills it, and close to the default
//! atlas' (skipped when no adapter is available).
use glyphux_wgpu::glyphux::io::font::{Font, FontScaling};
use glyphux_wgpu::text::{FontRef, TextStyle, layout_line};
use glyphux_wgpu::units::{Units, px};
use glyphux_wgpu::{
    AtlasConfig, AtlasFormat, FieldKind, Generator, GlyphAtlas, TextRenderer, default_device, read_texture_layer, wgpu,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../examples/web-demo/assets/Inter-Regular.otf"
);
const WIDTH: u32 = 512;
const HEIGHT: u32 = 160;

/// Two lines in an atlas of `config`: white, and with an outline, a glow and a shadow.
fn draw(device: &wgpu::Device, queue: &wgpu::Queue, config: AtlasConfig) -> Vec<u8> {
    let data = std::fs::read(FONT).unwrap();
    let font = Font::from_bytes(&data, 0, FontScaling::EmNormalized).unwrap();
    let font = FontRef { id: 0, font: &font };
    let mut atlas = GlyphAtlas::new(device, config).unwrap();
    let mut quads = Vec::new();
    let plain = TextStyle::new(px(60.0), [1.0; 4]);
    let effects = plain
        .outline([1.0, 0.2, 0.0, 1.0], px(2.0))
        .glow([0.0, 0.4, 1.0, 0.8], px(5.0))
        .shadow([0.0, 1.0, 0.0, 0.7], [px(3.0), px(3.0)], px(2.0));
    for (style, y) in [(plain, 60.0), (effects, 135.0)] {
        layout_line(
            &mut atlas,
            &font,
            "Regnbue & Wax 48",
            &style,
            &Units::default(),
            [12.0, y],
            &mut quads,
        );
    }
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    assert!(atlas.flush(device, &mut encoder) > 20);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut renderer = TextRenderer::new(device, format);
    renderer.prepare(device, queue, &atlas, [WIDTH as f32, HEIGHT as f32], &quads);
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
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
        renderer.render(&mut pass);
    }
    queue.submit([encoder.finish()]);
    read_texture_layer(device, queue, &target, 0)
}

/// Values of `a` and `b` more than `by` apart, and those that are not black in `a`.
fn differ(a: &[u8], b: &[u8], by: u8) -> (usize, usize) {
    assert_eq!(a.len(), b.len());
    let lit = |p: &&[u8; 4]| p[..3] != [0; 3];
    (
        a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > by).count(),
        4 * a.as_chunks::<4>().0.iter().filter(lit).count(),
    )
}

#[test]
fn draws_like_rgba() {
    let (device, queue) = match default_device() {
        Ok((_, d, q)) => (d, q),
        Err(e) => {
            eprintln!("skipping: {e}");
            return;
        }
    };
    let config = |format, generator| AtlasConfig {
        format,
        generator,
        detail_probe: false,
        ..AtlasConfig::single_channel()
    };
    for kind in [FieldKind::SDF, FieldKind::PSDF] {
        let draw = |format, generator| {
            draw(
                &device,
                &queue,
                AtlasConfig {
                    kind,
                    ..config(format, generator)
                },
            )
        };
        let rgba = draw(AtlasFormat::Rgba8Unorm, Generator::Cpu);
        let (_, lit) = differ(&rgba, &rgba, 0);
        assert!(lit > 40_000, "text was drawn ({lit})");
        // The same bytes sampled through one channel or four.
        let one = draw(AtlasFormat::R8Unorm, Generator::Cpu);
        assert_eq!(differ(&rgba, &one, 1).0, 0, "{kind:?}");
        let on_gpu = config(AtlasFormat::R8Unorm, Generator::Gpu);
        if glyphux_wgpu::atlas::validate(&on_gpu, &device).is_ok() {
            let one = draw(AtlasFormat::R8Unorm, Generator::Gpu);
            let (far, _) = differ(&rgba, &one, 16);
            assert!(far * 1000 <= lit, "{kind:?}: {far} of {lit} values differ on the GPU");
        } else {
            eprintln!("this adapter's compute passes can't write R8Unorm");
        }
    }
    // The default atlas shows the same text, corners aside.
    let default = AtlasConfig {
        detail_probe: false,
        generator: Generator::Cpu,
        ..AtlasConfig::default()
    };
    let default = draw(&device, &queue, default);
    let one = draw(&device, &queue, config(AtlasFormat::R8Unorm, Generator::Cpu));
    let (far, lit) = differ(&default, &one, 64);
    eprintln!("{far} of {lit} values are more than 64 from the default atlas'");
    assert!(far * 50 <= lit, "{far} of {lit} values differ from the default atlas'");
}

/// Compute passes write `R8Unorm` only with a device feature, and three channels never fit.
#[test]
fn unusable_configurations() {
    let device = match default_device() {
        Ok((_, d, _)) => d,
        Err(e) => {
            eprintln!("skipping: {e}");
            return;
        }
    };
    let writes = device
        .features()
        .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES);
    let on_gpu = AtlasConfig::single_channel();
    assert_eq!(glyphux_wgpu::atlas::validate(&on_gpu, &device).is_ok(), writes);
    let on_cpu = AtlasConfig {
        generator: Generator::Cpu,
        ..AtlasConfig::single_channel()
    };
    assert!(glyphux_wgpu::atlas::validate(&on_cpu, &device).is_ok());
    let three = AtlasConfig {
        kind: FieldKind::MTSDF,
        ..on_cpu
    };
    assert!(three.validate().is_err());
}
