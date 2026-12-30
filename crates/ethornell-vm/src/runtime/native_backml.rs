//! CDspObjBackML::Draw41E4B0, eight private layers composed as one Back.
use super::*;
use crate::render::shared::{NativeFixed16Kind,NativeRgbxFixed16Sample};

#[derive(Debug,Clone,PartialEq)]
pub(super) struct NativeBackMlLayer {
    pub index:usize,
    pub generation:u64,
    pub key:String,
    pub region:RuntimeClipRect,
    pub axis:NativeRgbxFixed16Sample,
    pub mode:i32,
    pub parameter:u16,
}

impl RuntimeTraceApi {
    /// A BackML owner emits one ordered batch. All bitmap handles are
    /// independently generation-bound; the full-size intermediate of a
    /// non-direct record is a virtual sample, never a CPU-uploaded raster.
    pub(super) fn native_backml_layers(&self,owner:i32,size:[u32;2],origin:[i32;2])->Option<Vec<NativeBackMlLayer>>{
        let p=self.graph_object_properties.get(&owner)?;
        if !self.native_host_plan_enabled||self.display_tree.kind(owner)!=Some(NativeDisplayKind::BackMl)
            ||p.background?.class!=NativeBackgroundClass::BackMl||size.contains(&0)||size.iter().any(|&v|v>8192){return None;}
        let mut layers=Vec::new();
        if p.background?.active==0{return Some(layers);}
        let state=&self.graph91_multilayer_background;
        if state.owner!=Some(owner)||!state.active{return None;}
        if self.bitmap_formats.get(&NATIVE_SCREEN_BITMAP).copied().unwrap_or(1)!=1{return None;}
        let progress=p.native.fixed_parameter_16_16;
        for (index,record) in state.layers.iter().copied().enumerate(){
            if !record.configured||!record.enabled||self.graph_resources.get(&record.bitmap)
                .is_none_or(|r|r.generation!=record.bitmap_generation){continue;}
            if self.bitmap_formats.get(&record.bitmap)!=Some(&1){return None;}
            let (key,region)=self.resource_image_region(record.bitmap)?;
            if ![region.x,region.y,region.width,region.height].iter().all(|v|v.is_finite()&&v.fract()==0.0)
                ||region.width<=0.0||region.height<=0.0{return None;}
            let parameter=u16::try_from(record.blend_parameter).ok().filter(|p|*p<=256)?;
            let (pivot,rotation,scales)=native_backml_transform(record,progress,true)?;
            let direct=index!=0&&matches!(record.blend_mode,0|1|0x20);
            if index!=0&&parameter==256&&(direct||record.blend_mode==0xf0){continue;}
            let (mode,kind)=if index==0{(0xc0,NativeFixed16Kind::BackgroundLayer)}
                else if direct{(1,NativeFixed16Kind::BackgroundDirectLayer)}
                else if matches!(record.blend_mode,2|4|5|6|0x21|0x41|0x80|0xc0|0xc1|0xf0){
                    (record.blend_mode,NativeFixed16Kind::BackgroundLayer)
                }else{return None;};
            let offset=[f64::from(origin[0])-f64::from(record.x_16_16)/65536.0,
                f64::from(origin[1])-f64::from(record.y_16_16)/65536.0];
            let mut axis=graph::native_fixed16_inverse([0,0,size[0] as i32,size[1] as i32],
                pivot,offset,rotation,scales.map(|v|v as u32),record.transparency!=0,1,false,true)?;
            axis.kind=kind;
            layers.push(NativeBackMlLayer{index,generation:record.bitmap_generation,key:key.to_owned(),region,axis,mode,parameter});
        }
        Some(layers)
    }
}

