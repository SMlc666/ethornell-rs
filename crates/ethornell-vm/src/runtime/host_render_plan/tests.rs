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
        native_rgbx_parameter: None,
        native_rgbx_raw_profile: None,
        native_rgbx_transition: None,
        native_rgbx_mask: None,
        native_rgbx_fixed16_sample: None,
        native_rgbx_vector_sample: None,
        native_rgbx_horizontal_filter: None,
        native_rgbx_mosaic: None,
        native_rgbx_displacement: None,
        native_rgbx_perspective: None,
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
        .lower_commands(commands.clone(), &font, &fallback, [64, 64], 1, Vec::new())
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
        .lower_commands(commands.clone(), &font, &fallback, [64, 64], 2, Vec::new())
        .unwrap();
    assert_eq!(first.textures(), repeat.textures());
    let mut unknown = commands.clone();
    if let RenderCommand::DrawTexture { blend_mode, .. } = &mut unknown[1] {
        *blend_mode = 777;
    }
    let unknown = presenter
        .lower_commands(unknown, &font, &fallback, [64, 64], 3, Vec::new())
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
            .lower_commands(bad, &font, &fallback, [64, 64], 4, Vec::new())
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
                Vec::new(),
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
                HostPlanBlend::LegacyRgbAlpha7 | HostPlanBlend::LegacyRgbxArithmetic | HostPlanBlend::LegacyRgbxCopyInterpolation | HostPlanBlend::LegacyRgbxFade | HostPlanBlend::LegacyRgbxMaskChannel | HostPlanBlend::LegacyRgbxTransition | HostPlanBlend::LegacyRgbxMasked | HostPlanBlend::LegacyRgbxSpriteMask | HostPlanBlend::LegacyRgbxBinaryArgbGate=>panic!("legacy RGBX oracle requires separate integer reference"),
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

/// Independent native bitmap arithmetic reference: use the VM's recovered
/// integer kernels, not its standalone floating affine approximation. The
/// source-qualified final draw uses the same main RGBX bitmap router.
// Independent original display-router C1 reference. Unlike the older
// mutating bitmap reference, the original white-color SSE route adds full
// 16-bit contributions before a single shift; mismatched formats return
// without touching destination. Keep this separate from Graph90 mutation.
fn original_display_white_rgbx(dst:&mut DecodedImage, src:&DecodedImage, sf:i32,x:i32,y:i32,p:i32) {
    if sf!=1 {return;}
    for iy in 0..src.height as i32 {
        for ix in 0..src.width as i32 {
            let (dx,dy)=(x+ix,y+iy);
            if dx<0||dy<0||dx>=dst.width as i32||dy>=dst.height as i32 {continue;}
            let di=(dy as usize*dst.width as usize+dx as usize)*4;
            let si=(iy as usize*src.width as usize+ix as usize)*4;
            for lane in 0..3 {
                dst.rgba[di+lane]=((i32::from(src.rgba[si+lane])*(256-p)+255*p)/256) as u8;
            }
        }
    }
}
#[test]
fn authored_plain_rgbx_native_arithmetic_matrix() {
    use serde_json::json;
    use std::path::PathBuf;
    let output=std::env::var_os("ETHORNELL_NATIVE_RGBX_FIXTURE_DIR").map(PathBuf::from);
    if let Some(dir)=&output {std::fs::create_dir_all(dir).unwrap();}
    let source=|variant:u32| DecodedImage {width:7,height:3,rgba:(0..21u32).flat_map(move |i| [
        ((i*37+variant*5)%256) as u8,((255-i*11+variant*3)%256) as u8,
        ((i*83+variant*13)%256) as u8,[0,1,2,64,127,128,253,254,255][(i as usize+variant as usize)%9]
    ]).collect()};
    let a=source(0);let b=source(1);
    let base=DecodedImage {width:64,height:64,rgba:(0..64*64u32).flat_map(|i| [
        ((i*17+203)%256) as u8,((i*21+71)%256) as u8,((i*37+19)%256) as u8,255
    ]).collect()};
    let mut cases=Vec::new();
    let mut copy_cases=Vec::new();
    let mut fade_cases=Vec::new();
    let mut mask_channel_cases=Vec::new();
    let mut changed_cases=0;
    for raw in [2,3,4,6,7,8,9,0x21,0x22,0x23,0x24,0x25,0x26,0x27,0x80,0xf0,5,0xc0,0xc1,0x40,0x41,0xff] {
        let copy=matches!(raw,0x80|0xf0);
        let fade=matches!(raw,5|0xc0|0xc1);
        let mask_channel=matches!(raw,0x40|0x41|0xff);
        let mut source_a=a.clone();let mut source_b=b.clone();
        if mask_channel {
            // RGBX mask must ignore its unused alpha and not clear RGB black.
            source_a.rgba[..12].copy_from_slice(&[0,0,0,255, 100,30,80,0, 0,0,0,0]);
            // ARGB mask distinguishes a=0,1,254,255 independently of RGB.
            source_b.rgba[..16].copy_from_slice(&[0,0,0,255, 0,100,3,0, 33,4,99,1, 7,6,5,254]);
        }
        let name=if copy {format!("native-rgbx-copy-interpolation-{raw:02x}")} else if fade {format!("native-rgbx-fade-{raw:02x}")} else if mask_channel {format!("native-rgbx-mask-channel-{raw:02x}")} else {format!("native-rgbx-arithmetic-{raw:02x}")};
        let typed_blend=if copy {"legacy_rgbx_copy_interpolation"} else if fade {"legacy_rgbx_fade"} else if mask_channel {"legacy_rgbx_mask_channel"} else {"legacy_rgbx_arithmetic"};
        let mut expected=base.clone();
        let mut commands=vec![json!({"op":"clear","color":[0,0,0,1]})];
        let textures=[(&base,1,"img_000000000000a201"),(&source_a,2,"img_000000000000a202"),(&source_b,3,"img_000000000000a203")];
        let mut texture_records=Vec::new();
        for (image,id,key) in textures {
            let file=format!("{name}-texture-{id}.rgba");
            if let Some(dir)=&output {std::fs::write(dir.join(&file),&image.rgba).unwrap();}
            texture_records.push(json!({"id":id,"revision":"1","key":key,"width":image.width,"height":image.height,"file":file}));
        }
        commands.push(json!({"op":"texture","texture":"img_000000000000a201","texture_id":1,"revision":"1",
            "rect":[0,0,64,64],"src":[0,0,1,1],"quad":null,"rotation_degrees":0,"clip":null,"opacity":1,
            "ignore_source_alpha":true,"sampling":"nearest","blend":"replace","native_blend":128,"rasterized_text":false}));
        for (sf,img,key,id,y) in [(1,&source_a,"img_000000000000a202",2,4),(2,&source_b,"img_000000000000a203",3,12)] {
            let params=if raw==0xff {vec![0,1,2,3,4,27,128,255,256]} else {vec![0,1,27,128,255,256]};
            for (i,p) in params.into_iter().enumerate() {
                if raw==0xff&&sf==1&&p==3 {continue;}
                // Negative x clips the first source; last additional draw
                // overlaps a real previous operation to verify ordering.
                let x=(if raw==0xff {7} else {9})*i as i32-2;
                let untouched=expected.rgba.clone();
                let handled=if raw==0xc1 {
                    original_display_white_rgbx(&mut expected,img,sf,x,y,p);
                    if sf==2 {assert_eq!(expected.rgba,untouched,"format mismatch must be no-op");}
                    true
                } else {super::super::bitmap_blend::blit_mode(&mut expected,1,img,sf,x,y,raw,p)};
                // Native cut-out router accepts only ARGB source. RGBX
                // source is an exact no-op, not an invented composition.
                if !handled {
                    assert!(sf==1 && matches!(raw,7|0x25));
                    assert_eq!(expected.rgba,untouched);
                }
                commands.push(json!({"op":"texture","texture":key,"texture_id":id,"revision":"1","rect":[x,y,7,3],
                    "src":[0,0,1,1],"quad":null,"rotation_degrees":0,"clip":null,"opacity":(256-p) as f32/256.0,
                    "ignore_source_alpha":sf==1,"sampling":"nearest","blend":typed_blend,"native_blend":raw,
                    "native_bitmap_format":sf,"native_bitmap_parameter":p,"rasterized_text":false}));
            }
        }
        if raw==0xc1 {
            let previous=expected.rgba.clone();
            original_display_white_rgbx(&mut expected,&source_b,2,17,12,127);
            assert_eq!(expected.rgba,previous);
        } else {assert!(super::super::bitmap_blend::blit_mode(&mut expected,1,&source_b,2,17,12,raw,127));}
        commands.push(json!({"op":"texture","texture":"img_000000000000a203","texture_id":3,"revision":"1","rect":[17,12,7,3],
            "src":[0,0,1,1],"quad":null,"rotation_degrees":0,"clip":null,"opacity":129.0/256.0,
            "ignore_source_alpha":false,"sampling":"nearest","blend":typed_blend,"native_blend":raw,
            "native_bitmap_format":2,"native_bitmap_parameter":127,"rasterized_text":false}));
        // RGBX's unused fourth byte is not output coverage. The resident
        // presentation keeps its clear alpha; compare every displayed RGB
        // and opaque presentation alpha byte, including untouched pixels.
        for p in expected.rgba.chunks_exact_mut(4){p[3]=255;}
        assert_ne!(expected.rgba,base.rgba,"meaningful arithmetic case {raw}");changed_cases+=1;
        let file=format!("{name}-native-rgbx.rgba");
        if let Some(dir)=&output {std::fs::write(dir.join(&file),&expected.rgba).unwrap();}
        let row=json!({"name":name,"width":64,"height":64,"sequence":changed_cases.to_string(),"stream":"241",
            "textures":texture_records,"commands":commands,"expected":file,"submission":{"draw_lists":1,"draw_calls":1,
                "dispatches":match raw {0xf0=>11,0xc1=>6,0xff=>18,_=>13}}});
        if copy {copy_cases.push(row);} else if fade {fade_cases.push(row);} else if mask_channel {mask_channel_cases.push(row);} else {cases.push(row);}
    }
    assert_eq!(changed_cases,22);
    assert_eq!(cases.len(),14); assert_eq!(copy_cases.len(),2); assert_eq!(fade_cases.len(),3); assert_eq!(mask_channel_cases.len(),3);
    if let Some(dir)=output {
        std::fs::write(dir.join("arithmetic_matrix.json"),serde_json::to_vec_pretty(&json!({
            "schema":"ethornell.native-rgbx-arithmetic-oracle.v1","reference_backend":"native_bitmap_blend","cases":cases
        })).unwrap()).unwrap();
        std::fs::write(dir.join("copy_interpolation_matrix.json"),serde_json::to_vec_pretty(&json!({
            "schema":"ethornell.native-rgbx-copy-interpolation-oracle.v1","reference_backend":"native_bitmap_blend","cases":copy_cases
        })).unwrap()).unwrap();
        std::fs::write(dir.join("fade_matrix.json"),serde_json::to_vec_pretty(&json!({
            "schema":"ethornell.native-rgbx-fade-oracle.v1","reference_backend":"native_display_router_math","cases":fade_cases
        })).unwrap()).unwrap();
        std::fs::write(dir.join("mask_channel_matrix.json"),serde_json::to_vec_pretty(&json!({
            "schema":"ethornell.native-rgbx-mask-channel-oracle.v1","reference_backend":"native_bitmap_blend","cases":mask_channel_cases
        })).unwrap()).unwrap();
    }
}


