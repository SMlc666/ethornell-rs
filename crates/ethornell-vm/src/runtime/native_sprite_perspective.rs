//! Sprite mode 6 (428120 -> 42A4F0 -> 40F700/40EB10/40FB20).
use super::*;
use crate::runtime::perspective_blit::{self, PerspectiveBlit, Surface};

#[derive(Debug, Clone)]
pub(crate) struct Mode6Raster {
    args: Vec<i32>,
    bindings: Vec<(i32, u64)>,
    revisions: Vec<(String,u64)>,
    pub(super) host: Option<NativePerspectiveReceipt>,
}
#[derive(Debug,Clone)]
pub(super) struct NativePerspectiveReceipt{
    pub key:String,
    pub region:RuntimeClipRect,
    pub source_format:i32,
    pub extent:[u32;2],
    pub spans:Option<perspective_blit::Spans>,
    pub level:u32,
    pub row_revision:u64,
    pub deformation:Option<([u32;2],u64)>,
    pub source_mix:Option<(String,u64,u16)>,
    pub source_mix_profile:Option<super::native_projected_source::HostProjectedDualProfile>,
}
impl NativePerspectiveReceipt{
    pub(super) fn row_key(owner:i32)->String{format!("runtime:sprite-mode6-rows:{owner}")}
    // Shared projected source cache table (the same pre-projection
    // 4293A0/418720 virtual bitmap used by the fixed16 renderer).
    pub(super) fn deform_key(owner:i32)->String{format!("runtime:sprite-mode5-deform:{owner}")}
}
/// Original 42BC3D direct projector is selected only for the native
/// raw0/1/20 family, formats1/2 → RGBX, with no active color slots.
pub(super) fn native_mode6_direct(raw:i32,filters_empty:bool)->bool{
    filters_empty&&matches!(raw,0|1|0x20)
}
impl RuntimeTraceApi {
    pub(super) fn mode6_bindings_current(&self, object: i32) -> bool {
        self.native_mode6_rasters.get(&object).is_none_or(|s| {
            s.bindings.iter().all(|(bitmap, generation)| {
                self.graph_resources
                    .get(bitmap)
                    .is_some_and(|r| r.generation == *generation)
            })
        })
    }
    pub(super) fn native_mode6_draw(&self,item:&RuntimeGraphDrawItem)->Option<&NativePerspectiveReceipt>{
        let owner=item.owner_object?;
        if !self.native_host_plan_enabled||!self.native_renderer_bgi_16562||self.graph90_sprite_mode(owner)!=Some(6)
            ||!self.mode6_bindings_current(owner)||!self.graph_object_is_drawable(owner)
            ||item.hit_id!=owner||item.ignore_source_alpha||item.rotation_degrees!=0.0||item.destination_quad.is_some()
            ||!matches!(item.blend_mode,0|1|0x20|2|3|4|5|6|7|8|9|0x21..=0x27|0x40|0x41|0x80|0xc0|0xc1|0xf0|0xff)
            ||![item.x,item.y,item.src_x,item.src_y,item.src_width,item.src_height].iter().all(|v|v.is_finite()&&v.fract()==0.0)
            ||![item.x,item.y].iter().all(|v|(-8192.0..=8192.0).contains(v))
            ||item.clip.is_some_and(|clip|![clip.x,clip.y,clip.width,clip.height].iter().all(|v|v.is_finite()&&v.fract()==0.0))
            ||self.native_filters.contains_key(&owner)||self.native_sprite_masks.contains_key(&owner)||self.aux_masked_sprites.contains_key(&owner)
            ||self.native_sprite_filtered_draws.contains_key(&owner)||self.linked_sprite_draws.contains_key(&owner){return None;}
        let state=self.native_mode6_rasters.get(&owner)?;
        let host=state.host.as_ref()?;
        let properties=self.graph_object_properties.get(&owner)?;
        let layer=self.graph_layers.get(&owner)?;
        let current_region=if host.level==0{
            let (key,region)=self.resource_image_region(state.args[4])?;
            if key!=host.key{return None;}region
        }else{
            if let Some((_,_,mix))=host.source_mix.as_ref(){
                let selected=super::native_projected_source::HostProjectedDual{level:host.level,mix:*mix,
                    dimensions:[host.region.width as u32,host.region.height as u32],profile:host.source_mix_profile?};
                if !self.projected_host_dual_current(owner,selected)||host.key!=format!("runtime:sprite-mode5-dual:{owner}:primary"){return None;}
            }else if !self.projected_host_mip_current(owner,host.level){return None;}
            let image=self.graph_images.get(&host.key)?;
            RuntimeClipRect{x:0.0,y:0.0,width:image.width as f32,height:image.height as f32}
        };
        let filters=self.native_sprite_color_filters(owner);
        // The same-format RGB1 temporary retains a fourth raw lane. The
        // GPU may not assert its original provenance through normalized
        // decoder textures for native FF parameter3.
        if item.blend_mode==0xff&&host.source_format==1&&self.native_rgbx_parameter(item)==Some(3){return None;}
        let direct=native_mode6_direct(item.blend_mode,filters.is_empty());
        if !super::native_sprite_filters::NativeColorFilterPacket::valid(&filters){return None;}
        if properties.format_resource!=Some(state.args[4])||properties.aux_resource.is_some()
            ||self.bitmap_formats.get(&state.args[4])!=Some(&host.source_format)
            ||state.bindings.len()!=1+usize::from(host.source_mix.is_some())
            ||host.source_mix.is_some()!=host.source_mix_profile.is_some()
            ||host.source_mix_profile.is_some_and(|profile|profile.source_format()!=host.source_format||!self.host_projected_dual_profile_current(profile))
            ||state.bindings.iter().enumerate().any(|(i,(id,_))|self.graph_resources.get(id).is_none_or(|bitmap|
                state.revisions[i].0!=bitmap.key||state.revisions[i].1!=self.graph_image_revision(&bitmap.key)))
            ||host.source_mix.as_ref().is_some_and(|(key,revision,mix)|{
                *mix>256||self.bitmap_formats.get(&state.args[5])!=Some(&host.source_format)
                    ||(if host.level==0{self.resource_image_region(state.args[5]).is_none_or(|(current,region)|current!=key||region!=host.region)}
                        else{key!=&format!("runtime:sprite-mode5-dual:{owner}:secondary")})
                    ||self.graph_image_revision(key)!=*revision||self.graph_images.get(key).is_none_or(|image|
                        host.region.x!=0.0||host.region.y!=0.0||host.region.width!=image.width as f32||host.region.height!=image.height as f32)
            })
            ||current_region!=host.region||host.key!=item.key
            ||layer.key!=host.key||layer.owner_object!=Some(owner)||layer.target_surface.is_some()||layer.opacity!=1.0
            ||layer.scale_x!=1.0||layer.scale_y!=1.0
            ||[item.width,item.height]!=host.extent.map(|v|v as f32)
            ||[item.src_x,item.src_y,item.src_width,item.src_height]!=[host.region.x,host.region.y,host.region.width,host.region.height]
            ||host.deformation.is_some_and(|(extent,revision)|{
                let key=NativePerspectiveReceipt::deform_key(owner);
                extent[1]!=host.region.height as u32||extent[0]<host.region.width as u32
                    ||self.graph_image_revision(&key)!=revision||self.graph_images.get(&key).is_none_or(|table|
                        table.width!=1||table.height!=extent[1])
            })
            ||self.graph_image_revision(&NativePerspectiveReceipt::row_key(owner))!=host.row_revision
            ||!self.graph_images.contains_key(perspective_blit::NATIVE_RCP_TEXTURE){return None;}
        let mut visible=RuntimeClipRect{x:item.x,y:item.y,width:item.width,height:item.height}
            .intersection(RuntimeClipRect{x:0.0,y:0.0,width:self.screen_width as f32,height:self.screen_height as f32});
        if let Some(clip)=item.clip{visible=visible.intersection(clip);}
        if visible.width>0.0&&visible.height>0.0{
            let crop=[(visible.x-item.x) as u32,(visible.y-item.y) as u32,visible.width as u32,visible.height as u32];
            if !perspective_blit::native_clip_qualified(host.spans.as_ref(),crop,direct){return None;}
        }
        self.native_rgbx_parameter(item).map(|_|host)
    }

    pub(super) fn tick_mode6_rasters(&mut self) {
        let changed = self
            .native_mode6_rasters
            .iter()
            .filter_map(|(&object, state)| {
                let changed = !self.mode6_bindings_current(object)
                    || state.bindings.iter().enumerate().any(|(i, (id, _))| {
                        self.graph_resources.get(id).is_some_and(|r| {
                            r.key!=state.revisions[i].0||self.graph_image_revision(&r.key)!=state.revisions[i].1
                        })
                    });
                changed.then(|| state.args.clone())
            })
            .collect::<Vec<_>>();
        for args in changed {
            self.sync_mode6_raster(&args);
        }
    }
    pub(super) fn mode6_transform_parameters(&self, a: &[i32]) -> Option<[i32; 7]> {
        if a.len() != 20 {
            return None;
        }
        let properties = self.graph_object_properties.get(&a[0])?;
        let native = properties.native;
        let pair = |id| properties.properties.get(&id).copied().unwrap_or((0, 0));

        let progress = native.fixed_parameter_16_16;
        let advance = |delta: i32| ((i64::from(delta) * i64::from(progress as u32)) >> 24) as i32;
        let curve = crate::runtime::animation::target_curve_fixed_16(pair(0x8f).0, progress);
        let angle_delta = |delta: i32| ((i64::from(delta) * i64::from(curve)) >> 16) as i32;
        let anchor = properties
            .properties
            .get(&0x40)
            .copied()
            .unwrap_or((a[8], a[9]));
        let pitch_heading = properties
            .properties
            .get(&0x43)
            .copied()
            .unwrap_or((a[10], a[11]));
        let bank = properties.properties.get(&0x41).map_or(a[12], |p| p.0);
        // 429FD0 shares the two-scale equation with mode 5. Rotation has
        // three independent coefficients in mode 6 (83 pitch/heading,81 bank).
        let (base_x, base_y) = properties
            .properties
            .get(&0x42)
            .copied()
            .unwrap_or((65536, 0));
        let base_x = if base_x == 0 { 1 } else { base_x };
        let coupled = base_y != 0;
        let base_y = if base_y == 0 { base_x } else { base_y };
        let scale_delta = pair(0x82);
        let uniform = pair(0x81).1;
        let product = |a: i32, b: i32| ((u64::from(a as u32) * u64::from(b as u32)) >> 16) as i32;
        let scales = if coupled {
            [
                product(
                    base_x,
                    65536i32.wrapping_add(advance(scale_delta.0.wrapping_add(uniform))),
                ),
                product(
                    base_y,
                    65536i32.wrapping_add(advance(scale_delta.1.wrapping_add(uniform))),
                ),
            ]
        } else {
            [
                product(
                    65536i32.wrapping_add(advance(scale_delta.0)),
                    base_x.wrapping_add(advance(uniform)),
                ),
                product(
                    65536i32.wrapping_add(advance(scale_delta.1)),
                    base_y.wrapping_add(advance(uniform)),
                ),
            ]
        };
        let offset_x = anchor
            .0
            .wrapping_shl(16)
            .wrapping_add(advance(pair(0x80).0));
        let offset_y = anchor
            .1
            .wrapping_shl(16)
            .wrapping_add(advance(pair(0x80).1));
        let pitch = pitch_heading.0.wrapping_add(angle_delta(pair(0x83).0));
        let heading = pitch_heading.1.wrapping_add(angle_delta(pair(0x83).1));
        let bank = bank.wrapping_add(angle_delta(pair(0x81).0));
        Some([
            offset_x, offset_y, pitch, heading, bank, scales[0], scales[1],
        ])
    }

    fn retire_mode6_projected_roles(&mut self,object:i32){
        self.graph_layers.remove(&object);
        self.native_mode6_rasters.remove(&object);
        self.evict_graph_image_if_unreferenced(&NativePerspectiveReceipt::row_key(object));
        self.evict_graph_image_if_unreferenced(&NativePerspectiveReceipt::deform_key(object));
        // The underlying source generation fence stays in the shared
        // pyramid cache. Only the no-longer-presented selected images
        // are retired; an accidental later setter cannot rebind stale IDs.
        for role in ["primary","secondary"]{
            self.evict_graph_image_if_unreferenced(&format!("runtime:sprite-mode5-dual:{object}:{role}"));
        }
    }