/// Use the existing original source-motion curve and reciprocal scale
/// interpolation; narrow the strict kernel to finite, positive scales.
fn native_backml_transform(record:native_graph_sys91::Graph91MultiLayerRecord,progress:i32,strict:bool)->Option<([i32;2],i32,[i32;2])>{
    let advance=|delta:i32| match record.source_curve {
        Some(curve)=>{let weight=if (1..=15).contains(&curve){animation::target_curve_fixed_16(curve,progress)}else{progress/256};
            ((i64::from(delta)*i64::from(weight))>>16) as i32},
        None=>((i64::from(delta)*i64::from(progress as u32))>>24) as i32,
    };
    let pivot=[record.source_x.wrapping_add(advance(record.source_delta_x)),record.source_y.wrapping_add(advance(record.source_delta_y))];
    let angle=record.rotation.wrapping_add(((i64::from(record.rotation_delta)*i64::from(animation::target_curve_fixed_16(record.auxiliary_a,progress)))>>16) as i32);
    let curve=f64::from(animation::target_curve_fixed_16(record.auxiliary_b,progress))/65536.0;
    let scale=|base:i32,delta:i32|->Option<i32>{
        let end=if strict{base.checked_add(delta)?}else{base.wrapping_add(delta)};
        if strict&&(base<=0||end<=0){return None;}
        let (a,b)=(65536.0/f64::from(base),65536.0/f64::from(end));
        let v=65536.0/(a+(b-a)*curve);
        if strict&&(!v.is_finite()||v.trunc()<1.0||v.trunc()>f64::from(i32::MAX)){return None;}
        Some(v as i64 as i32)
    };
    Some((pivot,angle,[scale(record.scale_x,record.scale_delta_x)?,scale(record.scale_y,record.scale_delta_y)?]))
}

impl RuntimeTraceApi {
    pub(super) fn validate_native_backml_call(
        &self,
        id: u16,
        a: &[i32],
    ) -> crate::VmResult<()> {
        let fail = |why: &str| crate::VmError::Runtime(format!("91:{id:02X}: {why}"));
        if id != 0x40
            && self.graph90_background_class(self.current_graph_object.unwrap_or(0))
                != Some(NativeBackgroundClass::BackMl)
        {
            return Err(fail("current background is not BackML"));
        }
        if id != 0x40 && a[0] as u32 >= 8 {
            return Err(fail("layer index exceeds seven"));
        }
        if (id == 0x40 && (a[6] == 0 || a[7] == 0)) || (id == 0x47 && (a[2] == 0 || a[3] == 0)) {
            return Err(fail("scale is zero"));
        }
        if id == 0x45 && a[1] as u32 > 256 {
            return Err(fail("blend parameter exceeds256"));
        }
        if id == 0x44 && !matches!(a[1],0..=9|0x20..=0x27|0x40|0x41|0x80|0xc0|0xc1|0xf0|0xff) {
            return Err(fail("invalid blend selector"));
        }
        if matches!(id, 0x40 | 0x46) {
            let bitmap = a[if id == 0x40 { 2 } else { 1 }];
            if bitmap as u32 >= 0x4000 || !self.graph_resources.contains_key(&bitmap) {
                return Err(fail("bitmap is missing or outside registry"));
            }
        }
        Ok(())
    }

    /// Mark the BackML composite stale. Native CDspObjBackML only stores its
    /// layer fields when a script or motion changes them and composites the
    /// layers when the frame (or a capture) draws it. Rebuilding the
    /// full-screen composite on every setter cost several full resamples per
    /// frame while a pan animated position, alpha and progress together.
    pub(super) fn refresh_native_backml(&mut self) {
        self.native_backml_dirty = true;
    }

    /// Composite BackML once if a setter changed it since the last draw.
    pub(super) fn flush_native_backml(&mut self) {
        if std::mem::take(&mut self.native_backml_dirty) {
            if self.native_host_plan_enabled {
                // Preserve the graph owner/priority and discard the old
                // CPU composite. Actual raw roles are resolved every draw.
                if let Some(owner)=self.graph91_multilayer_background.owner.filter(|&owner|self.graph90_background_class(owner)==Some(NativeBackgroundClass::BackMl)){
                    let (w,h)=snapshot::runtime_frame_size(self);
                    self.install_native_map_filter_layer(owner,native_background::BACK_INACTIVE_FILL_KEY.to_owned(),w,h);
                    if let Some(layer)=self.graph_layers.get_mut(&owner){layer.x=0.0;layer.y=0.0;}
                    self.evict_graph_image_if_unreferenced(&format!("runtime:backml:{owner}"));
                }
                return;
            }
            self.rebuild_native_backml();
        }
    }

