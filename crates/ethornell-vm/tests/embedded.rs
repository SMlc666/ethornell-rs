#![cfg(feature = "embedded-core")]

use ethornell_vm::archive::ArchiveSource;
use ethornell_vm::runtime::{
    HostConfig, HostRuntime,
    hosted_files::{ResourceFiles, UserStore},
};
use std::collections::BTreeMap;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex};

#[derive(Debug)]
struct Bytes(Cursor<Arc<[u8]>>);
impl Read for Bytes {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.0.read(out)
    }
}
impl Seek for Bytes {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.0.seek(from)
    }
}
impl ArchiveSource for Bytes {
    fn byte_len(&mut self) -> io::Result<u64> {
        Ok(self.0.get_ref().len() as u64)
    }
}

struct Files(Arc<[u8]>);
impl ResourceFiles for Files {
    fn list(&self) -> Vec<(String, u64)> {
        vec![("system.arc".into(), self.0.len() as u64)]
    }
    fn open(&self, path: &str) -> io::Result<Box<dyn ArchiveSource>> {
        assert_eq!(path, "system.arc");
        Ok(Box::new(Bytes(Cursor::new(self.0.clone()))))
    }
}

#[derive(Default)]
struct Saves(Mutex<BTreeMap<String, Vec<u8>>>);
impl UserStore for Saves {
    fn persist(&self, path: &str, data: Option<&[u8]>) {
        let mut files = self.0.lock().unwrap();
        if let Some(data) = data {
            files.insert(path.to_owned(), data.to_vec());
        } else {
            files.remove(path);
        }
    }
}

fn session(store: &Arc<Saves>, first_call: u8) -> HostRuntime {
    // Save or restore BGI.gdb, yield twice, then end the program.
    let bp = [0x80, first_call, 0x80, 0x5f, 0x80, 0x5f, 0x17];
    session_with_bp(store, &bp)
}

fn session_with_bp(store: &Arc<Saves>, bp: &[u8]) -> HostRuntime {
    let mut arc = b"BURIKO ARC20".to_vec();
    arc.extend_from_slice(&1u32.to_le_bytes());
    let mut entry = [0; 128];
    entry[..7].copy_from_slice(b"ipl._bp");
    entry[100..104].copy_from_slice(&(bp.len() as u32).to_le_bytes());
    arc.extend_from_slice(&entry);
    arc.extend_from_slice(bp);
    let restored = store.0.lock().unwrap().clone().into_iter().collect();
    HostRuntime::create_with_storage(
        HostConfig::new("game", "user"),
        "system.arc:ipl._bp",
        Arc::new(Files(arc.into())),
        store.clone(),
        restored,
    )
    .unwrap()
}

#[test]
fn public_sessions_have_independent_saves_clocks_frames_and_pcm() {
    let a = Arc::new(Saves::default());
    let b = Arc::new(Saves::default());
    let mut first = session(&a, 0x81);
    let mut other = session(&b, 0x80);
    first.step(0).unwrap();
    other.step(0).unwrap();
    first.step(16_000_000).unwrap();
    let image = first.take_frame_lease().unwrap();
    assert_eq!([image.width(), image.height()], first.logical_size());
    assert_eq!(
        image.rgba().len(),
        (image.width() * image.height() * 4) as usize
    );
    let retained = image.clone();
    assert_eq!(retained.rgba().as_ptr(), image.rgba().as_ptr());
    let original_pixels = image.rgba().to_vec();
    assert!(first.take_frame_lease().is_none());
    assert!(first.take_frame().is_none());
    assert_eq!(first.take_pcm().len(), 768);
    assert!(first.take_pcm().is_empty());
    assert!(other.take_pcm().is_empty());
    assert!(other.take_frame().is_none());
    assert!(
        a.0.lock()
            .unwrap()
            .iter()
            .any(|(name, data)| name.eq_ignore_ascii_case("BGI.gdb") && !data.is_empty())
    );
    assert!(b.0.lock().unwrap().is_empty());
    first.pause(1).unwrap();
    first.step(100_000_000).unwrap();
    first.pause(0).unwrap();
    first.step(200_000_000).unwrap();
    assert!(first.take_pcm().is_empty());
    first.input(4, 0.0, 0.0, 13, 0.0).unwrap();
    first.step(208_000_000).unwrap();
    assert_eq!(first.take_pcm().len(), 384);
    first.input(5, 0.0, 0.0, 13, 0.0).unwrap();
    first.step(216_000_000).unwrap();
    assert!(first.is_closed());
    drop(first);
    assert_eq!(image.rgba(), original_pixels);
    assert_eq!(retained.rgba(), original_pixels);
    assert_eq!(Arc::strong_count(&a), 1);
    let mut restored = session(&a, 0x80);
    restored.step(0).unwrap();
    restored.step(16_000_000).unwrap();
    assert!(restored.take_frame().is_some());
    other.step(500_000).unwrap();
    assert_eq!(other.take_pcm().len(), 24);
    other.step(17_000_000).unwrap();
    assert_eq!(other.take_pcm().len(), 792);
}

