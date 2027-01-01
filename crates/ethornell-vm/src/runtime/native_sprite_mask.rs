//! Sprite mode 3: configure-time format-3 mask copy and live fixed parameter.
use super::*;
use crate::GraphApi;

#[derive(Debug, Clone)]
pub(crate) struct SpriteMask {
    primary: i32,
    generation: u64,
    mask: Vec<u8>,
    width: u32,
    height: u32,
    shift: u32,
    last: Option<(u64, u32)>,
}

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) struct NativeSpriteMaskDraw{
    pub owner:i32,pub source_format:u8,pub threshold:u16,pub shift:u8,pub parameter:u16,pub direct:bool,pub current_raw:bool,
}

impl RuntimeTraceApi {
    pub(super) fn configure_sprite_mask(&mut self, args: &[i32]) -> crate::VmResult<()> {
        // sub_47D270: priority, transparency, blend mode, fixed parameter;
        // sub_462960: either bitmap invalid (1), the mask unsuitable (2).
        target_checks::priority(args[9])?;
        target_checks::effect_level(args[8])?;
        target_checks::effect_mode(args[7])?;
        target_checks::effect_level(args[6])?;
        let either = || {
            crate::VmError::Runtime(format!(
                "指定されたビットマップ [ {} , {} ] のいずれかが無効です",
                args[3], args[4]
            ))
        };
        let fail = |_: &str| either();
        let (_, source) = self.resource_image_region(args[3]).ok_or_else(either)?;
        let (width,height)=(source.width as u32,source.height as u32);
        let mask_info = self.query_bitmap_info(args[4]).ok_or_else(either)?;
        if mask_info.format != 3 {
            return Err(crate::VmError::Runtime(format!(
                "指定されたフィルタリング用ビットマップ [ {}  ] は不適切です",
                args[4]
            )));
        }
        let mask = self
            .graph_bitmap_image(args[4])
            .ok_or_else(|| fail("mask pixels are absent"))?;
        let mut copied = vec![0; width as usize * height as usize];
        for y in 0..height.min(mask.height) {
            for x in 0..width.min(mask.width) {
                copied[y as usize * width as usize + x as usize] =
                    mask.rgba[(y as usize * mask.width as usize + x as usize) * 4];
            }
        }
        let generation = self
            .graph_resources
            .get(&args[3])
            .ok_or_else(|| fail("primary binding is absent"))?
            .generation;
        if self.native_host_plan_enabled{
            // Configure-time format-3 descriptor ownership. The original mask
            // may subsequently be changed or released without changing this
            // Sprite's retained mask. Only this input table is materialized.
            let rgba=copied.iter().flat_map(|&value|[value,0,0,255]).collect();
            self.store_graph_image(format!("runtime:sprite-mask-source:{}",args[0]),DecodedImage{width,height,rgba});
        }
        self.native_sprite_masks.insert(
            args[0],
            SpriteMask {
                primary: args[3],
                generation,
                mask: if self.native_host_plan_enabled{Vec::new()}else{copied},
                width,
                height,
                shift: args[5] as u32,
                last: None,
            },
        );
        self.refresh_sprite_mask(args[0]);
        Ok(())
    }

    pub(super) fn sprite_mask_binding_current(&self, object: i32) -> bool {
        self.native_sprite_masks.get(&object).is_none_or(|s| {
            self.graph_resources
                .get(&s.primary)
                .is_some_and(|r| r.generation == s.generation)
        })
    }

    pub(super) fn sprite_mask_threshold(&self,object:i32)->Option<u32>{
        self.native_sprite_masks.get(&object)?;
        Some(self.graph_object_properties.get(&object)?.native.fixed_parameter_16_16 as u32>>16)
    }

