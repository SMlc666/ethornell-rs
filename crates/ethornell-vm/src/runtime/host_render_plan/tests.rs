use super::*;
use crate::render::{RenderCommand, TextGlow, TextStyleSpan, TextureHandle, TextureId};

#[derive(Default)]
struct Recorder {
    next: u64,
    textures: BTreeMap<TextureId, (HostPlanTexture, DecodedImage)>,
}
struct TestSink(std::rc::Rc<std::cell::RefCell<Recorder>>);

impl HostTextureSink for TestSink {
    fn stream_id(&self) -> u64 {
        91
    }
    fn cache_byte_limit(&self) -> usize {
        1024 * 1024
    }
    fn reserve_texture_bytes(&self, bytes: usize, temporary: usize) -> Result<()> {
        if temporary > self.cache_byte_limit() || bytes > self.cache_byte_limit() {
            return Err(error("test glyph budget"));
        }
        Ok(())
    }
    fn put_texture(
        &mut self,
        previous: Option<&TextureHandle>,
        pixels: HostTexturePixels<'_>,
        opaque: bool,
    ) -> Result<TextureHandle> {
        let mut state = self.0.borrow_mut();
        let image = match pixels {
            HostTexturePixels::Owned(image) => image,
            HostTexturePixels::Borrowed(image) => image.clone(),
        };
        let (id, revision) = if let Some(previous) = previous {
            (previous.id, state.textures[&previous.id].0.revision + 1)
        } else {
            state.next += 1;
            (state.next, 1)
        };
        let descriptor = HostPlanTexture {
            stream: self.stream_id(),
            id,
            revision,
            width: image.width,
            height: image.height,
            opaque,
        };
        state.textures.insert(id, (descriptor, image));
        Ok(TextureHandle {
            id,
            width: descriptor.width,
            height: descriptor.height,
        })
    }
    fn remove_texture(&mut self, id: TextureId) {
        self.0.borrow_mut().textures.remove(&id);
    }
    fn texture_info(&self, id: TextureId) -> Option<HostPlanTexture> {
        self.0.borrow().textures.get(&id).map(|pair| pair.0)
    }
}

fn example_image() -> DecodedImage {
    // Tiny authored nonuniform alpha+color bitmap to expose sampling,
    // clipping, rotation, XRGB and blend differences.
    let rgba = (0..8)
        .flat_map(|y| {
            (0..8).flat_map(move |x| {
                [
                    12 + x * 28,
                    10 + y * 30,
                    3 + (x + y) * 14,
                    if (x + y) % 3 == 0 { 35 } else { 240 },
                ]
            })
        })
        .collect();
    DecodedImage {
        width: 8,
        height: 8,
        rgba,
    }
}
fn draws(texture: TextureId) -> Vec<RenderCommand> {
    let bitmap = |mode, z, x, y, angle, quad, linear, opaque, opacity| RenderCommand::DrawTexture {
        texture,
        x,
        y,
        width: 24.,
        height: 20.,
        src_x: 0.125,
        src_y: 0.,
        src_width: 0.75,
        src_height: 1.,
        opacity,
        ignore_source_alpha: opaque,
        blend_mode: mode,
        legacy_rgb_alpha7: None,
        native_rgbx_transition: None,
        rotation_degrees: angle,
        destination_quad: quad,
        linear_sampling: linear,
        clip: Some([4., 4., 56., 56.]),
        z,
    };
    vec![
        RenderCommand::Clear {
            color: [0.08, 0.16, 0.32, 1.],
        },
        bitmap(128, 0, 0., 0., 0., None, false, true, 1.),
        bitmap(128, 1, 8., 8., 17., None, true, false, 0.75),
        bitmap(
            2,
            3,
            18.,
            4.,
            0.,
            Some([[18., 4.], [12., 26.], [43., 28.], [40., 8.]]),
            true,
            false,
            0.8,
        ),
        bitmap(3, 2, 12., 12., -13., None, false, false, 0.4),
        bitmap(0xf0, 4, 26., 12., 0., None, false, false, 0.5),
        RenderCommand::DrawText {
            text: "Aa\nfi".into(),
            x: 12.,
            y: 23.,
            color: [0.8, 0.9, 0.6, 0.9],
            size: 12.,
            line_height: Some(14.),
            styles: vec![TextStyleSpan {
                start_char: 0,
                end_char: 2,
                packed_rgb: Some(0xff8800),
                bold: true,
                italic: true,
            }],
            glow: Some(TextGlow {
                radius_x: 2,
                radius_y: 2,
                rgb: [10, 50, 200],
                concentration: 100,
            }),
            clip: Some([8., 20., 40., 33.]),
            z: 4,
        },
    ]
}