    pub(super) fn sync_mode6_raster(&mut self, a: &[i32]) -> bool {
        if a.len() != 20 {
            return false;
        }
        let object = a[0];
        if !self.mode6_bindings_current(object) {
            self.retire_mode6_projected_roles(object);
            return false;
        }
        let Some(properties) = self.graph_object_properties.get(&object) else {
            return false;
        };
        let native = properties.native;
        let Some([offset_x, offset_y, pitch, heading, bank, scale_x, scale_y]) =
            self.mode6_transform_parameters(a)
        else {
            return false;
        };
        let vector = self.graph90_resolve_projected_sprite_vector(
            NativeMode5NodeArgs::from_source_args(a).unwrap(),
        );
        let transition = properties
            .named_properties
            .get("mode6-transition-current")
            .copied()
            .unwrap_or(a[6]);
        let strict=self.native_host_plan_enabled;
        let refuse=|api:&mut Self,message:&str|{
            if strict{snapshot::record_unsupported_raster(message);}
            api.retire_mode6_projected_roles(object);
            false
        };
        let scale=crate::runtime::native_projected_source::perspective_ratio(vector.position_z,a[14] as u32);
        let live_dual=strict&&a[5]!=-1;
        if strict&&(!self.native_renderer_bgi_16562||a[14]<0||!(0..=5).contains(&a[13])){
            return refuse(self,"Unqualified native Sprite mode6 reference or source roles");
        }
        // Mode6 reprojects after actual source revisions (the 428E70
        // path), unlike Mode5's separate retained mix-cache lifetime.
        // Both raw roles or both explicitly invalidated selected mip
        // snapshots feed the same exact Q8 input; no CPU mixed bitmap.
        if live_dual&&(!(0..=256).contains(&transition)
            ||!matches!(self.bitmap_formats.get(&a[4]),Some(1|2))||self.bitmap_formats.get(&a[4])!=self.bitmap_formats.get(&a[5])){
            return refuse(self,"Unqualified native Sprite mode6 dual source profile");
        }
        let policy=live_dual.then_some(super::native_projected_source::HostProjectedDualRequest::Mode6Live);
        let Some(mut prepared) = self.prepare_projected_source_with_dual(object,a[4],a[5],transition,scale,strict,policy) else {
            return refuse(self,"Unqualified native Sprite mode6 source");
        };
        if strict&&((prepared.deformed!=prepared.host_deform.is_some())||!live_dual&&prepared.host_dual.is_some()||prepared.image.is_some()){
            return refuse(self,"Unqualified native Sprite mode6 virtual source");
        }
        let raw=if strict{
            let (key,region)=if let Some(dual)=prepared.host_dual{
                let [w,h]=dual.dimensions;
                (format!("runtime:sprite-mode5-dual:{object}:primary"),RuntimeClipRect{x:0.0,y:0.0,width:w as f32,height:h as f32})
            }else if let Some([w,h])=prepared.host_mip{
                (format!("runtime:sprite-mode5-mip:{object}"),RuntimeClipRect{x:0.0,y:0.0,width:w as f32,height:h as f32})
            }else if let Some((key,region))=self.resource_image_region(a[4]){(key.to_owned(),region)}
            else{return refuse(self,"Missing native Sprite mode6 source descriptor");};
            self.ensure_graph_image_materialized(&key);
            let Some(image)=self.graph_images.get(&key)else{return refuse(self,"Missing native Sprite mode6 source image");};
            let format=self.bitmap_formats.get(&a[4]).copied().unwrap_or(0);
            if !matches!(format,1|2)||![region.x,region.y,region.width,region.height].iter().all(|v|v.is_finite()&&v.fract()==0.0)
                ||region.x<0.0||region.y<0.0||!(1.0..=8192.0).contains(&region.width)||!(1.0..=8192.0).contains(&region.height)
                ||region.x+region.width>image.width as f32||region.y+region.height>image.height as f32{
                return refuse(self,"Invalid native Sprite mode6 source descriptor");
            }
            Some((key,region,format))
        }else{None};
        let source_mix=if live_dual{
            let Some((primary_key,primary_region,_))=raw.as_ref()else{return refuse(self,"Missing native Sprite mode6 primary");};
            let (key,region)=if let Some(dual)=prepared.host_dual{
                if dual.level!=prepared.level||dual.level==0||dual.mix!=transition as u16{return refuse(self,"Unqualified native Sprite mode6 selected dual mip");}
                (format!("runtime:sprite-mode5-dual:{object}:secondary"),*primary_region)
            }else if let Some((key,region))=self.resource_image_region(a[5]).map(|(key,region)|(key.to_owned(),region)){(key,region)}
            else{return refuse(self,"Missing native Sprite mode6 secondary descriptor");};
            self.ensure_graph_image_materialized(&key);
            let full=|key:&str,region:RuntimeClipRect|self.graph_images.get(key).is_some_and(|image|
                region.x==0.0&&region.y==0.0&&region.width==image.width as f32&&region.height==image.height as f32);
            if (prepared.level>0)!=prepared.host_dual.is_some()||*primary_region!=region||!full(primary_key,*primary_region)||!full(&key,region){
                return refuse(self,"Unqualified native Sprite mode6 dual source extent");
            }
            Some((key.clone(),self.graph_image_revision(&key),transition as u16))
        }else{None};
        let source_dimensions=prepared.host_deform.as_ref().map(|(extent,_)|*extent)
            .or_else(||raw.as_ref().map(|(_,r,_)|[r.width as u32,r.height as u32]))
            .or_else(||prepared.image.as_ref().map(|s|[s.width,s.height]));
        let Some([source_width,source_height])=source_dimensions else{return false;};
        let offset_x=(offset_x >> prepared.level).wrapping_add(prepared.anchor_shift);
        let offset_y=offset_y >> prepared.level;
        let scale_x=scale_x.wrapping_shl(prepared.level);
        let scale_y=scale_y.wrapping_shl(prepared.level);
        let (screen_width, screen_height) = snapshot::runtime_frame_size(self);
        let center = self.graph_config.center;
        let center = if native.use_graph_center != 0
            && center.0 >= 0
            && center.1 >= 0
            && center.0 < screen_width as i32
            && center.1 < screen_height as i32
        {
            center
        } else {
            (screen_width as i32 / 2, screen_height as i32 / 2)
        };
        let (dest_x, dest_y, translate_x, translate_y) = if a[15] != 0 {
            (
                center.0.wrapping_shl(16),
                center.1.wrapping_shl(16),
                vector.position_x,
                vector.position_y,
            )
        } else {
            (
                center.0.wrapping_shl(16).wrapping_add(vector.position_x),
                center.1.wrapping_shl(16).wrapping_add(vector.position_y),
                0,
                0,
            )
        };
        let blit = PerspectiveBlit {
            dest_x,
            dest_y,
            anchor_x: offset_x,
            anchor_y: offset_y,
            scale_x,
            scale_y,
            translate_x,
            translate_y,
            translate_z: vector.position_z,
            pitch,
            heading,
            bank,
            order: a[13],
            distance: a[14],
            mode: 0,
            parameter: 0,
        };
        let mut corners = if strict{perspective_blit::project_corners_bgi16562(source_width,source_height,&blit)}
            else{perspective_blit::project_corners(source_width,source_height,&blit)};
        if strict&&corners.iter().flatten().any(|v|!v.is_finite()){
            return refuse(self,"Unqualified native Sprite mode6 projected coordinates");
        }
        let bounds = perspective_blit::bounds(&corners);
        let [left, top, right, bottom] = bounds;
        let width = i64::from(right) - i64::from(left) + 1;
        let height = i64::from(bottom) - i64::from(top) + 1;
        if width <= 0
            || height <= 0
            || width
                .checked_mul(height)
                .is_none_or(|n| n > 16 * 1024 * 1024)
        {
            return refuse(self,"Unqualified native Sprite mode6 raster extent");
        }
        if strict&&(width>8192||height>8191||[left,top].iter().any(|v|!(-8192..=8192).contains(v))){
            return refuse(self,"Unqualified native Sprite mode6 raster dimensions");
        }
        for corner in &mut corners {
            corner[0] -= left as f32;
            corner[1] -= top as f32;
        }
        let extent=[width as u32,height as u32];
        let (key,host)=if let Some((key,region,source_format))=raw{
            let spans=match perspective_blit::rasterize_bgi16562(&corners,height as i32){
                Ok(spans)=>spans,Err(reason)=>return refuse(self,reason)
            };
            let table=match perspective_blit::native_row_texture(spans.as_ref(),extent){
                Ok(table)=>table,Err(reason)=>return refuse(self,reason)
            };
            let rows=NativePerspectiveReceipt::row_key(object);
            if self.graph_images.get(&rows).is_none_or(|old|old.rgba!=table.rgba||old.width!=table.width||old.height!=table.height){
                self.store_graph_image(rows.clone(),table);
            }
            if !self.graph_images.contains_key(perspective_blit::NATIVE_RCP_TEXTURE){
                self.store_graph_image(perspective_blit::NATIVE_RCP_TEXTURE.into(),perspective_blit::native_reciprocal_texture());
            }
            let deform_key=NativePerspectiveReceipt::deform_key(object);
            let deformation=if let Some((virtual_extent,table))=prepared.host_deform.take(){
                if self.graph_images.get(&deform_key).is_none_or(|old|old.rgba!=table.rgba||old.width!=table.width||old.height!=table.height){
                    self.store_graph_image(deform_key.clone(),table);
                }
                Some((virtual_extent,self.graph_image_revision(&deform_key)))
            }else{
                self.evict_graph_image_if_unreferenced(&deform_key);
                None
            };
            let host=NativePerspectiveReceipt{key:key.clone(),region,source_format,extent,spans,level:prepared.level,
                row_revision:self.graph_image_revision(&rows),deformation,source_mix,source_mix_profile:prepared.host_dual_profile};
            (key,Some(host))
        }else{
            let Some(source)=prepared.image else{return false;};
            let spans=perspective_blit::rasterize(&corners,height as i32);
            let mut image=DecodedImage{width:extent[0],height:extent[1],rgba:vec![0;width as usize*height as usize*4]};
            perspective_blit::draw(&mut image,2,&Surface{image:&source,format:2},spans.as_ref(),&blit);
            let key=format!("runtime:sprite-mode6:{object}");
            self.store_graph_image(key.clone(), image);
            (key,None)
        };
        self.graph_layers.insert(
            object,
            RuntimeGraphLayer {
                hit_id: object,
                owner_object: Some(object),
                key,
                target_surface: None,
                x: left as f32,
                y: top as f32,
                width: width as f32,
                height: height as f32,
                src_x: 0.0,
                src_y: 0.0,
                opacity: 1.0,
                z: native.priority as i32,
                enabled: true,
                draw_enabled: true,
                transform_x: native
                    .primary_offset_x
                    .wrapping_add(native.secondary_offset_x) as f32,
                transform_y: native
                    .primary_offset_y
                    .wrapping_add(native.secondary_offset_y) as f32,
                transform_z: 0,
                scale_x: 1.0,
                scale_y: 1.0,
                rotation_degrees: 0.0,
                clip: None,
            },
        );
        self.graph_object_layers
            .entry(object)
            .or_default()
            .insert(object);
        let properties = self.graph_object_properties.get_mut(&object).unwrap();
        properties
            .named_properties
            .insert("mode6-projected-width".into(), width as i32);
        properties
            .named_properties
            .insert("mode6-projected-height".into(), height as i32);
        properties.native.position_x = left;
        properties.native.position_y = top;
        self.display_tree
            .set_local_position(object, left as f32, top as f32);
        self.display_tree
            .set_chain_depth(object, native.priority as i32);
        let bindings = [a[4], a[5]]
            .into_iter()
            .filter(|id| *id != -1)
            .filter_map(|id| self.graph_resources.get(&id).map(|r| (id, r.generation)))
            .collect::<Vec<_>>();
        let revisions = bindings
            .iter()
            .map(|(id, _)| {let key=self.graph_resources[id].key.clone();let revision=self.graph_image_revision(&key);(key,revision)})
            .collect();
        self.native_mode6_rasters.insert(
            object,
            Mode6Raster {
                args: a.to_vec(),
                bindings,
                revisions,
                host,
            },
        );
        self.graph_redraw_requested.get_or_insert(false);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GraphApi, NativeCallFrame, NativeOpcode, Value};
    // Independently authored identity projection on opaque black RGBX:
    // native source1 direct copy vs source2 full alpha /256, not Q7.
    fn direct_identity_on_black(source:&DecodedImage,format:i32,x0:usize,y0:usize)->DecodedImage{
        let mut result=DecodedImage{width:20,height:20,rgba:[0,0,0,255].repeat(400)};
        for y in 0..source.height as usize{for x in 0..source.width as usize{
            let from=(y*source.width as usize+x)*4;let to=((y+y0)*20+x+x0)*4;
            for lane in 0..3{
                let s=u16::from(source.rgba[from+lane]);
                result.rgba[to+lane]=if format==1{s as u8}else{((s*u16::from(source.rgba[from+3]))>>8) as u8};
            }
        }}
        result
    }
    #[test]
    fn strict_current_mode6_all_raw_selectors_actual_graph91(){
        let manager=ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api=RuntimeTraceApi::new(manager);
        api.native_host_plan_enabled=true;api.native_renderer_bgi_16562=true;api.screen_width=800;api.screen_height=600;
        let call=|api:&mut RuntimeTraceApi,group,id,args:&[i32]|GraphApi::call_graph(api,&mut NativeCallFrame::new(
            NativeOpcode{group,id},args.iter().copied().map(Value::Int).collect())).unwrap();
        api.store_runtime_bitmap(1300,DecodedImage{width:800,height:600,rgba:[100,80,60,255].repeat(800*600)},1);
        let background=call(&mut api,0x90,0x50,&[]).as_i32();
        call(&mut api,0x90,0x56,&[background,0,0,1300,128,0,0]);call(&mut api,0x90,0x54,&[background,1]);
        let sources=[1,2].map(|fmt|DecodedImage{width:6,height:5,rgba:(0..30).flat_map(|i|
            [(17*i+5) as u8,(201-5*i) as u8,(11*i+3) as u8,if fmt==1{255}else{(31*i+13) as u8}]).collect()});
        for (i,source) in sources.iter().enumerate(){api.store_runtime_bitmap(1301+i as i32,source.clone(),1+i as i32);}
        let sprite=call(&mut api,0x90,0x50,&[]).as_i32();
        let modes=[2,0,1,0x20,3,4,5,6,7,8,9,0x21,0x22,0x23,0x24,0x25,0x26,0x27,0x40,0x41,0x80,0xc0,0xc1,0xf0,0xff];
        // Whole 800x600 normalized RGBX source-derived reference:
        // original sampled raw rows, named physical reciprocal, ordered
        // filter arithmetic and actual current bitmap final callback.
        let changed:&[&[(usize,[u8;3])]]=&[
            &[(6413,[109,98,66]),(6414,[100,81,60]),(7210,[100,85,60]),(7211,[110,120,66]),(7212,[126,153,76]),(7213,[151,165,92]),(7214,[123,105,75]),(8008,[100,86,60]),(8009,[102,145,61]),(8010,[114,176,69]),(8011,[142,168,87]),(8012,[170,160,105]),(8013,[179,152,123]),(8014,[134,119,108]),(8809,[133,167,81]),(8810,[162,163,100]),(8811,[187,154,117]),(8812,[121,146,135]),(8813,[116,138,152]),(8814,[138,125,104]),(9609,[156,131,96]),(9610,[208,148,129]),(9611,[193,140,148]),(9612,[144,132,165]),(9613,[163,124,174]),(9614,[190,116,86]),(9615,[118,84,64]),(10409,[123,104,93]),(10410,[135,134,160]),(10411,[154,126,139]),(10412,[182,118,110]),(10413,[204,110,83]),(10414,[170,97,78]),(10415,[113,83,63]),(11209,[105,84,65]),(11210,[174,121,75]),(11211,[164,107,68]),(11212,[135,92,66]),(12010,[108,84,60])],
            &[(475195,[0,26,0]),(475196,[0,26,0]),(475197,[0,26,0]),(475198,[7,12,0]),(475199,[0,0,0]),(475995,[0,26,0]),(475996,[0,26,0]),(475997,[0,24,0]),(475998,[0,79,8]),(475999,[0,80,37]),(476795,[0,26,0]),(476796,[0,26,0]),(476797,[0,93,0]),(476798,[0,71,23]),(476799,[0,89,53]),(477595,[0,26,0]),(477596,[0,40,0]),(477597,[0,69,10]),(477598,[0,79,41]),(477599,[6,33,72]),(478395,[0,13,0]),(478396,[1,122,0]),(478397,[0,77,27]),(478398,[0,87,59]),(478399,[0,41,87]),(479195,[0,26,0]),(479196,[0,56,0]),(479197,[0,85,44]),(479198,[0,31,74]),(479199,[0,49,78]),(479995,[0,26,0]),(479996,[0,26,0]),(479997,[0,5,20]),(479998,[0,39,81]),(479999,[0,57,11])],
            &[(6413,[59,58,36]),(6414,[50,41,30]),(7210,[50,45,30]),(7211,[60,80,36]),(7212,[76,113,46]),(7213,[101,125,62]),(7214,[73,65,45]),(8008,[50,46,30]),(8009,[52,105,31]),(8010,[64,136,39]),(8011,[92,128,57]),(8012,[120,120,75]),(8013,[129,112,93]),(8014,[84,79,78]),(8809,[83,127,51]),(8810,[112,123,70]),(8811,[137,114,87]),(8812,[71,106,105]),(8813,[66,98,122]),(8814,[88,85,74]),(9609,[106,91,66]),(9610,[158,108,99]),(9611,[143,100,118]),(9612,[94,92,135]),(9613,[113,84,144]),(9614,[140,76,56]),(9615,[68,44,34]),(10409,[73,64,63]),(10410,[85,94,130]),(10411,[104,86,109]),(10412,[132,78,80]),(10413,[154,70,53]),(10414,[120,57,48]),(10415,[63,43,33]),(11209,[55,44,35]),(11210,[124,81,45]),(11211,[114,67,38]),(11212,[85,52,36]),(11213,[50,40,30]),(12010,[58,44,30])],
            &[(6408,[99,79,59]),(6409,[99,79,59]),(6410,[99,79,59]),(6411,[99,79,59]),(6412,[99,79,59]),(6413,[99,79,59]),(6414,[99,79,59]),(6415,[99,79,59]),(7208,[99,79,59]),(7209,[99,79,59]),(7210,[99,79,59]),(7211,[99,79,59]),(7212,[99,80,59]),(7213,[99,79,59]),(7214,[99,79,59]),(7215,[99,79,59]),(8008,[99,79,59]),(8009,[99,80,59]),(8010,[99,80,59]),(8011,[99,79,59]),(8012,[99,79,59]),(8013,[99,80,59]),(8014,[99,79,59]),(8015,[99,79,59]),(8808,[99,79,59]),(8809,[99,79,59]),(8810,[99,79,59]),(8811,[99,80,59]),(8812,[99,80,60]),(8813,[99,79,60]),(8814,[99,79,59]),(8815,[99,79,59]),(9608,[99,79,59]),(9609,[99,79,59]),(9610,[99,80,59]),(9611,[99,79,60]),(9612,[99,79,60]),(9613,[99,79,60]),(9614,[99,79,59]),(9615,[99,79,59]),(10408,[99,79,59]),(10409,[99,79,59]),(10410,[99,79,60]),(10411,[99,79,60]),(10412,[99,79,59]),(10413,[99,79,59]),(10414,[99,79,59]),(10415,[99,79,59]),(11208,[99,79,59]),(11209,[99,79,59]),(11210,[99,79,59]),(11211,[99,79,59]),(11212,[99,79,59]),(11213,[99,79,59]),(11214,[99,79,59]),(11215,[99,79,59]),(12008,[99,79,59]),(12009,[99,79,59]),(12010,[99,79,59]),(12011,[99,79,59]),(12012,[99,79,59]),(12013,[99,79,59]),(12014,[99,79,59]),(12015,[99,79,59])],
            &[],
            &[],
            &[(6408,[0,0,0]),(6409,[0,0,0]),(6410,[0,0,0]),(6411,[0,0,0]),(6412,[0,0,0]),(6413,[16,33,10]),(6414,[0,2,0]),(6415,[0,0,0]),(7208,[0,0,0]),(7209,[0,0,0]),(7210,[0,9,0]),(7211,[18,72,11]),(7212,[47,131,29]),(7213,[91,152,58]),(7214,[42,45,26]),(7215,[0,0,0]),(8008,[0,10,0]),(8009,[4,116,2]),(8010,[25,172,16]),(8011,[76,157,48]),(8012,[125,143,80]),(8013,[141,128,112]),(8014,[60,70,85]),(8015,[0,0,0]),(8808,[0,0,0]),(8809,[59,156,37]),(8810,[110,148,71]),(8811,[156,132,102]),(8812,[38,118,134]),(8813,[29,103,164]),(8814,[68,81,78]),(8815,[0,0,0]),(9608,[0,0,0]),(9609,[101,92,64]),(9610,[194,122,124]),(9611,[166,108,157]),(9612,[79,93,188]),(9613,[112,79,203]),(9614,[161,64,46]),(9615,[33,8,7]),(10408,[0,0,0]),(10409,[42,42,59]),(10410,[63,97,178]),(10411,[97,83,142]),(10412,[147,68,89]),(10413,[186,53,42]),(10414,[125,30,32]),(10415,[23,5,6]),(11208,[0,0,0]),(11209,[8,8,8]),(11210,[132,73,26]),(11211,[115,49,14]),(11212,[63,22,10]),(11213,[0,0,0]),(11214,[0,0,0]),(11215,[0,0,0]),(12008,[0,0,0]),(12009,[0,0,0]),(12010,[15,8,0]),(12011,[0,0,0]),(12012,[0,0,0]),(12013,[0,0,0]),(12014,[0,0,0]),(12015,[0,0,0])],
            &[(475195,[100,89,60]),(475196,[100,89,60]),(475197,[100,89,60]),(475198,[102,85,60]),(475995,[100,89,60]),(475996,[100,89,60]),(475997,[100,89,60]),(475998,[100,107,64]),(475999,[100,108,74]),(476795,[100,89,60]),(476796,[100,89,60]),(476797,[100,112,60]),(476798,[100,105,69]),(476799,[100,111,80]),(477595,[100,89,60]),(477596,[100,94,60]),(477597,[100,104,64]),(477598,[100,107,76]),(477599,[102,91,88]),(478395,[100,85,60]),(478396,[100,122,60]),(478397,[100,107,70]),(478398,[100,110,83]),(478399,[100,94,93]),(479195,[100,89,60]),(479196,[100,100,60]),(479197,[100,109,77]),(479198,[100,91,89]),(479199,[100,97,90]),(479995,[100,89,60]),(479996,[100,89,60]),(479997,[100,82,68]),(479998,[100,94,91]),(479999,[100,100,64])],
            &[],
            &[(6408,[99,79,59]),(6409,[99,79,59]),(6410,[99,79,59]),(6411,[99,79,59]),(6412,[99,79,59]),(6413,[99,79,59]),(6414,[99,79,59]),(6415,[99,79,59]),(7208,[99,79,59]),(7209,[99,79,59]),(7210,[99,79,59]),(7211,[99,79,59]),(7212,[99,79,59]),(7213,[99,79,59]),(7214,[99,79,59]),(7215,[99,79,59]),(8008,[99,79,59]),(8009,[99,79,59]),(8010,[99,79,59]),(8011,[99,79,59]),(8012,[99,79,59]),(8013,[99,79,59]),(8014,[99,79,59]),(8015,[99,79,59]),(8808,[99,79,59]),(8809,[99,79,59]),(8810,[99,79,59]),(8811,[99,79,59]),(8812,[99,79,59]),(8813,[99,79,59]),(8814,[99,79,59]),(8815,[99,79,59]),(9608,[99,79,59]),(9609,[99,79,59]),(9610,[99,79,59]),(9611,[99,79,59]),(9612,[99,79,59]),(9613,[99,79,59]),(9614,[99,79,59]),(9615,[99,79,59]),(10408,[99,79,59]),(10409,[99,79,59]),(10410,[99,79,59]),(10411,[99,79,59]),(10412,[99,79,59]),(10413,[99,79,59]),(10414,[99,79,59]),(10415,[99,79,59]),(11208,[99,79,59]),(11209,[99,79,59]),(11210,[99,79,59]),(11211,[99,79,59]),(11212,[99,79,59]),(11213,[99,79,59]),(11214,[99,79,59]),(11215,[99,79,59]),(12008,[99,79,59]),(12009,[99,79,59]),(12010,[99,79,59]),(12011,[99,79,59]),(12012,[99,79,59]),(12013,[99,79,59]),(12014,[99,79,59]),(12015,[99,79,59])],
            &[],
            &[(6408,[100,103,60]),(6409,[100,103,60]),(6410,[100,103,60]),(6411,[100,103,60]),(6412,[100,103,60]),(6413,[105,90,60]),(6414,[100,104,60]),(6415,[100,103,60]),(7208,[100,103,60]),(7209,[100,103,60]),(7210,[100,100,60]),(7211,[104,124,60]),(7212,[100,155,63]),(7213,[100,144,77]),(7214,[100,82,62]),(7215,[100,103,60]),(8008,[100,101,60]),(8009,[100,161,60]),(8010,[100,190,60]),(8011,[100,139,73]),(8012,[100,146,89]),(8013,[100,153,105]),(8014,[100,130,92]),(8015,[100,103,60]),(8808,[100,103,60]),(8809,[100,146,68]),(8810,[100,148,85]),(8811,[100,155,100]),(8812,[100,162,117]),(8813,[100,112,132]),(8814,[100,122,88]),(8815,[100,103,60]),(9608,[100,103,60]),(9609,[100,120,81]),(9610,[100,157,110]),(9611,[100,106,128]),(9612,[100,113,143]),(9613,[100,121,152]),(9614,[100,128,72]),(9615,[100,99,60]),(10408,[100,103,60]),(10409,[100,81,78]),(10410,[100,115,139]),(10411,[100,122,119]),(10412,[100,130,93]),(10413,[100,80,69]),(10414,[100,89,65]),(10415,[102,105,60]),(11208,[100,103,60]),(11209,[100,99,60]),(11210,[100,125,62]),(11211,[100,84,60]),(11212,[100,92,60]),(11213,[100,103,60]),(11214,[100,103,60]),(11215,[100,103,60]),(12008,[100,103,60]),(12009,[100,103,60]),(12010,[106,99,60]),(12011,[100,103,60]),(12012,[100,103,60]),(12013,[100,103,60]),(12014,[100,103,60]),(12015,[100,103,60])],
            &[],
            &[],
            &[(6413,[111,105,69]),(6414,[100,82,60]),(7210,[100,87,60]),(7211,[113,135,70]),(7212,[132,181,85]),(7213,[162,197,109]),(7214,[129,115,83]),(8008,[100,88,60]),(8009,[103,169,62]),(8010,[118,212,74]),(8011,[152,201,101]),(8012,[185,190,129]),(8013,[196,179,156]),(8014,[141,134,133]),(8809,[140,200,92]),(8810,[175,194,121]),(8811,[207,182,148]),(8812,[126,171,175]),(8813,[120,160,201]),(8814,[147,142,127]),(9609,[169,151,115]),(9610,[232,174,166]),(9611,[213,163,194]),(9612,[154,152,221]),(9613,[177,141,234]),(9614,[210,129,100]),(9615,[122,86,66]),(10409,[129,113,111]),(10410,[143,155,213]),(10411,[166,144,181]),(10412,[200,133,136]),(10413,[227,121,96]),(10414,[185,103,87]),(10415,[116,84,65]),(11209,[106,86,67]),(11210,[190,136,83]),(11211,[178,118,72]),(11212,[143,97,69]),(12010,[110,86,60])],
            &[],
            &[(475195,[10,8,6]),(475196,[10,8,6]),(475197,[10,8,6]),(475198,[23,29,10]),(475199,[32,41,14]),(475995,[10,8,6]),(475996,[10,8,6]),(475997,[13,14,6]),(475998,[54,94,23]),(475999,[116,95,46]),(476795,[10,8,6]),(476796,[10,8,6]),(476797,[33,82,14]),(476798,[87,102,35]),(476799,[101,87,60]),(477595,[10,8,6]),(477596,[18,69,9]),(477597,[59,109,25]),(477598,[110,93,50]),(477599,[23,78,75]),(478395,[10,29,6]),(478396,[31,115,13]),(478397,[96,100,39]),(478398,[160,85,64]),(478399,[83,69,89]),(479195,[10,8,6]),(479196,[38,51,16]),(479197,[132,91,52]),(479198,[120,76,78]),(479199,[83,61,80]),(479995,[10,8,6]),(479996,[10,8,6]),(479997,[57,38,33]),(479998,[56,67,84]),(479999,[121,52,25])],
            &[(6408,[50,48,30]),(6409,[50,48,30]),(6410,[50,48,30]),(6411,[50,48,30]),(6412,[50,48,30]),(6413,[52,43,30]),(6414,[50,48,30]),(6415,[50,48,30]),(7208,[50,48,30]),(7209,[50,48,30]),(7210,[50,47,30]),(7211,[51,55,30]),(7212,[50,66,30]),(7213,[50,62,34]),(7214,[50,40,30]),(7215,[50,48,30]),(8008,[50,47,30]),(8009,[50,68,30]),(8010,[50,78,30]),(8011,[50,60,33]),(8012,[50,63,37]),(8013,[50,65,41]),(8014,[50,57,38]),(8015,[50,48,30]),(8808,[50,48,30]),(8809,[50,63,32]),(8810,[50,64,36]),(8811,[50,66,40]),(8812,[50,68,45]),(8813,[50,51,48]),(8814,[50,54,37]),(8815,[50,48,30]),(9608,[50,48,30]),(9609,[50,54,35]),(9610,[50,67,43]),(9611,[50,49,48]),(9612,[50,51,51]),(9613,[50,54,54]),(9614,[50,56,33]),(9615,[50,46,30]),(10408,[50,48,30]),(10409,[50,40,34]),(10410,[50,52,50]),(10411,[50,55,45]),(10412,[50,57,38]),(10413,[50,40,32]),(10414,[50,43,31]),(10415,[51,49,30]),(11208,[50,48,30]),(11209,[50,46,30]),(11210,[50,55,30]),(11211,[50,41,30]),(11212,[50,44,30]),(11213,[50,48,30]),(11214,[50,48,30]),(11215,[50,48,30]),(12008,[50,48,30]),(12009,[50,48,30]),(12010,[52,46,30]),(12011,[50,48,30]),(12012,[50,48,30]),(12013,[50,48,30]),(12014,[50,48,30]),(12015,[50,48,30])],
            &[(6413,[0,0,0]),(6414,[0,0,0]),(7210,[0,0,0]),(7211,[0,0,0]),(7212,[0,0,0]),(7213,[0,0,0]),(7214,[0,0,0]),(8008,[0,0,0]),(8009,[0,0,0]),(8010,[0,0,0]),(8011,[0,0,0]),(8012,[0,0,0]),(8013,[0,0,0]),(8014,[0,0,0]),(8809,[0,0,0]),(8810,[0,0,0]),(8811,[0,0,0]),(8812,[0,0,0]),(8813,[0,0,0]),(8814,[0,0,0]),(9609,[0,0,0]),(9610,[0,0,0]),(9611,[0,0,0]),(9612,[0,0,0]),(9613,[0,0,0]),(9614,[0,0,0]),(9615,[0,0,0]),(10409,[0,0,0]),(10410,[0,0,0]),(10411,[0,0,0]),(10412,[0,0,0]),(10413,[0,0,0]),(10414,[0,0,0]),(10415,[0,0,0]),(11209,[0,0,0]),(11210,[0,0,0]),(11211,[0,0,0]),(11212,[0,0,0]),(11213,[0,0,0]),(12010,[0,0,0])],
            &[(475195,[0,0,0]),(475196,[0,0,0]),(475197,[0,0,0]),(475198,[0,0,0]),(475199,[0,0,0]),(475995,[0,0,0]),(475996,[0,0,0]),(475997,[0,0,0]),(475998,[0,0,0]),(475999,[0,0,0]),(476795,[0,0,0]),(476796,[0,0,0]),(476797,[0,0,0]),(476798,[0,0,0]),(476799,[0,0,0]),(477595,[0,0,0]),(477596,[0,0,0]),(477597,[0,0,0]),(477598,[0,0,0]),(477599,[0,0,0]),(478395,[0,0,0]),(478396,[0,0,0]),(478397,[0,0,0]),(478398,[0,0,0]),(478399,[0,0,0]),(479195,[0,0,0]),(479196,[0,0,0]),(479197,[0,0,0]),(479198,[0,0,0]),(479199,[0,0,0]),(479995,[0,0,0]),(479996,[0,0,0]),(479997,[0,0,0]),(479998,[0,0,0]),(479999,[0,0,0])],
            &[(6408,[0,0,0]),(6409,[0,0,0]),(6410,[0,0,0]),(6411,[0,0,0]),(6412,[0,0,0]),(6413,[19,37,12]),(6414,[1,3,1]),(6415,[0,0,0]),(7208,[0,0,0]),(7209,[0,0,0]),(7210,[1,11,1]),(7211,[21,81,13]),(7212,[53,147,33]),(7213,[102,171,65]),(7214,[47,51,30]),(7215,[0,0,0]),(8008,[0,12,0]),(8009,[5,130,3]),(8010,[29,193,19]),(8011,[85,176,54]),(8012,[140,160,90]),(8013,[158,144,126]),(8014,[68,79,96]),(8015,[0,0,0]),(8808,[0,0,0]),(8809,[66,175,42]),(8810,[124,166,80]),(8811,[175,148,115]),(8812,[43,132,150]),(8813,[33,116,184]),(8814,[77,91,88]),(8815,[0,0,0]),(9608,[0,0,0]),(9609,[113,103,72]),(9610,[217,137,139]),(9611,[186,121,176]),(9612,[89,105,211]),(9613,[126,89,228]),(9614,[180,72,52]),(9615,[37,9,8]),(10408,[0,0,0]),(10409,[47,48,67]),(10410,[71,109,200]),(10411,[109,93,159]),(10412,[165,77,100]),(10413,[208,60,47]),(10414,[140,34,36]),(10415,[26,6,7]),(11208,[0,0,0]),(11209,[10,9,10]),(11210,[148,82,30]),(11211,[129,55,16]),(11212,[71,25,12]),(11213,[1,0,0]),(11214,[0,0,0]),(11215,[0,0,0]),(12008,[0,0,0]),(12009,[0,0,0]),(12010,[17,9,1]),(12011,[0,0,0]),(12012,[0,0,0]),(12013,[0,0,0]),(12014,[0,0,0]),(12015,[0,0,0])],
            &[(6408,[0,23,0]),(6409,[0,23,0]),(6410,[0,23,0]),(6411,[0,23,0]),(6412,[0,23,0]),(6413,[5,10,0]),(6414,[0,24,0]),(6415,[0,23,0]),(7208,[0,23,0]),(7209,[0,23,0]),(7210,[0,20,0]),(7211,[4,44,0]),(7212,[0,75,3]),(7213,[0,64,17]),(7214,[0,2,2]),(7215,[0,23,0]),(8008,[0,21,0]),(8009,[0,81,0]),(8010,[0,110,0]),(8011,[0,59,13]),(8012,[0,66,29]),(8013,[0,73,45]),(8014,[0,50,32]),(8015,[0,23,0]),(8808,[0,23,0]),(8809,[0,66,8]),(8810,[0,68,25]),(8811,[0,75,40]),(8812,[0,82,57]),(8813,[0,32,72]),(8814,[0,42,28]),(8815,[0,23,0]),(9608,[0,23,0]),(9609,[0,40,21]),(9610,[0,77,50]),(9611,[0,26,68]),(9612,[0,33,83]),(9613,[0,41,92]),(9614,[0,48,12]),(9615,[0,19,0]),(10408,[0,23,0]),(10409,[0,1,18]),(10410,[0,35,79]),(10411,[0,42,59]),(10412,[0,50,33]),(10413,[0,0,9]),(10414,[0,9,5]),(10415,[2,25,0]),(11208,[0,23,0]),(11209,[0,19,0]),(11210,[0,45,2]),(11211,[0,4,0]),(11212,[0,12,0]),(11213,[0,23,0]),(11214,[0,23,0]),(11215,[0,23,0]),(12008,[0,23,0]),(12009,[0,23,0]),(12010,[6,19,0]),(12011,[0,23,0]),(12012,[0,23,0]),(12013,[0,23,0]),(12014,[0,23,0]),(12015,[0,23,0])],
            &[(475195,[127,127,127]),(475196,[127,127,127]),(475197,[127,127,127]),(475198,[136,146,133]),(475199,[143,157,137]),(475995,[127,127,127]),(475996,[127,127,127]),(475997,[129,133,128]),(475998,[159,204,148]),(475999,[203,205,176]),(476795,[127,127,127]),(476796,[127,127,127]),(476797,[144,194,138]),(476798,[183,212,163]),(476799,[193,198,193]),(477595,[127,127,127]),(477596,[133,182,131]),(477597,[163,218,150]),(477598,[199,204,180]),(477599,[137,190,210]),(478395,[127,146,127]),(478396,[142,223,136]),(478397,[189,210,167]),(478398,[235,196,197]),(478399,[180,182,227]),(479195,[127,127,127]),(479196,[147,166,140]),(479197,[215,202,184]),(479198,[206,188,214]),(479199,[180,175,216]),(479995,[127,127,127]),(479996,[127,127,127]),(479997,[161,155,159]),(479998,[160,181,221]),(479999,[207,167,150])],
            &[(6408,[99,79,59]),(6409,[99,79,59]),(6410,[99,79,59]),(6411,[99,79,59]),(6412,[99,79,59]),(6413,[99,79,59]),(6414,[99,79,59]),(6415,[99,79,59]),(7208,[99,79,59]),(7209,[99,79,59]),(7210,[99,79,59]),(7211,[99,79,59]),(7212,[99,80,59]),(7213,[99,79,59]),(7214,[99,79,59]),(7215,[99,79,59]),(8008,[99,79,59]),(8009,[99,80,59]),(8010,[99,80,59]),(8011,[99,79,59]),(8012,[99,79,59]),(8013,[99,80,59]),(8014,[99,79,59]),(8015,[99,79,59]),(8808,[99,79,59]),(8809,[99,79,59]),(8810,[99,79,59]),(8811,[99,80,59]),(8812,[99,80,60]),(8813,[99,79,60]),(8814,[99,79,59]),(8815,[99,79,59]),(9608,[99,79,59]),(9609,[99,79,59]),(9610,[99,80,59]),(9611,[99,79,60]),(9612,[99,79,60]),(9613,[99,79,60]),(9614,[99,79,59]),(9615,[99,79,59]),(10408,[99,79,59]),(10409,[99,79,59]),(10410,[99,79,60]),(10411,[99,79,60]),(10412,[99,79,59]),(10413,[99,79,59]),(10414,[99,79,59]),(10415,[99,79,59]),(11208,[99,79,59]),(11209,[99,79,59]),(11210,[99,79,59]),(11211,[99,79,59]),(11212,[99,79,59]),(11213,[99,79,59]),(11214,[99,79,59]),(11215,[99,79,59]),(12008,[99,79,59]),(12009,[99,79,59]),(12010,[99,79,59]),(12011,[99,79,59]),(12012,[99,79,59]),(12013,[99,79,59]),(12014,[99,79,59]),(12015,[99,79,59])],
            &[(6408,[0,0,0]),(6409,[0,0,0]),(6410,[0,0,0]),(6411,[0,0,0]),(6412,[0,0,0]),(6413,[19,0,0]),(6414,[1,0,0]),(6415,[0,0,0]),(7208,[0,0,0]),(7209,[0,0,0]),(7210,[1,0,0]),(7211,[21,0,0]),(7212,[53,0,0]),(7213,[102,0,0]),(7214,[47,0,0]),(7215,[0,0,0]),(8008,[0,0,0]),(8009,[5,0,0]),(8010,[29,0,0]),(8011,[85,0,0]),(8012,[140,0,0]),(8013,[158,0,0]),(8014,[68,0,0]),(8015,[0,0,0]),(8808,[0,0,0]),(8809,[66,0,0]),(8810,[124,0,0]),(8811,[175,0,0]),(8812,[43,0,0]),(8813,[33,0,0]),(8814,[77,0,0]),(8815,[0,0,0]),(9608,[0,0,0]),(9609,[113,0,0]),(9610,[217,0,0]),(9611,[186,0,0]),(9612,[89,0,0]),(9613,[126,0,0]),(9614,[180,0,0]),(9615,[37,0,0]),(10408,[0,0,0]),(10409,[47,0,0]),(10410,[71,0,0]),(10411,[109,0,0]),(10412,[165,0,0]),(10413,[208,0,0]),(10414,[140,0,0]),(10415,[26,0,0]),(11208,[0,0,0]),(11209,[10,0,0]),(11210,[148,0,0]),(11211,[129,0,0]),(11212,[71,0,0]),(11213,[1,0,0]),(11214,[0,0,0]),(11215,[0,0,0]),(12008,[0,0,0]),(12009,[0,0,0]),(12010,[17,0,0]),(12011,[0,0,0]),(12012,[0,0,0]),(12013,[0,0,0]),(12014,[0,0,0]),(12015,[0,0,0])],
            &[(7211,[100,81,60]),(7212,[105,101,61]),(7213,[100,105,67]),(8010,[103,91,60]),(8011,[100,86,61]),(8012,[100,88,64]),(8013,[100,98,72]),(8809,[100,103,63]),(8810,[100,110,71]),(8811,[100,94,67]),(8812,[100,116,86]),(8813,[100,94,93]),(8814,[100,92,69]),(9609,[100,92,67]),(9610,[100,112,82]),(9611,[100,91,89]),(9612,[100,94,96]),(9613,[100,98,100]),(9614,[100,101,66]),(10410,[100,87,76]),(10411,[100,89,73]),(10412,[100,92,69]),(10413,[100,80,63]),(10414,[100,82,61]),(11210,[100,100,62])],
            &[(475198,[90,74,54]),(475199,[86,76,52]),(475997,[97,78,58]),(475998,[84,110,52]),(475999,[121,111,75]),(476797,[85,92,51]),(476798,[103,105,63]),(476799,[112,104,88]),(477596,[92,82,55]),(477597,[93,101,56]),(477598,[107,91,67]),(477599,[38,114,140]),(478395,[99,79,59]),(478396,[85,102,51]),(478397,[118,148,75]),(478398,[163,111,103]),(478399,[102,97,140]),(479196,[84,79,50]),(479197,[141,118,89]),(479198,[125,98,110]),(479199,[102,85,99]),(479997,[94,76,60]),(479998,[91,87,93]),(479999,[108,79,58])],
            &[(7211,[99,79,59]),(7212,[86,86,50]),(7213,[72,83,51]),(7214,[98,78,59]),(8010,[97,86,56]),(8011,[94,81,57]),(8012,[92,82,59]),(8013,[83,85,62]),(8014,[99,80,59]),(8809,[76,84,49]),(8810,[63,81,49]),(8811,[88,84,60]),(8812,[68,91,67]),(8813,[63,65,71]),(8814,[80,77,57]),(9609,[79,76,55]),(9610,[71,89,64]),(9611,[70,67,72]),(9612,[69,70,78]),(9613,[68,73,82]),(9614,[67,75,47]),(10410,[87,77,68]),(10411,[85,78,65]),(10412,[84,79,59]),(10413,[82,66,53]),(10414,[87,72,54]),(11210,[65,73,41])],
            &[(6413,[99,79,59]),(6414,[99,79,59]),(7210,[99,79,59]),(7211,[99,80,59]),(7212,[99,80,59]),(7214,[99,79,59]),(8009,[99,80,59]),(8010,[99,80,59]),(8011,[99,80,59]),(8014,[99,79,60]),(8809,[99,80,59]),(8812,[99,80,60]),(8813,[99,80,60]),(8814,[99,80,60]),(9612,[99,80,60]),(9614,[100,79,59]),(9615,[99,79,59]),(10409,[99,79,60]),(10410,[99,80,60]),(10412,[100,79,60]),(10413,[100,79,59]),(10414,[100,79,59]),(10415,[99,79,59]),(11209,[99,79,59]),(11210,[100,80,59]),(11211,[100,79,59]),(11212,[99,79,59]),(12010,[99,79,59])],
            &[],
            &[],
            &[(7211,[98,79,58]),(7212,[71,88,40]),(7213,[44,82,40]),(7214,[96,77,57]),(8010,[93,90,52]),(8011,[88,80,55]),(8012,[83,82,57]),(8013,[67,87,62]),(8014,[98,79,59]),(8809,[52,83,38]),(8810,[26,76,36]),(8811,[75,86,60]),(8812,[36,94,68]),(8813,[26,46,74]),(8814,[60,71,53]),(9609,[59,70,49]),(9610,[41,91,64]),(9611,[39,52,78]),(9612,[38,57,89]),(9613,[36,61,96]),(9614,[35,66,32]),(10410,[75,72,74]),(10411,[71,74,67]),(10412,[67,76,57]),(10413,[65,52,45]),(10414,[74,62,47]),(11210,[30,61,21])],
            &[(475198,[101,82,60]),(475199,[102,85,62]),(475998,[109,105,67]),(475999,[121,105,77]),(476797,[103,91,62]),(476798,[111,98,69]),(476799,[118,102,83]),(477596,[100,84,60]),(477597,[105,95,64]),(477598,[108,89,67]),(477599,[105,117,114]),(478396,[102,95,62]),(478397,[133,131,87]),(478398,[140,109,93]),(478399,[121,105,109]),(479196,[104,88,63]),(479197,[133,111,87]),(479198,[124,101,93]),(479199,[112,92,86]),(479997,[104,83,64]),(479998,[106,91,81]),(479999,[107,84,63])],
            &[(7211,[96,77,58]),(7212,[62,49,37]),(7213,[44,35,26]),(7214,[96,76,57]),(8010,[87,69,52]),(8011,[87,69,52]),(8012,[83,66,50]),(8013,[67,53,40]),(8014,[98,79,59]),(8809,[52,41,31]),(8810,[26,21,15]),(8811,[76,60,45]),(8812,[35,28,21]),(8813,[26,21,16]),(8814,[60,48,36]),(9609,[59,47,35]),(9610,[41,33,25]),(9611,[39,31,23]),(9612,[38,30,23]),(9613,[36,29,22]),(9614,[35,28,21]),(10410,[75,60,45]),(10411,[71,57,43]),(10412,[67,54,40]),(10413,[66,52,39]),(10414,[74,59,44]),(11210,[30,24,18])],
            &[(6413,[99,79,59]),(7211,[99,79,59]),(7212,[99,80,59]),(7213,[99,80,59]),(7214,[99,79,59]),(8010,[99,80,59]),(8011,[99,80,59]),(8012,[100,80,59]),(8013,[100,80,59]),(8014,[99,79,59]),(8809,[99,80,59]),(8810,[99,80,59]),(8811,[100,80,59]),(8812,[99,80,60]),(8813,[99,79,60]),(8814,[99,79,59]),(9609,[99,79,59]),(9611,[100,79,60]),(9612,[99,79,60]),(9613,[99,79,60]),(9614,[100,79,59]),(9615,[99,79,59]),(10409,[99,79,59]),(10410,[99,79,60]),(10411,[99,79,60]),(10412,[100,79,59]),(10413,[100,79,59]),(10414,[100,79,59]),(11209,[99,79,59]),(11210,[100,79,59]),(11211,[100,79,59]),(11212,[99,79,59]),(12010,[99,79,59])],
            &[],
            &[(6413,[102,84,61]),(7211,[102,90,61]),(7212,[118,130,71]),(7213,[151,165,92]),(7214,[106,86,63]),(8009,[100,85,60]),(8010,[105,116,63]),(8011,[115,113,70]),(8012,[128,112,78]),(8013,[149,125,99]),(8014,[108,89,72]),(8809,[128,155,78]),(8810,[198,212,123]),(8811,[145,118,89]),(8812,[125,159,150]),(8813,[126,171,205]),(8814,[127,112,91]),(9609,[141,117,86]),(9610,[213,151,132]),(9611,[201,146,156]),(9612,[150,139,180]),(9613,[174,132,195]),(9614,[209,123,91]),(9615,[103,80,60]),(10409,[105,85,67]),(10410,[118,108,111]),(10411,[130,106,104]),(10412,[150,103,90]),(10413,[166,99,75]),(10414,[136,88,69]),(10415,[101,80,60]),(11210,[200,135,80]),(11211,[108,83,61]),(11212,[104,81,60]),(12010,[101,80,60])],
            &[(7211,[100,79,60]),(7212,[95,59,59]),(7213,[100,55,53]),(8010,[97,69,60]),(8011,[100,74,59]),(8012,[100,72,56]),(8013,[100,62,48]),(8809,[100,57,57]),(8810,[100,50,49]),(8811,[100,66,53]),(8812,[100,44,34]),(8813,[100,66,27]),(8814,[100,68,51]),(9609,[100,68,53]),(9610,[100,48,38]),(9611,[100,69,31]),(9612,[100,66,24]),(9613,[100,62,20]),(9614,[100,59,54]),(10410,[100,73,44]),(10411,[100,71,47]),(10412,[100,68,51]),(10413,[100,80,57]),(10414,[100,78,59]),(11210,[100,60,58])],
            &[],
            &[(7211,[101,82,60]),(7212,[107,110,63]),(7213,[100,116,73]),(8010,[104,96,60]),(8011,[101,89,63]),(8012,[100,92,67]),(8013,[100,106,79]),(8809,[100,113,66]),(8810,[100,122,78]),(8811,[100,100,73]),(8812,[101,131,100]),(8813,[100,100,110]),(8814,[100,98,75]),(9609,[100,98,72]),(9610,[100,125,94]),(9611,[100,96,106]),(9612,[100,101,117]),(9613,[100,105,123]),(9614,[100,110,70]),(10410,[100,90,85]),(10411,[100,94,81]),(10412,[100,98,74]),(10413,[100,80,65]),(10414,[100,83,63]),(11210,[100,109,64])],
            &[(6413,[86,69,51]),(6414,[98,79,59]),(7210,[98,79,59]),(7211,[84,67,50]),(7212,[60,48,36]),(7213,[43,35,26]),(7214,[83,67,50]),(8009,[94,75,56]),(8010,[78,62,47]),(8011,[78,62,47]),(8012,[76,60,45]),(8013,[64,51,38]),(8014,[85,68,51]),(8809,[51,41,30]),(8810,[10,8,6]),(8811,[71,56,42]),(8812,[32,25,19]),(8813,[10,8,6]),(8814,[59,47,35]),(9609,[58,46,35]),(9610,[40,32,24]),(9611,[37,30,22]),(9612,[35,28,21]),(9613,[33,26,20]),(9614,[30,24,18]),(9615,[89,71,53]),(10409,[86,69,52]),(10410,[70,56,42]),(10411,[67,54,40]),(10412,[65,52,39]),(10413,[63,50,38]),(10414,[69,55,41]),(10415,[94,75,56]),(11209,[93,75,56]),(11210,[23,18,13]),(11211,[92,74,55]),(11212,[91,73,55]),(12010,[89,71,53])],
            &[(475199,[92,69,52]),(475998,[64,74,38]),(475999,[59,75,45]),(476797,[86,80,49]),(476798,[74,75,49]),(476799,[60,78,50]),(477597,[84,77,52]),(477598,[92,79,57]),(477599,[46,42,45]),(478396,[92,83,52]),(478397,[33,62,29]),(478398,[46,74,47]),(478399,[44,53,55]),(479196,[80,73,46]),(479197,[45,72,42]),(479198,[55,55,54]),(479199,[67,68,57]),(479997,[93,75,57]),(479998,[77,69,58]),(479999,[97,79,58])],
            &[(6413,[94,76,56]),(6414,[99,79,59]),(7210,[99,79,59]),(7211,[93,77,55]),(7212,[88,85,51]),(7213,[94,97,51]),(7214,[94,76,56]),(8009,[97,80,58]),(8010,[91,89,54]),(8011,[96,87,56]),(8012,[101,85,57]),(8013,[106,84,59]),(8014,[96,77,58]),(8809,[88,95,50]),(8810,[98,104,49]),(8811,[108,84,58]),(8812,[77,82,71]),(8813,[66,76,98]),(8814,[91,75,56]),(9609,[97,76,54]),(9610,[132,84,65]),(9611,[122,78,83]),(9612,[90,75,101]),(9613,[99,71,111]),(9614,[122,67,47]),(9615,[96,76,57]),(10409,[95,76,58]),(10410,[93,78,76]),(10411,[97,76,67]),(10412,[108,74,57]),(10413,[117,72,53]),(10414,[102,71,53]),(10415,[97,77,58]),(11209,[97,77,58]),(11210,[110,68,42]),(11211,[100,78,58]),(11212,[98,77,57]),(12010,[95,75,56])],
            &[(6413,[0,0,0]),(7211,[0,0,0]),(7212,[0,0,0]),(7213,[0,0,0]),(7214,[0,0,0]),(8010,[0,0,0]),(8011,[0,0,0]),(8012,[0,0,0]),(8013,[0,0,0]),(8014,[0,0,0]),(8809,[0,0,0]),(8810,[0,0,0]),(8811,[0,0,0]),(8812,[0,0,0]),(8813,[0,0,0]),(8814,[0,0,0]),(9609,[0,0,0]),(9610,[0,0,0]),(9611,[0,0,0]),(9612,[0,0,0]),(9613,[0,0,0]),(9614,[0,0,0]),(10410,[0,0,0]),(10411,[0,0,0]),(10412,[0,0,0]),(10413,[0,0,0]),(10414,[0,0,0]),(11210,[0,0,0])],
            &[(475195,[0,0,0]),(475196,[0,0,0]),(475197,[0,0,0]),(475198,[0,0,0]),(475199,[0,0,0]),(475995,[0,0,0]),(475996,[0,0,0]),(475997,[0,0,0]),(475998,[0,0,0]),(475999,[0,0,0]),(476795,[0,0,0]),(476796,[0,0,0]),(476797,[0,0,0]),(476798,[0,0,0]),(476799,[0,0,0]),(477595,[0,0,0]),(477596,[0,0,0]),(477597,[0,0,0]),(477598,[0,0,0]),(477599,[0,0,0]),(478395,[0,0,0]),(478396,[0,0,0]),(478397,[0,0,0]),(478398,[0,0,0]),(478399,[0,0,0]),(479195,[0,0,0]),(479196,[0,0,0]),(479197,[0,0,0]),(479198,[0,0,0]),(479199,[0,0,0]),(479995,[0,0,0]),(479996,[0,0,0]),(479997,[0,0,0]),(479998,[0,0,0]),(479999,[0,0,0])],
            &[(6408,[0,0,0]),(6409,[0,0,0]),(6410,[0,0,0]),(6411,[0,0,0]),(6412,[0,0,0]),(6413,[0,0,0]),(6414,[0,0,0]),(6415,[0,0,0]),(7208,[0,0,0]),(7209,[0,0,0]),(7210,[0,0,0]),(7211,[1,2,0]),(7212,[11,44,3]),(7213,[0,52,16]),(7214,[0,0,0]),(7215,[0,0,0]),(8008,[0,0,0]),(8009,[0,0,0]),(8010,[7,23,0]),(8011,[1,12,3]),(8012,[0,17,8]),(8013,[0,37,24]),(8014,[0,1,0]),(8015,[0,0,0]),(8808,[0,0,0]),(8809,[0,47,7]),(8810,[0,61,23]),(8811,[0,29,16]),(8812,[1,73,52]),(8813,[0,29,66]),(8814,[0,25,19]),(8815,[0,0,0]),(9608,[0,0,0]),(9609,[0,25,15]),(9610,[0,65,45]),(9611,[0,23,60]),(9612,[0,30,74]),(9613,[0,36,82]),(9614,[0,43,12]),(9615,[0,0,0]),(10408,[0,0,0]),(10409,[0,0,0]),(10410,[0,14,32]),(10411,[0,19,27]),(10412,[0,25,18]),(10413,[0,0,6]),(10414,[0,4,3]),(10415,[0,0,0]),(11208,[0,0,0]),(11209,[0,0,0]),(11210,[0,42,4]),(11211,[0,0,0]),(11212,[0,0,0]),(11213,[0,0,0]),(11214,[0,0,0]),(11215,[0,0,0]),(12008,[0,0,0]),(12009,[0,0,0]),(12010,[0,0,0]),(12011,[0,0,0]),(12012,[0,0,0]),(12013,[0,0,0]),(12014,[0,0,0]),(12015,[0,0,0])],
            &[(6413,[88,73,53]),(6414,[99,79,59]),(7210,[99,79,59]),(7211,[87,78,52]),(7212,[79,99,47]),(7213,[94,120,58]),(7214,[90,74,54]),(8009,[95,81,57]),(8010,[84,99,50]),(8011,[94,96,57]),(8012,[105,94,64]),(8013,[114,96,78]),(8014,[94,78,63]),(8809,[80,116,48]),(8810,[108,141,69]),(8811,[116,95,72]),(8812,[57,105,110]),(8813,[36,100,152]),(8814,[87,80,67]),(9609,[100,84,61]),(9610,[155,104,98]),(9611,[140,97,119]),(9612,[86,88,142]),(9613,[107,79,154]),(9614,[141,69,50]),(9615,[93,72,54]),(10409,[92,74,59]),(10410,[89,85,95]),(10411,[99,80,86]),(10412,[116,75,69]),(10413,[130,70,53]),(10414,[107,65,51]),(10415,[95,75,57]),(11209,[94,75,56]),(11210,[124,74,33]),(11211,[101,77,56]),(11212,[97,75,56]),(12010,[90,72,53])],
            &[],
            &[(6408,[99,79,59]),(6409,[99,79,59]),(6410,[99,79,59]),(6411,[99,79,59]),(6412,[99,79,59]),(6413,[99,79,59]),(6414,[99,79,59]),(6415,[99,79,59]),(7208,[99,79,59]),(7209,[99,79,59]),(7210,[99,79,59]),(7211,[99,80,59]),(7212,[99,80,59]),(7214,[99,79,59]),(7215,[99,79,59]),(8008,[99,79,59]),(8009,[99,80,59]),(8010,[99,80,59]),(8011,[99,80,59]),(8014,[99,79,60]),(8015,[99,79,59]),(8808,[99,79,59]),(8809,[99,80,59]),(8812,[99,80,60]),(8813,[99,80,60]),(8814,[99,80,60]),(8815,[99,79,59]),(9608,[99,79,59]),(9612,[99,80,61]),(9613,[100,80,61]),(9614,[100,79,59]),(9615,[99,79,59]),(10408,[99,79,59]),(10409,[99,79,60]),(10410,[99,80,61]),(10412,[100,79,60]),(10413,[100,79,59]),(10414,[100,79,59]),(10415,[99,79,59]),(11208,[99,79,59]),(11209,[99,79,59]),(11210,[100,80,59]),(11211,[100,79,59]),(11212,[99,79,59]),(11213,[99,79,59]),(11214,[99,79,59]),(11215,[99,79,59]),(12008,[99,79,59]),(12009,[99,79,59]),(12010,[99,79,59]),(12011,[99,79,59]),(12012,[99,79,59]),(12013,[99,79,59]),(12014,[99,79,59]),(12015,[99,79,59])],
            &[(6408,[0,0,0]),(6409,[0,0,0]),(6410,[0,0,0]),(6411,[0,0,0]),(6412,[0,0,0]),(6413,[1,1,1]),(6414,[0,0,0]),(6415,[0,0,0]),(7208,[0,0,0]),(7209,[0,0,0]),(7210,[0,0,0]),(7211,[9,9,9]),(7212,[98,98,98]),(7213,[143,143,143]),(7214,[11,11,11]),(7215,[0,0,0]),(8008,[0,0,0]),(8009,[0,0,0]),(8010,[34,34,34]),(8011,[34,34,34]),(8012,[43,43,43]),(8013,[85,85,85]),(8014,[4,4,4]),(8015,[0,0,0]),(8808,[0,0,0]),(8809,[123,123,123]),(8810,[189,189,189]),(8811,[62,62,62]),(8812,[165,165,165]),(8813,[188,188,188]),(8814,[101,101,101]),(8815,[0,0,0]),(9608,[0,0,0]),(9609,[104,104,104]),(9610,[150,150,150]),(9611,[155,155,155]),(9612,[158,158,158]),(9613,[163,163,163]),(9614,[167,167,167]),(9615,[0,0,0]),(10408,[0,0,0]),(10409,[0,0,0]),(10410,[65,65,65]),(10411,[73,73,73]),(10412,[83,83,83]),(10413,[88,88,88]),(10414,[66,66,66]),(10415,[0,0,0]),(11208,[0,0,0]),(11209,[0,0,0]),(11210,[178,178,178]),(11211,[0,0,0]),(11212,[0,0,0]),(11213,[0,0,0]),(11214,[0,0,0]),(11215,[0,0,0]),(12008,[0,0,0]),(12009,[0,0,0]),(12010,[0,0,0]),(12011,[0,0,0]),(12012,[0,0,0]),(12013,[0,0,0]),(12014,[0,0,0]),(12015,[0,0,0])],
        ];
        for fmt in [1,2]{
            for (i,raw) in modes.into_iter().enumerate(){
                let p=if raw==0xff{if fmt==1{2}else{3}}else if matches!(raw,2|0xc1){128}else{[0,27,128,255,1][i%5]};
                let clipped=i%3==1;let active=(i+fmt as usize)%2==0;
                let (x,y)=if clipped{(797,597)}else{(10,11)};
                let (heading,bank)=if clipped{(35,45)}else{(25,15)};
                call(&mut api,0x90,0x5d,&[sprite,(x-400)*65536,(y-300)*65536,0,1300+fmt,-1,0,-1,1,1,15*65536,heading*65536,bank*65536,3,256,0,0,raw,p,100]);
                for (slot,kind,strength,color) in [(0,1,256,0xef3801u32),(1,3,127,0),(2,5,129,0x80f00419)]{
                    let packed=if active{(strength<<16)|(kind<<8)|slot}else{slot};
                    call(&mut api,0x90,0x38,&[sprite,0x11,packed,if active{color as i32}else{0}]);
                }
                call(&mut api,0x90,0x54,&[sprite,1]);api.sync_display_tree_from_runtime();
                let item=api.graph_output_draw_items().into_iter().find(|i|i.owner_object==Some(sprite)).expect("current perspective");
                let receipt=api.native_mode6_draw(&item).expect("qualified current raw selector");
                assert_eq!((receipt.source_format,item.blend_mode,api.native_rgbx_parameter(&item)),(fmt,raw,Some(p as u16)));
                assert_eq!(api.graph_images[&receipt.key],sources[(fmt-1) as usize]);
                call(&mut api,0x90,0x11,&[1303,800,600,1]);
                assert_eq!(call(&mut api,0x91,0x05,&[1303,0,0,32767]),Value::Int(0));
                let mut expected=[100,80,60,255].repeat(800*600);
                for &(offset,rgb) in changed[(fmt as usize-1)*25+i]{expected[offset*4..offset*4+3].copy_from_slice(&rgb);}
                assert_eq!(api.graph_bitmap_pixels(1303).unwrap().rgba,expected,"source format {fmt} raw {raw:x} parameter {p}");
            }
        }
    }