#[cfg(all(feature = "gpu-wgpu", not(console_backend)))]
#[test]
fn host_owns_device_encoder_and_submission() {
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut game = session(&Arc::new(Saves::default()), 0x80);
    game.attach_graphics(&device, &queue, format, 320, 240)
        .unwrap();
    game.step(0).unwrap();
    game.step(16_000_000).unwrap();
    assert!(game.take_frame().is_none());
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("embedded-test"),
        size: wgpu::Extent3d {
            width: 320,
            height: 240,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let mut encoder = device.create_command_encoder(&Default::default());
    game.render_to(&view, &mut encoder).unwrap();
    queue.submit([encoder.finish()]);
    assert_eq!(game.take_pcm().len(), 768);
    game.detach_graphics().unwrap();
    game.step(32_000_000).unwrap();
    game.step(48_000_000).unwrap();
    assert!(game.take_frame().is_some());
}

mod texture_test {
    use super::*;
    use ethornell_vm::{
        HostPlanTexture, HostTexturePixels, HostTextureSink,
        core::{EthornellError, Result},
        image::DecodedImage,
        render::{TextureHandle, TextureId},
    };
    use std::{cell::RefCell, rc::Rc};

    // Deliberately test-only recorder. The external production host supplies
    // its shared texture ownership; the VM does not implement a duplicate.
    #[derive(Default)]
    struct Trace {
        next: u64,
        textures: BTreeMap<TextureId, (HostPlanTexture, Arc<DecodedImage>)>,
    }

    struct Sink(Rc<RefCell<Trace>>);

    impl HostTextureSink for Sink {
        fn stream_id(&self) -> u64 {
            17
        }
        fn cache_byte_limit(&self) -> usize {
            16 * 1024 * 1024
        }
        fn reserve_texture_bytes(&self, bytes: usize, temporary_bytes: usize) -> Result<()> {
            if bytes > self.cache_byte_limit() || temporary_bytes > self.cache_byte_limit() {
                return Err(EthornellError::Other("test resource budget".into()));
            }
            Ok(())
        }
        fn put_texture(
            &mut self,
            previous: Option<&TextureHandle>,
            pixels: HostTexturePixels<'_>,
            known_opaque: bool,
        ) -> Result<TextureHandle> {
            let image = Arc::new(match pixels {
                HostTexturePixels::Owned(image) => image,
                HostTexturePixels::Borrowed(image) => image.clone(),
            });
            let mut trace = self.0.borrow_mut();
            let (id, revision) = if let Some(previous) = previous {
                (previous.id, trace.textures[&previous.id].0.revision + 1)
            } else {
                trace.next += 1;
                (trace.next, 1)
            };
            let descriptor = HostPlanTexture {
                stream: self.stream_id(),
                id,
                revision,
                width: image.width,
                height: image.height,
                opaque: known_opaque,
            };
            trace.textures.insert(id, (descriptor, image));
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

    fn authored_program() -> Vec<u8> {
        // Real native graph bitmap allocation, first background color,
        // view attach, input loop, save, second actual bitmap mutation.
        let mut bp = vec![
            0, 10, 1, 0x20, 3, 1, 0x58, 2, 0, 1, 0x90, 0x11, 0, 10, 2, 0, 0, 0xc8, 0, 0x90, 0x13,
            0, 10, 0x90, 0x40, 0, 1, 0, 1, 0x90, 0x4c,
        ];
        let start = bp.len();
        bp.extend([0x80, 0x5f, 0, 13, 0x80, 0x11]);
        let jump = (start as i64 - bp.len() as i64) as i16 as u16;
        bp.extend([0x15, 0x09, jump as u8, (jump >> 8) as u8, 0x80, 0x81]);
        bp.extend([
            0, 10, 2, 0, 0xc8, 0, 0, 0x90, 0x13, 0, 10, 0x90, 0x40, 0, 1, 0x90, 0, 0x80, 0x5f, 0x17,
        ]);
        bp
    }

    #[test]
    fn authored_vm_plan_retains_texture_revisions_without_full_frame() {
        let a = Arc::new(Saves::default());
        let b = Arc::new(Saves::default());
        let trace = Rc::new(RefCell::new(Trace::default()));
        let bp = authored_program();
        let mut cpu = session_with_bp(&a, &bp);
        let mut plan = session_with_bp(&b, &bp);
        plan.enable_render_plan(Box::new(Sink(trace.clone())))
            .unwrap();
        for tick in [0, 16_000_000] {
            cpu.step(tick).unwrap();
            plan.step(tick).unwrap();
            assert_eq!(cpu.take_pcm(), plan.take_pcm());
        }
        let red = cpu.take_frame_lease().unwrap();
        assert_eq!(&red.rgba()[..4], &[200, 0, 0, 255]);
        let initial = plan.take_render_plan().unwrap();
        assert_eq!(initial.stream_id(), 17);
        assert_eq!(initial.size(), [800, 600]);
        assert_eq!(initial.textures().len(), 1);
        let desc = initial.textures()[0];
        let retained = trace.borrow().textures[&desc.id].1.clone();
        assert_eq!(retained.rgba, red.rgba());
        assert!(plan.take_frame_lease().is_none());
        assert!(plan.take_render_plan().is_none());
        assert!(b.0.lock().unwrap().is_empty());
        for game in [&mut cpu, &mut plan] {
            game.input(4, 0., 0., 27, 0.).unwrap();
            game.step(32_000_000).unwrap();
            game.input(5, 0., 0., 27, 0.).unwrap();
        }
        assert!(plan.take_render_plan().is_none());
        assert!(b.0.lock().unwrap().is_empty());
        for game in [&mut cpu, &mut plan] {
            game.input(4, 0., 0., 13, 0.).unwrap();
            game.step(48_000_000).unwrap();
        }
        assert_eq!(cpu.take_pcm(), plan.take_pcm());
        let green = cpu.take_frame_lease().unwrap();
        assert_eq!(&green.rgba()[..4], &[0, 200, 0, 255]);
        let next = plan.take_render_plan().unwrap();
        assert!(next.sequence() > initial.sequence());
        assert_eq!(next.textures().len(), 1);
        let new = next.textures()[0];
        assert_eq!(new.id, desc.id);
        assert!(new.revision > desc.revision);
        assert_eq!(trace.borrow().textures[&new.id].1.rgba, green.rgba());
        assert_eq!(retained.rgba, red.rgba());
        assert!(
            a.0.lock()
                .unwrap()
                .keys()
                .any(|key| key.eq_ignore_ascii_case("BGI.gdb"))
        );
        assert!(
            b.0.lock()
                .unwrap()
                .keys()
                .any(|key| key.eq_ignore_ascii_case("BGI.gdb"))
        );
        assert!(plan.take_frame().is_none());
        assert!(
            plan.enable_render_plan(Box::new(Sink(trace.clone())))
                .is_err()
        );
        for game in [&mut cpu, &mut plan] {
            game.input(5, 0., 0., 13, 0.).unwrap();
            game.step(64_000_000).unwrap();
            assert!(game.is_closed());
        }
    }
}

/// Independent original Rust WGPU rendering of the exact authored ARC20/BP
/// generated by the Urgal native bridge. No Godot, native wrapper, or shared
/// render IR participates in this reference. This opt-in gate accepts only
/// the one tiny public test program, never a commercial game root.
#[cfg(all(feature = "gpu-wgpu", not(console_backend)))]
#[test]
#[ignore = "requires the generated Urgal timed ARC20 fixture and Vulkan"]
fn authored_runtime_wgpu_timed_fixture() {
    use std::{fs, path::PathBuf};
    const W: u32 = 800;
    const H: u32 = 600;
    const ROW: u32 = W * 4;
    const PADDED_ROW: u32 = ROW.div_ceil(256) * 256;
    const DIRTY: [u32; 10] = [1, 3, 4, 5, 6, 7, 8, 9, 10, 12];
    const SIZE: wgpu::Extent3d = wgpu::Extent3d {
        width: W,
        height: H,
        depth_or_array_layers: 1,
    };
    let input = PathBuf::from(std::env::var_os("ETHORNELL_TIMED_VM_INPUT").unwrap());
    let output = PathBuf::from(std::env::var_os("ETHORNELL_TIMED_VM_OUTPUT").unwrap());
    let meta = fs::symlink_metadata(&input).unwrap();
    assert!(meta.is_file() && meta.len() == 262);
    let archive = fs::read(input).unwrap();
    let fnv = archive.iter().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
    });
    // Preserve the previous portable Raw128 archive and reference exactly.
    // A separately identified authored native F0 fade uses the real integer
    // interpolation selector; these even p steps happen to be equivalent
    // in the independent WGPU reference. Odd p/alpha cases are covered by
    // the separate native bitmap oracle, not an approximation here.
    let profile=std::env::var("ETHORNELL_TIMED_VM_PROFILE").unwrap_or_else(|_|"portable-raw128".into());
    let sha=match profile.as_str() {
        "portable-raw128" => { assert_eq!(fnv,0xe87239360c003d98); "accd004b88ae2838505c5c8feb81e8287459676ef8dbcd47ea9602d324c1e620" },
        "native-f0" => { assert_eq!(fnv,0x07362182287203a8); "7a6a7973d259ad489a25646c68627ec165458961c11828cc9e1b7acb008d49cc" },
        _ => panic!("unqualified timed reference profile"),
    };
    fs::create_dir(&output).unwrap();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    assert_eq!(adapter.get_info().backend, wgpu::Backend::Vulkan);
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut host = HostRuntime::create_with_storage(
        HostConfig::new("game", "user"),
        "system.arc:ipl._bp",
        Arc::new(Files(archive.into())),
        Arc::new(Saves::default()),
        Vec::new(),
    )
    .unwrap();
    assert_eq!(host.logical_size(), [W, H]);
    host.attach_graphics(&device, &queue, format, W, H).unwrap();
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("authored-timed-runtime-reference"),
        size: SIZE,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("authored-timed-runtime-readback"),
        size: u64::from(PADDED_ROW * H),
        mapped_at_creation: false,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
    });
    host.step(0).unwrap();
    for tick in 1u32..=13 {
        host.step(u64::from(tick) * 16_000_000).unwrap();
        assert_eq!(host.is_closed(), tick == 13);
        assert!(host.take_frame_lease().is_none());
        if tick == 13 {
            break;
        }
        let mut encoder = device.create_command_encoder(&Default::default());
        host.render_to(&view, &mut encoder).unwrap();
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
                    bytes_per_row: Some(PADDED_ROW),
                    rows_per_image: Some(H),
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
        let mut rgba = Vec::with_capacity((ROW * H) as usize);
        {
            let mapped = read.slice(..).get_mapped_range().unwrap();
            for row in mapped.chunks_exact(PADDED_ROW as usize) {
                rgba.extend_from_slice(&row[..ROW as usize]);
            }
        }
        read.unmap();
        // Use the authored timing and colors, not another renderer's pixels.
        // Tick 2 and 11 retain the last image without any new visual command.
        let green = match tick {
            3..=10 => ((tick - 2) * 25) as u8,
            11 => 200,
            _ => 0,
        };
        let expected = [200 - green, green, 0, 255];
        assert_eq!(rgba.len(), (W * H * 4) as usize);
        if let Some((i, pixel)) = rgba
            .chunks_exact(4)
            .enumerate()
            .find(|(_, p)| *p != expected)
        {
            panic!("Vulkan timed frame {tick}, pixel {i}: {pixel:?} != {expected:?}");
        }
        if DIRTY.contains(&tick) {
            fs::write(output.join(format!("frame-{tick}.rgba")), &rgba).unwrap();
        }
    }
    fs::write(
        output.join("manifest.json"),
        serde_json::to_vec(&serde_json::json!({
            "backend": "Vulkan",
            "source": "HostRuntime.render_to",
            "archive_sha256": sha,
            "width": W, "height": H, "step_ms": 16, "vm_steps": 13,
            "dirty_ticks": DIRTY,
        }))
        .unwrap(),
    )
    .unwrap();
    println!("ETHORNELL_TIMED_RUNTIME_WGPU=PASS VM_STEPS=13 DIRTY_FRAMES=10 EXACT_RGBA VULKAN PROFILE={profile}");
}
