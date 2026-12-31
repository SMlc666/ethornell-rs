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
            ||!matches!(item.blend_mode,0|1|0x20)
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
            if !perspective_blit::native_clip_qualified(host.spans.as_ref(),crop,filters.is_empty()){return None;}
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