    #[test]
    fn strict_native_mode6_retains_raw_roles_rows_and_explicit_capture_only(){
        for format in [1,2]{
            let manager=ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
            let mut api=RuntimeTraceApi::new(manager);
            api.native_host_plan_enabled=true;api.native_renderer_bgi_16562=true;
            api.screen_width=20;api.screen_height=20;
            let call=|api:&mut RuntimeTraceApi,group,id,args:&[i32]|GraphApi::call_graph(api,&mut NativeCallFrame::new(
                NativeOpcode{group,id},args.iter().copied().map(Value::Int).collect())).unwrap();
            let source=DecodedImage{width:6,height:5,rgba:(0..30).flat_map(|i|[(17*i+5) as u8,(201-5*i) as u8,(11*i+3) as u8,(31*i+13) as u8]).collect()};
            api.store_runtime_bitmap(1300,source.clone(),format);
            let sprite=call(&mut api,0x90,0x50,&[]).as_i32();
            let configure=[sprite,-6*65536,-5*65536,0,1300,-1,0,-1,0,0,0,0,0,0,256,0,0,1,0,0];
            call(&mut api,0x90,0x5d,&configure);
            call(&mut api,0x90,0x54,&[sprite,1]);api.sync_display_tree_from_runtime();
            assert_eq!(snapshot::take_raster_error(),None);
            let item=api.graph_draw_items().into_iter().find(|item|item.owner_object==Some(sprite)).expect("ordinary native Mode6 draw");
            let receipt=api.native_mode6_draw(&item).expect("qualified native source");
            assert_eq!(receipt.extent,[6,5]);assert_eq!(receipt.source_format,format);
            assert_eq!([item.x,item.y,item.width,item.height],[4.0,5.0,6.0,5.0]);
            assert_eq!([item.src_x,item.src_y,item.src_width,item.src_height],[0.0,0.0,6.0,5.0]);
            assert_eq!(api.graph_images[&item.key],source);
            let rows=NativePerspectiveReceipt::row_key(sprite);
            let row_revision=receipt.row_revision;
            let row_table=&api.graph_images[&rows];
            assert_eq!([row_table.width,row_table.height],[8,6]);
            assert_eq!(api.graph_images[perspective_blit::NATIVE_RCP_TEXTURE].rgba.len(),16384);
            assert!(!api.graph_images.contains_key(&format!("runtime:sprite-mode6:{sprite}")));
            // Real unfiltered direct callback: no temporary bitmap
            // alpha quantization, even for a single opaque odd tail.
            let expected=direct_identity_on_black(&source,format,4,5);
            call(&mut api,0x90,0x11,&[1301,20,20,1]);
            assert_eq!(call(&mut api,0x91,0x05,&[1301,0,0,32767]),Value::Int(0));
            assert_eq!(api.graph_bitmap_pixels(1301).unwrap().rgba,expected.rgba);
            // Real in-place bitmap mutation followed immediately by
            // Graph91 capture, before another timeline tick. The source
            // generation remains live and geometry must not be rebuilt.
            let color=if format==1{0x00c81428u32}else{0x80c81428u32};
            call(&mut api,0x90,0x13,&[1300,color as i32]);
            let changed=DecodedImage{width:6,height:5,rgba:[200,20,40,if format==1{255}else{128}].repeat(30)};
            let mutation_expected=direct_identity_on_black(&changed,format,4,5);
            assert_eq!(call(&mut api,0x91,0x05,&[1301,0,0,32767]),Value::Int(0));
            assert_eq!(api.graph_bitmap_pixels(1301).unwrap().rgba,mutation_expected.rgba);
            assert_eq!(api.graph_image_revision(&rows),row_revision);
            assert!(api.replace_graph_bitmap_pixels(1300,source.clone()));
            assert_eq!(call(&mut api,0x91,0x05,&[1301,0,0,32767]),Value::Int(0));
            assert_eq!(api.graph_bitmap_pixels(1301).unwrap().rgba,expected.rgba);
            // A pure alpha change retains the source and original geometry.
            call(&mut api,0x90,0x34,&[sprite,27]);
            api.sync_display_tree_from_runtime();
            assert_eq!(api.graph_image_revision(&rows),row_revision);
            // A real three-axis geometry rebuild changes row coefficients,
            // independent from the source pixels or texture revision.
            call(&mut api,0x90,0x38,&[sprite,0x43,0,25*65536]);
            call(&mut api,0x90,0x35,&[sprite,0]);api.sync_display_tree_from_runtime();
            assert_ne!(api.graph_image_revision(&rows),row_revision);
            let updated=api.graph_draw_items().into_iter().find(|i|i.owner_object==Some(sprite)).unwrap();
            assert!(api.native_mode6_draw(&updated).is_some());
            assert_eq!(api.graph_images[&updated.key],source);
            api.store_runtime_bitmap(1300,source.clone(),format);
            api.tick_mode6_rasters();
            assert!(!api.graph_layers.contains_key(&sprite));
            assert!(!api.graph_images.contains_key(&rows));
            // Unknown version is explicitly refused before any CPU display raster.
            api.native_renderer_bgi_16562=false;
            call(&mut api,0x90,0x5d,&configure);
            assert_eq!(snapshot::take_raster_error().as_deref(),Some("Unqualified native Sprite mode6 reference or source roles"));
            assert!(!api.graph_images.contains_key(&format!("runtime:sprite-mode6:{sprite}")));
        }
    }