#[test]
fn typed_plan_preserves_order_revisions_and_unrecovered_blend() {
    let font = crate::render::load_system_cjk_font().unwrap();
    let fallback = FontFallback::default();
    let state = std::rc::Rc::new(std::cell::RefCell::new(Recorder::default()));
    let mut presenter = PacketPresenter::new(Box::new(TestSink(state.clone())));
    let image = example_image();
    let handle = put_texture_checked(
        presenter.sink.as_mut(),
        None,
        HostTexturePixels::Borrowed(&image),
        false,
    )
    .unwrap();
    let commands = draws(handle.id);
    let first = presenter
        .lower_commands(commands.clone(), &font, &fallback, [64, 64], 1)
        .unwrap();
    assert_eq!(first.textures().len(), 2);
    assert!(!first.has_unrecovered_blend());
    assert_eq!(
        first.commands().iter().map(|c| c.blend).collect::<Vec<_>>(),
        [
            None,
            Some(HostPlanBlend::Replace),
            Some(HostPlanBlend::SourceOver),
            Some(HostPlanBlend::Subtractive),
            Some(HostPlanBlend::Additive),
            Some(HostPlanBlend::ConstantInterpolation),
            Some(HostPlanBlend::SourceOver),
        ]
    );
    assert!(first.commands().last().unwrap().rasterized_text);
    assert!(
        first
            .commands()
            .iter()
            .all(|c| !matches!(c.draw, RenderCommand::DrawText { .. }))
    );
    let repeat = presenter
        .lower_commands(commands.clone(), &font, &fallback, [64, 64], 2)
        .unwrap();
    assert_eq!(first.textures(), repeat.textures());
    let mut unknown = commands.clone();
    if let RenderCommand::DrawTexture { blend_mode, .. } = &mut unknown[1] {
        *blend_mode = 777;
    }
    let unknown = presenter
        .lower_commands(unknown, &font, &fallback, [64, 64], 3)
        .unwrap();
    assert!(unknown.has_unrecovered_blend());
    assert_eq!(
        unknown.commands()[1].blend,
        Some(HostPlanBlend::Unrecovered(777))
    );
    let mut bad = commands;
    if let RenderCommand::DrawTexture { x, .. } = &mut bad[1] {
        *x = f32::NAN;
    }
    assert!(
        presenter
            .lower_commands(bad, &font, &fallback, [64, 64], 4)
            .is_err()
    );
    assert!(checked_texture_bytes(16385, 1).is_err());
    assert!(checked_texture_bytes(16384, 16384).is_err());
    assert!(
        put_texture_checked(
            presenter.sink.as_mut(),
            Some(&TextureHandle {
                id: 999,
                width: 8,
                height: 8
            }),
            HostTexturePixels::Borrowed(&image),
            false
        )
        .is_err()
    );
}

