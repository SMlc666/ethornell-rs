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

#[derive(Debug,Clone,PartialEq)]
pub(super) struct NativeBackMlPlan {
    pub clear_base:bool,
    pub layers:Vec<NativeBackMlLayer>,
}

impl RuntimeTraceApi {
    /// A BackML owner emits one ordered batch. All bitmap handles are
    /// independently generation-bound; the full-size intermediate of a
    /// non-direct record is a virtual sample, never a CPU-uploaded raster.
    pub(super) fn native_backml_layers(&self,owner:i32,size:[u32;2],origin:[i32;2])->Option<NativeBackMlPlan>{
        let p=self.graph_object_properties.get(&owner)?;
        if !self.native_host_plan_enabled||self.display_tree.kind(owner)!=Some(NativeDisplayKind::BackMl)
            ||p.background?.class!=NativeBackgroundClass::BackMl||size.contains(&0)||size.iter().any(|&v|v>8192){return None;}
        let mut plan=NativeBackMlPlan{clear_base:true,layers:Vec::new()};
        if p.background?.active==0{return Some(plan);}
        let state=&self.graph91_multilayer_background;
        if state.owner!=Some(owner)||!state.active{return None;}
        if self.bitmap_formats.get(&NATIVE_SCREEN_BITMAP).copied().unwrap_or(1)!=1{return None;}
        let progress=p.native.fixed_parameter_16_16;
        for (index,record) in state.layers.iter().copied().enumerate(){
            if !record.configured||!record.enabled||self.graph_resources.get(&record.bitmap)
                .is_none_or(|r|r.generation!=record.bitmap_generation){continue;}
            let source_format=*self.bitmap_formats.get(&record.bitmap)?;
            if !matches!(source_format,1|2){return None;}
            let (key,region)=self.resource_image_region(record.bitmap)?;
            if ![region.x,region.y,region.width,region.height].iter().all(|v|v.is_finite()&&v.fract()==0.0)
                ||region.width<=0.0||region.height<=0.0{return None;}
            let parameter=u16::try_from(record.blend_parameter).ok().filter(|p|*p<=256)?;
            let scale_domain=if self.native_renderer_bgi_16562{BackMlScaleDomain::Signed16562}
                else if self.native_backml_signed_scale_1622{BackMlScaleDomain::Signed1622}
                else{BackMlScaleDomain::Positive};
            let (pivot,rotation,scales)=native_backml_transform(record,progress,scale_domain)?;
            let direct=index!=0&&matches!(record.blend_mode,0|1|0x20);
            // Direct alpha and the same-format virtual temporary reach
            // different kernels. The latter is source-version-qualified.
            let bgi16562=self.native_renderer_bgi_16562;
            if index==0{
                if source_format==2{
                    if !bgi16562{return None;}
                    // Mismatched base: outer screen-cover clears before
                    // calling the format-restricted router. Otherwise only
                    // an inner fully covered p0 copy clears; a scaled or
                    // nonzero-parameter mismatch preserves the lower owner.
                    plan.clear_base=native_backml_outer_cover(record,pivot,rotation,scales,
                        [self.screen_width as u32,self.screen_height as u32],region)
                        ||(parameter==0&&native_backml_full_crop(record,pivot,rotation,scales,size,origin,region).is_some());
                    continue;
                }
                plan.clear_base=false;
            }
            if index!=0&&parameter==256&&(direct||record.blend_mode==0xf0){continue;}
            let (mode,kind)=if index==0{(0xc0,NativeFixed16Kind::BackgroundLayer)}
                else if direct{(1,if source_format==1{NativeFixed16Kind::BackgroundDirectLayer}else{NativeFixed16Kind::BackgroundDirectArgbScaled})}
                else if bgi16562&&matches!(record.blend_mode,2..=9|0x21..=0x27|0x40|0x41|0x80|0xc0|0xc1|0xf0|0xff){
                    // RGB1's hidden fourth source byte is not part of the
                    // normalized resident source contract.
                    if source_format==1&&record.blend_mode==0xff&&parameter==3{return None;}
                    if bgi16562_noop(source_format,record.blend_mode,parameter){continue;}
                    (record.blend_mode,NativeFixed16Kind::BackgroundLayerBgi16562)
                }else if source_format==1&&matches!(record.blend_mode,2|4|5|6|0x21|0x41|0x80|0xc0|0xc1|0xf0){
                    (record.blend_mode,NativeFixed16Kind::BackgroundLayer)
                }else{return None;};
            let offset=[f64::from(origin[0])-f64::from(record.x_16_16)/65536.0,
                f64::from(origin[1])-f64::from(record.y_16_16)/65536.0];
            let mut axis=graph::native_fixed16_inverse([0,0,size[0] as i32,size[1] as i32],
                pivot,offset,rotation,scales.map(|v|v as u32),record.transparency!=0,source_format as u8,source_format==2&&direct,true)?;
            axis.kind=kind;
            if kind==NativeFixed16Kind::BackgroundDirectArgbScaled
                &&let Some(start)=native_backml_full_crop(record,pivot,rotation,scales,size,origin,region){
                // The original fast blitter bypasses the inverse trig
                // sampler, including rotations by full turns and Q4 flag.
                axis.kind=NativeFixed16Kind::BackgroundDirectArgbFull;
                axis.start_q16=start;axis.step_x_q16=[65536,0];axis.step_y_q16=[0,65536];
                axis.bilinear_q4=false;axis.direct_alpha=false;
            }
            plan.layers.push(NativeBackMlLayer{index,generation:record.bitmap_generation,key:key.to_owned(),region,axis,mode,parameter});
        }
        Some(plan)
    }
}

