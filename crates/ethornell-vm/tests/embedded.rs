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