    /// 42B54E selects the original direct 419090 path for 0/1/20,
    /// otherwise it samples the format-2 intermediate produced by 419500.
    /// Only the configured Sprite's main-display untransformed descriptor
    /// is qualified here. An unsupported child/effect/geometry is not
    /// silently presented as portable source-over.
    pub(super) fn native_sprite_mask_draw(&self,item:&RuntimeGraphDrawItem)->Option<NativeSpriteMaskDraw>{
        let owner=item.owner_object?;
        if !self.native_host_plan_enabled||self.graph90_sprite_mode(owner)!=Some(3)
            ||!self.sprite_mask_binding_current(owner)||self.native_filters.contains_key(&owner)
            ||self.aux_masked_sprites.contains_key(&owner)||item.destination_quad.is_some()||item.rotation_degrees!=0.0
            ||item.width!=item.src_width||item.height!=item.src_height
            ||![item.x,item.y,item.width,item.height,item.src_x,item.src_y].iter().all(|v|v.is_finite()&&v.fract()==0.0)
            ||item.clip.is_some_and(|c|![c.x,c.y,c.width,c.height].iter().all(|v|v.is_finite()&&v.fract()==0.0))
            ||!matches!(item.blend_mode,0|1|0x20|2|3|4|5|6|7|8|9|0x21..=0x27|0x40|0x41|0x80|0xc0|0xc1|0xf0|0xff){return None;}
        let state=self.native_sprite_masks.get(&owner)?;
        let threshold=self.sprite_mask_threshold(owner)?;
        if threshold>=256{return None;}
        let layer=self.graph_layers.get(&owner)?;
        if layer.target_surface.is_some()||layer.opacity!=1.0||layer.scale_x!=1.0||layer.scale_y!=1.0
            ||!self.graph_object_is_drawable(owner){return None;}
        let properties=self.graph_object_properties.get(&owner)?;
        let filters=self.native_sprite_color_filters(owner);
        if properties.aux_resource.is_some()||(!filters.is_empty()
            &&(!self.native_renderer_bgi_16562||!super::native_sprite_filters::NativeColorFilterPacket::valid(&filters))){return None;}
        let (source,region)=self.resource_image_region(state.primary)?;
        let source_format=*self.bitmap_formats.get(&state.primary)?;
        let parameter=self.native_rgbx_parameter(item)?;
        if !matches!(source_format,1|2)||item.ignore_source_alpha!=(source_format==1)
            ||source!=item.key||region.x!=item.src_x||region.y!=item.src_y
            ||region.width!=item.src_width||region.height!=item.src_height
            ||region.width!=state.width as f32||region.height!=state.height as f32{return None;}
        let direct=matches!(item.blend_mode,0|1|0x20)&&filters.is_empty();
        Some(NativeSpriteMaskDraw{owner,source_format:source_format as u8,
            threshold:threshold as u16,shift:if direct{(state.shift&31) as u8}else{state.shift.min(6) as u8},
            parameter,direct,current_raw:self.native_renderer_bgi_16562&&!direct})
    }

