//! Sprite source caches: 42AA60/42AB80/42AED0 and 4293A0 -> 418720.
use super::*;
use std::borrow::Cow;

#[derive(Debug, Clone)]
pub(crate) struct ProjectionMipCache {
    bindings: Vec<(i32, u64, Vec<DecodedImage>)>,
    materialized: bool,
    host_level: Option<u32>,
    host_dual: Option<HostProjectedDual>,
    host_dual_inputs: Option<HostDualInputIdentity>,
    mip_epoch:u64,
}
#[derive(Debug,Clone,PartialEq)]
enum HostDualInputIdentity{
    Raw([(String,RuntimeClipRect,u64);2]),
    Mip{level:u32,epoch:u64},
}
/// Selection lifetime of an exact two-role projected source. Mode5's
/// stored configure/mix cache is distinct from Mode6's current source
/// selection and explicit retained mip invalidation.
#[derive(Debug,Clone,Copy)]
pub(super) enum HostProjectedDualRequest{
    Mode5Cache{force:bool,transformed:bool},
    Mode6Live,
}
/// This identifies cache arithmetic, not the later display selector.
/// ARGB uses the existing measured raw reciprocal table, never Newton.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(crate) enum HostProjectedDualProfile{
    RgbxQ8,
    ArgbQ7AmdEpyc9v45{reciprocal_revision:u64},
}
impl HostProjectedDualProfile{
    pub(crate) fn source_format(self)->i32{
        match self{Self::RgbxQ8=>1,Self::ArgbQ7AmdEpyc9v45{..}=>2}
    }
    /// Exact immutable cache sample for explicit script bitmap capture;
    /// ordinary display must still consume the typed GPU source roles.
    pub(crate) fn mix_pixel(self,primary:[u8;4],secondary:[u8;4],mix:u16)->Option<[u8;4]>{
        if mix>256{return None;}
        match self{
            Self::RgbxQ8=>Some(std::array::from_fn(|i|{
                let p=i32::from(primary[i]);let s=i32::from(secondary[i]);
                (p+(((s-p)*i32::from(mix))>>8)) as u8
            })),
            Self::ArgbQ7AmdEpyc9v45{..}=>perspective_blit::native_argb_dual_cache_pixel(primary,secondary,mix),
        }
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(crate) struct HostProjectedDual{
    pub level:u32,
    pub mix:u16,
    pub dimensions:[u32;2],
    pub profile:HostProjectedDualProfile,
}
pub(super) struct ProjectedSource {
    pub image: Option<DecodedImage>,
    pub level: u32,
    pub anchor_shift: i32,
    pub deformed: bool,
    pub host_mip: Option<[u32;2]>,
    pub host_deform: Option<([u32;2],DecodedImage)>,
    pub host_dual: Option<HostProjectedDual>,
    // Mode6 level-zero live roles need the arithmetic identity even when
    // no retained mip/cache snapshot is required.
    pub host_dual_profile: Option<HostProjectedDualProfile>,
}

/// 41DD40/41DD60 averages every byte lane using two PAVGB stages:
/// rounded vertical pairs, then a rounded horizontal pair. Odd edges
/// repeat only the available pixel/row, equivalent to one-axis PAVGB.
fn half_region(source: &DecodedImage, x: usize, y: usize, width: usize, height: usize) -> DecodedImage {
    let mut out = crate::runtime::native_map_filter::blank(width.div_ceil(2) as u32, height.div_ceil(2) as u32);
    if out.width == 0 || out.height == 0 {
        return out;
    }
    let source_pixels = source.rgba.as_chunks::<4>().0;
    let stride = source.width as usize;
    let out_w = out.width as usize;
    let out_h = out.height as usize;
    let run_rows = |band_y0: usize, band_dst: &mut [[u8; 4]]| {
        for (local_y, dest) in band_dst.chunks_exact_mut(out_w).enumerate() {
            let row_y = band_y0 + local_y;
            let top_start = (y + row_y * 2) * stride + x;
            let bot_start = (y + (row_y * 2 + 1).min(height - 1)) * stride + x;
            let top = &source_pixels[top_start..top_start + width];
            let bottom = &source_pixels[bot_start..bot_start + width];
            for (pixel, (a, b)) in dest.iter_mut().zip(top.chunks(2).zip(bottom.chunks(2))) {
                // Repeating an odd edge preserves the native average.
                let right = a.len() - 1;
                for lane in 0..4 {
                    let left=(u16::from(a[0][lane])+u16::from(b[0][lane])+1)>>1;
                    let right=(u16::from(a[right][lane])+u16::from(b[right][lane])+1)>>1;
                    pixel[lane]=((left+right+1)>>1) as u8;
                }
            }
        }
    };
    let max_workers = {
        #[cfg(target_os = "vita")]
        {
            3usize
        }
        #[cfg(not(target_os = "vita"))]
        {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
                .min(8)
        }
    };
    let dst_px = out.rgba.as_chunks_mut::<4>().0;
    if max_workers <= 1 || out_h < 32 || out_w * out_h < 32_768 {
        run_rows(0, dst_px);
    } else {
        let rows_per_chunk = out_h.div_ceil(max_workers);
        let chunk_pixels = rows_per_chunk * out_w;
        let jobs: std::sync::Mutex<Vec<(usize, &mut [[u8; 4]])>> = std::sync::Mutex::new(
            dst_px
                .chunks_mut(chunk_pixels)
                .enumerate()
                .map(|(idx, chunk)| (idx * rows_per_chunk, chunk))
                .rev()
                .collect(),
        );
        let run_worker = || loop {
            let job = {
                let mut guard = jobs.lock().unwrap_or_else(|e| e.into_inner());
                guard.pop()
            };
            let Some((band_y0, chunk)) = job else { break };
            run_rows(band_y0, chunk);
        };
        std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(max_workers.saturating_sub(1));
            for _ in 0..max_workers.saturating_sub(1) {
                if let Ok(handle) = std::thread::Builder::new()
                    .stack_size(128 * 1024)
                    .spawn_scoped(scope, || run_worker())
                {
                    handles.push(handle);
                }
            }
            run_worker();
            for handle in handles {
                let _ = handle.join();
            }
        });
    }
    out
}