/// Independent native mask compositor reference for actual shared Vulkan
/// readback. Four selector/control kernels, all 256 scalar source values,
/// overlap, signed channel differences and a separately clipped second draw.
#[test]
fn authored_masked_rgbx_native_display_matrix() {
    use serde_json::json;
    let output=std::env::var_os("ETHORNELL_NATIVE_RGBX_FIXTURE_DIR").map(std::path::PathBuf::from);
    if let Some(dir)=&output {std::fs::create_dir_all(dir).unwrap();}
    let source=DecodedImage{width:16,height:16,rgba:(0..256u32).flat_map(|i|
        [(i*11) as u8,(255-i) as u8,(i*71+23) as u8,(i*3) as u8]).collect()};
    let mask=DecodedImage{width:16,height:16,rgba:(0..256u32).flat_map(|i|[i as u8,0,0,255]).collect()};
    let base=DecodedImage{width:64,height:64,rgba:(0..4096u32).flat_map(|i|
        [(i*13+91) as u8,(i*19+139) as u8,(i*31+63) as u8,255]).collect()};
    let mut cases=Vec::new();
    for (index,(q,p,c)) in [(0i32,128i32,0i32),(2,27,229),(9,128,0),(15,128,128)].into_iter().enumerate() {
        let coefficient=|m:i32|->i32 {
            if q<8 {
                let v=256-p*((1<<q)+1)+(m<<q);
                if v<=0{return 0;}
                let half=v.min(256)/2;
                return if c==0 {half*32}else{half*(256-c)/8};
            }
            let v=256-p*2+m;
            if v<=0{return 0;}
            if v>=256&&c==0{return 4096;}
            let num=(2*(q&7)+1) as f64;
            let width=256.0/num;
            let scale=num/256.0;
            let point=v.min(256) as f64;
            let lobe=(point*scale).trunc();
            let local=point-lobe*width;
            let line=if lobe as i32%2==0 {local}else{width-local};
            if c==0 {(line*256.0*scale).trunc() as i32*16}
            else {(line*256.0*c as f64*scale).trunc() as i32>>4}
        };
        let mut table=DecodedImage{width:256,height:1,rgba:Vec::with_capacity(1024)};
        for m in 0..256 {
            let w=coefficient(m);
            assert!((0..=4096).contains(&w));
            assert_eq!(super::super::graph::backf_display_coefficient(m as u8,q,p,c),w as u16);
            let [lo,hi]=(w as u16).to_le_bytes();table.rgba.extend_from_slice(&[lo,hi,0,255]);
        }
        if q==9 {assert_eq!(coefficient(86),253*16);}
        let name=format!("native-rgbx-masked-{index:02x}");
        let mut expected=base.clone();
        let mut commands=vec![json!({"op":"clear","color":[0,0,0,1]})];
        let mut textures=Vec::new();
        let table_key=format!("img_000000000000b30{}",index+4);
        for (id,key,image) in [(1,"img_000000000000b301",&base),(2,"img_000000000000b302",&source),
            (3,"img_000000000000b303",&mask),(4,table_key.as_str(),&table)] {
            let file=format!("{name}-texture-{id}.rgba");
            if let Some(dir)=&output {std::fs::write(dir.join(&file),&image.rgba).unwrap();}
            textures.push(json!({"id":id,"revision":"1","key":key,"width":image.width,"height":image.height,"file":file}));
        }
        commands.push(json!({"op":"texture","texture":"img_000000000000b301","texture_id":1,"revision":"1","rect":[0,0,64,64],
            "src":[0,0,1,1],"quad":null,"rotation_degrees":0,"clip":null,"opacity":1,"ignore_source_alpha":true,"sampling":"nearest",
            "blend":"replace","native_blend":128,"rasterized_text":false}));
        for (x,y,clip) in [(6,5,None),(-2,9,Some([0,10,12,10]))] {
            for sy in 0..16 {for sx in 0..16 {
                let dx=x+sx;let dy=y+sy;
                if !(0..64).contains(&dx)||!(0..64).contains(&dy)||clip.is_some_and(|[l,t,w,h]|dx<l||dx>=l+w||dy<t||dy>=t+h){continue;}
                let at=(sy*16+sx) as usize*4;let dst=(dy*64+dx) as usize*4;
                let w=coefficient(i32::from(mask.rgba[at]));
                for lane in 0..3 {
                    let d=i32::from(expected.rgba[dst+lane]);let s=i32::from(source.rgba[at+lane]);
                    expected.rgba[dst+lane]=(d+((s-d)*w).div_euclid(4096)) as u8;
                }
            }}
            commands.push(json!({"op":"texture","texture":"img_000000000000b302","texture_id":2,"revision":"1","rect":[x,y,16,16],"src":[0,0,1,1],
                "quad":null,"rotation_degrees":0,"clip":clip,"opacity":1,"ignore_source_alpha":true,"sampling":"nearest","blend":"legacy_rgbx_masked",
                "native_blend":1,"native_bitmap_format":1,"native_bitmap_parameter":null,"rasterized_text":false,"native_rgbx_mask":{
                    "texture":"img_000000000000b303","texture_id":3,"revision":"1","src":[0,0,1,1],"format":3,
                    "coefficients":{"texture":table_key,"texture_id":4,"revision":"1"}}}));
        }
        assert_ne!(expected.rgba,base.rgba);
        let file=format!("{name}-native-rgbx.rgba");
        if let Some(dir)=&output {std::fs::write(dir.join(&file),expected.rgba).unwrap();}
        cases.push(json!({"name":name,"width":64,"height":64,"sequence":(index+1).to_string(),"stream":"242","textures":textures,
            "commands":commands,"expected":file,"submission":{"draw_lists":1,"draw_calls":1,"dispatches":2}}));
    }
    assert_eq!(cases.len(),4);
    if let Some(dir)=output {std::fs::write(dir.join("masked_matrix.json"),serde_json::to_vec_pretty(&json!({
        "schema":"ethornell.native-rgbx-masked-oracle.v1","reference_backend":"native_mask_display_math","cases":cases})).unwrap()).unwrap();}
}