    fn rebuild_native_backml(&mut self) {
        let object = self.current_graph_object.unwrap_or(0);
        if self.graph90_background_class(object) != Some(NativeBackgroundClass::BackMl)
            || !self.graph91_multilayer_background.active
        {
            return;
        }
        let (w, h) = snapshot::runtime_frame_size(self);
        let mut out = crate::runtime::native_map_filter::blank(w, h);
        let df = self
            .bitmap_formats
            .get(&NATIVE_SCREEN_BITMAP)
            .copied()
            .unwrap_or(1);
        let progress = self
            .graph_object_properties
            .get(&object)
            .map_or(0, |p| p.native.fixed_parameter_16_16);
        for (index, record) in self
            .graph91_multilayer_background
            .layers
            .into_iter()
            .enumerate()
        {
            if !record.configured || !record.enabled {
                continue;
            }
            let Some(resource) = self
                .graph_resources
                .get(&record.bitmap)
                .filter(|r| r.generation == record.bitmap_generation)
            else {
                continue;
            };
            let _ = resource;
            let Some(source) = self.graph_bitmap_image_cow(record.bitmap) else {
                continue;
            };
            let sf = self
                .bitmap_formats
                .get(&record.bitmap)
                .copied()
                .unwrap_or(2);
            if !matches!(sf, 1 | 2) {
                continue;
            }
            // Both portable and strict host presentation consume the same
            // authored curve, pivot, rotation and reciprocal scale state.
            let Some(([source_x,source_y],angle,[sx,sy]))=native_backml_transform(record,progress,false)else{continue;};
            if sx == 0 || sy == 0 {
                continue;
            }
            let image = crate::runtime::native_effector::native_inverse_affine(
                &source,
                [w, h],
                [record.x_16_16, record.y_16_16],
                [source_x, source_y, angle, sx, sy],
                record.transparency != 0,
            );
            if index == 0 {
                // 4179B0 is a replacing transform. RGB lanes fade toward
                // black; the fourth source lane remains native payload.
                let tx = i64::from(record.x_16_16) - i64::from(source_x);
                let ty = i64::from(record.y_16_16) - i64::from(source_y);
                let native_fast = source.width >= w
                    && source.height >= h
                    && tx & 65535 == 0
                    && ty & 65535 == 0
                    && tx <= 0
                    && ty <= 0
                    && tx / 65536 + i64::from(source.width) >= i64::from(w)
                    && ty / 65536 + i64::from(source.height) >= i64::from(h)
                    && angle == 0
                    && sx == 65536
                    && sy == 65536;
                if native_fast {
                    crate::runtime::bitmap_blend::blit_mode_with_options(
                        &mut out,
                        df,
                        &image,
                        sf,
                        0,
                        0,
                        5,
                        record.blend_parameter,
                        self.native_additive_coverage,
                    );
                } else if sf == df {
                    if record.blend_parameter as u32 >= 256 {
                        out.rgba.fill(0);
                    } else {
                        out = image;
                        for pixel in out.rgba.as_chunks_mut::<4>().0 {
                            for lane in 0..3 {
                                pixel[lane] = ((i32::from(pixel[lane])
                                    * (256 - record.blend_parameter))
                                    >> 8) as u8;
                            }
                        }
                    }
                } else if sf == 1 && df == 2 {
                    out = image;
                    for p in out.rgba.as_chunks_mut::<4>().0 {
                        p[3] = 255;
                    }
                }
            } else if matches!(record.blend_mode, 0 | 1 | 32) {
                if df != 1 {
                    continue;
                }
                if sf == 1 {
                    let p = record.blend_parameter;
                    if p as u32 >= 256 {
                        continue;
                    }
                    let fast = angle % 23592960 == 0
                        && sx == 65536
                        && sy == 65536
                        && (record.x_16_16 | record.y_16_16 | source_x | source_y) & 65535 == 0;
                    for y in 0..h {
                        for x in 0..w {
                            if fast {
                                let xx =
                                    x as i64 + (source_x as i64 - record.x_16_16 as i64) / 65536;
                                let yy =
                                    y as i64 + (source_y as i64 - record.y_16_16 as i64) / 65536;
                                if xx < 0
                                    || yy < 0
                                    || xx >= source.width as i64
                                    || yy >= source.height as i64
                                {
                                    continue;
                                }
                            }
                            let offset = ((y * w + x) * 4) as usize;
                            for c in 0..4 {
                                out.rgba[offset + c] = (i32::from(image.rgba[offset + c])
                                    + ((i32::from(out.rgba[offset + c])
                                        - i32::from(image.rgba[offset + c]))
                                        * (p >> 1)
                                        >> 7))
                                    .clamp(0, 255)
                                    as u8;
                            }
                        }
                    }
                } else {
                    crate::runtime::bitmap_blend::blit_mode_with_options(
                        &mut out,
                        df,
                        &image,
                        sf,
                        0,
                        0,
                        1,
                        record.blend_parameter,
                        self.native_additive_coverage,
                    );
                }
            } else {
                crate::runtime::bitmap_blend::blit_mode_with_options(
                    &mut out,
                    df,
                    &image,
                    sf,
                    0,
                    0,
                    record.blend_mode,
                    record.blend_parameter,
                    self.native_additive_coverage,
                );
            }
        }
        if df == 1 {
            for pixel in out.rgba.as_chunks_mut::<4>().0 {
                pixel[3] = 255;
            }
        }
        let key = format!("runtime:backml:{object}");
        self.store_graph_image(key.clone(), out);
        self.install_native_map_filter_layer(object, key, w, h);
        // Layer destinations are private transform anchors. The Back itself
        // stays at its full-screen manager location, not the selected anchor.
        if let Some(layer) = self.graph_layers.get_mut(&object) {
            layer.x = 0.;
            layer.y = 0.;
        }
    }
    pub(super) fn set_native_backml_property(
        &mut self,
        object: i32,
        property: u32,
        value: i32,
        extra: i32,
    ) -> Option<std::result::Result<(), i32>> {
        if self.graph90_background_class(object) != Some(NativeBackgroundClass::BackMl) {
            return None;
        }
        let index = self.graph91_multilayer_background.selected_layer;
        let record = &mut self.graph91_multilayer_background.layers[index];
        match property {
            0x41 => {
                if record.scale_x == 0 || record.scale_y == 0 {
                    return Some(Err(254));
                }
                record.rotation = value;
                record.rotation_delta = 0;
                record.scale_delta_x = 0;
                record.scale_delta_y = 0;
            }
            0x80 => {
                record.source_delta_x = value;
                record.source_delta_y = extra;
            }
            0x81 => record.rotation_delta = value,
            0x82 => {
                record.scale_delta_x = value;
                record.scale_delta_y = extra;
            }
            // sub_423C60 -> sub_423A80: one field of the selected layer;
            // the extra operand is ignored; other transform fields are kept.
            0x8e => record.source_curve = Some(value),
            0x8f => {
                record.auxiliary_a = value;
                record.auxiliary_b = extra;
            }
            _ => return None,
        }
        self.refresh_native_backml();
        Some(Ok(()))
    }
    pub(super) fn set_native_backml_alpha(&mut self, object: i32, value: i32) -> bool {
        if self.graph90_background_class(object) != Some(NativeBackgroundClass::BackMl) {
            return false;
        }
        let index = self.graph91_multilayer_background.selected_layer;
        self.graph91_multilayer_background.layers[index].blend_parameter = value;
        self.refresh_native_backml();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GraphApi, NativeCallFrame, NativeOpcode, Value};
    #[test]
    fn strict_backml_original_order_clip_odd_tail_and_raw_generations(){
        let manager=ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api=RuntimeTraceApi::new(manager);
        api.native_host_plan_enabled=true;api.screen_width=5;api.screen_height=3;
        let call=|api:&mut RuntimeTraceApi,g,id,args:&[i32]|GraphApi::call_graph(api,
            &mut NativeCallFrame::new(NativeOpcode{group:g,id},args.iter().copied().map(Value::Int).collect())).unwrap();
        let base=[100u8,80,60,13];let front=[200u8,100,10,27];
        api.store_runtime_bitmap(100,DecodedImage{width:5,height:3,rgba:base.repeat(15)},1);
        api.store_runtime_bitmap(101,DecodedImage{width:3,height:2,rgba:front.repeat(6)},1);
        call(&mut api,0x90,0x4c,&[1,1]);
        call(&mut api,0x91,0x40,&[0,0,100,0,0,0,65536,65536,0]);
        call(&mut api,0x91,0x45,&[0,64]);
        call(&mut api,0x91,0x46,&[1,101,0,0]);
        call(&mut api,0x91,0x47,&[1,0,65536,65536,0]);
        call(&mut api,0x91,0x43,&[1,65536,0]);
        call(&mut api,0x91,0x42,&[1,1]);
        let phases=[(0,0),(1,128),(0x20,27),(1,256),(2,128),(5,27),(0x80,0),(0xc1,128),(0xf0,128),(0xf0,256),(4,128),(6,128),(0x21,27),(0x41,0),(0xc0,27)];
        for (mode,p) in phases{
            call(&mut api,0x91,0x44,&[1,mode]);call(&mut api,0x91,0x45,&[1,p]);
            for (ox,oy,w,h) in [(0,0,5,3),(1,-1,5,3),(0,1,4,2)]{
                call(&mut api,0x90,0x11,&[102,w,h,1]);
                assert_eq!(call(&mut api,0x91,0x05,&[102,ox,oy,32767]),Value::Int(0));
                api.sync_display_tree_from_runtime();
                let mut expected=Vec::new();
                for y in 0..h{for x in 0..w{
                    let global_x=x+ox;let global_y=y+oy;
                    let base_in=(0..5).contains(&global_x)&&(0..3).contains(&global_y);
                    let source_in=(1..4).contains(&global_x)&&(0..2).contains(&global_y);
                    for c in 0..3{
                        let d=if base_in{i32::from(base[c])*192>>8}else{0};
                        let s=if source_in{i32::from(front[c])}else{0};
                        let v=match mode {
                            0|1|0x20 if p==256=>d,
                            0|1|0x20 if p!=0&&!source_in&&w%2==1&&x==w-1=>0,
                            0|1|0x20=>s+(((d-s)*(p>>1))>>7),
                            2=>(d+(s*p>>8)).min(255),
                            4=>d+(((s-256)*(p>>1)*(d*2))>>16),
                            6=>{let weighted=s*p>>8;d+weighted-(d*weighted>>8)},
                            0x21=>(d+(s*(256-p)>>8)).min(255),
                            0x41=>0,
                            5|0xc0=>s*(256-p)>>8,
                            0x80=>s,
                            0xc1=>(s*(256-p)+255*p)>>8,
                            0xf0 if p==256=>d,
                            0xf0=>s+(((d-s)*(p>>1))>>7),
                            _=>unreachable!(),
                        };
                        expected.push(v as u8);
                    }
                    expected.push(255);
                }}
                assert_eq!(api.graph_bitmap_pixels(102).unwrap().rgba,expected,"mode {mode:x} p{p} origin {ox},{oy} {w}x{h}");
                let owner=api.graph91_multilayer_background.owner.unwrap();
                assert!(!api.graph_images.contains_key(&format!("runtime:backml:{owner}")));
                let layers=api.native_backml_layers(owner,[5,3],[0,0]).unwrap();
                assert_eq!(layers[0].index,0);assert_eq!(layers[0].parameter,64);
                assert_eq!(layers.len(),if matches!(mode,0|1|0x20|0xf0)&&p==256{1}else{2});
            }
        }
        // The direct Q4 path must not inherit the nearest odd-tail zero.
        call(&mut api,0x91,0x43,&[1,32768,0]);
        call(&mut api,0x91,0x47,&[1,0,65536,65536,1]);
        for mode in [1,2]{
            call(&mut api,0x91,0x44,&[1,mode]);call(&mut api,0x91,0x45,&[1,128]);
            call(&mut api,0x90,0x11,&[102,5,3,1]);
            assert_eq!(call(&mut api,0x91,0x05,&[102,0,0,32767]),Value::Int(0));
            let mut expected=Vec::new();
            for y in 0..3{for x in 0..5{
                let cover=if y<2{match x{0|3=>8,1|2=>16,_=>0}}else{0};
                for c in 0..3{
                    let d=i32::from(base[c])*192>>8;
                    let s=i32::from(front[c])*cover>>4;
                    expected.push(if mode==1{(s+(((d-s)*64)>>7)) as u8}else{(d+(s>>1)).min(255) as u8});
                }
                expected.push(255);
            }}
            assert_eq!(api.graph_bitmap_pixels(102).unwrap().rgba,expected,"mode{mode} Q4");
        }
        let owner=api.graph91_multilayer_background.owner.unwrap();
        api.store_runtime_bitmap(101,DecodedImage{width:3,height:2,rgba:[3,4,5,0].repeat(6)},1);
        assert_eq!(api.native_backml_layers(owner,[5,3],[0,0]).unwrap().len(),1);
        call(&mut api,0x91,0x46,&[1,100,0,0]);call(&mut api,0x91,0x44,&[1,0x80]);
        let layers=api.native_backml_layers(owner,[5,3],[0,0]).unwrap();
        assert_eq!(layers.len(),2);assert_eq!(layers[0].key,layers[1].key);
        assert_ne!(layers[0].index,layers[1].index);
        call(&mut api,0x91,0x44,&[1,8]);assert!(api.native_backml_layers(owner,[5,3],[0,0]).is_none());
    }
    #[test]
    fn backml_control_captures_selected_anchor_instead_of_base_zero() {
        let manager = ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api = RuntimeTraceApi::new(manager);
        api.screen_width = 4;
        api.screen_height = 2;
        api.store_runtime_bitmap(
            100,
            DecodedImage {
                width: 4,
                height: 2,
                rgba: [100, 0, 0, 255].repeat(8),
            },
            1,
        );
        GraphApi::call_graph(
            &mut api,
            &mut NativeCallFrame::new(
                NativeOpcode {
                    group: 0x91,
                    id: 0x40,
                },
                [2 << 16, 1 << 16, 100, 2 << 16, 1 << 16, 0, 65536, 65536, 0]
                    .into_iter()
                    .map(Value::Int)
                    .collect(),
            ),
        )
        .unwrap();
        assert_eq!(api.graph_control_origin(0), ((2 << 16, 1 << 16), 0));
        api.schedule_native_cdspobj_control(
            0,
            Some((2 << 16, 1 << 16)),
            0,
            0,
            0,
            Some(256),
            1000,
            1000,
            0,
            false,
            0,
            "test",
        )
        .unwrap();
        let events = api.layer_animations.tick_native_object_controls(500);
        api.apply_native_control_events(events);
        let layer = api.graph91_multilayer_background.layers[0];
        assert_eq!((layer.x_16_16, layer.y_16_16), (2 << 16, 1 << 16));
        api.flush_native_backml();
        assert_eq!(api.graph_images["runtime:backml:0"].rgba[0], 100);
    }