fn half(source: &DecodedImage) -> DecodedImage {
    half_region(source, 0, 0, source.width as usize, source.height as usize)
}

fn pyramid(source: &DecodedImage, region: RuntimeClipRect) -> Vec<DecodedImage> {
    let x = region.x as usize;
    let y = region.y as usize;
    let width = (region.width as usize).min((source.width as usize).saturating_sub(x));
    let height = (region.height as usize).min((source.height as usize).saturating_sub(y));
    let mut levels = Vec::new();
    if width >= 2 && height >= 2 {
        levels.push(half_region(source, x, y, width, height));
    }
    while levels.len() < 4 && let Some(level) = levels.last()
        && level.width >= 2 && level.height >= 2
    {
        levels.push(half(level));
    }
    levels
}
fn selected_level(scale: u32) -> u32 {
    // The original loops forever for zero scale; only four levels can exist.
    if scale == 0 {
        return 4;
    }
    let mut level = 0;
    let mut threshold = 32768;
    while scale <= threshold && level < 4 {
        level += 1;
        threshold >>= 1;
    }
    level
}
pub(super) fn perspective_ratio(z: i32, focal: u32) -> u32 {
    if z == 0 || focal == 0 {
        return 65536;
    }
    if z < 0 {
        (((u64::from(focal) << 16) + u64::from(z.unsigned_abs())) / u64::from(focal)) as u32
    } else {
        ((u64::from(focal) << 32) / ((u64::from(focal) << 16) + z as u64)) as u32
    }
}
/// Native 42E15D/41D3D0: the virtual bitmap's extent and a bounded
/// signed Q16 offset for each of its rows. The actual source byte samples
/// stay in the resident GPU texture; this is only the row coefficient table.
fn projected_row_offsets(width:u32,height:u32,wavelength:u32,phase:u32,amplitude:i32)
    ->Option<([u32;2],DecodedImage)>{
    if wavelength==0||amplitude<=0||!(1..=8192).contains(&width)||!(1..=8192).contains(&height){return None;}
    let expanded=width.checked_mul((amplitude as u32).checked_add(65536)?)?>>16;
    let virtual_width=width.checked_add(expanded.checked_sub(width)?.checked_add(1)?&!1)?;
    if !(width..=8192).contains(&virtual_width)||u64::from(virtual_width)*u64::from(height)>16*1024*1024{return None;}
    let start=width.wrapping_sub(virtual_width).wrapping_shl(15) as i32;
    let frequency=std::f64::consts::TAU/f64::from(wavelength);
    let strength=f64::from(amplitude as u32)*f64::from(width);
    let mut rgba=Vec::with_capacity(height as usize*4);
    for y in 0..height{
        let displacement=(libm::sin(frequency*f64::from(y+phase))*strength).trunc();
        if !displacement.is_finite()||displacement<f64::from(i32::MIN)||displacement>f64::from(i32::MAX){return None;}
        let offset=start.checked_add((displacement as i32)>>1)?;
        // Prove all possible logical taps are bounded. This qualification
        // also excludes ambiguous unsigned wrap in the virtual allocation.
        if !(-8192..=8192).contains(&(offset>>16)){return None;}
        rgba.extend_from_slice(&offset.to_le_bytes());
    }
    Some(([virtual_width,height],DecodedImage{width:1,height,rgba}))
}
fn row_deform(
    source: &DecodedImage,
    wavelength: u32,
    phase: u32,
    amplitude: i32,
) -> Option<DecodedImage> {
    if wavelength == 0 {
        return None;
    }
    let width = source.width.wrapping_add(
        (source
            .width
            .wrapping_mul(amplitude.wrapping_add(65536) as u32)
            .wrapping_shr(16)
            .wrapping_sub(source.width)
            .wrapping_add(1))
            & !1,
    );
    if width == 0 || u64::from(width) * u64::from(source.height) > 16 * 1024 * 1024 {
        return None;
    }
    let mut out = crate::runtime::native_map_filter::blank(width, source.height);
    let start = source.width.wrapping_sub(width).wrapping_shl(15) as i32;
    for y in 0..source.height {
        let angle =
            f64::from(y.wrapping_add(phase)) * std::f64::consts::TAU / f64::from(wavelength);
        let displacement =
            (angle.sin() * f64::from((amplitude as u32).wrapping_mul(source.width))).trunc();
        // x87 FISTP's out-of-range result is the integer-indefinite value.
        let displacement = if displacement < i32::MIN as f64 || displacement > i32::MAX as f64 {
            i32::MIN
        } else {
            displacement as i32
        };
        let offset = start.wrapping_add(displacement >> 1);
        let mut logical = offset >> 16;
        let weight = 16 - ((offset as u32 >> 12) & 15) as i32;
        let mut cursor = 0u32;
        // 418720 advances the source pointer only for an in-bounds logical
        // index. A positive starting offset still reads the first source byte.
        let mut read = |index: i32| -> [u8; 4] {
            if (index as u32) >= source.width || cursor >= source.width {
                return [0; 4];
            }
            let i = ((y * source.width + cursor) * 4) as usize;
            cursor += 1;
            source.rgba[i..i + 4].try_into().unwrap()
        };
        let mut previous = read(logical);
        for x in 0..width {
            logical = logical.wrapping_add(1);
            let next = read(logical);
            let i = ((y * width + x) * 4) as usize;
            for c in 0..4 {
                out.rgba[i + c] = (i32::from(next[c])
                    + ((i32::from(previous[c]) - i32::from(next[c])) * weight >> 4))
                    .clamp(0, 255) as u8;
            }
            previous = next;
        }
    }
    Some(out)
}
impl RuntimeTraceApi {
    pub(super) fn projected_bindings_current(&self, object: i32) -> bool {
        self.native_projection_mips
            .get(&object)
            .is_none_or(|cache| {
                cache.bindings.iter().all(|(id, generation, _)| {
                    self.graph_resources
                        .get(id)
                        .is_some_and(|r| r.generation == *generation)
                })
            })
    }
    pub(super) fn prepare_projected_source(
        &mut self,
        object: i32,
        primary: i32,
        secondary: i32,
        transition: i32,
        scale: u32,
        allow_geometry_only: bool,
    ) -> Option<ProjectedSource> {
        self.prepare_projected_source_with_dual(object,primary,secondary,transition,scale,allow_geometry_only,None)
    }