    #[test]
    fn strict_native_mode6_deforms_the_shared_virtual_source_before_projection(){
        for format in [1,2]{
            let manager=ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
            let mut api=RuntimeTraceApi::new(manager);
            api.native_host_plan_enabled=true;api.native_renderer_bgi_16562=true;api.screen_width=20;api.screen_height=20;
            let call=|api:&mut RuntimeTraceApi,group,id,args:&[i32]|GraphApi::call_graph(api,&mut NativeCallFrame::new(
                NativeOpcode{group,id},args.iter().copied().map(Value::Int).collect())).unwrap();
            let source=DecodedImage{width:6,height:5,rgba:(0..30).flat_map(|i|[(17*i+5) as u8,(201-5*i) as u8,(11*i+3) as u8,(31*i+13) as u8]).collect()};
            api.store_runtime_bitmap(1300,source.clone(),format);
            let sprite=call(&mut api,0x90,0x50,&[]).as_i32();
            let args=[sprite,-6*65536,-5*65536,0,1300,-1,0,-1,0,0,0,0,0,0,256,0,0,1,0,0];
            call(&mut api,0x90,0x5d,&args);
            // Actual native property setter plus documented rebuild.
            call(&mut api,0x90,0x38,&[sprite,0x60,4<<16,32768]);
            call(&mut api,0x90,0x38,&[sprite,0x41,0,0]);
            call(&mut api,0x90,0x54,&[sprite,1]);api.sync_display_tree_from_runtime();
            assert_eq!(snapshot::take_raster_error(),None);
            let item=api.graph_draw_items().into_iter().find(|item|item.owner_object==Some(sprite)).unwrap();
            let host=api.native_mode6_draw(&item).expect("shared virtual mode6 source");
            assert_eq!(host.extent,[10,5]);assert_eq!([item.x,item.y],[2.0,5.0]);
            assert_eq!(api.graph_images[&item.key],source);
            let (extent,deform_revision)=host.deformation.unwrap();
            let row_revision=host.row_revision;
            assert_eq!(extent,[10,5]);
            let key=NativePerspectiveReceipt::deform_key(sprite);
            // The source calculation is authored integer 4-period sine:
            // virtual width10, signed Q16 offsets [-2,-.5,-2,-3.5,-2].
            let offsets=[-131072i32,-32768,-131072,-229376,-131072];
            assert_eq!(api.graph_images[&key].rgba,offsets.into_iter().flat_map(i32::to_le_bytes).collect::<Vec<_>>());
            let mut virtual_image=DecodedImage{width:10,height:5,rgba:vec![0;10*5*4]};
            let raw=|x:i32,y:usize|-> [i32;4]{
                if !(0..6).contains(&x){return [0;4];}
                std::array::from_fn(|lane|i32::from(source.rgba[(y*6+x as usize)*4+lane]))
            };
            for (y,offset) in offsets.into_iter().enumerate(){for x in 0..10{
                let left=x+(offset>>16);let fraction=(offset>>12)&15;
                let a=raw(left,y);let b=raw(left+1,y);
                let p:[u8;4]=std::array::from_fn(|lane|((a[lane]*(16-fraction)+b[lane]*fraction)>>4) as u8);
                // RGB1 native projector ignores the virtual fourth lane;
                // ARGB2 direct samples preserve full alpha precision.
                let at=(y*10+x as usize)*4;virtual_image.rgba[at..at+4].copy_from_slice(&p);
            }}
            let expected=direct_identity_on_black(&virtual_image,format,2,5);
            call(&mut api,0x90,0x11,&[1301,20,20,1]);
            assert_eq!(call(&mut api,0x91,0x05,&[1301,0,0,32767]),Value::Int(0));
            assert_eq!(api.graph_bitmap_pixels(1301).unwrap().rgba,expected.rgba);
            call(&mut api,0x90,0x34,&[sprite,27]);
            api.sync_display_tree_from_runtime();
            assert_eq!(api.graph_image_revision(&key),deform_revision);
            assert_eq!(api.graph_image_revision(&NativePerspectiveReceipt::row_key(sprite)),row_revision);
            call(&mut api,0x90,0x38,&[sprite,0x43,0,25*65536]);
            call(&mut api,0x90,0x35,&[sprite,0]);api.sync_display_tree_from_runtime();
            assert_eq!(api.graph_image_revision(&key),deform_revision);
            assert_ne!(api.graph_image_revision(&NativePerspectiveReceipt::row_key(sprite)),row_revision);
            api.store_runtime_bitmap(1300,source.clone(),format);api.tick_mode6_rasters();
            assert!(!api.graph_images.contains_key(&key));
            assert!(!api.graph_images.contains_key(&NativePerspectiveReceipt::row_key(sprite)));
        }
    }