/// Independently evaluate the ordinary authored Window own-buffer
/// selector matrix with the recovered integer bitmap router. No native plan,
/// CPU compatibility presentation, or Godot GPU output enters the oracle.
#[test]
fn authored_window_rgbx_reference_matrix(){
    use serde_json::json;
    let current_output=std::env::var_os("ETHORNELL_WINDOW_CURRENT_REFERENCE_DIR");
    let older_output=std::env::var_os("ETHORNELL_WINDOW_REFERENCE_DIR");
    assert!(current_output.is_none()||older_output.is_none(),"Window profile reference outputs must be independent");
    let current=current_output.is_some();
    let output=current_output.or(older_output).map(std::path::PathBuf::from);
    if let Some(dir)=&output{std::fs::create_dir_all(dir).unwrap();}
    let mut cases=Vec::new();
    for mode in [0,1,2,3,4,5,6,7,8,9,0x20,0x21,0x22,0x23,0x24,0x25,0x26,0x27,0x40,0x41,0x80,0xc0,0xc1,0xf0,0xff] {
        for (own,global,x,y) in [(0,0,8,12),(27,64,if current{-1}else{-3},20),(256,0,if current{797}else{781},if current{598}else{590})]{
            cases.push((mode,own,global,x,y,true,false,0,256));
        }
    }
    for p in [1,2,3,4]{cases.push((0xff,p,0,6,6,true,false,0,256));}
    cases.push((5,128,32,5,4,true,false,64,128));
    cases.push((0xc0,128,32,5,4,true,false,64,128));
    cases.push((5,128,0,5,4,true,false,256,256));
    cases.push((5,128,0,5,4,true,false,0,0));
    cases.push((0x80,0,0,10,10,false,false,0,256));
    cases.push((0x80,128,256,3,5,true,true,0,256));
    let mut records=Vec::new();
    let mut changed=0;
    for (i,(mode,own,global,x,y,enabled,opaque,mask,multiplier)) in cases.into_iter().enumerate(){
        let mut expected=DecodedImage{width:800,height:600,rgba:[30,180,90,255].repeat(800*600)};
        let source=if current{
            // Actual literal 33x21 own buffer retains the smaller5x3
            // source and zero pads; below32x20 are native tile units.
            let mut rgba=vec![0u8;33*21*4];
            for y in 0..3usize{for x in 0..5usize{
                let j=(y*5+x) as u8;let at=(y*33+x)*4;
                rgba[at..at+4].copy_from_slice(&if opaque{[190,80,24,255]}else{
                    [17*j+1,200-7*j,3+11*j,[254,127,255,1,0][j as usize%5]]});
            }}
            DecodedImage{width:33,height:21,rgba}
        }else{DecodedImage{width:40,height:22,rgba:[190,80,24,if opaque{255}else{200}].repeat(40*22)}};
        let native_own=match mode {
            1|0x20..=0x24=>256-((multiplier*(256-own)*(256-mask))>>16),
            2|3|4|0xc0|0xc1=>(own*multiplier*(256-mask))>>16,
            _=>own,
        };
        let parameter=256-(((256-global)*(256-native_own))>>8);
        let before=expected.rgba.clone();
        let visible=enabled&&mask<256&&multiplier!=0;
        if visible{
            if current{
                assert!(super::super::bitmap_blend::blit_bgi16562_argb_rgbx(&mut expected,&source,x,y,mode,parameter));
            }else if mode==0xc1{
                original_display_white_rgbx(&mut expected,&source,2,x,y,parameter);
            }else{
                assert!(super::super::bitmap_blend::blit_mode(&mut expected,1,&source,2,x,y,mode,parameter));
            }
        }
        for pixel in expected.rgba.chunks_exact_mut(4){pixel[3]=255;}
        if expected.rgba!=before{changed+=1;}
        let file=format!("frame-{}.rgba",i+1);
        if let Some(dir)=&output{std::fs::write(dir.join(&file),&expected.rgba).unwrap();}
        records.push(json!({"mode":mode,"own":own,"global":global,"x":x,"y":y,"enabled":enabled,"opaque":opaque,
            "mask":mask,"multiplier":multiplier,"effective":parameter,"visible":visible,"file":file}));
    }
    assert_eq!(records.len(),85);
    assert!(changed>40);
    if let Some(dir)=output{
        std::fs::write(dir.join("manifest.json"),serde_json::to_vec_pretty(&json!({
            "schema":if current{"ethornell.native-window-current-oracle.v1"}else{"ethornell.native-window-oracle.v1"},
            "reference_backend":if current{"native_bgi16562_bitmap_blend"}else{"native_bitmap_blend"},"width":800,"height":600,
            "cases":records,
        })).unwrap()).unwrap();
    }
}

