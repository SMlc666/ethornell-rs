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


    // Data-only generated version resource; there is no executable code or
    // commercial game material in this ordinary resource-provider fixture.
    fn version_resource(minor: u16, build: u16, compatibility: Option<u16>) -> Vec<u8> {
        fn word(b: &mut [u8], n: usize, v: u16) { b[n..n+2].copy_from_slice(&v.to_le_bytes()); }
        fn dword(b: &mut [u8], n: usize, v: u32) { b[n..n+4].copy_from_slice(&v.to_le_bytes()); }
        fn wide(s: &str) -> Vec<u8> { s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect() }
        fn align(b: &mut Vec<u8>) { while b.len()%4 != 0 { b.push(0); } }
        fn block(key: &str, value: &[u8], len: u16, ty: u16, children: &[Vec<u8>]) -> Vec<u8> {
            let mut b=vec![0;6]; b.extend(wide(key)); align(&mut b); b.extend(value);
            for child in children { align(&mut b); b.extend(child); }
            let size=b.len() as u16; word(&mut b,0,size); word(&mut b,2,len); word(&mut b,4,ty); b
        }
        let name=wide("Ethornell");
        let mut text=if build==0 { format!("Version : 1.{minor}") } else { format!("Version : 1.{minor}.{build}") };
        if let Some(c)=compatibility { text.push_str(&format!(" - Compatibility : 1.{c}")); }
        let version=wide(&text);
        let strings=block("StringFileInfo",&[],0,1,&[block("040904B0",&[],0,1,&[
            block("InternalName",&name,(name.len()/2) as u16,1,&[]),
            block("FileVersion",&version,(version.len()/2) as u16,1,&[]),
        ])]);
        let translation=block("VarFileInfo",&[],0,1,&[block("Translation",&[9,4,0xb0,4],4,0,&[])]);
        let mut fixed=vec![0;52];
        for (pos,v) in [(0,0xfeef04bd),(4,0x10000),(8,0x10000|u32::from(minor)),(12,u32::from(build)<<16),
            (16,0x10000|u32::from(minor)),(20,u32::from(build)<<16),(24,0x3f),(32,0x40004),(36,1)] { dword(&mut fixed,pos,v); }
        let info=block("VS_VERSION_INFO",&fixed,52,0,&[strings,translation]);
        let mut pe=vec![0;2048]; pe[..2].copy_from_slice(b"MZ"); dword(&mut pe,0x3c,0x80);
        pe[0x80..0x82].copy_from_slice(b"PE");
        for (pos,v) in [(0x84,0x14c),(0x86,1),(0x94,224),(0x96,0x102)] { word(&mut pe,pos,v); }
        let opt=0x98;
        for (off,v) in [(0,0x10b),(40,4),(48,4),(68,2)] { word(&mut pe,opt+off,v); }
        for (off,v) in [(8,1536),(28,0x400000),(32,0x1000),(36,0x200),(56,0x2000),(60,0x200),
            (72,0x100000),(76,0x1000),(80,0x100000),(84,0x1000),(92,16),(112,0x1000),(116,(88+info.len()) as u32)] {
            dword(&mut pe,opt+off,v);
        }
        let section=opt+224; let raw=512;
        pe[section..section+5].copy_from_slice(b".rsrc");
        for (off,v) in [(8,(88+info.len()) as u32),(12,0x1000),(16,1536),(20,raw as u32),(36,0x40000040)] { dword(&mut pe,section+off,v); }
        for off in [14,38,62] { word(&mut pe,raw+off,1); }
        for (off,v) in [(16,16),(20,0x80000018),(40,1),(44,0x80000030),(64,1033),(68,72),
            (72,0x1000+88),(76,info.len() as u32),(80,1200)] { dword(&mut pe,raw+off,v); }
        pe[raw+88..raw+88+info.len()].copy_from_slice(&info);
        pe
    }

    struct VersionedFiles(BTreeMap<String, Arc<[u8]>>);
    impl ResourceFiles for VersionedFiles {
        fn list(&self) -> Vec<(String,u64)> {
            self.0.iter().map(|(n,b)|(n.clone(),b.len() as u64)).collect()
        }
        fn open(&self, path: &str) -> io::Result<Box<dyn ArchiveSource>> {
            self.0.get(path).map(|b|Box::new(Bytes(Cursor::new(b.clone()))) as Box<dyn ArchiveSource>)
                .ok_or_else(||io::Error::from(io::ErrorKind::NotFound))
        }
    }
    fn versioned_session(bp:&[u8], version:Option<(u16,u16,Option<u16>)>) -> HostRuntime {
        let mut arc=b"BURIKO ARC20".to_vec(); arc.extend_from_slice(&1u32.to_le_bytes());
        let mut entry=[0;128];
        entry[..7].copy_from_slice(b"ipl._bp");
        entry[100..104].copy_from_slice(&(bp.len() as u32).to_le_bytes());
        arc.extend(entry); arc.extend(bp);
        let mut files=BTreeMap::from([("system.arc".into(),Arc::<[u8]>::from(arc)),
            ("config.toml".into(),Arc::<[u8]>::from(&br#"[game]
api-set = "amachoco"
"#[..]))]);
        if let Some((minor,build,compat))=version {
            files.insert("fixture.exe".into(),version_resource(minor,build,compat).into());
        }
        HostRuntime::create_with_storage(HostConfig::new("game","user"),"system.arc:ipl._bp",
            Arc::new(VersionedFiles(files)),Arc::new(Saves::default()),vec![]).unwrap()
    }

    fn backml_signed_program(scales:[i32;2], delta:[i32;2], progress:i32, q4:bool) -> Vec<u8> {
        let mut bp=vec![];
        let mut call=|group:u8,id:u8,args:&[i32]|{
            for &v in args {
                if let Ok(v)=i8::try_from(v) {bp.extend([0,v as u8]);}
                else if let Ok(v)=i16::try_from(v) {bp.push(1);bp.extend(v.to_le_bytes());}
                else {bp.push(2);bp.extend(v.to_le_bytes());}
            }
            bp.extend([group,id]);
        };
        call(0x80,0x60,&[2,0,0]);
        call(0x90,0x11,&[10,3,2,1]); call(0x90,0x13,&[10,0x00284464]);
        call(0x90,0x4c,&[1,1]);
        // Fractional source and destination anchors expose independently
        // truncated inverse coordinates, not a geometric reflection.
        call(0x91,0x40,&[65536,-32768,10,32767,16384,0,scales[0],scales[1],i32::from(q4)]);
        call(0x91,0x48,&[0,0,0]);
        call(0x91,0x4a,&[0,0,delta[0],delta[1]]);
        call(0x90,0x35,&[0,progress]);
        call(0x80,0x5f,&[]); call(0x80,0x5f,&[]);
        bp.push(0x17); bp
    }
    #[test]
    fn ordinary_backml_signed_scale_requires_exact_1622_and_unsigned_inverse() {
        use ethornell_vm::render::RenderCommand;
        let cases=[
            ([-65536,65536],[-65536,32768],0,false),
            ([-65536,65536],[-65536,32768],128,true),
            ([65536,-131072],[0,65536],256,false),
            ([-65536,-131072],[-65536,65536],128,true),
            ([-1073741824,-65536],[0,-65536],256,false),
        ];
        // Independent 1.622 zero-rotation source arithmetic: the harmonic
        // interpolation is signed; inverse sampling reads its u32 bits.
        // Integer weight cases are exact dyadic fractions.
        for (scales,delta,progress,q4) in cases {
            let mut game=versioned_session(&backml_signed_program(scales,delta,progress,q4),Some((622,0,Some(72))));
            let trace=Rc::new(RefCell::new(Trace::default()));
            game.enable_render_plan(Box::new(Sink(trace.clone()))).unwrap();
            game.step(0).unwrap();
            game.step(16_000_000).unwrap();
            let plan=game.take_render_plan().expect("ordinary strict BackML plan");
            assert!(!plan.has_unrecovered_blend()); assert!(game.take_frame().is_none());
            let mut count=0;
            for command in plan.commands() {
                if let RenderCommand::DrawTexture{native_rgbx_fixed16_sample:Some(axis),texture,..}=&command.draw {
                    count+=1;
                    let inverse:[f64;2]=std::array::from_fn(|i|{
                        let (a,b)=(f64::from(scales[i]), f64::from(scales[i]+delta[i]));
                        let t=f64::from(progress)/256.0;
                        let raw=(a*b/(b*(1.0-t)+a*t)).trunc() as i32 as u32;
                        65536.0/f64::from(raw)
                    });
                    assert_eq!(axis.start_q16,[(32767.0-inverse[0]*65536.0).trunc() as i32,
                        (16384.0+inverse[1]*32768.0).trunc() as i32]);
                    assert_eq!(axis.step_x_q16,[(inverse[0]*65536.0).trunc() as i32,0]);
                    assert_eq!(axis.step_y_q16,[0,(inverse[1]*65536.0).trunc() as i32]);
                    assert_eq!(axis.bilinear_q4,q4);
                    let trace=trace.borrow();
                    let (descriptor,image)=&trace.textures[texture];
                    assert_eq!([descriptor.width,descriptor.height],[3,2]); assert_eq!(image.rgba.len(),24);
                }
            }
            assert_eq!(count,1);
        }
        let invalid=[
            (Some((622,1,Some(72))),[-65536,65536],[0,0]),
            (Some((656,3,Some(72))),[-65536,65536],[0,0]),
            (Some((622,0,Some(71))),[-65536,65536],[0,0]),
            (Some((622,0,None)),[-65536,65536],[0,0]),
            (None,[-65536,65536],[0,0]),
            (Some((622,0,Some(72))),[-65536,65536],[131072,0]),
            (Some((622,0,Some(72))),[-65536,65536],[65536,0]),
            (Some((622,0,Some(72))),[i32::MIN,65536],[-1,0]),
        ];
        for (version,scales,delta) in invalid {
            let mut game=versioned_session(&backml_signed_program(scales,delta,128,false),version);
            game.enable_render_plan(Box::new(Sink(Rc::new(RefCell::new(Trace::default()))))).unwrap();
            let result=game.step(0).and_then(|()|game.step(16_000_000));
            assert!(result.is_err(),"unsupported signed domain must refuse: {version:?} {scales:?} {delta:?}");
            assert!(game.take_frame().is_none());
        }
        // A finite crossing is still unqualified on the older 1.622
        // profile, not merely refused at its singular midpoint.
        let mut game=versioned_session(&backml_signed_program([-65536,65536],[131072,0],64,false),Some((622,0,Some(72))));
        game.enable_render_plan(Box::new(Sink(Rc::new(RefCell::new(Trace::default()))))).unwrap();
        assert!(game.step(0).and_then(|()|game.step(16_000_000)).is_err());
    }

    #[test]
    fn ordinary_backml_16562_signed_and_finite_cross_sign_scales() {
        use ethornell_vm::render::RenderCommand;
        let cases=[
            ([-65536,65536],[-65536,32768],128,true),
            ([-65536,-131072],[-65536,65536],128,true),
            ([-65536,65536],[131072,0],64,false),
            ([-65536,65536],[131072,0],192,true),
            ([65536,65536],[-131072,0],64,true),
            ([65536,65536],[-131072,0],192,false),
            ([-131072,65536],[196608,0],85,false),
            ([-131072,65536],[196608,0],86,true),
            ([i32::MIN,65536],[0,0],128,true),
        ];
        let version=Some((656,2,Some(72)));
        for (scales,delta,progress,q4) in cases {
            let mut game=versioned_session(&backml_signed_program(scales,delta,progress,q4),version);
            let trace=Rc::new(RefCell::new(Trace::default()));
            game.enable_render_plan(Box::new(Sink(trace))).unwrap();
            game.step(0).unwrap();
            game.step(16_000_000).unwrap();
            let plan=game.take_render_plan().expect("ordinary strict current BackML plan");
            assert!(!plan.has_unrecovered_blend()); assert!(game.take_frame().is_none());
            let mut count=0;
            for command in plan.commands() {
                if let RenderCommand::DrawTexture{native_rgbx_fixed16_sample:Some(axis),..}=&command.draw {
                    count+=1;
                    let inverse:[f64;2]=std::array::from_fn(|i|{
                        let a=i128::from(scales[i]);let b=a+i128::from(delta[i]);
                        let t=i128::from(progress);
                        let raw=(256*a*b/(b*(256-t)+a*t)) as i32 as u32;
                        65536.0/f64::from(raw)
                    });
                    assert_eq!(axis.start_q16,[(32767.0-inverse[0]*65536.0).trunc() as i32,
                        (16384.0+inverse[1]*32768.0).trunc() as i32]);
                    assert_eq!(axis.step_x_q16,[(inverse[0]*65536.0).trunc() as i32,0]);
                    assert_eq!(axis.step_y_q16,[0,(inverse[1]*65536.0).trunc() as i32]);
                    assert_eq!(axis.bilinear_q4,q4);
                }
            }
            assert_eq!(count,1);
        }
        // The current renderer arithmetic is known, but zero endpoints,
        // wrapped additions and indefinite SSE conversion are not silently
        // treated as equivalent to a legitimate finite signed word.
        for (scales,delta,progress) in [
            ([-65536,65536],[131072,0],128),
            ([-65536,65536],[65536,0],64),
            ([i32::MIN,65536],[-1,0],128),
            ([-1_000_000_000,65536],[2_000_000_000,0],127),
        ] {
            let mut game=versioned_session(&backml_signed_program(scales,delta,progress,false),version);
            game.enable_render_plan(Box::new(Sink(Rc::new(RefCell::new(Trace::default()))))).unwrap();
            let result=game.step(0).and_then(|()|game.step(16_000_000));
            assert!(result.is_err(),"unqualified signed current domain must refuse");
            assert!(game.take_frame().is_none());
        }
    }

    fn neutral_effector_program(background:bool,edge:Option<i32>,radius:i32)->Vec<u8>{
        let mut bp=vec![];
        let mut call=|group:u8,id:u8,args:&[i32]|{
            for &v in args {
                if let Ok(v)=i8::try_from(v) {bp.extend([0,v as u8]);}
                else if let Ok(v)=i16::try_from(v) {bp.push(1);bp.extend(v.to_le_bytes());}
                else {bp.push(2);bp.extend(v.to_le_bytes());}
            }
            bp.extend([group,id]);
        };
        call(0x80,0x60,&[2,0,0]);
        call(0x90,0x11,&[10,if background{800}else{3},if background{600}else{2},1]);
        call(0x90,0x13,&[10,0x00284464]);
        call(0x90,0x4c,&[1,1]);
        if background {
            // Nonuniform raw BackGRD source; actual horizontal shader
            // output cannot be replaced by an unprocessed CPU copy.
            call(0x90,0x11,&[11,400,600,1]);call(0x90,0x13,&[11,0x00dc0f6a]);
            call(0x90,0x18,&[10,400,0,11,128,0]);
            call(0x90,0x46,&[10,0,4]);
        }
        else { call(0x91,0x40,&[0,0,10,0,0,0,65536,65536,0]); }
        if let Some(edge)=edge {
            call(0x91,0x60,&[]);
            call(0x91,0x66,&[0x91000000u32 as i32,edge,radius,100]);
        }
        call(0x80,0x5f,&[]); call(0x80,0x5f,&[]);
        bp.push(0x17);bp
    }

    #[test]
    fn ordinary_neutral_effector_does_not_replace_the_native_prefix() {
        use ethornell_vm::render::RenderCommand;
        let version=Some((656,2,Some(72)));
        // The actual main-target raw BackML path is not a precomposited
        // CPU texture. A neutral gradient must not replace it with a
        // generic full-screen scratch image.
        let mut differences=vec![];
        for background in [false,true] {for edge in [0,1] {
            let traces:Vec<_>=[None,Some(edge)].into_iter().map(|effect|{
                let mut game=versioned_session(&neutral_effector_program(background,effect,0),version);
                let trace=Rc::new(RefCell::new(Trace::default()));
                game.enable_render_plan(Box::new(Sink(trace.clone()))).unwrap();
                game.step(0).unwrap(); game.step(16_000_000).unwrap();
                let plan=game.take_render_plan().expect("ordinary BackML plan, neutral effect");
                assert!(!plan.has_unrecovered_blend()); assert!(game.take_frame().is_none());
                let images:Vec<_>=plan.commands().iter().filter_map(|command|
                    if let RenderCommand::DrawTexture{texture,..}=command.draw{
                        let trace=trace.borrow(); let (info,image)=&trace.textures[&texture];
                        Some(([info.width,info.height],image.rgba.clone()))
                    }else{None}).collect();
                (plan.commands().to_vec(),images)
            }).collect();
            if traces[1]!=traces[0] {
                differences.push((background,edge,
                    traces[1].1.iter().map(|v|v.0).collect::<Vec<_>>(),
                    traces[0].1.iter().map(|v|v.0).collect::<Vec<_>>()));
            }
            assert_eq!(traces[0].1.len(),1);
            assert_eq!(traces[0].1[0].0,if background{[800,600]}else{[3,2]});
        }}
        assert!(differences.is_empty(),"neutral effector replaced or changed a native prefix: {differences:?}");
    }

    fn authored_rain_program(mask:Option<(i32,i32,i32)>,mutate:bool) -> Vec<u8> {
        let mut bp=vec![];
        let mut call=|group:u8,id:u8,args:&[i32]|{
            for &v in args {
                if let Ok(v)=i8::try_from(v) {bp.extend([0,v as u8]);}
                else if let Ok(v)=i16::try_from(v) {bp.push(1);bp.extend(v.to_le_bytes());}
                else {bp.push(2);bp.extend(v.to_le_bytes());}
            }
            bp.extend([group,id]);
        };
        let rain=0xc1000000u32 as i32;
        call(0x80,0x60,&[2,0,0]);
        call(0x80,0x00,&[1]);
        call(0xc0,0x40,&[64,48]);
        call(0xc0,0x46,&[rain,-100,300,1000,100,-1000,2000]);
        call(0xc0,0x47,&[rain,60]);call(0xc0,0x48,&[rain,350]);
        call(0xc0,0x49,&[rain,0xffc05a28u32 as i32]);
        call(0xc0,0x4a,&[rain,4]);call(0xc0,0x4b,&[rain,20]);
        call(0xc0,0x4c,&[rain,0,0,0]);call(0xc0,0x4d,&[rain,0,0,0]);
        call(0xc0,0x4e,&[rain,100]);call(0xc0,0x42,&[rain,40]);
        let (selector,p)=if let Some((gate,selector,p))=mask{
            call(0x90,0x11,&[30,64,48,3]);call(0x90,0x13,&[30,gate]);call(0xc0,0x43,&[rain,30]);(selector,p)
        }else{(1,0)};
        call(0xc0,0x44,&[rain,1]);call(0xc0,0x45,&[rain,0,0,selector,p,100]);
        call(0xc0,0x4f,&[1,60]);call(0x80,0x5f,&[]);
        if mutate{
            call(0x90,0x13,&[30,255]);call(0x80,0x5f,&[]);
            call(0x90,0x12,&[30]);call(0x90,0x11,&[30,64,48,3]);call(0x90,0x13,&[30,1]);call(0x80,0x5f,&[]);
            call(0xc0,0x43,&[rain,30]);call(0x80,0x5f,&[]);
            call(0xc0,0x44,&[rain,0]);call(0x80,0x5f,&[]);
            call(0xc0,0x44,&[rain,1]);call(0x80,0x5f,&[]);
        }
        for _ in 0..8{call(0x80,0x5f,&[]);}
        bp.push(0x17);bp
    }

    #[test]
    fn ordinary_current_unmasked_rain_is_a_native_retained_argb_plane() {
        use ethornell_vm::render::{NativeRgbxRawProfile,RenderCommand};
        let version=Some((656,2,Some(72)));
        let mut game=versioned_session(&authored_rain_program(None,false),version);
        let trace=Rc::new(RefCell::new(Trace::default()));
        game.enable_render_plan(Box::new(Sink(trace.clone()))).unwrap();
        game.step(0).unwrap();
        let _=game.take_render_plan();
        game.step(16_000_000).unwrap();
        let _=game.take_render_plan(); // bootstrap config, before the next native sample
        game.step(32_000_000).unwrap();
        let plan=game.take_render_plan().expect("actual retained rain redraw");
        let draws:Vec<_>=plan.commands().iter().filter_map(|command|
            if let RenderCommand::DrawTexture{texture,native_rgbx_parameter,native_rgbx_raw_profile:Some(NativeRgbxRawProfile::Bgi16562ArgbToRgbx),linear_sampling:false,..}=command.draw{
                let trace=trace.borrow();let (info,image)=&trace.textures[&texture];
                Some(([info.width,info.height],native_rgbx_parameter,image.rgba.clone()))
            }else{None}).collect();
        assert_eq!(draws.len(),1,"unmasked native rain is one retained screen bitmap, not zero fake drops");
        assert_eq!(draws[0].0,[64,48]);
        assert_eq!(draws[0].1,Some(0));
        assert!(draws[0].2.chunks_exact(4).any(|p|p[3]!=0),"actual native stage emits visible line samples");
        let hash=draws[0].2.iter().fold(0xcbf29ce484222325u64,|h,&b|(h^u64::from(b)).wrapping_mul(0x100000001b3));
        assert_eq!(hash,0x8034abb30ffe2146); // independent original ordered line fixture, 2 stages
        for (time,expected) in [(48_000_000,0x65304116f5e5f4a7u64),(64_000_000,0xfb1c09fe92504da8),(80_000_000,0xc3f9c56086fba5ca),(96_000_000,0xa0c986aff587eaa5)]{
            game.step(time).unwrap();let plan=game.take_render_plan().expect("clocked retained plane commit");
            let draw=plan.commands().iter().find_map(|c|if let RenderCommand::DrawTexture{texture,native_rgbx_parameter:Some(0),native_rgbx_raw_profile:Some(NativeRgbxRawProfile::Bgi16562ArgbToRgbx),..}=c.draw{Some(texture)}else{None}).unwrap();
            let hash=trace.borrow().textures[&draw].1.rgba.iter().fold(0xcbf29ce484222325u64,|h,&b|(h^u64::from(b)).wrapping_mul(0x100000001b3));
            assert_eq!(hash,expected,"actual plane at {time}ns");
            assert!(!plan.has_unrecovered_blend());assert!(game.take_frame().is_none());
        }
        assert!(!plan.has_unrecovered_blend());assert!(game.take_frame().is_none());
    }

    #[test]
    fn ordinary_current_rain_uses_distinct_live_binary_mask_receipts(){
        use ethornell_vm::render::{HostPlanBlend,NativeRgbxMaskKind,NativeRgbxRawProfile,RenderCommand};
        let version=Some((656,2,Some(72)));
        for (gate,selector,p,expected_blend) in [
            (0,1,0,HostPlanBlend::LegacyRgbxBinaryArgbGate),
            (1,0,128,HostPlanBlend::LegacyRgbxBinaryArgbGate),
            (255,1,128,HostPlanBlend::LegacyRgbxBinaryArgbGate),
            (1,0x20,255,HostPlanBlend::LegacyRgbxBinaryArgbGate),
            (1,0x80,37,HostPlanBlend::LegacyRgbxCopyInterpolation),
            (255,0xff,3,HostPlanBlend::LegacyRgbxMaskChannel),
            (0,2,64,HostPlanBlend::LegacyRgbxArithmetic),
        ]{
            let mut game=versioned_session(&authored_rain_program(Some((gate,selector,p)),false),version);
            let trace=Rc::new(RefCell::new(Trace::default()));
            game.enable_render_plan(Box::new(Sink(trace.clone()))).unwrap();
            game.step(0).unwrap();game.step(16_000_000).unwrap();let _=game.take_render_plan();
            game.step(32_000_000).unwrap();let plan=game.take_render_plan().unwrap();
            let draws=plan.commands().iter().filter_map(|c|if let RenderCommand::DrawTexture{
                texture,native_rgbx_parameter:Some(parameter),native_rgbx_raw_profile,native_rgbx_mask:Some(mask),ignore_source_alpha:false,linear_sampling:false,..
            }=c.draw{Some((c,texture,parameter,mask,native_rgbx_raw_profile))}else{None}).collect::<Vec<_>>();
            assert_eq!(draws.len(),1,"ordinary selector {selector:x}");
            let (draw,texture,parameter,mask,profile)=draws[0];
            assert_eq!(profile,(!matches!(selector,0|1|0x20)).then_some(NativeRgbxRawProfile::Bgi16562ArgbToRgbx));
            assert_eq!(draw.blend,Some(expected_blend));assert_eq!(parameter,p as u16);
            assert_eq!(mask.kind,NativeRgbxMaskKind::BinaryArgbGate{direct:matches!(selector,0|1|0x20)});
            assert_eq!(mask.mask_src,[0.0,0.0,1.0,1.0]);
            let trace=trace.borrow();
            let source=&trace.textures[&texture].1;
            let hash=source.rgba.iter().fold(0xcbf29ce484222325u64,|h,&b|(h^u64::from(b)).wrapping_mul(0x100000001b3));
            assert_eq!(hash,0x8034abb30ffe2146);
            assert!(trace.textures[&mask.mask_texture].1.rgba.chunks_exact(4).all(|pixel|pixel[0]==gate as u8));
            assert!(!plan.has_unrecovered_blend());assert!(game.take_frame().is_none());
        }
    }

    #[test]
    fn ordinary_current_rain_rebind_and_hidden_clock_are_live(){
        use ethornell_vm::render::RenderCommand;
        let mut game=versioned_session(&authored_rain_program(Some((1,1,0)),true),Some((656,2,Some(72))));
        let trace=Rc::new(RefCell::new(Trace::default()));
        game.enable_render_plan(Box::new(Sink(trace.clone()))).unwrap();
        game.step(0).unwrap();
        for (time,expected_gate,expected_plane) in [
            (16_000_000,Some(1),None),
            (32_000_000,Some(255),Some(0x8034abb30ffe2146u64)),
            (48_000_000,None,None), // stale bound descriptor generation, not unmasked fallback
            (64_000_000,Some(1),Some(0xfb1c09fe92504da8)),
            (80_000_000,None,None), // hidden continues native simulation
            (96_000_000,Some(1),Some(0xa0c986aff587eaa5)),
        ] {
            game.step(time).unwrap();
            let plan=game.take_render_plan().expect("ordinary committed native frame");
            let draws:Vec<_>=plan.commands().iter().filter_map(|c|if let RenderCommand::DrawTexture{texture,native_rgbx_mask:Some(mask),..}=c.draw{
                Some((texture,mask.mask_texture))
            }else{None}).collect();
            if let Some(gate)=expected_gate{
                assert_eq!(draws.len(),1,"gate at {time}");
                let trace=trace.borrow();
                assert!(trace.textures[&draws[0].1].1.rgba.chunks_exact(4).all(|p|p[0]==gate));
                if let Some(expect)=expected_plane{
                    let hash=trace.textures[&draws[0].0].1.rgba.iter().fold(0xcbf29ce484222325u64,|h,&b|(h^u64::from(b)).wrapping_mul(0x100000001b3));
                    assert_eq!(hash,expect);
                }
            }else{
                assert!(draws.is_empty(),"stale/hidden native draw must be removed");
                assert!(!plan.commands().iter().any(|c|matches!(c.draw,RenderCommand::DrawTexture{..})));
            }
            assert!(game.take_frame().is_none());
        }
    }

    fn authored_particle_retained_program() -> Vec<u8> {
        authored_particle_display_program(0xffb06020u32 as i32, [5,3,0x80,0,100])
    }

    fn authored_particle_display_program(color:i32, display:[i32;5]) -> Vec<u8> {
        let mut bp=vec![];
        let mut call=|group:u8,id:u8,args:&[i32]|{
            for &v in args{
                if let Ok(v)=i8::try_from(v){bp.extend([0,v as u8]);}
                else if let Ok(v)=i16::try_from(v){bp.push(1);bp.extend(v.to_le_bytes());}
                else{bp.push(2);bp.extend(v.to_le_bytes());}
            }
            bp.extend([group,id]);
        };
        let particle=0xc0000000u32 as i32;
        call(0x80,0x60,&[2,0,0]);call(0x80,0x00,&[1]);
        call(0x90,0x11,&[30,7,5,2]);call(0x90,0x13,&[30,color]);
        call(0xc0,0x00,&[64,48]);call(0xc0,0x24,&[0,30]);
        // One live native snow particle; fixed8 X advances three pixels
        // per simulation stage, no random position or camera rotation.
        call(0xc0,0x25,&[0,0,0,0,3*256*256,0,0,0,0,0,0]);
        call(0xc0,0x0b,&[particle,0,0,0,0,0,0,80,32,24]);
        call(0xc0,0x20,&[particle,0,1,0]);call(0xc0,0x09,&[particle,0]);
        call(0xc0,0x05,&[particle,0,0,0x80,0,10]);call(0x80,0x5f,&[]);
        call(0xc0,0x08,&[particle]);call(0x80,0x5f,&[]);
        // Native C0:05 is display-only even while the world advances.
        call(0xc0,0x05,&[particle,display[0],display[1],display[2],display[3],display[4]]);call(0x80,0x5f,&[]);
        call(0xc0,0x08,&[particle]);call(0x80,0x5f,&[]);
        for _ in 0..4{call(0x80,0x5f,&[]);}bp.push(0x17);bp
    }

    #[test]
    fn ordinary_current_particle_display_does_not_commit_live_world(){
        use ethornell_vm::render::RenderCommand;
        let mut game=versioned_session(&authored_particle_retained_program(),Some((656,2,Some(72))));
        let trace=Rc::new(RefCell::new(Trace::default()));game.enable_render_plan(Box::new(Sink(trace.clone()))).unwrap();
        game.step(0).unwrap();game.step(16_000_000).unwrap();let _=game.take_render_plan();
        let sample=|game:&mut HostRuntime,time:u64|{
            game.step(time).unwrap();
            let plan=game.take_render_plan().expect("current native particle presentation");
            let (id,x,y)=plan.commands().iter().find_map(|row|if let RenderCommand::DrawTexture{texture,x,y,width,height,..}=row.draw{
                if width==64.0&&height==48.0{Some((texture,x,y))}else{None}
            }else{None}).expect("one retained screen plane");
            let t=trace.borrow();let (descriptor,pixels)=&t.textures[&id];
            let hash=pixels.rgba.iter().fold(0xcbf29ce484222325u64,|h,&b|(h^u64::from(b)).wrapping_mul(0x100000001b3));
            assert!(pixels.rgba.chunks_exact(4).any(|p|p[3]!=0),"genuine nonempty source plane");
            (id,descriptor.revision,hash,x,y)
        };
        let first=sample(&mut game,32_000_000);
        let display=sample(&mut game,48_000_000);
        assert_eq!([display.3,display.4],[5.0,3.0]);
        assert_eq!((display.0,display.1,display.2),(first.0,first.1,first.2),"display setter must retain exact committed source until native commit");
        let next=sample(&mut game,64_000_000);
        assert_ne!(next.2,first.2,"next explicit native commit publishes the advanced world");
    }

    #[test]
    fn ordinary_current_particle_final_uses_exact_shared_retained_raw_profile(){
        use ethornell_vm::render::{HostPlanBlend,RenderCommand,NativeRgbxRawProfile};
        for (index,mode,parameter) in [(0,0,27),(1,1,0),(2,0x20,128),(3,0x80,0),
            (4,6,27),(5,8,128),(6,0xff,3),(7,0xc1,128)] {
            let color=if index&1==0{0xfeb06020u32}else{0xff20b060u32};
            let display=[if index&1==0{-31}else{5},if index%3==0{-20}else{3},mode,parameter,100];
            let bp=authored_particle_display_program(color as i32,display);
            let mut game=versioned_session(&bp,Some((656,2,Some(72))));
            let trace=Rc::new(RefCell::new(Trace::default()));
            game.enable_render_plan(Box::new(Sink(trace.clone()))).unwrap();
            for time in [0,16_000_000,32_000_000]{game.step(time).unwrap();let _=game.take_render_plan();}
            game.step(48_000_000).unwrap();
            let plan=game.take_render_plan().expect("real current particle main presentation");
            let mut count=0;
            for command in plan.commands(){
                if let RenderCommand::DrawTexture{texture,x,y,width,height,blend_mode,src_x,src_y,src_width,src_height,
                    native_rgbx_parameter,native_rgbx_raw_profile,native_rgbx_mask,linear_sampling,ignore_source_alpha,..}=command.draw {
                    if width!=64.0||height!=48.0{continue;}
                    count+=1;
                    let t=trace.borrow();let source=&t.textures[&texture].1;
                    assert!(source.rgba.chunks_exact(4).any(|p|p[3]!=0),"real nonempty retained plane");
                    assert_eq!(blend_mode,mode);assert_eq!(native_rgbx_parameter,Some(parameter as u16));
                    assert_eq!(native_rgbx_raw_profile,Some(NativeRgbxRawProfile::Bgi16562ArgbToRgbx));
                    let (expected,blend)=match mode{
                        0|1|0x20=>(HostPlanBlend::LegacyRgbAlpha7,"legacy_rgb_alpha7"),
                        6|8=>(HostPlanBlend::LegacyRgbxArithmetic,"legacy_rgbx_arithmetic"),
                        0x80=>(HostPlanBlend::LegacyRgbxCopyInterpolation,"legacy_rgbx_copy_interpolation"),
                        0xff=>(HostPlanBlend::LegacyRgbxMaskChannel,"legacy_rgbx_mask_channel"),
                        0xc1=>(HostPlanBlend::LegacyRgbxFade,"legacy_rgbx_fade"),
                        _=>unreachable!(),
                    };
                    assert_eq!(command.blend,Some(expected));
                    assert!(native_rgbx_mask.is_none()&&!linear_sampling&&!ignore_source_alpha);
                    assert_eq!([x,y,width,height],[display[0]as f32,display[1]as f32,64.0,48.0]);
                    assert_eq!([src_x,src_y,src_width,src_height],[0.0,0.0,1.0,1.0]);
                    if std::env::var_os("URG_TEST_GENERATED_PARTICLE_PACKET").is_some(){
                        let rgba=source.rgba.iter().map(|b|format!("{b:02x}")).collect::<String>();
                        eprintln!("PARTICLE_SOURCE {}",serde_json::json!({"index":index,"mode":mode,"parameter":parameter,
                            "rect":[x,y,width,height],"viewport":plan.size(),"blend":blend,"source_size":[source.width,source.height],"rgba":rgba}));
                    }
                }
            }
            assert_eq!(count,1);assert!(!plan.has_unrecovered_blend());assert!(game.take_frame().is_none());
        }
    }

    #[test]
    fn ordinary_current_firefly_uses_exact_named_retained_cache() {
        verify_ordinary_current_firefly(&[
            ([7,5],[7,5],0x01d51191,0x0110e12c,2,2,128,0x685f915c8ea5a1a5),
            ([7,3],[3,5],0x1ffccce7,0x1fa2b530,2,2,128,0xd8c9bce259044f40),
        ]);
    }

    #[test]
    fn ordinary_current_firefly_uses_actual_mixed_format_cache_branch(){
        verify_ordinary_current_firefly(&[
            ([7, 5],[7, 5],0x00c77373,0xfe98ed68,1,2,128,0x315c3023986799e9),
            ([3, 3],[7, 5],0x01d5080d,0xfe64ce51,2,1,128,0x12b458bdfe5bd03a),
            ([7, 3],[3, 5],0x407e87b6,0xff51e83d,1,2,128,0xfd1bbc524aff653b),
            ([7, 3],[3, 5],0x404c7b47,0xff430bde,2,1,128,0xbcbabde813e6d9cc),
            ([7, 3],[9, 1],0xfe18a619,0x0051f4cd,1,2,128,0x6ff31dcba9f0fa29),
            ([7, 3],[9, 1],0xfed85512,0x00543dda,2,1,128,0xc59b87d55880e3d0),

        ]);
    }

    fn verify_ordinary_current_firefly(cases:&[([i32;2],[i32;2],u32,u32,i32,i32,i32,u64)]) {
        use ethornell_vm::render::{RenderCommand,NativeRgbxRawProfile};
        // Actual BP Firefly allocation, source registration, emission and
        // commit expose the independent full retained source reference.
        for &(ps,ss,pc,sc,pf,sf,mix,expected) in cases {
            let mut bp=vec![];
            let mut call=|group:u8,id:u8,args:&[i32]|{
                for &v in args{
                    if let Ok(v)=i8::try_from(v){bp.extend([0,v as u8]);}
                    else if let Ok(v)=i16::try_from(v){bp.push(1);bp.extend(v.to_le_bytes());}
                    else{bp.push(2);bp.extend(v.to_le_bytes());}
                }
                bp.extend([group,id]);
            };
            let particle=0xc0000000u32 as i32;
            call(0x80,0x60,&[2,0,0]);call(0x80,0x00,&[1]);
            call(0x90,0x11,&[30,ps[0],ps[1],pf]);call(0x90,0x13,&[30,pc as i32]);
            call(0x90,0x11,&[31,ss[0],ss[1],sf]);call(0x90,0x13,&[31,sc as i32]);
            call(0xc0,0x00,&[16,12]);call(0xc0,0x2c,&[0,30]);
            call(0xc0,0x1a,&[1,0,1,31,1,1,0,mix]);
            call(0xc0,0x2d,&[0,1000,0,0,0,0,0,0,0,0,0,0,1,0,0,1,1,0x80]);
            call(0xc0,0x0b,&[particle,0,0,0,0,0,0,80,8,6]);
            call(0xc0,0x28,&[particle,0,1,0]);
            call(0xc0,0x05,&[particle,0,0,0x80,0,100]);call(0x80,0x5f,&[]);
            call(0xc0,0x08,&[particle]);call(0x80,0x5f,&[]);
            for _ in 0..4{call(0x80,0x5f,&[]);}bp.push(0x17);
            let mut game=versioned_session(&bp,Some((656,2,Some(72))));
            let trace=Rc::new(RefCell::new(Trace::default()));
            game.enable_render_plan(Box::new(Sink(trace.clone()))).unwrap();
            for time in [0,16_000_000]{game.step(time).unwrap();let _=game.take_render_plan();}
            game.step(32_000_000).unwrap();
            let plan=game.take_render_plan().expect("real authored current Firefly frame");
            let mut count=0;
            for command in plan.commands(){
                if let RenderCommand::DrawTexture{texture,width:16.0,height:12.0,
                    native_rgbx_raw_profile:Some(NativeRgbxRawProfile::Bgi16562ArgbToRgbx),..}=command.draw{
                    count+=1;let t=trace.borrow();let src=&t.textures[&texture].1;
                    assert!(src.rgba.chunks_exact(4).any(|p|p[3]!=0),"real emitted Firefly");
                    let hash=src.rgba.iter().fold(0xcbf29ce484222325u64,|h,&b|(h^u64::from(b)).wrapping_mul(0x100000001b3));
                    assert_eq!(hash,expected,"complete retained Firefly source");
                }
            }
            assert_eq!(count,1);assert!(game.take_frame().is_none());
        }
    }

    #[test]
    fn ordinary_current_particle_selects_native_area_at_half_scale() {
        use ethornell_vm::render::{NativeRgbxRawProfile,RenderCommand};
        let mut bp=vec![];
        let mut call=|group:u8,id:u8,args:&[i32]|{
            for &v in args{
                if let Ok(v)=i8::try_from(v){bp.extend([0,v as u8]);}
                else if let Ok(v)=i16::try_from(v){bp.push(1);bp.extend(v.to_le_bytes());}
                else{bp.push(2);bp.extend(v.to_le_bytes());}
            }
            bp.extend([group,id]);
        };
        let particle=0xc0000000u32 as i32;
        call(0x80,0x60,&[2,0,0]);call(0x80,0x00,&[1]);
        // Construct the independent nonuniform 8x6 authored source through
        // actual Graph90 bitmap operations (including hidden source RGB).
        call(0x90,0x11,&[30,8,6,2]);call(0x90,0x11,&[31,1,1,2]);
        for i in 0..48usize{
            let rgba=[((i*29+5*17+3)%256)as u8,((i*63+5*11+101)%256)as u8,
                ((i*83+5*23+57)%256)as u8,[0,1,2,127,128,253,254,255][(i+5)%8]];
            let argb=u32::from_be_bytes([rgba[3],rgba[0],rgba[1],rgba[2]]);
            call(0x90,0x13,&[31,argb as i32]);
            call(0x90,0x18,&[30,(i%8)as i32,(i/8)as i32,31,0x80,0]);
        }
        call(0xc0,0x00,&[16,12]);call(0xc0,0x2c,&[0,30]);
        call(0xc0,0x2d,&[0,1000,0,0,0,0,0,0,0,0,0,0,1,0,0,1,1,0x80]);
        // Native projected z>>8 equals focal: exactly shrink16, half-scale.
        call(0xc0,0x0b,&[particle,0,0,-5242880,0,0,0,80,8,6]);
        call(0xc0,0x28,&[particle,0,1,0]);call(0xc0,0x05,&[particle,0,0,0x80,0,100]);
        call(0x80,0x5f,&[]);call(0xc0,0x08,&[particle]);call(0x80,0x5f,&[]);
        for _ in 0..4{call(0x80,0x5f,&[]);}bp.push(0x17);
        let mut game=versioned_session(&bp,Some((656,2,Some(72))));
        let trace=Rc::new(RefCell::new(Trace::default()));
        game.enable_render_plan(Box::new(Sink(trace.clone()))).unwrap();
        for time in [0,16_000_000]{game.step(time).unwrap();let _=game.take_render_plan();}
        game.step(32_000_000).unwrap();
        let plan=game.take_render_plan().expect("actual authored half-scale particle");
        let mut count=0;
        for command in plan.commands(){
            if let RenderCommand::DrawTexture{texture,width:16.0,height:12.0,
                native_rgbx_raw_profile:Some(NativeRgbxRawProfile::Bgi16562ArgbToRgbx),..}=command.draw{
                count+=1;let t=trace.borrow();let src=&t.textures[&texture].1;
                let hash=src.rgba.iter().fold(0xcbf29ce484222325u64,|h,&b|(h^u64::from(b)).wrapping_mul(0x100000001b3));
                assert_eq!(hash,0x5d58681e8a18ada1,"independent current native area mip and complete retained particle plane");
            }
        }
        assert_eq!(count,1);assert!(game.take_frame().is_none());
    }

    #[test]
    fn ordinary_current_firefly_native_internal_white_is_not_dropped(){
        // First actual emitted Fill is age0 (p256, white); next explicit
        // commit completes the one-step fade (p0, source).
        verify_ordinary_current_firefly_internal_selector(0x01543010,0xc1,
            [0xaf83bfe9d7fbb83f,0xdfb824c1555cc3a6]);
    }

    #[test]
    fn ordinary_current_firefly_native_internal_named_amd_alpha(){
        // Raw selector0 ignores fade. Both commits contain a paired
        // alpha254 branch (not raw copy), plus one scalar tail.
        verify_ordinary_current_firefly_internal_selector(0xfeb06020,0,
            [0xf9670ab78c4de663,0xf9670ab78c4de663]);
    }

    fn verify_ordinary_current_firefly_internal_selector(color:u32, mode:i32, expected:[u64;2]){
        use ethornell_vm::render::{RenderCommand,NativeRgbxRawProfile};
        let mut bp=vec![];
        let mut call=|group:u8,id:u8,args:&[i32]|{
            for &v in args{
                if let Ok(v)=i8::try_from(v){bp.extend([0,v as u8]);}
                else if let Ok(v)=i16::try_from(v){bp.push(1);bp.extend(v.to_le_bytes());}
                else{bp.push(2);bp.extend(v.to_le_bytes());}
            }
            bp.extend([group,id]);
        };
        let particle=0xc0000000u32 as i32;
        call(0x80,0x60,&[2,0,0]);call(0x80,0x00,&[1]);
        call(0x90,0x11,&[30,3,1,2]);call(0x90,0x13,&[30,color as i32]);
        call(0xc0,0x00,&[16,12]);call(0xc0,0x2c,&[0,30]);
        call(0xc0,0x2d,&[0,1000,0,0,0,0,0,0,0,0,0,0,1,0,0,1,1,mode]);
        call(0xc0,0x0b,&[particle,0,0,0,0,0,0,80,8,6]);call(0xc0,0x28,&[particle,0,1,0]);
        call(0xc0,0x05,&[particle,0,0,0x80,0,100]);call(0x80,0x5f,&[]);
        call(0xc0,0x08,&[particle]);call(0x80,0x5f,&[]);
        call(0xc0,0x08,&[particle]);call(0x80,0x5f,&[]);
        for _ in 0..4{call(0x80,0x5f,&[]);}bp.push(0x17);
        let mut game=versioned_session(&bp,Some((656,2,Some(72))));
        let trace=Rc::new(RefCell::new(Trace::default()));
        game.enable_render_plan(Box::new(Sink(trace.clone()))).unwrap();
        for time in [0,16_000_000]{game.step(time).unwrap();let _=game.take_render_plan();}
        for (time,expected) in [32_000_000,48_000_000].into_iter().zip(expected){
            game.step(time).unwrap();let plan=game.take_render_plan().unwrap();
            let mut count=0;
            for command in plan.commands(){
                if let RenderCommand::DrawTexture{texture,width:16.0,height:12.0,
                    native_rgbx_raw_profile:Some(NativeRgbxRawProfile::Bgi16562ArgbToRgbx),..}=command.draw{
                    count+=1;let t=trace.borrow();let src=&t.textures[&texture].1;
                    let hash=src.rgba.iter().fold(0xcbf29ce484222325u64,|h,&b|(h^u64::from(b)).wrapping_mul(0x100000001b3));
                    assert_eq!(hash,expected,"native current internal selector {mode:x} generated frame {time}");
                }
            }
            assert_eq!(count,1);assert!(game.take_frame().is_none());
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
    fn authored_private_window_capture_feeds_native_plan_without_cpu_frame() {
        let mut bp=Vec::new();
        let mut graph=|id:u8,args:&[i32]| {
            for arg in args {bp.push(0x02);bp.extend(arg.to_le_bytes());}
            bp.extend([0x90,id]);
        };
        let window=0xb000_0000u32 as i32;
        // Ordinary authored BP: allocate an ARGB bitmap, retain it in a
        // Window, hide the presentation, capture its private bitmap, then
        // consume that capture with the native format2 -> format1 copy.
        graph(0x11,&[10,800,600,2]);
        graph(0x13,&[10,0x8064c850u32 as i32]);
        graph(0x80,&[800,600]);
        graph(0x86,&[window,0,0,10]);
        graph(0x85,&[window,15,17,1,128,0,51]);
        graph(0x84,&[window,0]);
        graph(0x83,&[11,window]);
        graph(0x11,&[12,800,600,1]);
        graph(0x1e,&[12,0,0,11,0,0,800,600]);
        graph(0x81,&[window]);
        graph(0x40,&[12]);
        graph(0x4c,&[1,1]);
        bp.extend([0x80,0x5f,0x80,0x5f,0x17]);
        let trace=Rc::new(RefCell::new(Trace::default()));
        let mut host=session_with_bp(&Arc::new(Saves::default()),&bp);
        host.enable_render_plan(Box::new(Sink(trace.clone()))).unwrap();
        for tick in [0,16_000_000] {host.step(tick).unwrap();}
        let packet=host.take_render_plan().expect("native render packet");
        assert_eq!(packet.size(),[800,600]);
        assert_eq!(packet.textures().len(),1);
        let desc=packet.textures()[0];
        let trace=trace.borrow();
        let image=&trace.textures[&desc.id].1;
        assert_eq!((image.width,image.height),(800,600));
        // The known native 2->1 conversion applies alpha exactly once.
        // Format1's fourth lane is not a display alpha contract.
        assert!(image.rgba.chunks_exact(4).all(|pixel|pixel[..3]==[50,100,40]),
            "capture RGB was changed before the native copy: {:?}",&image.rgba[..4]);
        assert!(host.take_frame_lease().is_none());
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