    #[test]
    fn strict_native_mode6_argb_typed_live_and_selected_mip_roles(){
        use super::super::native_projected_source::HostProjectedDualProfile;
        let manager=ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api=RuntimeTraceApi::new(manager);
        api.native_host_plan_enabled=true;api.native_renderer_bgi_16562=true;api.screen_width=20;api.screen_height=20;
        let call=|api:&mut RuntimeTraceApi,group,id,args:&[i32]|GraphApi::call_graph(api,&mut NativeCallFrame::new(
            NativeOpcode{group,id},args.iter().copied().map(Value::Int).collect())).unwrap();
        let a=DecodedImage{width:6,height:5,rgba:[244,3,18,0].repeat(30)};
        let b=DecodedImage{width:6,height:5,rgba:[17,211,190,255].repeat(30)};
        api.store_runtime_bitmap(1300,a.clone(),2);api.store_runtime_bitmap(1302,b.clone(),2);
        let sprite=call(&mut api,0x90,0x50,&[]).as_i32();
        let args=[sprite,-6*65536,-5*65536,0,1300,1302,128,3,0,0,0,0,0,0,256,0,0,1,0,0];
        call(&mut api,0x90,0x5d,&args);call(&mut api,0x90,0x54,&[sprite,1]);api.sync_display_tree_from_runtime();
        let profile=HostProjectedDualProfile::ArgbQ7AmdEpyc9v45{reciprocal_revision:api.graph_image_revision(perspective_blit::NATIVE_RCP_TEXTURE)};
        call(&mut api,0x90,0x11,&[1301,20,20,1]);
        for mix in [0,1,27,128,255,256]{
            call(&mut api,0x90,0x35,&[sprite,mix]);api.sync_display_tree_from_runtime();
            let item=api.graph_draw_items().into_iter().find(|i|i.owner_object==Some(sprite)).unwrap();
            let receipt=api.native_mode6_draw(&item).expect("actual ARGB live source producer");
            assert_eq!(receipt.source_mix_profile,Some(profile));assert_eq!(receipt.source_format,2);assert_eq!(receipt.level,0);
            let (peer,rev,t)=receipt.source_mix.as_ref().unwrap();assert_eq!(*t,mix as u16);assert_eq!(*rev,api.graph_image_revision(peer));
            assert_eq!(api.graph_images[&receipt.key],a);assert_eq!(api.graph_images[peer],b);
            assert!(api.native_mode6_draw(&item).is_some()); // exact shared ARGB consumer
            // Original zero-primary-alpha source retains hidden secondary
            // RGB. The native direct projective callback uses full alpha
            // Q15 over RGBX, not the raw-cache coefficient or pair LUT.
            let pixel=[17,211,190,(mix*255/256) as u8];
            let image=DecodedImage{width:6,height:5,rgba:pixel.repeat(30)};
            let expected=direct_identity_on_black(&image,2,4,5);
            assert_eq!(call(&mut api,0x91,0x05,&[1301,0,0,32767]),Value::Int(0));
            assert_eq!(api.graph_bitmap_pixels(1301).unwrap().rgba,expected.rgba);
        }
        call(&mut api,0x91,0x33,&[sprite,-6*65536,-5*65536,256*65536]);api.sync_display_tree_from_runtime();
        let item=api.graph_draw_items().into_iter().find(|i|i.owner_object==Some(sprite)).unwrap();
        let r=api.native_mode6_draw(&item).expect("actual ARGB selected mip source producer");assert_eq!(r.level,1);
        assert_eq!(r.source_mix_profile,Some(profile));assert_eq!(api.graph_images[&r.key].rgba,[244,3,18,0].repeat(9));
        assert_eq!(api.graph_images[&r.source_mix.as_ref().unwrap().0].rgba,[17,211,190,255].repeat(9));
        // A foreign table revision cannot be accepted as the earlier
        // captured native source profile even at the same extent.
        let mut wrong=perspective_blit::native_reciprocal_texture();wrong.rgba[117]^=1;
        api.store_graph_image(perspective_blit::NATIVE_RCP_TEXTURE.into(),wrong);
        assert!(api.native_mode6_draw(&item).is_none());
        api.store_runtime_bitmap(1302,b,2);api.tick_mode6_rasters();
        assert!(!api.graph_layers.contains_key(&sprite));
        assert!(!api.graph_images.contains_key(&format!("runtime:sprite-mode5-dual:{sprite}:primary")));
    }