/// Independent original sampled descriptor and final native router.
/// Q16 nearest adds 0x8000; bilinear 41BDF0/41A790 uses two signed Q4
/// stages. Source rows are distinct and include full/partial alpha.
#[test]
fn authored_mode2_axis_reference_matrix(){
    use serde_json::json;
    let projected_output=std::env::var_os("ETHORNELL_MODE5_RAW_REFERENCE_DIR").map(std::path::PathBuf::from);
    let mip_output=std::env::var_os("ETHORNELL_MODE5_MIP_REFERENCE_DIR").map(std::path::PathBuf::from);
    let projected=projected_output.is_some();
    let deformation_output=std::env::var_os("ETHORNELL_MODE5_DEFORM_REFERENCE_DIR").map(std::path::PathBuf::from);
    let dual_output=std::env::var_os("ETHORNELL_MODE5_DUAL_REFERENCE_DIR").map(std::path::PathBuf::from);
    let argb_dual_output=std::env::var_os("ETHORNELL_MODE5_ARGB_DUAL_REFERENCE_DIR").map(std::path::PathBuf::from);
    let argb_dual=argb_dual_output.is_some();
    let dual=dual_output.is_some()||argb_dual;
    let deformation=deformation_output.is_some();
    let mip=mip_output.is_some();
    assert!(usize::from(projected)+usize::from(mip)+usize::from(deformation)+usize::from(dual_output.is_some())+usize::from(argb_dual)<=1,"Independent reference outputs must not alias");
    let output=argb_dual_output.or(dual_output).or(deformation_output).or(mip_output).or(projected_output).or_else(||std::env::var_os("ETHORNELL_MODE2_AXIS_REFERENCE_DIR").map(std::path::PathBuf::from));
    if let Some(dir)=&output{std::fs::create_dir_all(dir).unwrap();}
    let source=[[[200,0,0,128],[0,200,0,255],[0,0,200,64]],[[121,43,181,254];3]];
    let cases=[
        (0x80,256,8,12,2,1,0),(0x80,27,-2,20,4,1,0),(4,128,795,599,8,1,0),(2,256,20,11,16,1,0),
        (5,85,10,5,2,1,0),(0xc0,85,10,5,4,1,0),(0xff,3,4,4,2,1,0),(0x40,0,5,8,4,1,0),(0x40,1,5,8,4,1,0),
        (0x41,0,799,12,8,1,0),(0xc1,27,6,3,2,1,0),(0xf0,256,6,3,2,1,0),
        (0,0,8,12,2,1,0),(0,27,-2,20,4,1,0),(0,256,10,10,2,1,0),(1,0,797,599,2,1,0),(1,27,20,11,8,1,0),(1,256,0,0,2,1,0),
        (0x20,0,6,3,4,1,0),(0x20,27,10,11,2,1,0),(0x20,256,0,0,2,1,0),
        (0x80,256,8,-1,1,2,0),(4,128,-2,598,2,4,0),(1,27,799,-2,4,2,0),
        (0,0,10,10,1,8,0),(0x20,27,2,3,2,4,0),(5,85,12,14,8,16,0),
        (0x80,0,8,12,2,2,1),(4,128,-1,-1,4,2,1),(0,27,796,598,4,4,1),
        (1,0,7,7,2,4,1),(0x20,256,0,0,1,2,1),(0xff,3,10,10,8,2,1)];
    // Independently evaluated original 42E290/419A10 arithmetic for
    // synthetic 3x2 source inputs. These hard-coded receipts do not call
    // the producer's new raster or inverse-map implementation.
    let affine_cases=[
        (4,128,-1,12,0,[1,0],0,[98304,163840],[-3,12,4,3],[0,12,1,3],[109226,0],[43690,0],[0,26214]),
        (0,27,1,1,1,[1,1],5898240,[131072,65536],[0,-1,2,5],[0,0,2,4],[98304,0],[0,65536],[-32768,0]),
        (1,0,795,590,0,[-1,1],-5898240,[131072,65536],[795,592,2,5],[795,592,2,5],[0,65536],[0,-65536],[32768,0]),
        (32,27,3,3,1,[1,0],2949120,[131072,131072],[1,1,5,5],[1,1,5,5],[65535,-92681],[23170,23170],[-23170,23170]),
        (128,256,799,598,1,[1,-1],-1966080,[196608,98304],[794,597,7,6],[794,597,6,3],[-39979,5853],[18918,-21845],[10922,37837]),
        (240,27,-1,0,0,[0,0],65536,[131072,65536],[-1,-1,5,2],[0,0,4,1],[32763,1143],[32763,1143],[-571,65526]),
        (64,1,4,7,1,[0,1],-8847360,[81920,98304],[2,7,4,3],[2,7,4,3],[74145,127323],[-37072,-30893],[37072,-30893]),
        (255,4,14,12,0,[1,0],11796480,[131072,65536],[12,11,5,2],[12,11,5,2],[131072,65535],[-32768,0],[0,-65536]),
        (4,128,23,25,1,[0,0],0,[49152,98304],[23,25,2,2],[23,25,2,2],[0,0],[87381,0],[0,43690]),
        (6,256,791,591,1,[1,1],1474560,[114688,147456],[788,588,5,4],[788,588,5,4],[4734,-48633],[34598,11146],[-14331,26909]),
        (193,27,4,7,1,[1,0],-2949120,[131072,131072],[1,5,5,5],[1,5,5,5],[-50316,23170],[23170,-23170],[23170,23170]),
        (0,256,3,3,1,[1,0],2949120,[131072,131072],[1,1,5,5],[1,1,5,5],[65535,-92681],[23170,23170],[-23170,23170]),
        (65,0,2,599,0,[0,1],8847360,[131072,163840],[-3,596,6,5],[0,596,3,4],[115852,84072],[-23170,18536],[-23170,-18536]),
        (128,0,-1,5,1,[0,1],-98304,[131072,131072],[-1,3,5,3],[0,3,4,3],[31041,-835],[32756,-857],[857,32756])];
    let rgb_affine_cases=[
        (0,256,3,3,1,[1,0],2949120,[131072,131072],[1,1,5,5],[1,1,5,5],[65535,-92681],[23170,23170],[-23170,23170]),
        (1,256,23,25,1,[0,0],0,[49152,98304],[23,25,2,2],[23,25,2,2],[0,0],[87381,0],[0,43690]),
        (32,27,-1,5,1,[0,1],-98304,[131072,131072],[-1,3,5,3],[0,3,4,3],[31041,-835],[32756,-857],[857,32756]),
        (0,27,799,598,1,[1,-1],-1966080,[196608,98304],[794,597,7,6],[794,597,6,3],[-39979,5853],[18918,-21845],[10922,37837]),
        (1,0,791,591,1,[1,1],1474560,[114688,147456],[788,588,5,4],[788,588,5,4],[4734,-48633],[34598,11146],[-14331,26909]),
        (32,256,-1,12,0,[1,0],0,[98304,163840],[-3,12,4,3],[0,12,1,3],[109226,0],[43690,0],[0,26214]),
        (2,256,-1,0,0,[0,0],65536,[131072,65536],[-1,-1,5,2],[0,0,4,1],[32763,1143],[32763,1143],[-571,65526]),
        (3,128,4,7,1,[1,0],-2949120,[131072,131072],[1,5,5,5],[1,5,5,5],[-50316,23170],[23170,-23170],[23170,23170]),
        (4,128,1,1,1,[1,1],5898240,[131072,65536],[0,-1,2,5],[0,0,2,4],[98304,0],[0,65536],[-32768,0]),
        (5,85,4,7,1,[0,1],-8847360,[81920,98304],[2,7,4,3],[2,7,4,3],[74145,127323],[-37072,-30893],[37072,-30893]),
        (6,256,3,3,1,[1,0],2949120,[131072,131072],[1,1,5,5],[1,1,5,5],[65535,-92681],[23170,23170],[-23170,23170]),
        (7,128,795,590,0,[-1,1],-5898240,[131072,65536],[795,592,2,5],[795,592,2,5],[0,65536],[0,-65536],[32768,0]),
        (8,128,14,12,0,[1,0],11796480,[131072,65536],[12,11,5,2],[12,11,5,2],[131072,65535],[-32768,0],[0,-65536]),
        (9,128,2,599,0,[0,1],8847360,[131072,163840],[-3,596,6,5],[0,596,3,4],[115852,84072],[-23170,18536],[-23170,-18536]),
        (33,27,3,3,1,[1,0],2949120,[131072,131072],[1,1,5,5],[1,1,5,5],[65535,-92681],[23170,23170],[-23170,23170]),
        (34,85,23,25,1,[0,0],0,[49152,98304],[23,25,2,2],[23,25,2,2],[0,0],[87381,0],[0,43690]),
        (35,128,-1,5,1,[0,1],-98304,[131072,131072],[-1,3,5,3],[0,3,4,3],[31041,-835],[32756,-857],[857,32756]),
        (36,27,799,598,1,[1,-1],-1966080,[196608,98304],[794,597,7,6],[794,597,6,3],[-39979,5853],[18918,-21845],[10922,37837]),
        (37,85,791,591,1,[1,1],1474560,[114688,147456],[788,588,5,4],[788,588,5,4],[4734,-48633],[34598,11146],[-14331,26909]),
        (38,128,-1,12,0,[1,0],0,[98304,163840],[-3,12,4,3],[0,12,1,3],[109226,0],[43690,0],[0,26214]),
        (39,27,-1,0,0,[0,0],65536,[131072,65536],[-1,-1,5,2],[0,0,4,1],[32763,1143],[32763,1143],[-571,65526]),
        (64,1,4,7,1,[1,0],-2949120,[131072,131072],[1,5,5,5],[1,5,5,5],[-50316,23170],[23170,-23170],[23170,23170]),
        (65,0,1,1,1,[1,1],5898240,[131072,65536],[0,-1,2,5],[0,0,2,4],[98304,0],[0,65536],[-32768,0]),
        (255,3,4,7,1,[0,1],-8847360,[81920,98304],[2,7,4,3],[2,7,4,3],[74145,127323],[-37072,-30893],[37072,-30893]),
        (255,4,3,3,1,[1,0],2949120,[131072,131072],[1,1,5,5],[1,1,5,5],[65535,-92681],[23170,23170],[-23170,23170]),
        (128,256,795,590,0,[-1,1],-5898240,[131072,65536],[795,592,2,5],[795,592,2,5],[0,65536],[0,-65536],[32768,0]),
        (240,27,14,12,0,[1,0],11796480,[131072,65536],[12,11,5,2],[12,11,5,2],[131072,65535],[-32768,0],[0,-65536]),
        (192,85,2,599,0,[0,1],8847360,[131072,163840],[-3,596,6,5],[0,596,3,4],[115852,84072],[-23170,18536],[-23170,-18536]),
        (193,27,3,3,1,[1,0],2949120,[131072,131072],[1,1,5,5],[1,1,5,5],[65535,-92681],[23170,23170],[-23170,23170])];
    let pixel=|x:i32,y:i32,sf:i32|-> [u8;4] {
        if (0..3).contains(&x)&&(0..2).contains(&y){
            let mut p=source[y as usize][x as usize];
            if sf==1{p[3]=255;} // original 41CD20/41C660 promotion before filtering
            p
        }else{[0;4]}
    };
    let mut records=Vec::new();let mut changed=0;
    let mut all=Vec::new();
    for (mode,p,x,y,sx,sy,filter) in cases.into_iter(){
        let (width,height)=(2*sx+1,sy+1);
        let (x0,y0)=(x.max(0),y.max(0));
        let (x1,y1)=((x+width).min(800),(y+height).min(600));
        let dest=[x0,y0,x1-x0,y1-y0];
        all.push((mode,p,filter,2,dest,[(x0-x)*65536/sx,(y0-y)*65536/sy],[65536/sx,0],[0,65536/sy],
            json!({"mode":mode,"effective":p,"x":x,"y":y,"scale":[sx,sy],"filter":filter})));
    }
    for (mode,p,x,y,filter,pivot,rotation,scale,rect,dest,start,dx,dy) in affine_cases{
        all.push((mode,p,filter,2,dest,start,dx,dy,
            json!({"mode":mode,"effective":p,"x":x,"y":y,"pivot":pivot,"rotation":rotation,"scale_fixed16":scale,
                "rect":rect,"destination":dest,"start":start,"step_x":dx,"step_y":dy,"filter":filter})));
    }
    for (mode,p,x,y,filter,pivot,rotation,scale,rect,dest,start,dx,dy) in rgb_affine_cases{
        all.push((mode,p,filter,1,dest,start,dx,dy,
            json!({"mode":mode,"effective":p,"x":x,"y":y,"pivot":pivot,"rotation":rotation,"scale_fixed16":scale,
                "rect":rect,"destination":dest,"start":start,"step_x":dx,"step_y":dy,"filter":filter,"source_format":1})));
    }
    let dynamic_cases=[
        ("initial",[0,0,0,131072,131072],[5,6,5,3],[5,6,5,3],[0,0],[32768,0],[0,32768]),
        ("pending-pivot",[0,0,0,131072,131072],[5,6,5,3],[5,6,5,3],[0,0],[32768,0],[0,32768]),
        ("immediate-rotation",[65536,65536,2949120,131072,131072],[2,3,5,5],[2,3,5,5],[65535,-73486],[23170,23170],[-23170,23170]),
        ("pending-offset",[65536,65536,2949120,131072,131072],[2,3,5,5],[2,3,5,5],[65535,-73486],[23170,23170],[-23170,23170]),
        ("pending-coefficients",[65536,65536,2949120,131072,131072],[2,3,5,5],[2,3,5,5],[65535,-73486],[23170,23170],[-23170,23170]),
        ("progress-quarter",[73728,57344,5206230,156672,142848],[2,3,4,6],[2,3,4,6],[139505,-47857],[5023,29557],[-26949,5509]),
        ("progress-half",[81920,49152,7119720,184320,153600],[2,3,5,7],[2,3,5,7],[170500,-3525],[-7447,26495],[-22079,-8936]),
        ("same-scale",[81920,49152,7119720,258048,215040],[1,2,7,10],[1,2,7,10],[166281,-1016],[-5319,18925],[-15771,-6383]),
        ("coupled-scale",[81920,49152,7119720,262144,278528],[1,2,7,10],[1,2,7,10],[164963,10418],[-5236,14611],[-15524,-4928]),
        ("apply-pending-reset",[0,0,0,196608,262144],[5,6,7,5],[5,6,7,5],[0,0],[21845,0],[0,16384]),
        ("invalid-retained",[0,0,0,196608,262144],[5,6,7,5],[5,6,7,5],[0,0],[21845,0],[0,16384]),
        ("recover",[0,0,0,131072,131072],[5,6,5,3],[5,6,5,3],[0,0],[32768,0],[0,32768]),
        ("position-no-rebuild",[0,0,0,131072,131072],[0,0,5,3],[0,0,5,3],[0,0],[32768,0],[0,32768]),
        ("reconfigure",[163840,-81920,-1966080,98304,163840],[-1,2,5,5],[0,2,4,5],[-63183,-3276],[37837,-13107],[21845,22702]),
        ("progress-end",[196608,-98304,-1966080,98304,163840],[-2,2,5,5],[0,2,3,5],[-30415,-19660],[37837,-13107],[21845,22702]),
    ];
    for (label,effective,rect,dest,start,dx,dy) in dynamic_cases{
        all.push((4,128,1,2,dest,start,dx,dy,
            json!({"mode":4,"effective":128,"dynamic_phase":label,"effective_transform":effective,
                "rect":rect,"destination":dest,"start":start,"step_x":dx,"step_y":dy,"filter":1,"source_format":2,
                "submission":!matches!(label,"pending-pivot"|"pending-offset"|"pending-coefficients"|"invalid-retained")})));
    }
    if projected {
        let mut selected:Vec<_>=[27,29,36,43,44,46,47,49,54,57,61,68].iter().map(|&i|{
            let mut row=all[i].clone();
            row.8["mode2_reference_index"]=json!(i);
            row
        }).collect();
        // Exact independently evaluated native projected bounds and
        // inverse starts consume the *fractional* display origin.
        for (mode,p,sf,vector,pivot,rotation,rect,dest,start,dx,dy) in [
            (4,128,2,[-12926976,-9625600],[0,0],0,[5,6,5,3],[5,6,5,3],[-16384,-8192],[32768,0],[0,32768]),
            (0,256,1,[-13123584,-9756672],[0,0],0,[-1,2,5,3],[0,2,4,3],[16384,-8192],[32768,0],[0,32768]),
            (1,27,2,[13090816,9773056],[1,0],2949120,[797,596,6,6],[797,596,3,4],[59743,-110059],[23170,23170],[-23170,23170]),
        ]{
            selected.push((mode,p,1,sf,dest,start,dx,dy,json!({
                "mode":mode,"effective":p,"source_format":sf,"vector_q16":vector,"pivot":pivot,"rotation":rotation,
                "rect":rect,"destination":dest,"start":start,"step_x":dx,"step_y":dy,"filter":1
            })));
        }
        all=selected;
    }
    let mut mip_sources=Vec::new();
    if mip{
        // Pure original 41DD40 both-format source receipts, independently
        // verified on odd dimensions and every byte lane; no production
        // mip builder or producer IR is invoked by this oracle.
        let mut raw=Vec::new();
        for y in 0..35{for x in 0..33{raw.extend([x*17+y*3+1,x*5+y*13+2,x*7+y*11+3,x*9+y*2+4].map(|v|v as u8));}}
        let (mut w,mut h)=(33usize,35usize);
        for expected in [0x65a70defe520050du64,0x38e5cf7991d7ec3d,0xcf733db7a1691af9,0xac1ae8ecddbcefe4]{
            let (nw,nh)=(w.div_ceil(2),h.div_ceil(2));
            let mut reduced=Vec::new();
            for y in 0..nh{for x in 0..nw{
                let (x0,x1,y0,y1)=(x*2,(x*2+1).min(w-1),y*2,(y*2+1).min(h-1));
                for c in 0..4{
                    let a=u16::from(raw[(y0*w+x0)*4+c]);let b=u16::from(raw[(y0*w+x1)*4+c]);
                    let d=u16::from(raw[(y1*w+x0)*4+c]);let e=u16::from(raw[(y1*w+x1)*4+c]);
                    reduced.push((((a+d+1)/2+(b+e+1)/2+1)/2) as u8);
                }
            }}
            assert_eq!(reduced.iter().fold(14695981039346656037u64,|h,&b|(h^u64::from(b)).wrapping_mul(1099511628211)),expected);
            mip_sources.push(DecodedImage{width:nw as u32,height:nh as u32,rgba:reduced.clone()});
            raw=reduced;w=nw;h=nh;
        }
        // Original 42E2D0 bounds computed from the full raw descriptor,
        // and 419A10 inverse using the actual selected mip pivot/scale.
        all.clear();
        for (mode,p,sf,level,x,y,pivot,rotation,filter,rect,dest,start,dx,dy) in [
            (4,128,2,1,5,7,[0,0],0,0,[5,7,17,18],[5,7,17,18],[0,0],[65536,0],[0,65536]),
            (1,27,2,2,797,596,[2,1],2949120,1,[796,590,13,13],[796,590,4,10],[264472,-308002],[46340,46340],[-46340,46340]),
            (128,0,2,3,0,5,[1,2],-5898240,0,[-4,4,5,6],[0,4,1,6],[-57344,16383],[0,-65536],[65536,0]),
            (0,128,2,4,3,2,[0,0],-2949120,1,[1,2,4,4],[1,2,4,4],[-92681,92681],[46340,-46340],[46340,46340]),
            (0,256,1,1,4,6,[2,1],2949120,1,[2,-5,25,24],[2,0,25,19],[250899,-337959],[46340,46340],[-46340,46340]),
            (2,256,1,2,-1,0,[0,1],0,0,[-1,-1,9,10],[0,0,8,9],[65536,16384],[65536,0],[0,65536]),
            (255,3,1,3,10,11,[3,2],8847360,0,[7,5,7,8],[7,5,7,8],[441644,155406],[-46340,46340],[-46340,-46340]),
            (192,85,1,4,799,599,[1,1],0,1,[798,598,4,4],[798,598,2,2],[-61440,-61440],[65536,0],[0,65536]),
        ]{
            all.push((mode,p,filter,sf,dest,start,dx,dy,json!({"mode":mode,"effective":p,"source_format":sf,"mip_level":level,
                "x":x,"y":y,"pivot":pivot,"rotation":rotation,"rect":rect,"destination":dest,"start":start,"step_x":dx,"step_y":dy,"filter":filter})));
        }
    }
    // Independently materialize original generated raw/selected mip and
    // virtual row sources. Neither helper invokes the production producer.
    let virtual_raw=|level:usize,second:bool|{
        let (mut w,mut h)=((4usize<<level)+1,(3usize<<level)+1);
        let mut source=Vec::new();
        for y in 0..h as i32{for x in 0..w as i32{
            let v=if second{[190-x*9+y*3,31+x*7-y*4,220-x*13-y*5,255-x*7-y*3]}
                else{[x*17+y*3+1,x*5+y*13+2,x*7+y*11+3,x*9+y*2+4]};
            source.extend(v.map(|c|c as u8));
        }}
        for _ in 0..level{
            let (nw,nh)=(w.div_ceil(2),h.div_ceil(2));let mut next=Vec::new();
            let get=|x:usize,y:usize,c:usize|u16::from(source[(y*w+x)*4+c]);
            for y in 0..nh{for x in 0..nw{for c in 0..4{
                let (x0,x1,y0,y1)=(x*2,(x*2+1).min(w-1),y*2,(y*2+1).min(h-1));
                next.push((((get(x0,y0,c)+get(x0,y1,c)+1)/2+(get(x1,y0,c)+get(x1,y1,c)+1)/2+1)/2) as u8);
            }}}
            source=next;w=nw;h=nh;
        }
        assert_eq!((w,h),(5,4));source
    };
    let virtual_rows=|source:&[u8],phase:i32,amplitude:i32,vw:i32|{
        if amplitude==0{return source.to_vec();}
        let base=(5-vw)*32768;let delta=amplitude*5/2;
        let offsets=[base,base+delta,base,base-delta];
        let raw=|x:i32,y:i32|-> [i32;4]{
            if !(0..5).contains(&x){return [0;4];}
            let at=((y*5+x)*4) as usize;
            std::array::from_fn(|c|i32::from(source[at+c]))
        };
        let mut rgba=Vec::new();
        for y in 0..4{
            let q=offsets[((y+phase)%4) as usize];let f=(q>>12)&15;
            for x in 0..vw{
                let a=raw((q>>16)+x,y);let b=raw((q>>16)+x+1,y);
                rgba.extend((0..4).map(|c|((a[c]*(16-f)+b[c]*f)/16) as u8));
            }
        }
        rgba
    };
    let mut deformed_sources=Vec::new();
    if deformation{
        all.clear();
        // Original pure 41D3D0 full source digest, width-adjusted 42E2D0
        // raster and 419A10 clipped inverse receipt on each authored case.
        // This independent reference materializes the virtual bitmap;
        // production retains raw bytes and evaluates the two samplers on GPU.
        for (sf,mode,p,phase,amplitude,x,y,pivot,rotation,scale,filter,rect,dest,start,dx,dy,vw,digest,level) in [
            (2,4,128,0,32768,5,7,[0,0],0,65536,0,[3,7,8,4],[3,7,8,4],[-65536,0],[65536,0],[0,65536],7,0x11815a3a68f4da1au64,0),
            (2,1,27,1,32768,797,596,[2,1],2949120,131072,1,[790,589,15,15],[790,589,10,11],[196607,-258850],[23170,23170],[-23170,23170],7,0x27a88a267bcea927,0),
            (2,128,0,2,65536,0,5,[1,2],-5898240,65536,0,[-1,1,4,10],[0,1,3,10],[0,131071],[0,-65536],[65536,0],11,0x2343912ca662c0c3,0),
            (2,0,128,3,32768,3,2,[0,0],-2949120,131072,1,[-4,0,15,14],[0,0,11,14],[-50316,23170],[23170,-23170],[23170,23170],7,0x623d7bb1477ce7a7,0),
            (1,0,256,0,32768,4,6,[2,1],2949120,131072,1,[-3,-1,15,15],[0,0,12,14],[242948,-166168],[23170,23170],[-23170,23170],7,0x11815a3a68f4da1a,0),
            (1,2,256,1,65536,-1,0,[0,1],0,65536,0,[-4,-1,10,4],[0,0,6,3],[262144,65536],[65536,0],[0,65536],11,0x9ee39e9faf523c93,0),
            (1,255,3,2,32768,10,11,[3,2],8847360,65536,0,[6,8,8,8],[6,8,8,8],[586530,84731],[-46340,46340],[-46340,-46340],7,0xdb9ec266d7a57370,0),
            (1,192,85,3,65536,799,599,[1,1],0,131072,1,[792,597,19,7],[792,597,8,3],[32768,0],[32768,0],[0,32768],11,0xa5453c6bf8c48693,0),
            (2,1,27,1,32768,5,7,[0,0],0,32768,1,[3,7,8,4],[3,7,8,4],[-65536,0],[65536,0],[0,65536],7,0x3444bfc372652534,1),
            (1,4,128,3,65536,799,598,[2,1],2949120,32768,1,[796,593,9,10],[796,593,4,7],[354825,-337959],[46340,46340],[-46340,46340],11,0x119981b733c848b7,1),
            (2,128,0,2,65536,-1,0,[1,2],-5898240,16384,0,[-4,-3,5,9],[0,0,1,6],[212992,-32768],[0,-65536],[65536,0],11,0xda5c68a27c46b816,2),
            (1,0,256,0,32768,10,11,[3,2],8847360,16384,1,[6,6,8,8],[6,6,8,8],[531756,79108],[-46340,46340],[-46340,-46340],7,0x58ed16d2379b383d,2),
        ]{
            let source=virtual_raw(level,false);
            let rgba=virtual_rows(&source,phase,amplitude,vw);
            assert_eq!(rgba.iter().fold(14695981039346656037u64,|h,&b|(h^u64::from(b)).wrapping_mul(1099511628211)),digest);
            deformed_sources.push(DecodedImage{width:vw as u32,height:4,rgba});
            all.push((mode,p,filter,sf,dest,start,dx,dy,json!({"mode":mode,"effective":p,"source_format":sf,
                "phase":phase,"amplitude":amplitude,"mip_level":level,"x":x,"y":y,"pivot":pivot,"rotation":rotation,"scale":scale,"rect":rect,
                "destination":dest,"start":start,"step_x":dx,"step_y":dy,"filter":filter,"virtual_extent":[vw,4]})));
        }
    }
    if dual{
        all.clear();
        // Actual native RGB1 cache (40D2C0) full-source and optional
        // 41D3D0 virtual pixel digests, with exact projected inverse.
        for (mode,p,mix,level,x,y,pivot,rotation,scale,filter,amp,phase,rect,dest,start,dx,dy,vw,cache_digest,digest) in [
            (4,128,0,0,5,7,[0,0],0,131072,0,0,0,[5,7,9,7],[5,7,9,7],[0,0],[32768,0],[0,32768],5,0x873416a70b389665u64,0x873416a70b389665u64),
            (1,27,1,0,797,596,[2,1],2949120,131072,1,0,0,[792,591,11,11],[792,591,8,9],[131071,-166168],[23170,23170],[-23170,23170],5,0xb1125b63c679cbe1,0xb1125b63c679cbe1),
            (128,0,27,0,0,5,[1,2],-5898240,65536,0,0,0,[-1,4,4,5],[0,4,3,5],[0,131072],[0,-65536],[65536,0],5,0x2184a2da52f13753,0x2184a2da52f13753),
            (0,256,128,0,3,2,[0,0],-2949120,131072,1,0,0,[-2,2,11,10],[0,2,9,10],[-69511,69511],[23170,-23170],[23170,23170],5,0xbf4c594bdbfb5f67,0xbf4c594bdbfb5f67),
            (2,256,255,1,-1,0,[0,1],0,32768,0,0,0,[-1,-1,5,4],[0,0,4,3],[65536,32768],[65536,0],[0,65536],5,0x6d7464ba7a6794c5,0x6d7464ba7a6794c5),
            (255,3,256,1,10,11,[3,2],8847360,32768,0,0,0,[7,7,6,7],[7,7,6,7],[422690,111876],[-46340,46340],[-46340,-46340],5,0xda08920384f98c20,0xda08920384f98c20),
            (192,85,64,0,799,599,[1,1],0,131072,1,32768,1,[794,597,14,7],[794,597,6,3],[-32768,0],[32768,0],[0,32768],7,0xe8646e87fb115b93,0xcbb1a8c031f24b57),
            (4,128,192,1,799,598,[2,1],2949120,32768,1,65536,3,[796,593,9,10],[796,593,4,7],[354825,-337959],[46340,46340],[-46340,46340],11,0xda0d8785059da841,0xa9ae01c93f69868d),
        ]{
            let a=virtual_raw(level,false);let b=virtual_raw(level,true);
            // The named raw reciprocal is a measured input constant;
            // independently replay the original binary32 arithmetic,
            // not the production u32 rounded significand helper.
            let cache:Vec<u8>=if argb_dual{
                let profile=super::super::perspective_blit::native_reciprocal_texture();
                a.chunks_exact(4).zip(b.chunks_exact(4)).flat_map(|(a,b)|{
                    let wp=(256-mix)*i32::from(a[3]);let total=wp+mix*i32::from(b[3]);
                    let coef=if total==0{0}else{
                        let bits=(total as f32).to_bits();
                        let bucket=((bits&0x007f_ffff)>>11) as usize;
                        let raw=u32::from_le_bytes(profile.rgba[bucket*4..bucket*4+4].try_into().unwrap());
                        let scaled=f32::from_bits(raw-((bits>>23)-127)*0x0080_0000);
                        ((wp*128) as f32*scaled) as i32
                    };
                    [0,1,2].map(|c|((i32::from(a[c])*coef+i32::from(b[c])*(128-coef))/128).clamp(0,255) as u8)
                        .into_iter().chain([(total>>8) as u8])
                }).collect()
            }else{a.into_iter().zip(b).map(|(a,b)|((i32::from(a)*(256-mix)+i32::from(b)*mix)/256) as u8).collect()};
            let hash=|rgba:&[u8]|rgba.iter().fold(14695981039346656037u64,|h,&b|(h^u64::from(b)).wrapping_mul(1099511628211));
            if !argb_dual{assert_eq!(hash(&cache),cache_digest);}
            let rgba=virtual_rows(&cache,phase,amp,vw);
            if !argb_dual{assert_eq!(hash(&rgba),digest);}
            deformed_sources.push(DecodedImage{width:vw as u32,height:4,rgba});
            let sf=if argb_dual{2}else{1};
            all.push((mode,p,filter,sf,dest,start,dx,dy,json!({"mode":mode,"effective":p,"source_format":sf,"mix":mix,
                "phase":phase,"amplitude":amp,"mip_level":level,"x":x,"y":y,"pivot":pivot,"rotation":rotation,"scale":scale,"rect":rect,
                "destination":dest,"start":start,"step_x":dx,"step_y":dy,"filter":filter,"virtual_extent":[vw,4]})));
        }
    }
    for (i,(mode,p,filter,sf,dest,start,step_x,step_y,mut metadata)) in all.into_iter().enumerate(){
        let pixel=|x:i32,y:i32,sf:i32|-> [u8;4] {
            let image=if deformation||dual{&deformed_sources[i]}else if mip{
                let level=metadata["mip_level"].as_u64().unwrap() as usize;
                &mip_sources[level-1]
            }else{return pixel(x,y,sf);};
            if x<0||y<0||x>=image.width as i32||y>=image.height as i32{return [0;4];}
            let at=((y as u32*image.width+x as u32)*4) as usize;
            let mut p:[u8;4]=image.rgba[at..at+4].try_into().unwrap();
            if sf==1{p[3]=255;}
            p
        };

        let [x,y,width,height]=dest;
        let mut rgba=Vec::new();
        for row in 0..height {for col in 0..width{
            let qx=start[0]+col*step_x[0]+row*step_y[0];let qy=start[1]+col*step_x[1]+row*step_y[1];
            let sample=if filter==0{pixel((qx+32768)>>16,(qy+32768)>>16,sf)}else{
                let (ix,iy)=(qx>>16,qy>>16);let (fx,fy)=((qx>>12)&15,(qy>>12)&15);
                let taps=[pixel(ix,iy,sf),pixel(ix+1,iy,sf),pixel(ix,iy+1,sf),pixel(ix+1,iy+1,sf)];
                let mut result=[0;4];
                for c in 0..4{
                    // Positive numerator division expresses independent
                    // signed-floor native Q4 interpolation.
                    let top=(i32::from(taps[0][c])*(16-fx)+i32::from(taps[1][c])*fx)/16;
                    let bottom=(i32::from(taps[2][c])*(16-fx)+i32::from(taps[3][c])*fx)/16;
                    result[c]=((top*(16-fy)+bottom*fy)/16) as u8;
                }
                result
            };
            rgba.extend_from_slice(&sample);
        }}
        if i==0&&!projected&&!mip&&!deformation&&!dual{assert_eq!(&rgba[..20],&[source[0][0],source[0][1],source[0][1],source[0][2],source[0][2]].concat());}
        let intermediate=DecodedImage{width:width as u32,height:height as u32,rgba};
        let mut expected=DecodedImage{width:800,height:600,rgba:[30,180,90,255].repeat(800*600)};
        let before=expected.rgba.clone();
        if sf==2&&matches!(mode,0|1|0x20){
            for row in 0..height{for col in 0..width{
                let (dx,dy)=(x+col,y+row);
                if !(0..800).contains(&dx)||!(0..600).contains(&dy){continue;}
                let at=((row*width+col)*4) as usize;let source=&intermediate.rgba[at..at+4];
                let w=((if source[3]>=254{128}else{i32::from(source[3]>>1)})*(256-p))>>8;
                let at=((dy*800+dx)*4) as usize;
                for c in 0..3{
                    let d=i32::from(expected.rgba[at+c]);
                    expected.rgba[at+c]=(d+(((i32::from(source[c])-d)*w)>>7)).clamp(0,255) as u8;
                }
            }}
        }else if argb_dual{
            // This exact current version uses 42BAD2->40B6B0 for the
            // sampled format2 temporary, not the older pair LUT.
            assert!(super::super::bitmap_blend::blit_bgi16562_argb_rgbx(&mut expected,&intermediate,x,y,mode,p));
        }else if mode==0xc1{
            original_display_white_rgbx(&mut expected,&intermediate,2,x,y,p);
        }else{assert!(super::super::bitmap_blend::blit_mode(&mut expected,1,&intermediate,2,x,y,mode,p));}
        for pixel in expected.rgba.chunks_exact_mut(4){pixel[3]=255;}
        if expected.rgba!=before{changed+=1;}
        let file=format!("frame-{}.rgba",i+1);
        if let Some(dir)=&output{std::fs::write(dir.join(&file),&expected.rgba).unwrap();}
        metadata["visible"]=json!(!(p==256&&(matches!(mode,1|0x20|0xf0)||(sf==2&&mode==0))));
        metadata["file"]=json!(file);
        records.push(metadata);
    }
    assert_eq!(records.len(),if deformation{12}else if mip||dual{8}else if projected{15}else{91});assert!(changed>=if deformation{9}else if mip||dual{5}else if projected{11}else{75});
    if let Some(dir)=output{
        std::fs::write(dir.join("manifest.json"),serde_json::to_vec_pretty(&json!({
            "schema":if argb_dual{"ethornell.native-mode5-argb-dual-oracle.v1"}else if dual{"ethornell.native-mode5-dual-oracle.v1"}else if deformation{"ethornell.native-mode5-deform-oracle.v1"}else if mip{"ethornell.native-mode5-mip-oracle.v1"}else if projected{"ethornell.native-mode5-raw-oracle.v1"}else{"ethornell.native-mode2-axis-oracle.v1"},"reference_backend":"native_q16_q4_and_bitmap_blend",
            "width":800,"height":600,"cases":records,
        })).unwrap()).unwrap();
    }
}