fn bgi16562_noop(format:i32,mode:i32,p:u16)->bool{
    let (mode,p)=bgi16562_effective(mode,i32::from(p));
    if mode==0xf0&&p==256{return true;}
    match (format,mode){
        (1,3|7)=>true,
        (1,2|4|6|8|9)=>p==0,
        (2,2|3)=>p==0||p==256,
        (2,4|6|7|8|9)=>p==0,
        (2,5|0xc0)=>p!=0,
        (2,0xc1)=>true,
        _=>false,
    }
}
fn bgi16562_effective(mode:i32,p:i32)->(i32,i32){
    if (0x21..=0x27).contains(&mode){([2,3,4,6,7,8,9][(mode-0x21) as usize],256-p)}else{(mode,p)}
}

/// Graph91 capture only: normalized opaque RGBX view of the distinct
/// 1.656.2 final bitmap router. The ordinary renderer implements the same
/// integer operations directly against the resident target. No raw fourth
/// byte equivalence is claimed for format1 copy and channel extraction.
/// Current ordinary same-format RGBX bitmap final callback. Used by
/// source-qualified same-format native temporaries, not mismatched
/// BackML format2 semantics or direct perspective sampling.
pub(super) fn bgi16562_same_format_rgbx_pixel(mut d:[u8;4],s:[u8;4],mode:i32,p:u16)->[u8;4]{
    if mode==0||matches!(mode,1|0x20)&&p==0{
        d[..3].copy_from_slice(&s[..3]);d[3]=255;return d;
    }
    if matches!(mode,1|0x20){
        if p<256{
            for c in 0..3{let a=i32::from(s[c]);let b=i32::from(d[c]);d[c]=(a+(((b-a)*i32::from(p>>1))>>7)) as u8;}
        }
        d[3]=255;return d;
    }
    bgi16562_rgbx_pixel(d,s,1,mode,p,None)
}

pub(super) fn bgi16562_rgbx_pixel(mut d:[u8;4],s:[u8;4],format:u8,mode:i32,parameter:u16,peer_alpha:Option<u8>)->[u8;4]{
    let (mode,p)=bgi16562_effective(mode,i32::from(parameter));
    let mode=if mode==5{0xc0}else{mode};
    let rgb=format==1;
    let a=i32::from(s[3]);
    let k=(a>>1)*p>>8;
    let channel=|c:usize|->i32{
        let sv=i32::from(s[c]);let dv=i32::from(d[c]);
        match mode{
            0x40=>if (rgb&&s[..3].iter().any(|&v|v!=0))||(!rgb&&(if p==0{a==255}else{a!=0})){0}else{dv},
            0x41=>0,
            0xff=>match p{
                0..=2=>if c==(2-p) as usize{sv}else{0},
                3=>if rgb{dv}else{a},
                _=>if rgb||(a>=254&&peer_alpha.is_none_or(|v|v>=254)){sv}else{dv},
            },
            0x80=>if rgb{sv}else{0},
            0xf0=>if p==256{dv}else if p==0{if rgb{sv}else{0}}else{sv+(((dv-sv)*(p>>1))>>7)},
            0xc0=>if rgb{sv*(256-p)>>8}else if p==0{0}else{dv},
            0xc1=>if rgb{(sv*(256-p)+255*p)>>8}else{dv},
            2=>if rgb{dv+(sv*p>>8)}else if p==256{dv}else{dv+(sv*k>>7)},
            3=>if rgb||p==256{dv}else{dv-(sv*k>>7)},
            4=>if rgb{dv+(((sv-256)*(p>>1)*(dv*2))>>16)}else{dv+((((sv*dv>>8)-dv)*k)>>7)},
            6=>{let w=if rgb{sv*p>>8}else{sv*(a*p>>8)>>8};dv+w-(dv*w>>8)},
            7=>if rgb{dv}else{dv*(256-(a*p>>8))>>8},
            8|9=>{
                let low=sv*dv>>7;
                let high=2*(sv+dv)-255-low;
                let v=if (if mode==8{dv}else{sv})>127{high}else{low};
                if rgb{dv+((v-dv)*p>>8)}else{dv+((v-dv)*(a*p>>4)>>12)}
            },
            _=>unreachable!("qualified BackML temporary bitmap selector"),
        }
    };
    let result:[u8;3]=std::array::from_fn(|c|channel(c).clamp(0,255) as u8);
    d[..3].copy_from_slice(&result);d[3]=255;d
}