    #[test]
    fn strict_native_mode6_two_live_rgb_roles_and_immediate_capture(){
        let manager=ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api=RuntimeTraceApi::new(manager);
        api.native_host_plan_enabled=true;api.native_renderer_bgi_16562=true;
        api.screen_width=20;api.screen_height=20;
        let call=|api:&mut RuntimeTraceApi,group,id,args:&[i32]|GraphApi::call_graph(api,&mut NativeCallFrame::new(
            NativeOpcode{group,id},args.iter().copied().map(Value::Int).collect())).unwrap();
        let primary=DecodedImage{width:6,height:5,rgba:(0..30).flat_map(|i|[(17*i+5) as u8,(201-5*i) as u8,(11*i+3) as u8,255]).collect()};
        let secondary=DecodedImage{width:6,height:5,rgba:(0..30).flat_map(|i|[(193-7*i) as u8,(17+11*i) as u8,(220-5*i) as u8,255]).collect()};
        let mutated=DecodedImage{width:6,height:5,rgba:[200,20,40,255].repeat(30)};
        api.store_runtime_bitmap(1300,primary.clone(),1);api.store_runtime_bitmap(1302,secondary.clone(),1);
        let sprite=call(&mut api,0x90,0x50,&[]).as_i32();
        let mut args=[sprite,-6*65536,-5*65536,0,1300,1302,0,3,0,0,0,0,0,0,256,0,0,1,0,0];
        call(&mut api,0x90,0x5d,&args);call(&mut api,0x90,0x54,&[sprite,1]);api.sync_display_tree_from_runtime();
        assert_eq!(snapshot::take_raster_error(),None);
        let rows=NativePerspectiveReceipt::row_key(sprite);
        let row_revision=api.graph_image_revision(&rows);
        call(&mut api,0x90,0x11,&[1301,20,20,1]);
        // Independent exact signed Q8 source interpolation, optional Q4
        // virtual row samples, then identity projective raster and opaque
        // RGBX capture. No call to the production perspective sampler.
        let expected=|peer:&DecodedImage,mix:i32,deform:bool|{
            let mut result=[0,0,0,255].repeat(400);
            let mixed:Vec<u8>=primary.rgba.iter().zip(&peer.rgba).map(|(&a,&b)|
                ((i32::from(a)*(256-mix)+i32::from(b)*mix)>>8) as u8).collect();
            let tap=|x:i32,y:usize,c:usize|if (0..6).contains(&x){i32::from(mixed[(y*6+x as usize)*4+c])}else{0};
            let offsets=[-131072i32,-32768,-131072,-229376,-131072];
            let width=if deform{10}else{6};let x0=if deform{2}else{4};
            for y in 0..5{for x in 0..width{for c in 0..3{
                let value=if deform{let n=offsets[y];let l=x as i32+(n>>16);let f=(n>>12)&15;
                    (tap(l,y,c)*(16-f)+tap(l+1,y,c)*f)>>4
                }else{tap(x as i32,y,c)};
                result[((y+5)*20+x+x0)*4+c]=value as u8;
            }}}
            result
        };
        let capture=|api:&mut RuntimeTraceApi,peer:&DecodedImage,mix:i32,deform:bool|{
            assert_eq!(call(api,0x91,0x05,&[1301,0,0,32767]),Value::Int(0));
            assert_eq!(api.graph_bitmap_pixels(1301).unwrap().rgba,expected(peer,mix,deform));
        };
        for mix in [0,1,27,128,255,256]{
            call(&mut api,0x90,0x35,&[sprite,mix]);api.sync_display_tree_from_runtime();
            let item=api.graph_draw_items().into_iter().find(|item|item.owner_object==Some(sprite)).unwrap();
            let receipt=api.native_mode6_draw(&item).expect("qualified live RGB1 pair");
            assert_eq!(receipt.source_mix.as_ref().unwrap().2,mix as u16);assert_eq!(receipt.row_revision,row_revision);
            assert_eq!(api.graph_images[&receipt.key],primary);assert_eq!(api.graph_images[&receipt.source_mix.as_ref().unwrap().0],secondary);
            capture(&mut api,&secondary,mix,false);
        }
        call(&mut api,0x90,0x38,&[sprite,0x60,4<<16,32768]);
        call(&mut api,0x90,0x38,&[sprite,0x41,0,0]);call(&mut api,0x90,0x35,&[sprite,128]);api.sync_display_tree_from_runtime();
        capture(&mut api,&secondary,128,true);
        let row_revision=api.graph_image_revision(&rows);
        // Actual same-step mutation through Graph90 then Graph91, before
        // the runtime's ordinary update phase, retains the source roles.
        call(&mut api,0x90,0x13,&[1302,0x00c81428]);capture(&mut api,&mutated,128,true);
        assert_eq!(api.graph_image_revision(&rows),row_revision);
        args[5]=1300;args[6]=128;call(&mut api,0x90,0x5d,&args);call(&mut api,0x90,0x54,&[sprite,1]);api.sync_display_tree_from_runtime();
        let item=api.graph_draw_items().into_iter().find(|item|item.owner_object==Some(sprite)).unwrap();
        let receipt=api.native_mode6_draw(&item).unwrap();assert_eq!(receipt.source_mix.as_ref().unwrap().0,receipt.key);
        let deformed=receipt.deformation.is_some();
        capture(&mut api,&primary,128,deformed);
        args[5]=1302;args[6]=27;call(&mut api,0x90,0x5d,&args);call(&mut api,0x90,0x54,&[sprite,1]);api.sync_display_tree_from_runtime();
        api.store_runtime_bitmap(1302,secondary,1);api.tick_mode6_rasters();
        assert!(!api.graph_layers.contains_key(&sprite));assert!(!api.graph_images.contains_key(&rows));
        assert!(!api.graph_images.contains_key(&NativePerspectiveReceipt::deform_key(sprite)));
    }