    #[test]
    fn backml_source_curve_changes_pixels_and_only_updates_the_selected_layer() {
        let manager = ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api = RuntimeTraceApi::new(manager);
        api.screen_width = 2;
        api.screen_height = 2;
        let call = |api: &mut RuntimeTraceApi, g, id, args: &[i32]| {
            GraphApi::call_graph(
                api,
                &mut NativeCallFrame::new(
                    NativeOpcode { group: g, id },
                    args.iter().copied().map(Value::Int).collect(),
                ),
            )
            .unwrap()
        };
        api.store_runtime_bitmap(
            100,
            DecodedImage {
                width: 8,
                height: 8,
                rgba: (0..64).flat_map(|i| [i * 3, 0, 0, 0]).collect(),
            },
            1,
        );
        call(&mut api, 0x90, 0x4c, &[1, 1]);
        call(&mut api, 0x91, 0x40, &[0, 0, 100, 0, 0, 0, 65536, 65536, 0]);
        call(&mut api, 0x91, 0x49, &[0, 4 * 65536, 4 * 65536]);
        call(&mut api, 0x90, 0x35, &[0, 128]);
        let first_pixel = |api: &mut RuntimeTraceApi| {
            api.flush_native_backml();
            api.graph_images["runtime:backml:0"].rgba[0]
        };
        assert_eq!(
            first_pixel(&mut api),
            54,
            "legacy half-progress samples source (2,2)"
        );
        call(&mut api, 0x90, 0x38, &[0, 0x8e, 4, 123]);
        assert_eq!(
            first_pixel(&mut api),
            27,
            "quadratic half-progress samples source (1,1)"
        );
        call(&mut api, 0x90, 0x38, &[0, 0x8e, 0, -1]);
        assert_eq!(
            first_pixel(&mut api),
            54,
            "curve zero is linear; extra is ignored"
        );
        call(&mut api, 0x90, 0x38, &[0, 0x8e, 999, 0]);
        assert_eq!(
            first_pixel(&mut api),
            54,
            "unknown selectors use the same linear fallback"
        );
        call(&mut api, 0x91, 0x46, &[1, 100, 0, 0]);
        call(&mut api, 0x91, 0x47, &[1, 90 * 65536, 65536, 65536, 0]);
        call(&mut api, 0x91, 0x41, &[1]);
        call(&mut api, 0x90, 0x38, &[0, 0x8f, 2, 3]);
        let mut expected = api.graph91_multilayer_background.layers[1];
        expected.source_curve = Some(5);
        call(&mut api, 0x90, 0x38, &[0, 0x8e, 5, 999]);
        assert_eq!(api.graph91_multilayer_background.layers[1], expected);
        assert_eq!(
            api.graph91_multilayer_background.layers[0].source_curve,
            Some(999)
        );
    }