/// The BackML outer fast check uses full screen dimensions, unlike
/// the inner transform's actual (possibly cropped) destination.
fn native_backml_outer_cover(record:native_graph_sys91::Graph91MultiLayerRecord,pivot:[i32;2],rotation:i32,scales:[i32;2],
    size:[u32;2],region:RuntimeClipRect)->bool{
    if rotation!=0||scales!=[65536;2]{return false;}
    let tx=i64::from(record.x_16_16)-i64::from(pivot[0]);
    let ty=i64::from(record.y_16_16)-i64::from(pivot[1]);
    tx&65535==0&&ty&65535==0&&tx<=0&&ty<=0
        &&region.width as i64+tx/65536>=i64::from(size[0])
        &&region.height as i64+ty/65536>=i64::from(size[1])
}

/// 419900 fast-blit admission: the actual target lies fully within
/// one integral identity source crop. The native p0 fast pair copy and
/// scaled alpha LUT must never be substituted for one another.
fn native_backml_full_crop(record:native_graph_sys91::Graph91MultiLayerRecord,pivot:[i32;2],rotation:i32,scales:[i32;2],
    size:[u32;2],origin:[i32;2],region:RuntimeClipRect)->Option<[i32;2]>{
    if rotation%23_592_960!=0||scales!=[65536;2]||
        (record.x_16_16|record.y_16_16|pivot[0]|pivot[1])&65535!=0{return None;}
    let x=i64::from(origin[0])+(i64::from(pivot[0])-i64::from(record.x_16_16))/65536;
    let y=i64::from(origin[1])+(i64::from(pivot[1])-i64::from(record.y_16_16))/65536;
    if x<0||y<0||x+i64::from(size[0])>region.width as i64||y+i64::from(size[1])>region.height as i64{return None;}
    Some([i32::try_from(x*65536).ok()?,i32::try_from(y*65536).ok()?])
}

#[derive(Clone,Copy,PartialEq,Eq)]
enum BackMlScaleDomain { Portable, Positive, Signed1622, Signed16562 }