    #[test]
    fn strict_native_mode6_ordered_post_projection_color_filters_preserve_raw_source_and_actual_capture(){
        let manager=ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api=RuntimeTraceApi::new(manager);
        api.native_host_plan_enabled=true;api.native_renderer_bgi_16562=true;api.screen_width=20;api.screen_height=20;
        let call=|api:&mut RuntimeTraceApi,group,id,args:&[i32]|GraphApi::call_graph(api,&mut NativeCallFrame::new(
            NativeOpcode{group,id},args.iter().copied().map(Value::Int).collect())).unwrap();
        let raw=DecodedImage{width:6,height:5,rgba:(0..30).flat_map(|i|[(17*i+5) as u8,(201-5*i) as u8,(11*i+3) as u8,255]).collect()};
        api.store_runtime_bitmap(1300,raw.clone(),1);
        let sprite=call(&mut api,0x90,0x50,&[]).as_i32();
        let args=[sprite,-6*65536,-5*65536,0,1300,-1,0,-1,0,0,0,0,0,0,256,0,0,1,0,0];
        call(&mut api,0x90,0x5d,&args);call(&mut api,0x90,0x54,&[sprite,1]);api.sync_display_tree_from_runtime();
        let rows=NativePerspectiveReceipt::row_key(sprite);let row_revision=api.graph_image_revision(&rows);
        call(&mut api,0x90,0x11,&[1301,20,20,1]);
        let updates=[(0,1,256,0xef3801),(1,2,128,0x13f1ce),(2,3,127,0x3070d2),(3,4,255,0x19c07f),
            (4,5,129,0xf00419),(0,1,0,0x334488),(1,2,65535,0xc9138f),(5,1,32768,0xa153e7),(2,0,256,0),
            (15,3,256,0x9799fb),(4,0,0,0)];
        let mut slots=BTreeMap::new();
        let wrap=|v:i64|(v+32768).rem_euclid(65536)-32768;
        for (slot,kind,strength,color) in updates.into_iter().chain((0..16).map(|slot|(slot,0,0,0))){
            let p=((strength as u32)<<16)|((kind as u32)<<8)|slot as u32;
            call(&mut api,0x90,0x38,&[sprite,0x11,p as i32,color]);
            slots.remove(&slot);if kind!=0{slots.insert(slot,(kind,strength,color));}
            api.sync_display_tree_from_runtime();
            let item=api.graph_draw_items().into_iter().find(|item|item.owner_object==Some(sprite)).unwrap();
            let receipt=api.native_mode6_draw(&item).expect("strict filtered projection");
            assert_eq!(receipt.row_revision,row_revision);
            assert_eq!(api.graph_images[&receipt.key],raw);
            assert!(!api.native_sprite_filtered_draws.contains_key(&sprite));
            let mut expected=[0,0,0,255].repeat(400);
            for y in 0..5{for x in 0..6{
                let at=(y*6+x)*4;
                let mut rgb=raw.rgba[at..at+3].iter().map(|v|i64::from(*v)).collect::<Vec<_>>();
                for &(kind,strength,color) in slots.values(){
                    let m=i64::from(strength);let grey=77*rgb[0]+150*rgb[1]+29*rgb[2];
                    for (lane,d) in rgb.iter_mut().enumerate(){
                        let a=*d;let c=i64::from((color>>(16-lane*8))&255);
                        let next=match kind{
                            1=>a+wrap(((a^c)-a)*wrap(m).div_euclid(2)).div_euclid(128),
                            2=>a+wrap((grey*c/65536-a)*(m/2)).div_euclid(128),
                            3=>((a*(256-m)).rem_euclid(65536)+(c*m).rem_euclid(65536)).min(65535)/256,
                            4=>a+(c*m).rem_euclid(65536)/256,
                            5=>a-(c*m).rem_euclid(65536)/256,
                            _=>unreachable!()};
                        *d=next.clamp(0,255);
                    }
                }
                let off=((y+5)*20+x+4)*4;
                for lane in 0..3{expected[off+lane]=rgb[lane] as u8;}
            }}
            assert_eq!(call(&mut api,0x91,0x05,&[1301,0,0,32767]),Value::Int(0));
            assert_eq!(api.graph_bitmap_pixels(1301).unwrap().rgba,expected);
        }
        assert!(api.native_sprite_color_filters(sprite).is_empty());
        assert!(!super::super::native_sprite_filters::NativeColorFilterPacket::valid(&[(256,0),(256,0)]));
        assert!(!super::super::native_sprite_filters::NativeColorFilterPacket::valid(&[(6<<8,0)]));
        assert!(!super::super::native_sprite_filters::NativeColorFilterPacket::valid(&[((1<<8)|16,0)]));
    }