#[cfg(all(gpu_host, not(console_backend)))]
#[test]
fn wgpu_original_commands_and_lowered_texture_plan_match_real_pixels() {
    use crate::render::Renderer;
    let font = crate::render::load_system_cjk_font().unwrap();
    let fallback = FontFallback::default();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let reference_backend = format!("{:?}", adapter.get_info().backend);
    println!("ETHORNELL_HOST_PLAN_WGPU_BACKEND={reference_backend}");
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
    const SIZE: wgpu::Extent3d = wgpu::Extent3d {
        width: 64,
        height: 64,
        depth_or_array_layers: 1,
    };
    let readback = |renderer: &mut Renderer<'_>| -> Vec<u8> {
        renderer.set_virtual_size(64., 64.);
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("native-draw-plan-oracle"),
            size: SIZE,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            view_formats: &[],
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        });
        let read = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("typed-plan-readback"),
            size: 64 * 64 * 4,
            mapped_at_creation: false,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        renderer
            .encode_frame(
                &target.create_view(&Default::default()),
                &mut encoder,
                false,
            )
            .unwrap();
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &read,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(64),
                },
            },
            SIZE,
        );
        queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        read.slice(..)
            .map_async(wgpu::MapMode::Read, move |result| tx.send(result).unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        rx.recv().unwrap().unwrap();
        let output = read.slice(..).get_mapped_range().unwrap().to_vec();
        read.unmap();
        output
    };
    let mut original = Renderer::offscreen(
        &device,
        &queue,
        FORMAT,
        64,
        64,
        font.clone(),
        fallback.clone(),
    )
    .unwrap();
    let mut lowered = Renderer::offscreen(
        &device,
        &queue,
        FORMAT,
        64,
        64,
        font.clone(),
        fallback.clone(),
    )
    .unwrap();
    let image = example_image();
    let direct = original.insert_rgba(&image).unwrap();
    // No renderer or framebuffer participates in construction of the plan.
    let state = std::rc::Rc::new(std::cell::RefCell::new(Recorder::default()));
    let mut presenter = PacketPresenter::new(Box::new(TestSink(state.clone())));
    let id = put_texture_checked(
        presenter.sink.as_mut(),
        None,
        HostTexturePixels::Borrowed(&image),
        false,
    )
    .unwrap()
    .id;
    let output = std::env::var_os("ETHORNELL_HOST_PLAN_FIXTURE_DIR").map(std::path::PathBuf::from);
    if let Some(dir) = &output {
        std::fs::create_dir_all(dir).unwrap();
        assert!(
            std::fs::read_dir(dir).unwrap().next().is_none(),
            "fixture output must be empty"
        );
    }
    let mut manifest = Vec::new();
    let cases: [(&str, &[usize]); 8] = [
        ("replace-nearest-crop", &[0, 1]),
        ("source-over-linear-rotation", &[0, 2]),
        ("additive-affine", &[0, 3]),
        ("subtractive-rotation", &[0, 4]),
        ("constant-interpolation", &[0, 5]),
        ("native-styled-text-glow", &[0, 6]),
        ("ordered-composite", &[0, 1, 2, 3, 4, 5, 6]),
        ("fractional-f32-scissor-edge", &[0, 1]),
    ];
    for (case_index, (name, rows)) in cases.into_iter().enumerate() {
        let select = |commands: Vec<RenderCommand>| {
            let mut selected = rows
                .iter()
                .map(|&i| commands[i].clone())
                .collect::<Vec<_>>();
            if name == "fractional-f32-scissor-edge" {
                let x = 0.30000004_f32;
                let w = 1.70000005_f32;
                // The exact native f32 endpoint is 2; representing both
                // values in f64 before adding crosses the integer boundary.
                assert_eq!(x + w, 2.0);
                assert!((x as f64) + (w as f64) > 2.0);
                let mut horizontal = selected[1].clone();
                let RenderCommand::DrawTexture { clip, .. } = &mut selected[1] else {
                    unreachable!("known authored bitmap");
                };
                *clip = Some([x, 0., w, 20.]);
                let RenderCommand::DrawTexture { clip, .. } = &mut horizontal else {
                    unreachable!("known authored bitmap");
                };
                *clip = Some([0., x, 24., w]);
                selected.push(horizontal);
            }
            selected
        };
        original.submit(&select(draws(direct.id)));
        let expected = readback(&mut original);
        let plan = presenter
            .lower_commands(
                select(draws(id)),
                &font,
                &fallback,
                [64, 64],
                case_index as u64 + 1,
            )
            .unwrap();
        assert!(!plan.has_unrecovered_blend());
        let mut remap = BTreeMap::new();
        for descriptor in plan.textures() {
            let source = &state.borrow().textures[&descriptor.id].1;
            let actual = if descriptor.opaque {
                lowered.insert_opaque_rgba(source)
            } else {
                lowered.insert_rgba(source)
            }
            .unwrap();
            remap.insert(descriptor.id, actual.id);
        }
        let commands = plan
            .commands()
            .iter()
            .map(|entry| {
                let mut command = entry.draw.clone();
                if let RenderCommand::DrawTexture { texture, .. } = &mut command {
                    *texture = remap[texture];
                }
                command
            })
            .collect::<Vec<_>>();
        lowered.submit(&commands);
        let actual = readback(&mut lowered);
        assert_eq!(actual.len(), 64 * 64 * 4);
        if name == "fractional-f32-scissor-edge" {
            let pixel = |x: usize, y: usize| &expected[(y * 64 + x) * 4..][..4];
            let clear = pixel(63, 63);
            // Direct independent WGPU actually draws exactly two rows and
            // columns, not merely a type-level scissor conversion.
            assert_ne!(pixel(1, 10), clear);
            assert_eq!(pixel(2, 10), clear);
            assert_ne!(pixel(10, 1), clear);
            assert_eq!(pixel(10, 2), clear);
        }
        let colors = expected.chunks_exact(4).collect::<BTreeSet<_>>();
        assert!(
            colors.len() > if name == "ordered-composite" { 75 } else { 3 },
            "meaningful oracle coverage for {name}"
        );
        let unequal = actual.iter().zip(&expected).filter(|(a, b)| a != b).count();
        assert_eq!(
            unequal, 0,
            "original and lowered draw pixels differ for {name}"
        );
        if let Some(dir) = &output {
            // Only these source-authored synthetic bitmap/text commands;
            // never write a game session, real resource, or media artifact.
            manifest.push(write_generated_oracle(
                dir,
                name,
                &plan,
                &state.borrow(),
                &expected,
            ));
        }
    }
    if let Some(dir) = &output {
        let data = serde_json::json!({
            "schema":"ethornell.host-render-plan-oracle.v1",
            "reference_backend":reference_backend,
            "cases":manifest,
        });
        std::fs::write(
            dir.join("matrix.json"),
            serde_json::to_vec_pretty(&data).unwrap(),
        )
        .unwrap();
    }
}