/// Use the original source-motion curve and reciprocal scale interpolation.
/// 1.622 qualifies same-sign signed endpoints. The separately verified
/// 1.656.2 current draw converts both endpoints as signed dwords and its
/// unsigned inverse sampler consumes the resulting bits, including finite
/// sign crossings. Neither case is a mirror. Keep zero/overflow/indefinite
/// conversions refused until their outer draw contract is qualified.
fn native_backml_transform(record:native_graph_sys91::Graph91MultiLayerRecord,progress:i32,domain:BackMlScaleDomain)->Option<([i32;2],i32,[i32;2])>{
    let strict=domain!=BackMlScaleDomain::Portable;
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
        if strict&&(base==0||end==0){return None;}
        if domain==BackMlScaleDomain::Positive&&(base<0||end<0){return None;}
        if domain==BackMlScaleDomain::Signed1622&&base.is_negative()!=end.is_negative(){return None;}
        let (a,b)=(65536.0/f64::from(base),65536.0/f64::from(end));
        let v=65536.0/(a+(b-a)*curve);
        if strict&&(!v.is_finite()||v.trunc()==0.0
            ||(domain!=BackMlScaleDomain::Signed16562&&v.is_sign_negative()!=base.is_negative())
            ||v.trunc()<f64::from(i32::MIN)||v.trunc()>f64::from(i32::MAX)){return None;}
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
            let Some(([source_x,source_y],angle,[sx,sy]))=native_backml_transform(record,progress,BackMlScaleDomain::Portable)else{continue;};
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
                let layers=api.native_backml_layers(owner,[5,3],[0,0]).unwrap().layers;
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
        assert_eq!(api.native_backml_layers(owner,[5,3],[0,0]).unwrap().layers.len(),1);
        call(&mut api,0x91,0x46,&[1,100,0,0]);call(&mut api,0x91,0x44,&[1,0x80]);
        let layers=api.native_backml_layers(owner,[5,3],[0,0]).unwrap().layers;
        assert_eq!(layers.len(),2);assert_eq!(layers[0].key,layers[1].key);
        assert_ne!(layers[0].index,layers[1].index);
        call(&mut api,0x91,0x44,&[1,8]);assert!(api.native_backml_layers(owner,[5,3],[0,0]).is_none());
    }
    fn signed_backml_clipped_capture_reference(current:bool,cases:&[([i32;2],[i32;2],&[i32])])->usize {
        let manager=ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api=RuntimeTraceApi::new(manager);
        api.native_host_plan_enabled=true;
        api.native_backml_signed_scale_1622=!current;
        api.native_renderer_bgi_16562=current;
        api.screen_width=5;api.screen_height=3;
        let call=|api:&mut RuntimeTraceApi,g,id,args:&[i32]|GraphApi::call_graph(api,
            &mut NativeCallFrame::new(NativeOpcode{group:g,id},args.iter().copied().map(Value::Int).collect())).unwrap();
        let source:Vec<u8>=[[10,70,240],[240,5,20],[40,120,185],[193,255,10],[87,20,100],[180,65,255]]
            .into_iter().flat_map(|[r,g,b]|[r,g,b,17]).collect();
        api.store_runtime_bitmap(100,DecodedImage{width:3,height:2,rgba:source.clone()},1);
        call(&mut api,0x90,0x4c,&[1,1]);
        let tap=|x:i32,y:i32,c:usize|if (0..3).contains(&x)&&(0..2).contains(&y){
            i32::from(source[(y as usize*3+x as usize)*4+c])
        }else{0};
        let mut frames=0;
        for &(base,delta,weights) in cases {for q4 in [0,1] {for &progress in weights {
            // Author a stationary subpixel pivot and moved destination. The
            // reference uses a rational harmonic mean, independent of the
            // production floating reciprocal interpolation. Selected values
            // avoid unqualified out-of-range and rounding-boundary cases.
            let dest=[65536,-32768];let pivot=[32767,16384];
            call(&mut api,0x91,0x40,&[dest[0],dest[1],100,pivot[0],pivot[1],0,base[0],base[1],q4]);
            call(&mut api,0x91,0x48,&[0,0,0]);
            call(&mut api,0x91,0x4a,&[0,0,delta[0],delta[1]]);
            call(&mut api,0x90,0x35,&[0,progress]);
            let raw:[i128;2]=std::array::from_fn(|i|{
                let a=i128::from(base[i]);let b=a+i128::from(delta[i]);let t=i128::from(progress);
                let interpolated=(256*a*b)/(b*(256-t)+a*t);
                i128::from(interpolated as i32 as u32)
            });
            for (ox,oy,w,h) in [(0,0,5,3),(1,-1,5,3),(-1,1,4,2),(2,1,1,1)] {
                let origin=[ox,oy];
                let start:[i32;2]=std::array::from_fn(|i|
                    ((i128::from(pivot[i])*raw[i]+(i128::from(origin[i])*65536-i128::from(dest[i]))*65536)/raw[i]) as i32);
                let steps:[i32;2]=std::array::from_fn(|i|(4294967296i128/raw[i]) as i32);
                let mut expected=Vec::new();
                for y in 0..h {for x in 0..w {
                    let (qx,qy)=(start[0]+x*steps[0],start[1]+y*steps[1]);
                    for c in 0..3 {
                        let value=if q4==0 {tap((qx+32768)>>16,(qy+32768)>>16,c)}else{
                            let (xx,yy)=(qx>>16,qy>>16);
                            let (fx,fy)=((qx>>12)&15,(qy>>12)&15);
                            let weighted=|v0,v1,f:i32|(v0*(16-f)+v1*f)>>4;
                            weighted(weighted(tap(xx,yy,c),tap(xx+1,yy,c),fx),
                                weighted(tap(xx,yy+1,c),tap(xx+1,yy+1,c),fx),fy)
                        };
                        expected.push(value as u8);
                    }
                    expected.push(255);
                }}
                call(&mut api,0x90,0x11,&[102,w,h,1]);
                assert_eq!(call(&mut api,0x91,0x05,&[102,ox,oy,32767]),Value::Int(0));
                assert_eq!(api.graph_bitmap_pixels(102).unwrap().rgba,expected,
                    "signed BackML {base:?} {delta:?} p{progress} filter{q4} crop {origin:?} {w}x{h}");
                let owner=api.graph91_multilayer_background.owner.unwrap();
                let plan=api.native_backml_layers(owner,[w as u32,h as u32],origin).unwrap();
                assert_eq!(plan.layers.len(),1);
                assert_eq!(plan.layers[0].axis.start_q16,start);
                assert_eq!(plan.layers[0].axis.step_x_q16,[steps[0],0]);
                assert_eq!(plan.layers[0].axis.step_y_q16,[0,steps[1]]);
                frames+=1;
            }
        }}}
        assert_eq!(api.graph_bitmap_pixels(100).unwrap().rgba,source);
        let owner=api.graph91_multilayer_background.owner.unwrap();
        api.native_backml_signed_scale_1622=false;
        api.native_renderer_bgi_16562=false;
        assert!(api.native_backml_layers(owner,[5,3],[0,0]).is_none());
        frames
    }

    #[test]
    fn bgi1622_signed_backml_clipped_capture_matches_independent_integer_reference() {
        let weights=&[0,64,128,192,256];
        assert_eq!(signed_backml_clipped_capture_reference(false,&[
            ([-65536,65536],[-65536,32768],weights),
            ([65536,-131072],[32768,65536],weights),
            ([-65536,-131072],[-65536,65536],weights),
            ([-1073741824,-65536],[0,-65536],weights),
        ]),160);
    }

    #[test]
    fn bgi16562_finite_signed_and_cross_sign_clipped_capture_matches_integer_reference() {
        let weights=&[0,64,128,192,256];
        let crossing=&[0,64,192,256];
        // Both directions and both axes; cover each side of an unequal
        // reciprocal singularity without accepting the indefinite result.
        // The last case is a legitimate representable INT_MIN, not the
        // x86 indefinite conversion of an out-of-range/NaN result.
        assert_eq!(signed_backml_clipped_capture_reference(true,&[
            ([-65536,65536],[-65536,32768],weights),
            ([65536,-131072],[32768,65536],weights),
            ([-65536,-131072],[-65536,65536],weights),
            ([-1073741824,-65536],[0,-65536],weights),
            ([-65536,65536],[131072,0],crossing),
            ([65536,-65536],[0,131072],crossing),
            ([65536,65536],[-131072,-131072],crossing),
            ([-131072,65536],[196608,0],&[0,64,85,86,192,256]),
            ([i32::MIN,65536],[0,0],&[128]),
        ]),312);
    }

    #[test]
    fn bgi1622_signed_backml_later_direct_layers_keep_format_specific_coverage() {
        let manager=ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api=RuntimeTraceApi::new(manager);
        api.native_host_plan_enabled=true;
        api.native_backml_signed_scale_1622=true;
        api.screen_width=5;api.screen_height=3;
        let call=|api:&mut RuntimeTraceApi,g,id,args:&[i32]|GraphApi::call_graph(api,
            &mut NativeCallFrame::new(NativeOpcode{group:g,id},args.iter().copied().map(Value::Int).collect())).unwrap();
        let back=[100u8,80,60,17];
        api.store_runtime_bitmap(100,DecodedImage{width:5,height:3,rgba:back.repeat(15)},1);
        call(&mut api,0x90,0x4c,&[1,1]);
        call(&mut api,0x91,0x40,&[0,0,100,0,0,0,65536,65536,0]);
        call(&mut api,0x91,0x42,&[1,1]);
        let source:Vec<u8>=[[10,70,240,254],[240,5,20,27],[40,120,185,255],
            [193,255,10,1],[87,20,100,128],[180,65,255,0]].into_iter().flatten().collect();
        for format in [1,2] {
            api.store_runtime_bitmap(101,DecodedImage{width:3,height:2,rgba:source.clone()},format);
            call(&mut api,0x91,0x46,&[1,101,32767,16384]);
            call(&mut api,0x91,0x43,&[1,65536,-32768]);
            let tap=|x:i32,y:i32,c:usize|if (0..3).contains(&x)&&(0..2).contains(&y){
                i32::from(source[(y as usize*3+x as usize)*4+c])
            }else{0};
            for q4 in [0,1] {for parameter in [0,27,128,255,256] {
                call(&mut api,0x91,0x47,&[1,0,-65536,65536,q4]);
                call(&mut api,0x91,0x44,&[1,1]);
                call(&mut api,0x91,0x45,&[1,parameter]);
                call(&mut api,0x90,0x11,&[102,5,3,1]);
                assert_eq!(call(&mut api,0x91,0x05,&[102,0,0,32767]),Value::Int(0));
                let mut expected=Vec::new();
                for y in 0..3 {for x in 0..5 {
                    // -65536 as unsigned 4294901760 => x q16 step 1,
                    // not a mirrored 65536 step. Y is ordinary identity.
                    let qx=32765+x;
                    let qy=49152+y*65536;
                    let sample=|c:usize|if q4==0{tap((qx+32768)>>16,(qy+32768)>>16,c)}else{
                        let (xx,yy)=(qx>>16,qy>>16);
                        let (fx,fy)=((qx>>12)&15,(qy>>12)&15);
                        let mix=|a,b,f:i32|(a*(16-f)+b*f)>>4;
                        mix(mix(tap(xx,yy,c),tap(xx+1,yy,c),fx),
                            mix(tap(xx,yy+1,c),tap(xx+1,yy+1,c),fx),fy)
                    };
                    for c in 0..3 {
                        let (d,s)=(i32::from(back[c]),sample(c));
                        let a=sample(3);
                        let value=if parameter==256 {d}
                            else if format==1 {
                                let odd_outside=q4==0&&x==4&&((qy+32768)>>16>=2)&&parameter>0;
                                if odd_outside{0}else{s+(((d-s)*(parameter>>1))>>7)}
                            }else {
                                let weight=(if a>=254{128}else{a>>1})*(256-parameter)>>8;
                                d+(((s-d)*weight)>>7)
                            };
                        expected.push(value as u8);
                    }
                    expected.push(255);
                }}
                assert_eq!(api.graph_bitmap_pixels(102).unwrap().rgba,expected,
                    "signed later direct layer format{format} p{parameter} filter{q4}");
                let owner=api.graph91_multilayer_background.owner.unwrap();
                let plan=api.native_backml_layers(owner,[5,3],[0,0]).unwrap();
                if parameter==256{assert_eq!(plan.layers.len(),1);}
                else{
                    assert_eq!(plan.layers.len(),2);
                    assert_eq!(plan.layers[1].axis.kind,if format==1{NativeFixed16Kind::BackgroundDirectLayer}else{NativeFixed16Kind::BackgroundDirectArgbScaled});
                    assert_eq!(plan.layers[1].axis.step_x_q16,[1,0]);
                }
            }}
        }
    }

    #[test]
    fn strict_backml_argb_direct_full_pairs_and_scaled_lut_are_distinct(){
        let manager=ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api=RuntimeTraceApi::new(manager);
        api.native_host_plan_enabled=true;api.screen_width=5;api.screen_height=3;
        let call=|api:&mut RuntimeTraceApi,g,id,args:&[i32]|GraphApi::call_graph(api,
            &mut NativeCallFrame::new(NativeOpcode{group:g,id},args.iter().copied().map(Value::Int).collect())).unwrap();
        let back=[100u8,80,60,55];let front=[200u8,100,40];
        let alphas=[0u8,255,254,127,255,254,128];
        let row:Vec<u8>=alphas.into_iter().flat_map(|a|[front[0],front[1],front[2],a]).collect();
        api.store_runtime_bitmap(100,DecodedImage{width:5,height:3,rgba:back.repeat(15)},1);
        api.store_runtime_bitmap(101,DecodedImage{width:7,height:5,rgba:row.repeat(5)},2);
        call(&mut api,0x90,0x4c,&[1,1]);call(&mut api,0x91,0x40,&[0,0,100,0,0,0,65536,65536,0]);
        call(&mut api,0x91,0x46,&[1,101,0,0]);call(&mut api,0x91,0x42,&[1,1]);
        call(&mut api,0x91,0x43,&[1,-65536,-65536]);call(&mut api,0x91,0x47,&[1,360*65536,65536,65536,1]);
        for mode in [0,1,0x20]{for p in [0,1,27,128,255,256]{
            call(&mut api,0x91,0x44,&[1,mode]);call(&mut api,0x91,0x45,&[1,p]);
            for (ox,w) in [(0,5),(1,4)]{
                call(&mut api,0x90,0x11,&[102,w,3,1]);assert_eq!(call(&mut api,0x91,0x05,&[102,ox,0,32767]),Value::Int(0));
                let mut expected=Vec::new();
                for _ in 0..3{for x in 0..w as usize{
                    let a=i32::from(alphas[x+ox as usize+1]);
                    let peer=x^1;
                    let copy=p==0&&a>=254&&(peer>=w as usize||alphas[peer+ox as usize+1]>=254);
                    let weight=if p==0{0}else{((a>>1)*(256-p))>>8};
                    for c in 0..3{
                        let d=i32::from(back[c]);let s=i32::from(front[c]);
                        expected.push(if copy{s as u8}else{(d+(((s-d)*weight)>>7)) as u8});
                    }
                    expected.push(255);
                }}
                assert_eq!(api.graph_bitmap_pixels(102).unwrap().rgba,expected,"full direct mode{mode:x} p{p} crop {ox} {w}");
                api.sync_display_tree_from_runtime();
                let owner=api.graph91_multilayer_background.owner.unwrap();
                let layers=api.native_backml_layers(owner,[w as u32,3],[ox,0]).unwrap().layers;
                if p==256{assert_eq!(layers.len(),1);}
                else{assert_eq!(layers[1].axis.kind,NativeFixed16Kind::BackgroundDirectArgbFull);assert_eq!(layers[1].axis.start_q16,[(ox+1)<<16,65536]);}
                assert!(!api.graph_images.contains_key(&format!("runtime:backml:{owner}")));
            }
        }}
        // Fractional anchor/pivot individually cannot use the fast branch
        // even when their relative offset is an integer.
        call(&mut api,0x91,0x46,&[1,101,32768,0]);call(&mut api,0x91,0x43,&[1,-32768,-65536]);
        call(&mut api,0x91,0x45,&[1,0]);
        let owner=api.graph91_multilayer_background.owner.unwrap();
        assert_eq!(api.native_backml_layers(owner,[5,3],[0,0]).unwrap().layers[1].axis.kind,NativeFixed16Kind::BackgroundDirectArgbScaled);
        // Different genuine small source, partial coverage, Q4 and
        // alpha254/255 direct LUT. Source bytes stay unchanged.
        let small:Vec<u8>=[254u8,255,128,27,0,1].into_iter().flat_map(|a|[front[0],front[1],front[2],a]).collect();
        api.store_runtime_bitmap(101,DecodedImage{width:3,height:2,rgba:small.clone()},2);
        call(&mut api,0x91,0x46,&[1,101,0,0]);call(&mut api,0x91,0x44,&[1,1]);
        let get=|x:i32,y:i32,c:usize|if (0..3).contains(&x)&&(0..2).contains(&y){i32::from(small[(y as usize*3+x as usize)*4+c])}else{0};
        for filter in [0,1]{for p in [0,27,128,256]{
            let anchor=if filter!=0{32768}else{65536};
            call(&mut api,0x91,0x43,&[1,anchor,0]);call(&mut api,0x91,0x47,&[1,0,65536,65536,filter]);
            call(&mut api,0x91,0x45,&[1,p]);
            call(&mut api,0x90,0x11,&[102,5,3,1]);assert_eq!(call(&mut api,0x91,0x05,&[102,0,0,32767]),Value::Int(0));
            let mut expected=Vec::new();
            for y in 0..3{for x in 0..5{
                let q=x*65536-anchor;
                let tap=|c|if filter==0{get((q+32768)>>16,y,c)}else{
                    let l=get(q>>16,y,c);let r=get((q>>16)+1,y,c);l+(((r-l)*((q>>12)&15))>>4)
                };
                let a=tap(3);let weight=((if a>=254{128}else{a>>1})*(256-p))>>8;
                for c in 0..3{let d=i32::from(back[c]);expected.push((d+(((tap(c)-d)*weight)>>7)) as u8);}
                expected.push(255);
            }}
            assert_eq!(api.graph_bitmap_pixels(102).unwrap().rgba,expected,"scaled direct filter{filter} p{p}");
            api.sync_display_tree_from_runtime();
            let layers=api.native_backml_layers(owner,[5,3],[0,0]).unwrap().layers;
            if p!=256{assert_eq!(layers[1].axis.kind,NativeFixed16Kind::BackgroundDirectArgbScaled);}
        }}
        assert_eq!(api.graph_bitmap_pixels(101).unwrap().rgba,small);
        call(&mut api,0x91,0x44,&[1,2]);assert!(api.native_backml_layers(owner,[5,3],[0,0]).is_none());
        call(&mut api,0x91,0x46,&[0,101,0,0]);assert!(api.native_backml_layers(owner,[5,3],[0,0]).is_none());
    }
    #[test]
    fn native_bgi16562_temporary_capture_matches_original_synthetic_full_images(){
        // These per-selector digests are independent original callback
        // receipts over authored synthetic 3x2 sources, both source
        // formats, nine parameters, two samplers and three capture extents.
        // The unused RGBX fourth lane is normalized to opaque; no original
        // game data or image content is included in these controls.
        let expected:[[u64;22];2]=[
            [0x90752b8376b9ce77,0x914e3c32984d4dc5,0x926627abcd603f33,0x9ab99b9416b76687,0x41ecf933248abece,0x914e3c32984d4dc5,0x43c83de20d1789bc,0x57d49aac9689ba5e,0x55f084c65d2de6f2,0x914e3c32984d4dc5,0x3a3f8e863e8abe53,0x85d50d76d4be062a,0x914e3c32984d4dc5,0x47dd23c5bc16c7fc,0x1d2641db956fbbea,0x298e1f90f1951e05,0xb8fdef289c436a05,0x4d492891b04b21c8,0x9ab99b9416b76687,0x0c40a0a35ab35971,0x343329d473c1ce5a,0xa6666782468d87f5],
            [0x4e3f4cf26ee5e6f3,0x10c3e470dccd7233,0x95df5b9bdc7703e5,0x9e82a9113dac6605,0xb1c05fd3288a32eb,0x115b686f5df7a406,0xd90fd6fa3d1d5851,0xe619eed003d57c07,0x76a9d3ebf4f165ad,0xf2d674177e37a5a5,0x872c487ed5d1c8f4,0x9ffa1676ddc832d7,0xac31cfda00651ade,0x91d2b649efda9f85,0x57ace18ab87200ae,0x0491cccddd2ab415,0xb8fdef289c436a05,0xb8fdef289c436a05,0x9e82a9113dac6605,0x914e3c32984d4dc5,0xa2add8cd1fd93acf,0x1676e37a917d7ca6],
        ];
        let manager=ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api=RuntimeTraceApi::new(manager);
        api.native_host_plan_enabled=true;api.native_renderer_bgi_16562=true;
        api.screen_width=5;api.screen_height=3;
        let call=|api:&mut RuntimeTraceApi,g,id,args:&[i32]|GraphApi::call_graph(api,
            &mut NativeCallFrame::new(NativeOpcode{group:g,id},args.iter().copied().map(Value::Int).collect())).unwrap();
        api.store_runtime_bitmap(100,DecodedImage{width:5,height:3,rgba:[100,80,60,17].repeat(15)},1);
        call(&mut api,0x90,0x4c,&[1,1]);call(&mut api,0x91,0x40,&[0,0,100,0,0,0,65536,65536,0]);
        call(&mut api,0x91,0x42,&[1,1]);
        let colors=[[200,100,40],[20,240,190],[255,0,127],[1,250,5],[0,0,0],[80,160,240]];
        let alphas=[254,255,128,27,0,1];
        let modes=[2,3,4,5,6,7,8,9,0x21,0x22,0x23,0x24,0x25,0x26,0x27,0x40,0x41,0x80,0xc0,0xc1,0xf0,0xff];
        let mut count=0;
        for format in [1,2]{
            let source:Vec<u8>=colors.into_iter().enumerate().flat_map(|(i,[r,g,b])|[r,g,b,if format==1&&i==4{200}else{alphas[i]}]).collect();
            api.store_runtime_bitmap(101,DecodedImage{width:3,height:2,rgba:source.clone()},format);
            call(&mut api,0x91,0x46,&[1,101,0,0]);
            for (n,mode) in modes.into_iter().enumerate(){
                let mut hash=0xcbf29ce484222325u64;
                call(&mut api,0x91,0x44,&[1,mode]);
                for p in [0,1,2,3,4,27,128,255,256]{
                    if format==1&&mode==0xff&&p==3{continue;}
                    call(&mut api,0x91,0x45,&[1,p]);
                    for filter in [0,1]{
                        call(&mut api,0x91,0x43,&[1,if filter==0{65536}else{32768},0]);
                        call(&mut api,0x91,0x47,&[1,0,65536,65536,filter]);
                        for (ox,oy,w,h) in [(0,0,5,3),(1,-1,5,3),(0,1,4,2)]{
                            call(&mut api,0x90,0x11,&[102,w,h,1]);
                            assert_eq!(call(&mut api,0x91,0x05,&[102,ox,oy,32767]),Value::Int(0));
                            let got=api.graph_bitmap_pixels(102).unwrap();
                            assert_eq!(got.rgba.len(),(w*h*4) as usize);
                            for &v in &got.rgba{hash=(hash^u64::from(v)).wrapping_mul(0x100000001b3);}
                            count+=1;
                        }
                    }
                }
                assert_eq!(hash,expected[(format-1) as usize][n],"format{format} native bitmap selector {mode:x}");
            }
            assert_eq!(api.graph_bitmap_pixels(101).unwrap().rgba,source);
        }
        assert_eq!(count,2370);
        api.sync_display_tree_from_runtime();
        let owner=api.graph91_multilayer_background.owner.unwrap();
        // This profile capability must never be inferred from a selector.
        api.native_renderer_bgi_16562=false;
        assert!(api.native_backml_layers(owner,[5,3],[0,0]).is_none());
    }
    #[test]
    fn bgi16562_mismatched_base_distinguishes_lower_owner_noop_and_clear(){
        let manager=ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api=RuntimeTraceApi::new(manager);
        api.native_host_plan_enabled=true;api.native_renderer_bgi_16562=true;
        api.screen_width=5;api.screen_height=3;
        let call=|api:&mut RuntimeTraceApi,g,id,args:&[i32]|GraphApi::call_graph(api,
            &mut NativeCallFrame::new(NativeOpcode{group:g,id},args.iter().copied().map(Value::Int).collect())).unwrap();
        let lower=[80,180,50,255];
        api.store_runtime_bitmap(100,DecodedImage{width:5,height:3,rgba:lower.repeat(15)},1);
        api.store_runtime_bitmap(101,DecodedImage{width:5,height:3,rgba:[170,68,34,255].repeat(15)},2);
        api.store_runtime_bitmap(102,DecodedImage{width:3,height:2,rgba:[200,100,40,127].repeat(6)},2);
        let Value::Int(sprite)=call(&mut api,0x90,0x50,&[])else{panic!("lower sprite");};
        call(&mut api,0x90,0x56,&[sprite,0,0,100,128,0,10]);
        call(&mut api,0x90,0x54,&[sprite,1]);call(&mut api,0x90,0x09,&[100]);
        call(&mut api,0x90,0x4c,&[1,1]);call(&mut api,0x91,0x40,&[0,0,101,0,0,0,65536,65536,0]);
        let owner=api.graph91_multilayer_background.owner.unwrap();
        for (src,angle,parameter,clear) in [(101,0,128,true),(102,0,0,false),(101,360*65536,0,true),(101,360*65536,128,false)]{
            call(&mut api,0x91,0x46,&[0,src,0,0]);call(&mut api,0x91,0x47,&[0,angle,65536,65536,0]);
            call(&mut api,0x91,0x45,&[0,parameter]);api.flush_native_backml();api.sync_display_tree_from_runtime();
            let plan=api.native_backml_layers(owner,[5,3],[0,0]).unwrap();
            assert_eq!(plan.clear_base,clear);assert!(plan.layers.is_empty());
            // Unbounded explicit scene capture retains ordinary chain
            // order. Graph91:05's existing priority-bounded path moves
            // backgrounds first; it is a different capture contract.
            let composed=snapshot::compose_runtime_region(&api,false,None,[0,0],(5,3));
            assert_eq!(composed.rgba,if clear{[0,0,0,255].repeat(15)}else{lower.repeat(15)},
                "source{src} angle{angle} p{parameter}");
        }
        // An actual capture fitting the smaller descriptor reaches inner
        // p0 clear even while the complete ordinary screen preserves lower.
        call(&mut api,0x91,0x46,&[0,102,0,0]);call(&mut api,0x91,0x47,&[0,0,65536,65536,0]);call(&mut api,0x91,0x45,&[0,0]);
        assert!(!api.native_backml_layers(owner,[5,3],[0,0]).unwrap().clear_base);
        assert!(api.native_backml_layers(owner,[3,2],[0,0]).unwrap().clear_base);
        api.flush_native_backml();api.sync_display_tree_from_runtime();
        assert_eq!(snapshot::compose_runtime_region(&api,false,None,[0,0],(3,2)).rgba,[0,0,0,255].repeat(6));
        api.store_runtime_bitmap(102,DecodedImage{width:3,height:2,rgba:[7,8,9,0].repeat(6)},2);
        assert!(api.native_backml_layers(owner,[5,3],[0,0]).unwrap().clear_base);
        // Known runtime metadata still does not qualify hidden RGB1 alpha.
        call(&mut api,0x91,0x46,&[0,100,0,0]);call(&mut api,0x91,0x46,&[1,100,0,0]);
        call(&mut api,0x91,0x42,&[1,1]);call(&mut api,0x91,0x44,&[1,0xff]);call(&mut api,0x91,0x45,&[1,3]);
        assert!(api.native_backml_layers(owner,[5,3],[0,0]).is_none());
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