    #[test]
    fn strict_native_mode6_selected_dual_mip_retains_both_source_pyramids_until_actual_invalidation(){
        let manager=ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api=RuntimeTraceApi::new(manager);
        api.native_host_plan_enabled=true;api.native_renderer_bgi_16562=true;
        api.screen_width=20;api.screen_height=20;
        let call=|api:&mut RuntimeTraceApi,group,id,args:&[i32]|GraphApi::call_graph(api,&mut NativeCallFrame::new(
            NativeOpcode{group,id},args.iter().copied().map(Value::Int).collect())).unwrap();
        let a=DecodedImage{width:6,height:5,rgba:(0..30).flat_map(|i|[(17*i+5) as u8,(201-5*i) as u8,(11*i+3) as u8,255]).collect()};
        let b=DecodedImage{width:6,height:5,rgba:(0..30).flat_map(|i|[(193-7*i) as u8,(17+11*i) as u8,(220-5*i) as u8,255]).collect()};
        let changed=DecodedImage{width:6,height:5,rgba:[200,20,40,255].repeat(30)};
        api.store_runtime_bitmap(1300,a.clone(),1);api.store_runtime_bitmap(1302,b.clone(),1);
        let sprite=call(&mut api,0x90,0x50,&[]).as_i32();
        let args=[sprite,-6*65536,-5*65536,0,1300,1302,128,3,0,0,0,0,0,0,256,0,0,1,0,0];
        call(&mut api,0x90,0x5d,&args);call(&mut api,0x90,0x54,&[sprite,1]);
        call(&mut api,0x90,0x13,&[1302,0x00c81428]);
        call(&mut api,0x91,0x33,&[sprite,-6*65536,-5*65536,256*65536]);
        api.sync_display_tree_from_runtime();assert_eq!(snapshot::take_raster_error(),None);
        let first_key=format!("runtime:sprite-mode5-dual:{sprite}:primary");let second_key=format!("runtime:sprite-mode5-dual:{sprite}:secondary");
        let half=|raw:&DecodedImage|{
            let mut bytes=Vec::new();for y in 0..3{for x in 0..3{for lane in 0..4{
                let sample=|xx:usize,yy:usize|u16::from(raw.rgba[(yy*6+xx)*4+lane]);
                let t=2*y;let d=(t+1).min(4);let l=2*x;let r=l+1;
                let lv=(sample(l,t)+sample(l,d)+1)/2;let rv=(sample(r,t)+sample(r,d)+1)/2;
                bytes.push(((lv+rv+1)/2) as u8);
            }}}bytes
        };
        assert_eq!(api.graph_images[&first_key].rgba,half(&a));assert_eq!(api.graph_images[&second_key].rgba,half(&b));
        let old_revision=api.graph_image_revision(&second_key);
        call(&mut api,0x90,0x11,&[1301,20,20,1]);
        let expected=|peer:&DecodedImage|{
            let aa=half(&a);let bb=half(peer);let mut out=[0,0,0,255].repeat(400);
            for y in 0..3{for x in 0..3{for lane in 0..3{
                let i=(y*3+x)*4+lane;out[((y+5)*20+x+4)*4+lane]=((u16::from(aa[i])+u16::from(bb[i]))/2) as u8;
            }}}out
        };
        assert_eq!(call(&mut api,0x91,0x05,&[1301,0,0,32767]),Value::Int(0));
        assert_eq!(api.graph_bitmap_pixels(1301).unwrap().rgba,expected(&b));
        // Same source generation, live raw change was deliberately not a
        // mip edit; only the actual explicit 90:53 update advances it.
        assert_eq!(api.graph_image_revision(&second_key),old_revision);
        call(&mut api,0x90,0x53,&[sprite,0,0,6,5]);
        assert_eq!(api.graph_images[&second_key].rgba,half(&changed));
        assert_ne!(api.graph_image_revision(&second_key),old_revision);
        assert_eq!(call(&mut api,0x91,0x05,&[1301,0,0,32767]),Value::Int(0));
        assert_eq!(api.graph_bitmap_pixels(1301).unwrap().rgba,expected(&changed));
        api.store_runtime_bitmap(1302,b,1);api.tick_mode6_rasters();
        assert!(!api.graph_layers.contains_key(&sprite));assert!(!api.graph_images.contains_key(&first_key));assert!(!api.graph_images.contains_key(&second_key));
        assert!(!api.projected_bindings_current(sprite)); // actual stale generation fence retained
    }

    #[test]
    fn mode6_uses_euler_projection_transition_and_live_bitmap_revision() {
        let manager = ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api = RuntimeTraceApi::new(manager);
        let call = |api: &mut RuntimeTraceApi, id, args: &[i32]| {
            GraphApi::call_graph(
                api,
                &mut NativeCallFrame::new(
                    NativeOpcode { group: 0x90, id },
                    args.iter().copied().map(Value::Int).collect(),
                ),
            )
            .unwrap()
        };
        for (id, key, color) in [
            (1, "test:mode6-red", [255, 0, 0, 255]),
            (2, "test:mode6-blue", [0, 0, 255, 255]),
        ] {
            api.store_graph_image(
                key.into(),
                DecodedImage {
                    width: 16,
                    height: 12,
                    rgba: color.repeat(16 * 12),
                },
            );
            api.graph_resources
                .insert(id, RuntimeGraphResource::whole(key.into()));
            api.bitmap_formats.insert(id, 1);
        }
        let sprite = call(&mut api, 0x50, &[]).as_i32();
        call(
            &mut api,
            0x5D,
            &[
                sprite, 0, 0, 0, 1, 2, 256, -1, 0, 0, 0, 0, 0, 0, 256, 0, 0, 1, 0, 0,
            ],
        );
        assert_eq!(
            api.graph91_object_get_property(sprite, 0x10000000, 0)
                .unwrap(),
            vec![0, 0, 0, 65536, 65536]
        );
        let width = api.graph_layers[&sprite].width;
        let key = api.graph_layers[&sprite].key.clone();
        assert!(key.starts_with("runtime:sprite-mode6:"));
        assert!(
            api.graph_images[&key]
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[2] > 200 && p[0] == 0)
        );
        assert!(!api.graph_layer_ignores_source_alpha(sprite, &api.graph_layers[&sprite]));
        // Property 43 changes the stored pitch/heading. Fixed-parameter
        // resync consumes it through the native three-axis geometry builder.
        call(&mut api, 0x38, &[sprite, 0x43, 0, 60 << 16]);
        call(&mut api, 0x35, &[sprite, 0]);
        assert!(api.graph_layers[&sprite].width < width);
        api.store_graph_image(
            "test:mode6-blue".into(),
            DecodedImage {
                width: 16,
                height: 12,
                rgba: [0, 255, 0, 255].repeat(16 * 12),
            },
        );
        api.tick_mode6_rasters();
        assert!(
            api.graph_images[&key]
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[1] > 200 && p[2] == 0)
        );
        api.graph_resources.remove(&2);
        api.tick_mode6_rasters();
        assert!(!api.graph_layers.contains_key(&sprite));
    }
}