    pub(super) fn ensure_host_projected_dual_profile(&mut self,format:i32)->Option<HostProjectedDualProfile>{
        if format==1{return Some(HostProjectedDualProfile::RgbxQ8);}
        if format!=2||!self.native_renderer_bgi_16562{return None;}
        let key=perspective_blit::NATIVE_RCP_TEXTURE;
        if !self.graph_images.contains_key(key){
            self.store_graph_image(key.into(),perspective_blit::native_reciprocal_texture());
        }
        let revision=self.graph_image_revision(key);
        (revision!=0&&perspective_blit::native_reciprocal_texture_matches(self.graph_images.get(key)?))
            .then_some(HostProjectedDualProfile::ArgbQ7AmdEpyc9v45{reciprocal_revision:revision})
    }
    pub(super) fn host_projected_dual_profile_current(&self,profile:HostProjectedDualProfile)->bool{
        match profile{
            HostProjectedDualProfile::RgbxQ8=>true,
            HostProjectedDualProfile::ArgbQ7AmdEpyc9v45{reciprocal_revision}=>{
                let key=perspective_blit::NATIVE_RCP_TEXTURE;
                self.native_renderer_bgi_16562&&reciprocal_revision!=0&&self.graph_image_revision(key)==reciprocal_revision
                    &&self.graph_images.get(key).is_some_and(|image|image.width==4096&&image.height==1&&image.rgba.len()==4096*4)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_projected_source_with_dual(
        &mut self,object:i32,primary:i32,secondary:i32,transition:i32,scale:u32,
        allow_geometry_only:bool,host_dual:Option<HostProjectedDualRequest>,
    )->Option<ProjectedSource>{
        if !self.projected_bindings_current(object) {
            return None;
        }
        let format = self.bitmap_formats.get(&primary).copied().unwrap_or(2);
        if !matches!(format, 1 | 2) {
            return None;
        }
        let bitmaps = [primary, secondary];
        let ids = if secondary == -1 { &bitmaps[..1] } else { &bitmaps[..] };
        let (packed, amplitude) = self
            .graph_object_properties.get(&object)
            .and_then(|properties| properties.properties.get(&0x60))
            .copied().unwrap_or((0, 0));
        let needs_deformation = (packed as u32 >> 16) != 0 && amplitude != 0;
        let dimensions = |id| {
            if let Some((_, rect)) = self.resource_image_region(id) {
                Some((rect.width as u32, rect.height as u32))
            } else {
                self.graph_bitmap_image(id).map(|image| (image.width, image.height))
            }
        };
        let primary_size = dimensions(primary)?;
        if secondary != -1
            && (self.bitmap_formats.get(&secondary).copied().unwrap_or(2) != format
                || primary_size != dimensions(secondary)?)
        {
            return None;
        }
        let host_dual_profile=if host_dual.is_some(){
            if !self.native_host_plan_enabled||secondary==-1||!(0..=256).contains(&transition)
                ||self.bitmap_formats.get(&primary)!=Some(&format)||self.bitmap_formats.get(&secondary)!=Some(&format){return None;}
            Some(self.ensure_host_projected_dual_profile(format)?)
        }else{None};
        // The pyramid belongs to the bitmaps it was built from. A Graph90:5C
        // that changes the primary reprojects once with the old bitmap (from
        // the common-state setters) before the new one is recorded; the new
        // binding replaces that pyramid instead of failing against it.
        if self
            .native_projection_mips
            .get(&object)
            .is_some_and(|cache| cache.bindings.iter().map(|b| b.0).ne(ids.iter().copied()))
        {
            self.native_projection_mips.remove(&object);
        }
        // Vita: a character sprite or CG pays 1/3 extra RAM and CPU time for a
        // mip pyramid plus CPU affine resampling that Vita's SGX543 GPU can draw
        // directly with hardware linear filtering. Defer the pyramid for all
        // non-deformed geometry-only sprites (including dual-bitmap crossfades)
        // until CPU pixels or deformation are actually requested.
        let lazy_ok = cfg!(target_os = "vita") && allow_geometry_only && !needs_deformation;
        if !lazy_ok
            && self
                .native_projection_mips
                .get(&object)
                .is_some_and(|cache| !cache.materialized)
        {
            self.native_projection_mips.remove(&object);
        }
        if !self.native_projection_mips.contains_key(&object) {
            let bindings = ids
                .iter()
                .map(|&id| {
                    let generation = self.graph_resources.get(&id)?.generation;
                    if lazy_ok {
                        return Some((id, generation, Vec::new()));
                    }
                    let levels = if let Some((key, rect)) =
                        self.resource_image_region(id).map(|(k, r)| (k.to_string(), r))
                    {
                        self.ensure_graph_image_materialized(&key);
                        pyramid(self.graph_images.get(&key)?, rect)
                    } else {
                        let image = self.graph_bitmap_image(id)?;
                        pyramid(&image, RuntimeClipRect {
                            x: 0.0, y: 0.0, width: image.width as f32, height: image.height as f32,
                        })
                    };
                    Some((id, generation, levels))
                })
                .collect::<Option<Vec<_>>>()?;
            self.native_projection_mips
                .insert(object, ProjectionMipCache { bindings, materialized: !lazy_ok, host_level:None,host_dual:None,host_dual_inputs:None,mip_epoch:1 });
        }
        let cache=&self.native_projection_mips[&object];
        let level=selected_level(scale).min(cache.bindings[0].2.len() as u32);
        // Actual 42DF40 builds the mode5 dual cache on forced configuration
        // or when the stored mix differs in the transformed branch. A move
        // or stretch with the same mix keeps the cache's original mip level.
        let live_mode6=matches!(host_dual,Some(HostProjectedDualRequest::Mode6Live));
        // Mode6 level zero directly retains both raw roles. Its independent
        // mip pyramids were still built at initial configuration, not
        // reconstructed from a later in-place source edit on level change.
        if let Some(request)=host_dual && (!live_mode6||level>0){
            let (force,transformed)=match request{
                HostProjectedDualRequest::Mode5Cache{force,transformed}=>(force,transformed),
                HostProjectedDualRequest::Mode6Live=>(true,true),
            };
            let profile=host_dual_profile?;
            let mix=transition as u16;
            let rebuild=force||cache.host_dual.is_none_or(|old|old.profile!=profile||transformed&&old.mix!=mix);
            if rebuild{
                let input_identity=if level==0{
                    let source=|i:usize|{
                        let (key,rect)=self.resource_image_region(ids[i])?;
                        let revision=self.graph_image_revision(key);
                        (revision!=0).then(||(key.to_owned(),rect,revision))
                    };
                    source(0).zip(source(1)).map(|(a,b)|HostDualInputIdentity::Raw([a,b]))
                }else{Some(HostDualInputIdentity::Mip{level,epoch:cache.mip_epoch})};
                let primary_key=format!("runtime:sprite-mode5-dual:{object}:primary");
                let secondary_key=format!("runtime:sprite-mode5-dual:{object}:secondary");
                // Mix-only updates need neither full source clones nor
                // byte scans. Exact raw revision/region or retained mip
                // epoch proves both owned snapshots are unchanged.
                let reusable=input_identity.is_some()&&cache.host_dual_inputs==input_identity
                    &&self.graph_images.contains_key(&primary_key)&&self.graph_images.contains_key(&secondary_key);
                let dimensions=if reusable {
                    cache.host_dual?.dimensions
                }else{
                    let at_level=|i:usize|{
                        if level==0{self.graph_bitmap_pixels(ids[i]).map(Cow::into_owned)}
                        else{Some(cache.bindings[i].2[(level-1) as usize].clone())}
                    };
                    let first=at_level(0)?;let second=at_level(1)?;
                    if first.width!=second.width||first.height!=second.height{return None;}
                    let dimensions=[first.width,first.height];
                    self.store_graph_image(primary_key,first);self.store_graph_image(secondary_key,second);
                    dimensions
                };
                let cache=self.native_projection_mips.get_mut(&object)?;
                cache.host_dual=Some(HostProjectedDual{level,mix,dimensions,profile});
                cache.host_dual_inputs=input_identity;
            }
            if transformed{
                let receipt=self.native_projection_mips.get(&object)?.host_dual?;
                let (host_deform,anchor_shift)=if needs_deformation{
                    let [w,h]=receipt.dimensions;
                    let Some((extent,table))=projected_row_offsets(w,h,(packed as u32>>16)>>receipt.level,
                        (packed as u32&65535)>>receipt.level,amplitude)else{
                        snapshot::record_raster_error("Unqualified native projected dual row coefficients");return None;
                    };
                    (Some((extent,table)),(extent[0].wrapping_sub(w).wrapping_shl(15)&0xffff0000) as i32)
                }else{(None,0)};
                return Some(ProjectedSource{image:None,level:receipt.level,anchor_shift,deformed:needs_deformation,host_mip:None,
                    host_deform,host_dual:Some(receipt),host_dual_profile});
            }
        }
        let cache=&self.native_projection_mips[&object];
        // Mode 5 reads the original GPU texture at level zero. Build its
        // native mip snapshot even on the first bind, without copying level zero.
        if allow_geometry_only && level == 0 && !needs_deformation {
            return Some(ProjectedSource { image: None, level, anchor_shift: 0, deformed: false, host_mip:None, host_deform:None,host_dual:None,host_dual_profile });
        }
        if self.native_host_plan_enabled&&allow_geometry_only&&(secondary==-1||live_mode6&&level==0)&&(level>0||needs_deformation) {
            let dimensions=if level>0{
                let image=&cache.bindings[0].2[(level-1) as usize];
                [image.width,image.height]
            }else{[primary_size.0,primary_size.1]};
            let row_table=if needs_deformation{
                let Some(table)=projected_row_offsets(dimensions[0],dimensions[1],(packed as u32>>16)>>level,
                    (packed as u32&65535)>>level,amplitude)else{
                    snapshot::record_raster_error("Unqualified native projected row coefficients");
                    return None;
                };
                Some(table)
            }else{None};
            // A mip is a retained exact source, not a transformed frame.
            let host_mip=if level>0{
                let key=format!("runtime:sprite-mode5-mip:{object}");
                if cache.host_level!=Some(level)||!self.graph_images.contains_key(&key){
                    let image=cache.bindings[0].2[(level-1) as usize].clone();
                    self.store_graph_image(key,image);
                    self.native_projection_mips.get_mut(&object)?.host_level=Some(level);
                }
                Some(dimensions)
            }else{None};
            let (host_deform,anchor_shift)=if let Some((extent,table))=row_table{
                (Some((extent,table)),(extent[0].wrapping_sub(dimensions[0]).wrapping_shl(15)&0xffff0000) as i32)
            }else{(None,0)};
            return Some(ProjectedSource{image:None,level,anchor_shift,deformed:needs_deformation,host_mip,host_deform,host_dual:None,host_dual_profile});
        }
        // An admitted ARGB Q7 host profile cannot silently return the
        // old portable rational mixed image on an unsupported geometry.
        if matches!(host_dual_profile,Some(HostProjectedDualProfile::ArgbQ7AmdEpyc9v45{..})){return None;}
        let at_level = |i: usize| {
            if level == 0 {
                self.graph_bitmap_pixels(ids[i])
            } else {
                Some(Cow::Borrowed(&cache.bindings[i].2[(level - 1) as usize]))
            }
        };
        let primary_pixels = at_level(0)?;
        let mut image = if secondary != -1 {
            let secondary_pixels = at_level(1)?;
            crate::runtime::bitmap_blend::crossfade_cache(&primary_pixels, &secondary_pixels, format, transition)?
        } else {
            primary_pixels.into_owned()
        };
        if format == 1 {
            for p in image.rgba.as_chunks_mut::<4>().0 {
                p[3] = 255;
            }
        }
        let wavelength = (packed as u32) >> 16;
        let deformed = needs_deformation;
        let mut anchor_shift = 0;
        if deformed {
            let original_width = image.width;
            image = row_deform(
                &image,
                wavelength >> level,
                (packed as u32 & 65535) >> level,
                amplitude,
            )?;
            anchor_shift =
                (image.width.wrapping_sub(original_width).wrapping_shl(15) & 0xffff0000) as i32;
        }
        Some(ProjectedSource {
            image: Some(image),
            level,
            anchor_shift,
            deformed,
            host_mip:None,host_deform:None,host_dual:None,host_dual_profile:None,
        })
    }
    pub(super) fn projected_host_dual_current(&self,object:i32,receipt:HostProjectedDual)->bool{
        self.projected_bindings_current(object)&&self.host_projected_dual_profile_current(receipt.profile)
            &&self.native_projection_mips.get(&object).is_some_and(|cache|cache.host_dual==Some(receipt))
    }
    pub(super) fn projected_host_mip_current(&self,object:i32,level:u32)->bool {
        self.projected_bindings_current(object)&&self.native_projection_mips.get(&object).is_some_and(|cache|cache.host_level==Some(level))
    }
    pub(super) fn invalidate_projected_mips(&mut self, object: i32, rect: [i32; 4]) {
        let Some(mut cache) = self.native_projection_mips.remove(&object) else {
            return;
        };
        if !cache.materialized {
            self.native_projection_mips.insert(object, cache);
            return;
        }
        cache.host_level=None;
        cache.mip_epoch=cache.mip_epoch.wrapping_add(1).max(1);
        for (id, generation, levels) in &mut cache.bindings {
            if self
                .graph_resources
                .get(id)
                .is_none_or(|r| r.generation != *generation)
            {
                continue;
            }
            let Some(mut source) = self.graph_bitmap_pixels(*id) else {
                continue;
            };
            let [mut left, mut top, width, height] = rect;
            let mut right = left.wrapping_add(width).wrapping_sub(1);
            let mut bottom = top.wrapping_add(height).wrapping_sub(1);
            for image in levels {
                if right.wrapping_sub(left) <= 0 {
                    if left < 1 {
                        right = right.wrapping_add(1);
                    } else {
                        left = left.wrapping_sub(1);
                    }
                }
                if bottom.wrapping_sub(top) <= 0 {
                    if top < 1 {
                        bottom = bottom.wrapping_add(1);
                    } else {
                        top = top.wrapping_sub(1);
                    }
                }
                left = (left & !1) >> 1;
                top = (top & !1) >> 1;
                right = (right | 1) >> 1;
                bottom = (bottom | 1) >> 1;
                let fresh = half(&source);
                for y in top.max(0)..=bottom.min(image.height as i32 - 1) {
                    for x in left.max(0)..=right.min(image.width as i32 - 1) {
                        let i = ((y as u32 * image.width + x as u32) * 4) as usize;
                        image.rgba[i..i + 4].copy_from_slice(&fresh.rgba[i..i + 4]);
                    }
                }
                source = Cow::Borrowed(image);
            }
        }
        self.native_projection_mips.insert(object, cache);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_mip_odd_edges_and_mixed_byte_lanes_match_two_pavgb_stages(){
        // Actual original pure bitmap routine (format1 and 2 have the
        // identical four-byte reduction). Nonuniform 3x3 includes odd
        // right/bottom edges and asymmetric rounding along each axis.
        let source=DecodedImage{width:3,height:3,rgba:vec![
            0,1,2,3, 1,2,3,4, 7,8,9,10,
            2,3,4,5, 0,0,0,0, 255,254,253,252,
            10,11,12,13, 11,12,13,14, 80,90,100,110,
        ]};
        let first=half(&source);
        assert_eq!((first.width,first.height),(2,2));
        assert_eq!(first.rgba,vec![1,2,3,3,131,131,131,131,11,12,13,14,80,90,100,110]);
        let second=half(&first);
        assert_eq!((second.width,second.height),(1,1));
        assert_eq!(second.rgba,vec![56,59,62,65]);
    }

    #[test]
    fn argb_projected_source_profile_is_exact_retained_and_revision_bound(){
        let manager=ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api=RuntimeTraceApi::new(manager);
        api.native_host_plan_enabled=true;
        let a=DecodedImage{width:8,height:8,rgba:[244,3,18,0].repeat(64)};
        let b=DecodedImage{width:8,height:8,rgba:[17,211,190,255].repeat(64)};
        api.store_runtime_bitmap(10,a.clone(),2);api.store_runtime_bitmap(11,b.clone(),2);
        let force=Some(HostProjectedDualRequest::Mode5Cache{force:true,transformed:true});
        let update=Some(HostProjectedDualRequest::Mode5Cache{force:false,transformed:true});
        let key=perspective_blit::NATIVE_RCP_TEXTURE;
        assert!(api.prepare_projected_source_with_dual(20,10,11,27,65536,true,force).is_none());
        assert!(!api.graph_images.contains_key(key));
        api.native_renderer_bgi_16562=true;
        api.store_runtime_bitmap(12,b.clone(),1);
        assert!(api.prepare_projected_source_with_dual(21,10,12,27,65536,true,force).is_none());
        assert!(api.prepare_projected_source_with_dual(21,10,11,257,65536,true,force).is_none());
        assert!(!api.graph_images.contains_key(key));
        let ready=api.prepare_projected_source_with_dual(20,10,11,27,65536,true,force).unwrap();
        let receipt=ready.host_dual.unwrap();
        let revision=api.graph_image_revision(key);
        let profile=HostProjectedDualProfile::ArgbQ7AmdEpyc9v45{reciprocal_revision:revision};
        assert_eq!(receipt.profile,profile);assert_eq!(ready.host_dual_profile,Some(profile));
        for t in 0..=256{assert_eq!(profile.mix_pixel([17,211,39,0],[244,3,200,0],t),Some([244,3,200,0]));}
        assert_eq!(profile.mix_pixel([255,0,128,1],[0,255,0,0],0),Some([253,1,127,1]));
        assert_eq!(profile.mix_pixel([255,0,128,1],[0,255,0,255],256),Some([0,255,0,255]));
        assert!(profile.mix_pixel([0;4],[0;4],257).is_none());
        assert_eq!(HostProjectedDualProfile::RgbxQ8.mix_pixel([255,0,128,1],[0,255,0,255],128),Some([127,127,64,128]));
        assert_eq!((receipt.level,receipt.mix,receipt.dimensions),(0,27,[8,8]));
        assert!(ready.image.is_none());assert!(api.projected_host_dual_current(20,receipt));
        let primary_key="runtime:sprite-mode5-dual:20:primary";
        let secondary_key="runtime:sprite-mode5-dual:20:secondary";
        assert_eq!(api.graph_images[primary_key],a);assert_eq!(api.graph_images[secondary_key],b);
        let revs=[api.graph_image_revision(primary_key),api.graph_image_revision(secondary_key)];
        let moved=api.prepare_projected_source_with_dual(20,10,11,27,32768,true,update).unwrap();
        assert_eq!(moved.host_dual,Some(receipt));
        assert_eq!(revs,[api.graph_image_revision(primary_key),api.graph_image_revision(secondary_key)]);
        let changed=api.prepare_projected_source_with_dual(20,10,11,128,32768,true,update).unwrap();
        let mip=changed.host_dual.unwrap();assert_eq!((mip.level,mip.mix,mip.dimensions),(1,128,[4,4]));
        assert_eq!(mip.profile,profile);assert!(changed.image.is_none());
        assert_eq!(api.graph_images[primary_key].rgba,[244,3,18,0].repeat(16));
        assert_eq!(api.graph_images[secondary_key].rgba,[17,211,190,255].repeat(16));
        assert_eq!(api.graph_image_revision(key),revision);
        // Original force-configure builds the cache even if the first
        // direct display is untransformed. A later transform with the
        // same mix must see the retained raw source, not a late mutation.
        let configured=api.prepare_projected_source_with_dual(23,10,11,27,65536,true,
            Some(HostProjectedDualRequest::Mode5Cache{force:true,transformed:false})).unwrap();
        assert!(configured.host_dual.is_none());
        let retained_key="runtime:sprite-mode5-dual:23:primary";
        assert_eq!(api.graph_images[retained_key],a);
        api.store_runtime_bitmap(13,DecodedImage{width:8,height:8,rgba:[90,80,70,255].repeat(64)},2);
        let generation=api.graph_resources[&10].generation;
        api.composite_graph_bitmap(10,13,0,0,0x80,0).unwrap();
        assert_eq!(api.graph_resources[&10].generation,generation);
        let first_transform=api.prepare_projected_source_with_dual(23,10,11,27,32768,true,update).unwrap();
        assert_eq!(first_transform.host_dual.unwrap().level,0);
        assert_eq!(api.graph_images[retained_key],a);
        let live=api.prepare_projected_source_with_dual(22,10,11,256,65536,true,Some(HostProjectedDualRequest::Mode6Live)).unwrap();
        assert_eq!(live.host_dual,None);assert_eq!(live.host_dual_profile,Some(profile));assert!(live.image.is_none());
        let mut wrong=perspective_blit::native_reciprocal_texture();wrong.rgba[117]^=1;
        api.store_graph_image(key.into(),wrong);
        assert!(!api.projected_host_dual_current(20,mip));
        assert!(!api.host_projected_dual_profile_current(profile));
        assert!(api.prepare_projected_source_with_dual(20,10,11,128,32768,true,update).is_none());
        api.store_graph_image(key.into(),perspective_blit::native_reciprocal_texture());
        let fresh=api.prepare_projected_source_with_dual(20,10,11,128,32768,true,update).unwrap().host_dual.unwrap();
        assert_ne!(fresh.profile,profile);assert!(api.projected_host_dual_current(20,fresh));
        api.store_runtime_bitmap(11,b,2);
        assert!(!api.projected_host_dual_current(20,fresh));
        assert!(api.prepare_projected_source_with_dual(20,10,11,128,32768,true,update).is_none());
    }

    #[test]
    fn actual_graph_mode5_argb_uses_typed_unmixed_cache_roles(){
        use crate::{GraphApi,NativeCallFrame,NativeOpcode,Value};
        let manager=ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api=RuntimeTraceApi::new(manager);
        api.native_host_plan_enabled=true;api.native_renderer_bgi_16562=true;api.screen_width=20;api.screen_height=20;
        let call=|api:&mut RuntimeTraceApi,id,args:&[i32]|GraphApi::call_graph(api,&mut NativeCallFrame::new(NativeOpcode{group:0x90,id},args.iter().copied().map(Value::Int).collect())).unwrap();
        let a=DecodedImage{width:8,height:8,rgba:[244,3,18,0].repeat(64)};
        let b=DecodedImage{width:8,height:8,rgba:[17,211,190,255].repeat(64)};
        api.store_runtime_bitmap(1280,a.clone(),2);api.store_runtime_bitmap(1281,b.clone(),2);
        let sprite=call(&mut api,0x50,&[]).as_i32();
        call(&mut api,0x5c,&[sprite,-2*65536,-2*65536,-640*65536,1280,1281,27,3,0,0,0,640,0,1,4,128,100]);
        call(&mut api,0x54,&[sprite,1]);api.sync_display_tree_from_runtime();
        let (r,secondary,generation)=api.graph_mode5_render_states[&sprite].native_dual.expect("actual transformed ARGB cache producer");
        assert_eq!((r.level,r.mix,r.dimensions),(0,27,[8,8]));
        assert_eq!(r.profile.source_format(),2);assert!(api.projected_host_dual_current(sprite,r));
        assert_eq!(secondary,1281);assert_eq!(generation,api.graph_resources[&1281].generation);
        assert_eq!(api.graph_images[&format!("runtime:sprite-mode5-dual:{sprite}:primary")],a);
        assert_eq!(api.graph_images[&format!("runtime:sprite-mode5-dual:{sprite}:secondary")],b);
        assert!(!api.graph_images.contains_key(&format!("runtime:sprite-mode5-raster:{sprite}")));
        assert!(!api.graph_images.contains_key(&format!("runtime:sprite-mode5:{sprite}:cache")));
        // Configure the same native roles for the direct final alpha
        // callback after 2x nearest; Graph91 explicitly captures the
        // generated whole scene, never an ordinary CPU framebuffer.
        call(&mut api,0x5c,&[sprite,-2*65536,-2*65536,-640*65536,1280,1281,27,3,0,0,0,640,0,0,1,0,100]);
        call(&mut api,0x54,&[sprite,1]);api.sync_display_tree_from_runtime();
        GraphApi::call_graph(&mut api,&mut NativeCallFrame::new(NativeOpcode{group:0x90,id:0x11},[1282,20,20,1].into_iter().map(Value::Int).collect())).unwrap();
        assert_eq!(GraphApi::call_graph(&mut api,&mut NativeCallFrame::new(NativeOpcode{group:0x91,id:0x05},
            [1282,0,0,32767].into_iter().map(Value::Int).collect())).unwrap(),Value::Int(0));
        let mut expected=[0,0,0,255].repeat(400);
        // Primary alpha0: hidden secondary RGB remains, native mixed
        // alpha=floor(27*255/256)=26; direct LUT coefficient=13.
        for y in 8..20{for x in 8..20{
            let at=(y*20+x)*4;
            for c in 0..3{expected[at+c]=([17,211,190][c]*13/128) as u8;}
        }}
        assert_eq!(api.graph_bitmap_pixels(1282).unwrap().rgba,expected);
        call(&mut api,0x51,&[sprite]);
        assert!(!api.graph_images.contains_key(&format!("runtime:sprite-mode5-dual:{sprite}:primary")));
        assert!(!api.graph_images.contains_key(&format!("runtime:sprite-mode5-dual:{sprite}:secondary")));
    }

    #[test]
    fn gpu_only_moves_skip_pixels_but_keep_eager_mips_and_mode6_source() {
        let manager = ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api = RuntimeTraceApi::new(manager);
        let red = DecodedImage { width: 8, height: 8, rgba: [100, 0, 0, 255].repeat(64) };
        let blue = DecodedImage { width: 8, height: 8, rgba: [0, 0, 100, 255].repeat(64) };
        api.store_runtime_bitmap(10, red.clone(), 2);
        let initial = api.prepare_projected_source(20, 10, -1, 0, 65536, true).unwrap();
        assert!(initial.image.is_none());
        assert!(!api.native_projection_mips[&20].bindings[0].2.is_empty());
        api.store_runtime_bitmap(11, blue.clone(), 2);
        let generation = api.graph_resources[&10].generation;
        api.composite_graph_bitmap(10, 11, 0, 0, 0x80, 0).unwrap();
        assert_eq!(api.graph_resources[&10].generation, generation);
        let moved = api.prepare_projected_source(20, 10, -1, 0, 65536, true).unwrap();
        assert!(moved.image.is_none());
        assert_eq!(moved.level, 0);
        // Mode 6 always needs CPU pixels, even with an existing level-0 cache.
        let perspective = api.prepare_projected_source(20, 10, -1, 0, 65536, false).unwrap();
        assert_eq!(perspective.image.unwrap(), blue);
        // Native mip snapshots retain the original pixels until explicit 5F.
        let reduced = api.prepare_projected_source(20, 10, -1, 0, 32768, true).unwrap();
        assert_eq!(reduced.level, 1);
        assert_eq!(reduced.image.unwrap().rgba, [100, 0, 0, 255].repeat(16));
        api.invalidate_projected_mips(20, [0, 0, 8, 8]);
        let refreshed = api.prepare_projected_source(20, 10, -1, 0, 32768, true).unwrap();
        assert_eq!(refreshed.image.unwrap().rgba, [0, 0, 100, 255].repeat(16));
        // Reused bitmap handles still invalidate the original binding.
        api.store_runtime_bitmap(10, red, 2);
        assert!(api.prepare_projected_source(20, 10, -1, 0, 65536, true).is_none());
    }
}