    #[test]
    fn backml_fixed_source_motion_selected_alpha_and_private_blend_execute() {
        let manager = ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api = RuntimeTraceApi::new(manager);
        api.screen_width = 4;
        api.screen_height = 2;
        let call = |api: &mut RuntimeTraceApi, g, id, args: &[i32]| {
            GraphApi::call_graph(
                api,
                &mut NativeCallFrame::new(
                    NativeOpcode { group: g, id },
                    args.iter().copied().map(Value::Int).collect(),
                ),
            )
            .unwrap()
        };
        api.store_runtime_bitmap(
            100,
            DecodedImage {
                width: 4,
                height: 2,
                rgba: vec![10, 0, 0, 0, 20, 0, 0, 0, 30, 0, 0, 0, 40, 0, 0, 0].repeat(2),
            },
            1,
        );
        api.store_runtime_bitmap(
            101,
            DecodedImage {
                width: 4,
                height: 2,
                rgba: [0, 0, 100, 0].repeat(8),
            },
            1,
        );
        call(&mut api, 0x90, 0x4c, &[1, 1]);
        call(&mut api, 0x91, 0x40, &[0, 0, 100, 0, 0, 0, 65536, 65536, 0]);
        let image = |api: &mut RuntimeTraceApi| {
            api.flush_native_backml();
            api.graph_images[&format!("runtime:backml:{}", api.current_graph_object.unwrap_or(0))]
                .clone()
        };
        assert_eq!(image(&mut api).rgba[0], 10);
        call(&mut api, 0x91, 0x49, &[0, 65536, 0]);
        call(&mut api, 0x90, 0x35, &[0, 256]);
        assert_eq!(image(&mut api).rgba[0], 20);
        call(&mut api, 0x90, 0x32, &[0, 128]);
        assert_eq!(image(&mut api).rgba[0], 10);
        assert_eq!(api.graph91_object_get_property(0, 2, 0).unwrap(), vec![128]);
        call(&mut api, 0x91, 0x46, &[1, 101, 0, 0]);
        call(&mut api, 0x91, 0x47, &[1, 0, 65536, 65536, 0]);
        call(&mut api, 0x91, 0x44, &[1, 2]);
        call(&mut api, 0x91, 0x45, &[1, 128]);
        call(&mut api, 0x91, 0x42, &[1, 1]);
        assert_eq!(&image(&mut api).rgba[..4], &[10, 0, 50, 255]);
        // Source binding is a generation, not a reusable public slot.
        api.store_runtime_bitmap(
            101,
            DecodedImage {
                width: 4,
                height: 2,
                rgba: [0, 255, 0, 0].repeat(8),
            },
            1,
        );
        api.refresh_native_backml();
        assert_eq!(&image(&mut api).rgba[..4], &[10, 0, 0, 255]);
        assert_eq!(
            api.graph_output_draw_items()
                .iter()
                .filter(|i| i.key.starts_with("runtime:backml:"))
                .count(),
            1
        );
    }
}