#[cfg(all(gpu_host, not(console_backend)))]
fn write_generated_oracle(
    dir: &std::path::Path,
    name: &str,
    plan: &HostRenderPlan,
    state: &Recorder,
    expected: &[u8],
) -> serde_json::Value {
    use serde_json::json;
    let mut keys = BTreeMap::new();
    let textures = plan
        .textures()
        .iter()
        .map(|desc| {
            let image = &state.textures[&desc.id].1;
            let file = format!("{name}-texture-{}.rgba", desc.id);
            std::fs::write(dir.join(&file), &image.rgba).unwrap();
            // Independently recomputable content name; the actual host is
            // free to use a different immutable key scheme.
            let mut hash = 0xcbf2_9ce4_8422_2325u64;
            for byte in desc
                .width
                .to_le_bytes()
                .into_iter()
                .chain(desc.height.to_le_bytes())
                .chain(image.rgba.iter().copied())
            {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
            }
            let key = format!("img_{hash:016x}");
            keys.insert(desc.id, key.clone());
            json!({"id":desc.id,"revision":desc.revision.to_string(),"key":key,
            "width":desc.width,"height":desc.height,"file":file})
        })
        .collect::<Vec<_>>();
    let commands = plan.commands().iter().map(|entry| match &entry.draw {
        RenderCommand::Clear { color } => json!({"op":"clear","color":color}),
        RenderCommand::DrawTexture { texture,x,y,width,height,src_x,src_y,src_width,src_height,
            opacity,ignore_source_alpha,rotation_degrees,destination_quad,linear_sampling,clip,blend_mode,.. } => {
            let blend = match entry.blend.unwrap() {
                HostPlanBlend::Replace=>"replace", HostPlanBlend::SourceOver=>"source_over",
                HostPlanBlend::Additive=>"additive",HostPlanBlend::Subtractive=>"subtractive",
                HostPlanBlend::ConstantInterpolation=>"constant_interpolation",
                HostPlanBlend::LegacyRgbAlpha7 | HostPlanBlend::LegacyRgbxTransition=>panic!("legacy RGBX oracle requires separate integer reference"),
                HostPlanBlend::Unrecovered(_)=>panic!("test fixture must use recovered blends"),
            };
            let desc = state.textures[texture].0;
            json!({"op":"texture","texture":keys[texture],"texture_id":texture,"revision":desc.revision.to_string(),
                "rect":[x,y,width,height],"src":[src_x,src_y,src_width,src_height],"quad":destination_quad,
                "rotation_degrees":rotation_degrees,"clip":clip,"opacity":opacity,
                "ignore_source_alpha":ignore_source_alpha,"sampling":if *linear_sampling {"linear"} else {"nearest"},
                "blend":blend,"native_blend":blend_mode,"rasterized_text":entry.rasterized_text})
        }
        _ => panic!("native text was not lowered"),
    }).collect::<Vec<_>>();
    let frame = format!("{name}-wgpu.rgba");
    std::fs::write(dir.join(&frame), expected).unwrap();
    json!({"name":name,"width":plan.size()[0],"height":plan.size()[1],
        "sequence":plan.sequence().to_string(),"stream":plan.stream_id().to_string(),
        "textures":textures,"commands":commands,"expected":frame})
}