    pub(super) fn refresh_sprite_mask(&mut self, object: i32) -> bool {
        let Some(state) = self.native_sprite_masks.get(&object) else {
            return false;
        };
        if !self.sprite_mask_binding_current(object) {
            self.graph_layers.remove(&object);
            return false;
        }
        let Some(properties) = self.graph_object_properties.get(&object) else {
            return false;
        };
        let threshold = properties.native.fixed_parameter_16_16 as u32 >> 16;
        let resource = &self.graph_resources[&state.primary];
        let revision = *self.graph_image_revisions.get(&resource.key).unwrap_or(&0);
        if state.last == Some((revision, threshold)) {
            return true;
        }
        if self.native_host_plan_enabled{
            self.native_sprite_masks.get_mut(&object).unwrap().last=Some((revision,threshold));
            self.graph_redraw_requested.get_or_insert(false);
            return true;
        }
        let mut image = match self.graph_bitmap_image(state.primary) {
            Some(i) => i,
            None => return false,
        };
        let state = self.native_sprite_masks.get(&object).unwrap();
        let rgb = self.bitmap_formats.get(&state.primary) == Some(&1);
        let scale = 1i32.wrapping_shl(state.shift).wrapping_add(1);
        let limit = (threshold as i32).wrapping_mul(scale);
        for y in 0..image.height {
            for x in 0..image.width {
                let mask = if x < state.width && y < state.height {
                    state.mask[y as usize * state.width as usize + x as usize]
                } else {
                    0
                };
                let coverage = if threshold >= 256 {
                    256
                } else {
                    limit
                        .wrapping_sub(i32::from(mask).wrapping_shl(state.shift))
                        .clamp(0, 256)
                };
                let i = (y as usize * image.width as usize + x as usize) * 4;
                image.rgba[i + 3] = if rgb {
                    coverage.min(255) as u8
                } else {
                    (u32::from(image.rgba[i + 3]) * coverage as u32 >> 8) as u8
                };
            }
        }
        let key = format!("runtime:sprite-mask:{object}");
        self.store_graph_image(key.clone(), image);
        if let Some(layer) = self.graph_layers.get_mut(&object) {
            layer.key = key;
            layer.src_x = 0.0;
            layer.src_y = 0.0;
        }
        self.native_sprite_masks.get_mut(&object).unwrap().last = Some((revision, threshold));
        self.graph_redraw_requested.get_or_insert(false);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mode3_copies_mask_and_rebuilds_from_fixed_parameter() {
        let manager=ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api=RuntimeTraceApi::new(manager);
        for (bitmap,key,format,rgba) in [(1,"test:mask-primary",1,vec![100,20,30,255,80,60,40,255]),(2,"test:mask-source",3,vec![0,0,0,255,255,255,255,255])] {
            api.store_graph_image(key.into(),DecodedImage{width:2,height:1,rgba});
            api.graph_resources.insert(bitmap,RuntimeGraphResource::whole(key.into()));api.bitmap_formats.insert(bitmap,format);
        }
        let mut call=crate::NativeCallFrame::new(crate::NativeOpcode{group:0x90,id:0x50},vec![]);
        let object=GraphApi::call_graph(&mut api,&mut call).unwrap().as_i32();
        let mut call=crate::NativeCallFrame::new(crate::NativeOpcode{group:0x90,id:0x5A},[object,0,0,1,2,0,128,1,0,0].into_iter().map(crate::Value::Int).collect());
        GraphApi::call_graph(&mut api,&mut call).unwrap();
        let key=api.graph_layers[&object].key.clone();
        assert_eq!(api.graph_images[&key].rgba[3],255);assert_eq!(api.graph_images[&key].rgba[7],1);
        api.graph_resources.remove(&2);
        api.graph90_set_fixed_parameter_raw_recursive(object,256<<16);
        assert_eq!(api.graph_images[&key].rgba[7],255);
        assert!(api.sprite_mask_binding_current(object));
    }
    #[test]
    fn strict_mode3_uses_owned_mask_actual_graph91_capture_and_plain_endpoint(){
        let mut api=RuntimeTraceApi::new(ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap());
        api.native_host_plan_enabled=true;api.screen_width=4;api.screen_height=2;
        let call=|api:&mut RuntimeTraceApi,group,id,args:&[i32]|{
            let mut frame=crate::NativeCallFrame::new(crate::NativeOpcode{group,id},args.iter().copied().map(crate::Value::Int).collect());
            GraphApi::call_graph(api,&mut frame).unwrap()
        };
        let background=[30u8,180,90,255];
        let primary=[[220u8,25,80,200],[10,220,200,255],[200,40,250,1],[5,90,200,128],[50,90,10,254],[100,90,60,0]];
        let mask=[1u8,27,128,254,63,255];
        api.store_runtime_bitmap(10,DecodedImage{width:4,height:2,rgba:background.repeat(8)},1);
        call(&mut api,0x90,0x40,&[10]);call(&mut api,0x90,0x4c,&[1,1]);
        let object=call(&mut api,0x90,0x50,&[]).as_i32();
        for sf in [1,2] {
            api.store_runtime_bitmap(11,DecodedImage{width:3,height:2,rgba:primary.concat()},sf);
            for (shift,threshold,mode,p) in [(0,27,1,27),(7,128,0,128),(31,0,0x20,0),(15,1,0x80,0),
                (31,0,0x80,0),(6,255,0x80,0),(0,256,0x80,0),(6,0,0xff,0),(31,1,0xff,0),(6,128,0xff,3),(6,128,2,256)]{
                api.store_runtime_bitmap(12,DecodedImage{width:3,height:2,rgba:mask.iter().flat_map(|&v|[v,v,v,255]).collect()},3);
                call(&mut api,0x90,0x5a,&[object,-1,0,11,12,shift,threshold,mode,p,100]);
                call(&mut api,0x90,0x54,&[object,1]);
                let retained=format!("runtime:sprite-mask-source:{object}");
                let original_revision=api.graph_image_revisions[&retained];
                // Native mask ownership is detached from the source slot.
                api.store_runtime_bitmap(12,DecodedImage{width:3,height:2,rgba:[255,255,255,255].repeat(6)},3);
                api.graph90_set_fixed_parameter_raw_recursive(object,threshold<<16);
                api.sync_display_tree_from_runtime();
                let draw=api.graph_output_draw_items().into_iter().find(|d|d.owner_object==Some(object)).expect("visible Sprite mode3");
                assert_eq!(draw.key,api.resolve_resource_key(11).unwrap());
                assert_eq!(api.graph_image_revisions[&retained],original_revision);
                assert!(!api.graph_images.contains_key(&format!("runtime:sprite-mask:{object}")));
                let direct=matches!(mode,0|1|0x20);
                if threshold<256 {
                    let m=api.native_sprite_mask_draw(&draw).expect("native source mask plan");
                    assert_eq!((i32::from(m.threshold),m.direct,i32::from(m.shift)),(threshold,direct,if direct{shift&31}else{shift.min(6)}));
                }else{
                    assert!(api.native_sprite_mask_draw(&draw).is_none());assert_eq!(api.native_rgbx_parameter_draw(&draw),Some(0));
                }
                call(&mut api,0x90,0x11,&[14,4,2,1]);
                assert_eq!(call(&mut api,0x91,0x05,&[14,0,0,32767]),crate::Value::Int(0));
                let mut expected=background.repeat(8);
                for y in 0..2usize{for x in 0..2usize{
                    let i=y*3+x+1;
                    let s=primary[i];
                    let rgb:[u8;3]=if threshold>=256{
                        if sf==1{s[..3].try_into().unwrap()}else{std::array::from_fn(|c|((u32::from(s[c])*u32::from(s[3]>>1))>>7) as u8)}
                    }else if direct{
                        let cover=(threshold.wrapping_shl(shift as u32&31)).wrapping_add(threshold)
                            .wrapping_sub(i32::from(mask[i]).wrapping_shl(shift as u32&31)).clamp(0,256);
                        let k=if sf==1{cover>>1}else{(i32::from(s[3])*cover)>>9};
                        let w=(k*(256-p))>>3;
                        std::array::from_fn(|c|(i32::from(background[c])+(((i32::from(s[c])-i32::from(background[c]))*w)>>12)) as u8)
                    }else{
                        let q=shift.min(6);let cover=((threshold<<q)+threshold-(i32::from(mask[i])<<q)).clamp(0,255);
                        let alpha=if sf==1{cover}else{(i32::from(s[3])*cover)>>8};
                        if mode==0xff{
                            match p{0=>[0,0,if threshold==0{0}else{s[2]}],3=>[alpha as u8;3],_=>unreachable!()}
                        }else if mode==2{
                            std::array::from_fn(|c|(i32::from(background[c])+((i32::from(s[c])*(alpha>>1))>>7)).min(255) as u8)
                        }else{std::array::from_fn(|c|((i32::from(s[c])*(alpha>>1))>>7) as u8)}
                    };
                    expected[(y*4+x)*4..(y*4+x)*4+3].copy_from_slice(&rgb);
                }}
                assert_eq!(api.graph_bitmap_pixels(14).unwrap().rgba,expected,"sf{sf} q{shift} threshold{threshold} raw{mode} p{p}");
            }
        }
        api.store_runtime_bitmap(11,DecodedImage{width:3,height:2,rgba:primary.concat()},2);
        api.sync_display_tree_from_runtime();
        assert!(api.graph_output_draw_items().iter().all(|item|item.owner_object!=Some(object)));
    }


    #[test]
    fn current_sprite_mask_filters_and_plain_endpoint_match_actual_native_whole_capture(){
        let manager=crate::archive::ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api=RuntimeTraceApi::new(manager);
        api.native_host_plan_enabled=true;api.native_renderer_bgi_16562=true;api.screen_width=800;api.screen_height=600;
        use crate::{NativeCallFrame,NativeOpcode,Value};
        let call=|api:&mut RuntimeTraceApi,group,id,args:&[i32]|GraphApi::call_graph(api,&mut NativeCallFrame::new(
            NativeOpcode{group,id},args.iter().copied().map(Value::Int).collect())).unwrap();
        let background=[30,180,90,255];
        api.store_runtime_bitmap(10,DecodedImage{width:800,height:600,rgba:background.repeat(800*600)},1);
        call(&mut api,0x90,0x40,&[10]);call(&mut api,0x90,0x4c,&[1,1]);
        let sprite=call(&mut api,0x90,0x50,&[]).as_i32();
        let source=[[220,25,80,200],[10,220,200,255],[200,40,250,1],[5,90,200,128],[50,90,10,254],[100,90,60,0]];
        let mask=[1,27,128,254,63,255];
        for sf in [1,2]{
            api.store_runtime_bitmap(10+sf,DecodedImage{width:3,height:2,rgba:source.concat()},sf);
        }
        let filter=|api:&mut RuntimeTraceApi,slot:i32,kind:i32,strength:i32,col:i32|{
            call(api,0x90,0x38,&[sprite,0x11,((strength as u32)<<16|((kind as u32)<<8)|slot as u32) as i32,col]);
        };
        filter(&mut api,0,1,256,0xef3801);filter(&mut api,1,3,127,0);filter(&mut api,2,5,129,0x80f00419u32 as i32);
        let modes=[1,0,0x20,2,3,4,5,6,7,8,9,0x21,0x22,0x23,0x24,0x25,0x26,0x27,0x40,0x41,0x80,0xc0,0xc1,0xf0,0xff];
        // Independently evaluated actual current 419500, native 4114xx
        // post-filters, and 40B6B0 normalized complete RGBX reference.
        let changed:&[&[(usize,[u8;3])]]=&[
            &[(1600,[10,136,89]),(1601,[16,103,118]),(2400,[10,92,30])],
            &[],
            &[],
            &[(1607,[30,190,110]),(1608,[30,255,155]),(1609,[30,184,173]),(2407,[30,214,155]),(2408,[30,214,90]),(2409,[30,214,103])],
            &[],
            &[(1607,[27,166,83]),(1608,[27,172,85]),(1609,[28,171,88]),(2408,[27,168,82])],
            &[],
            &[],
            &[(1600,[7,46,23]),(1601,[7,46,23]),(2400,[7,46,23]),(2401,[7,46,23])],
            &[],
            &[(1600,[27,178,87]),(1601,[28,171,91]),(2400,[27,171,82])],
            &[],
            &[],
            &[],
            &[],
            &[(1607,[10,60,30]),(1608,[10,60,30]),(1609,[16,99,49]),(2408,[10,60,30])],
            &[],
            &[(1607,[14,101,58])],
            &[(1600,[0,0,0]),(1601,[0,0,0]),(2400,[0,0,0]),(2401,[0,0,0])],
            &[(1607,[0,0,0]),(1608,[0,0,0]),(1609,[0,0,0]),(2407,[0,0,0]),(2408,[0,0,0]),(2409,[0,0,0])],
            &[(1600,[0,83,66]),(1601,[0,4,77]),(2400,[0,34,0]),(2401,[0,0,0])],
            &[],
            &[],
            &[(1607,[29,178,89]),(1608,[29,179,89]),(1609,[29,178,90]),(2407,[29,178,89]),(2408,[29,178,89]),(2409,[29,178,89])],
            &[(1600,[0,0,0]),(1601,[0,0,0]),(2400,[0,0,0]),(2401,[0,0,0])],
            &[(1600,[10,136,90]),(2400,[10,92,30])],
            &[],
            &[],
            &[(1607,[30,191,114]),(1608,[30,255,156]),(2407,[47,210,149]),(2408,[30,214,90])],
            &[],
            &[(1607,[27,168,84]),(1608,[27,172,85]),(2408,[27,168,82])],
            &[],
            &[],
            &[(1600,[7,46,23]),(2400,[7,46,23])],
            &[],
            &[(1600,[27,178,87]),(2400,[27,171,82])],
            &[],
            &[],
            &[],
            &[],
            &[(1607,[11,67,33]),(1608,[10,60,30]),(2408,[10,60,30])],
            &[],
            &[(1607,[18,121,66])],
            &[(1600,[0,0,0]),(2400,[0,0,0])],
            &[(1607,[0,0,0]),(1608,[0,0,0]),(1609,[0,0,0]),(2407,[0,0,0]),(2408,[0,0,0]),(2409,[0,0,0])],
            &[(1600,[0,83,66]),(1601,[0,0,0]),(2400,[0,34,0]),(2401,[0,0,0])],
            &[],
            &[],
            &[(1607,[29,178,89]),(1608,[29,179,90]),(1609,[29,178,89]),(2407,[30,179,90]),(2408,[29,178,89]),(2409,[29,178,89])],
            &[(1600,[0,0,0]),(1601,[0,0,0]),(2400,[0,0,0]),(2401,[0,0,0])],
            &[(1600,[191,191,191]),(1601,[0,0,0]),(2400,[191,191,191]),(2401,[0,0,0])],
            &[(1600,[190,190,190]),(1601,[0,0,0]),(2400,[189,189,189]),(2401,[0,0,0])],
            &[(1600,[191,191,191]),(1601,[0,0,0]),(2400,[190,190,190]),(2401,[0,0,0])],
            &[(1600,[255,255,255]),(1601,[1,1,1]),(2400,[254,254,254]),(2401,[0,0,0])],
        ];
        for (i,reference) in changed.iter().enumerate(){
            let sf=1+(i/25).min(1) as i32;
            if i<50{
                let q=i%25;let mode=modes[q];
                let p=if mode==0xff{3}else if mode==0xc1{128}else{[27,128,0,255,1][q%5]};
                api.store_runtime_bitmap(20,DecodedImage{width:3,height:2,rgba:mask.iter().flat_map(|&v|[v,v,v,255]).collect()},3);
                call(&mut api,0x90,0x5a,&[sprite,if q%2==0{-1}else{7},2,10+sf,20,if q%2==0{31}else{2},[128,1,27,255,0][q%5],mode,p,300]);
                call(&mut api,0x90,0x13,&[20,255]);call(&mut api,0x90,0x54,&[sprite,1]);
            }else{match i{
                50=>{call(&mut api,0x90,0x35,&[sprite,128]);},
                51=>filter(&mut api,1,4,257,0x7f0102),
                52=>{call(&mut api,0x90,0x35,&[sprite,256]);},
                53=>{for slot in 0..3{filter(&mut api,slot,0,0,0);}},
                _=>unreachable!(),
            }}
            call(&mut api,0x90,0x11,&[14,800,600,1]);
            assert_eq!(call(&mut api,0x91,0x05,&[14,0,0,32767]),Value::Int(0));
            api.sync_display_tree_from_runtime();
            let item=api.graph_output_draw_items().into_iter().find(|d|d.owner_object==Some(sprite)).expect("visible mode3");
            if i<52{
                let receipt=api.native_sprite_mask_draw(&item).expect("qualified current mask");
                assert!(!receipt.direct&&receipt.current_raw);
                let key=format!("runtime:sprite-mask-source:{sprite}");
                assert_eq!(api.graph_images[&key].rgba.iter().step_by(4).copied().collect::<Vec<_>>(),mask);
            }else{
                assert!(api.native_sprite_mask_draw(&item).is_none());
                assert_eq!(api.native_sprite_fixed16_sample(&item,true).is_some(),i==52);
            }
            assert!(!api.graph_images.contains_key(&format!("runtime:sprite-filter:{sprite}")));
            let mut expected=background.repeat(800*600);
            for &(at,rgb) in *reference{expected[at*4..at*4+3].copy_from_slice(&rgb);}
            assert_eq!(api.graph_bitmap_pixels(14).unwrap().rgba,expected,"phase {i}");
        }
    }

}
