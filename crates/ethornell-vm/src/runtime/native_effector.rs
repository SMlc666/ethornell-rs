//! Five CDspObjEffector modes. Native 4201B0 consumes the already-drawn
//! destination, using a private scratch/feedback bitmap at +0x168.
use super::*;
use crate::GraphApi;
#[derive(Debug, Clone)]
pub(crate) struct EffectorRaster {
    bindings: Vec<(i32, u64)>,
    transform: [i32; 5],
    waves: Vec<i16>,
    feedback: DecodedImage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EffectorCacheKey {
    object: i32,
    mode: i32,
    vector_maps: [i32; 2],
    vector_revision: Option<u64>,
    parameters: [i32; 9],
    alpha: i32,
    filter: Option<i32>,
    modern_gradient_blur: bool,
    screen_format: i32,
    bindings: Vec<(i32, u64, Option<u64>)>,
    transform: [i32; 5],
    waves: Vec<i16>,
}
impl RuntimeTraceApi {
    pub(super) fn configure_native_effector(
        &mut self,
        id: u16,
        a: &[i32],
    ) -> crate::VmResult<()> {
        // sub_4830B0..sub_483790: priority and transparency checks first,
        // then the configure helper's codes (255 unknown effector, 1/2 map
        // missing, 3/4 not a vector map, 5 gradation type, 6 distance,
        // 7 ripple slot, 9 scale).
        let err = |message: String| crate::VmError::Runtime(message);
        let object = a[0];
        let (w, h) = snapshot::runtime_frame_size(self);
        let priority = *a.last().unwrap();
        let alpha = a[a.len() - 2];
        target_checks::priority(priority)?;
        target_checks::effect_level(alpha)?;
        if !self.graph91_effectors.contains_key(&object) {
            return Err(err("無効なエフェクターハンドルが指定されました".into()));
        }
        let mode = i32::from(id - 0x65);
        let maps = match id {
            0x65 => [a[1], a[2]],
            0x67 => [a[1], -1],
            _ => [-1, -1],
        };
        // FD sub_426220 accepts six modes; older 420xxx code accepts two.
        let gradient_max = if self.modern_gradient_blur { 5 } else { 1 };
        if id == 0x66 && a[1] as u32 > gradient_max {
            return Err(err(format!("指定されたグラデーションタイプ [ {} ] は無効です", a[1])));
        }
        if id == 0x68 && (a[4] == 0 || a[5] == 0) {
            return Err(err(format!("無効な伸縮倍率 [ {} , {} ] が指定されました", a[4], a[5])));
        }
        let mut bindings = Vec::new();
        for (index, bitmap) in maps.into_iter().enumerate() {
            if bitmap == -1 && index == 1 {
                continue;
            }
            if bitmap == -1 && !matches!(id, 0x65 | 0x67) {
                continue;
            }
            let missing = || {
                err(match (id, index) {
                    (0x67, _) => format!(
                        "ベクトル＆ディスタンスマップとして指定されたビットマップ [ {bitmap} ] は無効です"
                    ),
                    (_, 0) => format!("第一ベクトルマップとして指定されたビットマップ [ {bitmap} ] は無効です"),
                    _ => format!("第二ベクトルマップとして指定されたビットマップ [ {bitmap} ] は無効です"),
                })
            };
            let info = self.query_bitmap_info(bitmap).ok_or_else(missing)?;
            let format = if id == 0x67 { 6 } else { 4 };
            if info.format != format
                || info.width < w
                || info.height < h
                || (id == 0x67 && (info.width != w || info.height != h))
            {
                return Err(err(match (id, index) {
                    (0x67, _) => format!(
                        "指定されたビットマップ [ {bitmap} ] はベクトル＆ディスタンスマップではない、\n\n或いはスクリーンサイズと一致していません"
                    ),
                    (_, 0) => format!(
                        "第一ベクトルマップとして指定されたビットマップ [ {bitmap} ] はベクトルマップではない、\n\n若しくはスクリーンサイズとピクセル数が一致していません"
                    ),
                    _ => format!(
                        "第二ベクトルマップとして指定されたビットマップ [ {bitmap} ] はベクトルマップではない、\n\n若しくはスクリーンサイズとピクセル数が一致していません"
                    ),
                }));
            }
            bindings.push((bitmap, self.graph_resources.get(&bitmap).ok_or_else(missing)?.generation));
        }
        let waves = if id == 0x67 {
            if a[2] == 0 {
                return Err(err(format!("無効なディスタンスの最大値 [ {} ] が指定されました", a[2])));
            }
            self.effects
                .vm_wave_samples(a[3], a[2], 0, alpha)
                .ok_or_else(|| err(format!("指定された波紋 [ {} ] は登録されていません", a[3])))?
        } else {
            Vec::new()
        };
        let parameters = match id {
            0x65 => [a[3], a[4], 0, 0, 0, 0, 0, 0, 0],
            0x66 => [a[1], a[2], 0, 0, 0, 0, 0, 0, 0],
            0x67 => [a[2], a[3], a[4], 0, 0, 0, 0, 0, 0],
            0x68 => [a[1], a[2], a[3], a[4], a[5], a[6], a[7], 0, 0],
            _ => [alpha, 0, 0, 0, 0, 0, 0, 0, 0],
        };
        let state = self.graph91_effectors.get_mut(&object).unwrap();
        state.mode = mode;
        state.vector_maps = maps;
        state.parameters = parameters;
        state.priority = priority;
        tracing::debug!(
            object,
            id,
            mode,
            priority,
            alpha,
            ?parameters,
            "GraphConfigureNativeEffector"
        );
        self.native_effector_rasters.insert(
            object,
            EffectorRaster {
                bindings,
                transform: [0, 0, 0, 65536, 65536],
                waves,
                feedback: crate::runtime::native_map_filter::blank(w, h),
            },
        );
        let properties = self.graph_object_properties.entry(object).or_default();
        if id == 0x68 {
            for key in [0x80, 0x81, 0x82, 0x8f] {
                properties.properties.remove(&key);
            }
            properties.native.fixed_parameter_16_16 = 0;
        }
        self.graph90_set_common_state(object, None, None, Some(alpha), Some(priority));
        self.sync_native_effector_parameters(object);
        let key = format!("runtime:effector:{object}");
        self.store_graph_image(key.clone(), crate::runtime::native_map_filter::blank(w, h));
        self.install_native_map_filter_layer(object, key, w, h);
        // Configuring never touches vtable+4; keep a 91:64 hide in place.
        let shown = self.graph_object_draw_enabled.get(&object).copied().unwrap_or(true);
        self.set_graph_object_draw_enabled_raw(object, shown);
        self.refresh_native_filters();
        Ok(())
    }
    /// Native +72 alpha and +80 fixed-parameter virtuals rebuild derived
    /// state. Merely assigning a coefficient does not rebuild it (4208D0).
    pub(super) fn sync_native_effector_parameters(&mut self, object: i32) {
        let Some(state) = self.graph91_effectors.get(&object) else {
            return;
        };
        let Some(raster) = self.native_effector_rasters.get_mut(&object) else {
            return;
        };
        let Some(properties) = self.graph_object_properties.get(&object) else {
            return;
        };
        let p = state.parameters;
        if state.mode == 2 {
            let offset = properties.properties.get(&0x100).map_or(0, |v| v.1);
            if let Some(waves) =
                self.effects
                    .vm_wave_samples(p[1], p[0], offset, properties.alpha_parameter())
            {
                raster.waves = waves;
            }
        }
        if state.mode != 3 {
            return;
        }
        let progress = properties.native.fixed_parameter_16_16;
        let pair = |id| properties.properties.get(&id).copied().unwrap_or_default();
        let delta = |value: i32| ((i64::from(value) * i64::from(progress as u32)) >> 24) as i32;
        let curve = crate::runtime::animation::target_curve_fixed_16(pair(0x8f).0, progress);
        let alpha = properties.alpha_parameter() as u32;
        let scale = |base: i32, coefficient: i32| {
            let change = (i128::from(coefficient) * i128::from(progress as u32)) >> 24;
            ((((i128::from(base as u32) + change - 65536) * i128::from(alpha)) >> 8) as i32)
                .wrapping_add(65536)
        };
        let angle = ((i128::from(p[2]) + ((i128::from(pair(0x81).0) * i128::from(curve)) >> 16))
            * i128::from(alpha)
            >> 8) as i32;
        raster.transform = [
            p[0].wrapping_add(delta(pair(0x80).0)),
            p[1].wrapping_add(delta(pair(0x80).1)),
            angle,
            scale(p[3], pair(0x82).0),
            scale(p[4], pair(0x82).1),
        ];
    }
    pub(super) fn set_native_effector_property(
        &mut self,
        object: i32,
        property: u32,
        value: i32,
        extra: i32,
    ) -> Option<std::result::Result<(), i32>> {
        let state = self.graph91_effectors.get(&object)?;
        match property {
            0x80 | 0x81 | 0x82 if state.mode != 3 => Some(Ok(())),
            0x80 | 0x81 | 0x82 | 0x8f | 0xff => {
                self.graph_object_properties
                    .entry(object)
                    .or_default()
                    .properties
                    .insert(property, (value, extra));
                Some(Ok(()))
            }
            0x100 => {
                if state.mode != 2 {
                    return Some(Ok(()));
                }
                let alpha = if value as u32 > 256 {
                    self.graph_object_properties[&object].alpha_parameter()
                } else {
                    value
                };
                if self
                    .effects
                    .vm_wave_samples(state.parameters[1], state.parameters[0], extra, alpha)
                    .is_none()
                {
                    return Some(Err(254));
                }
                self.graph_object_properties
                    .entry(object)
                    .or_default()
                    .properties
                    .insert(property, (alpha, extra));
                self.set_graph_object_alpha_recursive_raw(object, alpha);
                self.sync_native_effector_parameters(object);
                Some(Ok(()))
            }
            _ => None,
        }
    }
    /// The audited current gradient radius-zero branch copies the already
    /// drawn main RGBX prefix into its equal-format scratch and straight back.
    /// It has no feedback side effect. Do not regenerate that prefix via the
    /// generic CPU compositor: native raw GPU draws may not have a CPU image.
    /// Other effect modes, placements, owners and formats remain separate.
    pub(super) fn native_effector_main_identity(&self,item:&RuntimeGraphDrawItem)->bool {
        if !self.native_host_plan_enabled||!self.native_renderer_bgi_16562
            ||self.bitmap_formats.get(&NATIVE_SCREEN_BITMAP).copied().unwrap_or(1)!=1{return false;}
        let Some(owner)=item.owner_object else{return false;};
        if self.display_tree.kind(owner)!=Some(NativeDisplayKind::Effector)
            ||self.display_tree.parent(owner).is_some()||self.graph_links.parent(owner).is_some()
            ||self.graph_native_owners.contains_key(&owner){return false;}
        let Some(state)=self.graph91_effectors.get(&owner)else{return false;};
        if state.mode!=1||!matches!(state.parameters[0],0|1){return false;}
        let Some(raster)=self.native_effector_rasters.get(&owner)else{return false;};
        let Some(p)=self.graph_object_properties.get(&owner)else{return false;};
        // The original 0x80 alpha branch returns the stored radius. Scope
        // this elision to the default raw-copy owner, not inferred opacity.
        if p.blend_mode!=0x80||p.native.blend_mode!=0x80||p.alpha_parameter()!=0
            ||p.mask_alpha!=0||p.alpha_multiplier!=256{return false;}
        let Some(layer)=self.graph_layers.get(&owner)else{return false;};
        let (width,height)=snapshot::runtime_frame_size(self);
        layer.owner_object==Some(owner)&&layer.hit_id==owner&&item.hit_id==owner
            &&layer.target_surface.is_none()&&layer.key==item.key
            &&layer.key==format!("runtime:effector:{owner}")
            &&[layer.x,layer.y,layer.src_x,layer.src_y,layer.transform_x,layer.transform_y,layer.rotation_degrees]==[0.0;7]
            &&[layer.width,layer.height]==[width as f32,height as f32]
            &&[layer.scale_x,layer.scale_y,layer.opacity]==[1.0;3]&&layer.clip.is_none()
            &&[item.x,item.y,item.src_x,item.src_y,item.rotation_degrees]==[0.0;5]
            &&[item.width,item.height,item.src_width,item.src_height]==[width as f32,height as f32,width as f32,height as f32]
            &&item.clip.is_none()&&item.destination_quad.is_none()&&item.opacity==1.0&&item.blend_mode==0x80
            &&raster.feedback.width==width&&raster.feedback.height==height
    }

    /// Pure effectors (modes 0..=3) depend only on the display prefix and
    /// their parameters/bindings, so they can be cached across frames. Mode 4
    /// (feedback) mutates its private trail buffer on every tick and returns None.
    pub(super) fn effector_cache_key(&self, object: i32) -> Option<EffectorCacheKey> {
        let state = self.graph91_effectors.get(&object)?;
        if state.mode == 4 {
            return None;
        }
        let raster = self.native_effector_rasters.get(&object)?;
        let properties = self.graph_object_properties.get(&object)?;
        let bindings = raster
            .bindings
            .iter()
            .map(|&(bitmap, expected_generation)| {
                let current_generation = self.graph_resources.get(&bitmap).map(|r| r.generation);
                (bitmap, expected_generation, current_generation)
            })
            .collect();
        Some(EffectorCacheKey {
            object,
            mode: state.mode,
            vector_maps: state.vector_maps,
            // In-place map writes leave the bitmap binding's generation unchanged.
            vector_revision: matches!(state.mode, 0 | 2).then_some(self.effects.vector_revision),
            parameters: state.parameters,
            alpha: properties.transparency_parameter(),
            filter: properties.properties.get(&255).map(|v| v.0),
            modern_gradient_blur: self.modern_gradient_blur,
            screen_format: self
                .bitmap_formats
                .get(&NATIVE_SCREEN_BITMAP)
                .copied()
                .unwrap_or(1),
            bindings,
            transform: raster.transform,
            waves: raster.waves.clone(),
        })
    }
    pub(super) fn render_native_effector(
        &mut self,
        object: i32,
        source: &DecodedImage,
    ) -> Option<DecodedImage> {
        let state = self.graph91_effectors.get(&object)?.clone();
        let raster = self.native_effector_rasters.get(&object)?;
        if raster.bindings.iter().any(|(bitmap, generation)| {
            self.graph_resources
                .get(bitmap)
                .is_none_or(|r| r.generation != *generation)
        }) {
            return Some(source.clone());
        }
        let properties = self.graph_object_properties.get(&object)?;
        let alpha = properties.transparency_parameter();
        let p = state.parameters;
        let filter = properties.properties.get(&255).map(|v| v.0);
        let mut result = match state.mode {
            0 => self.effects.warp_displacement_into(
                source,
                [source.width, source.height],
                state.vector_maps[0],
                (state.vector_maps[1] != -1).then_some(state.vector_maps[1]),
                alpha,
                filter.unwrap_or(p[1]) != 0,
            )?,
            1 if self.modern_gradient_blur => modern_gradient_blur(source, alpha, p[0]),
            1 => crate::runtime::native_background_effect::native_horizontal_blur(source, alpha, p[0] != 0),
            2 => self.effects.warp_vector_map(
                state.vector_maps[0],
                source,
                &raster.waves,
                [0, 0],
                [source.width, source.height],
                false,
                filter.unwrap_or(0) != 0,
            )?,
            3 => effector_affine(source, raster.transform, filter.unwrap_or(p[5]) != 0),
            4 => {
                let mut image = source.clone();
                let df = self
                    .bitmap_formats
                    .get(&NATIVE_SCREEN_BITMAP)
                    .copied()
                    .unwrap_or(1);
                crate::runtime::bitmap_blend::blit_mode(
                    &mut image,
                    df,
                    &raster.feedback,
                    df,
                    0,
                    0,
                    1,
                    256 - alpha,
                );
                self.native_effector_rasters.get_mut(&object)?.feedback = image.clone();
                image
            }
            _ => source.clone(),
        };
        if self
            .bitmap_formats
            .get(&NATIVE_SCREEN_BITMAP)
            .copied()
            .unwrap_or(1)
            == 1
        {
            for pixel in result.rgba.as_chunks_mut::<4>().0 {
                pixel[3] = 255;
            }
        }
        Some(result)
    }
}
/// FD 4149A0 selects horizontal (0/1), vertical (2/3), or horizontal then
/// vertical (4/5); odd modes clamp edges, even modes pad with zero. FD SSE2
/// kernels halve each byte before accumulating and use unsigned mulhi with
/// floor((131072 + 2*count)/count), rather than the legacy blur's rounding.
fn modern_gradient_blur(source: &DecodedImage, alpha: i32, mode: i32) -> DecodedImage {
    if alpha == 0 || source.width == 0 || source.height == 0 { return source.clone(); }
    let clamp = mode & 1 != 0;
    match mode / 2 {
        0 => modern_blur_pass(source, alpha, false, clamp),
        1 => modern_blur_pass(source, alpha, true, clamp),
        2 => modern_blur_pass(&modern_blur_pass(source, alpha, false, clamp), alpha, true, clamp),
        _ => unreachable!("gradient mode validated before configuring the effector"),
    }
}

fn modern_blur_horizontal_rows(
    src_rgba: &[u8],
    out_rgba: &mut [u8],
    w: usize,
    y_start: usize,
    radius: i32,
    reciprocal: u32,
    clamp: bool,
) {
    let src_px = src_rgba.as_chunks::<4>().0;
    let dst_px = out_rgba.as_chunks_mut::<4>().0;
    let length = w as i32;
    let r = radius as usize;
    let left_end = r.min(w);
    let right_start = w.saturating_sub(r + 1).max(left_end);
    for (local_line, out_row) in dst_px.chunks_exact_mut(w).enumerate() {
        let line = y_start + local_line;
        let row = &src_px[line * w..(line + 1) * w];
        let sample = |position: i32| -> [u32; 4] {
            let p = if clamp {
                position.clamp(0, length - 1) as usize
            } else if position < 0 || position >= length {
                return [0; 4];
            } else {
                position as usize
            };
            let px = row[p];
            [
                u32::from(px[0] >> 1),
                u32::from(px[1] >> 1),
                u32::from(px[2] >> 1),
                u32::from(px[3] >> 1),
            ]
        };
        let mut sums = [0u32; 4];
        for position in -radius..=radius {
            let s = sample(position);
            sums[0] += s[0];
            sums[1] += s[1];
            sums[2] += s[2];
            sums[3] += s[3];
        }
        for x in 0..left_end {
            out_row[x] = [
                ((sums[0] * reciprocal) >> 16).min(255) as u8,
                ((sums[1] * reciprocal) >> 16).min(255) as u8,
                ((sums[2] * reciprocal) >> 16).min(255) as u8,
                ((sums[3] * reciprocal) >> 16).min(255) as u8,
            ];
            let xi = x as i32;
            let old = sample(xi - radius);
            let add = sample(xi + radius + 1);
            sums[0] = sums[0] - old[0] + add[0];
            sums[1] = sums[1] - old[1] + add[1];
            sums[2] = sums[2] - old[2] + add[2];
            sums[3] = sums[3] - old[3] + add[3];
        }
        for x in left_end..right_start {
            out_row[x] = [
                ((sums[0] * reciprocal) >> 16).min(255) as u8,
                ((sums[1] * reciprocal) >> 16).min(255) as u8,
                ((sums[2] * reciprocal) >> 16).min(255) as u8,
                ((sums[3] * reciprocal) >> 16).min(255) as u8,
            ];
            let old = row[x - r];
            let add = row[x + r + 1];
            sums[0] = sums[0] - u32::from(old[0] >> 1) + u32::from(add[0] >> 1);
            sums[1] = sums[1] - u32::from(old[1] >> 1) + u32::from(add[1] >> 1);
            sums[2] = sums[2] - u32::from(old[2] >> 1) + u32::from(add[2] >> 1);
            sums[3] = sums[3] - u32::from(old[3] >> 1) + u32::from(add[3] >> 1);
        }
        for x in right_start..w {
            out_row[x] = [
                ((sums[0] * reciprocal) >> 16).min(255) as u8,
                ((sums[1] * reciprocal) >> 16).min(255) as u8,
                ((sums[2] * reciprocal) >> 16).min(255) as u8,
                ((sums[3] * reciprocal) >> 16).min(255) as u8,
            ];
            let xi = x as i32;
            let old = sample(xi - radius);
            let add = sample(xi + radius + 1);
            sums[0] = sums[0] - old[0] + add[0];
            sums[1] = sums[1] - old[1] + add[1];
            sums[2] = sums[2] - old[2] + add[2];
            sums[3] = sums[3] - old[3] + add[3];
        }
    }
}

fn modern_blur_vertical_band(
    src_rgba: &[u8],
    out_band: &mut [u8],
    w: usize,
    h: usize,
    x_start: usize,
    band_w: usize,
    radius: i32,
    reciprocal: u32,
    clamp: bool,
) {
    let src_px = src_rgba.as_chunks::<4>().0;
    let dst_px = out_band.as_chunks_mut::<4>().0;
    let length = h as i32;
    let row_slice = |y: i32| -> Option<&[[u8; 4]]> {
        let ry = if clamp {
            y.clamp(0, length - 1) as usize
        } else if y < 0 || y >= length {
            return None;
        } else {
            y as usize
        };
        let base = ry * w + x_start;
        Some(&src_px[base..base + band_w])
    };
    let mut sums = vec![[0u32; 4]; band_w];
    for y in -radius..=radius {
        if let Some(row) = row_slice(y) {
            for (sum, &px) in sums.iter_mut().zip(row.iter()) {
                sum[0] += u32::from(px[0] >> 1);
                sum[1] += u32::from(px[1] >> 1);
                sum[2] += u32::from(px[2] >> 1);
                sum[3] += u32::from(px[3] >> 1);
            }
        }
    }
    for y in 0..length {
        let out_row = &mut dst_px[y as usize * band_w..(y as usize + 1) * band_w];
        let sub_row = (y + 1 < length).then(|| row_slice(y - radius)).flatten();
        let add_row = (y + 1 < length).then(|| row_slice(y + radius + 1)).flatten();
        match (sub_row, add_row) {
            (Some(old_r), Some(add_r)) => {
                for (((out, sum), &old), &add) in out_row
                    .iter_mut()
                    .zip(sums.iter_mut())
                    .zip(old_r.iter())
                    .zip(add_r.iter())
                {
                    *out = [
                        ((sum[0] * reciprocal) >> 16).min(255) as u8,
                        ((sum[1] * reciprocal) >> 16).min(255) as u8,
                        ((sum[2] * reciprocal) >> 16).min(255) as u8,
                        ((sum[3] * reciprocal) >> 16).min(255) as u8,
                    ];
                    sum[0] = sum[0] - u32::from(old[0] >> 1) + u32::from(add[0] >> 1);
                    sum[1] = sum[1] - u32::from(old[1] >> 1) + u32::from(add[1] >> 1);
                    sum[2] = sum[2] - u32::from(old[2] >> 1) + u32::from(add[2] >> 1);
                    sum[3] = sum[3] - u32::from(old[3] >> 1) + u32::from(add[3] >> 1);
                }
            }
            (Some(old_r), None) => {
                for ((out, sum), &old) in out_row.iter_mut().zip(sums.iter_mut()).zip(old_r.iter())
                {
                    *out = [
                        ((sum[0] * reciprocal) >> 16).min(255) as u8,
                        ((sum[1] * reciprocal) >> 16).min(255) as u8,
                        ((sum[2] * reciprocal) >> 16).min(255) as u8,
                        ((sum[3] * reciprocal) >> 16).min(255) as u8,
                    ];
                    sum[0] -= u32::from(old[0] >> 1);
                    sum[1] -= u32::from(old[1] >> 1);
                    sum[2] -= u32::from(old[2] >> 1);
                    sum[3] -= u32::from(old[3] >> 1);
                }
            }
            (None, Some(add_r)) => {
                for ((out, sum), &add) in out_row.iter_mut().zip(sums.iter_mut()).zip(add_r.iter())
                {
                    *out = [
                        ((sum[0] * reciprocal) >> 16).min(255) as u8,
                        ((sum[1] * reciprocal) >> 16).min(255) as u8,
                        ((sum[2] * reciprocal) >> 16).min(255) as u8,
                        ((sum[3] * reciprocal) >> 16).min(255) as u8,
                    ];
                    sum[0] += u32::from(add[0] >> 1);
                    sum[1] += u32::from(add[1] >> 1);
                    sum[2] += u32::from(add[2] >> 1);
                    sum[3] += u32::from(add[3] >> 1);
                }
            }
            (None, None) => {
                for (out, sum) in out_row.iter_mut().zip(sums.iter()) {
                    *out = [
                        ((sum[0] * reciprocal) >> 16).min(255) as u8,
                        ((sum[1] * reciprocal) >> 16).min(255) as u8,
                        ((sum[2] * reciprocal) >> 16).min(255) as u8,
                        ((sum[3] * reciprocal) >> 16).min(255) as u8,
                    ];
                }
            }
        }
    }
}

fn modern_blur_pass(source: &DecodedImage, alpha: i32, vertical: bool, clamp: bool) -> DecodedImage {
    let radius = (alpha as u32).min(255) as i32;
    let count = 2 * radius + 1;
    let reciprocal = ((0x20000 + 2 * count) / count) as u32;
    let w = source.width as usize;
    let h = source.height as usize;
    let row_bytes = w * 4;
    let mut output = crate::runtime::native_map_filter::blank(source.width, source.height);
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
    let threads = if w * h >= 65_536 { max_workers } else { 1 };
    if !vertical {
        let threads = threads.min(h).max(1);
        if threads <= 1 {
            modern_blur_horizontal_rows(&source.rgba, &mut output.rgba, w, 0, radius, reciprocal, clamp);
        } else {
            let rows_per_chunk = h.div_ceil(threads);
            let chunk_bytes = rows_per_chunk * row_bytes;
            let src_rgba = &source.rgba;
            let jobs: std::sync::Mutex<Vec<(usize, &mut [u8])>> = std::sync::Mutex::new(
                output
                    .rgba
                    .chunks_mut(chunk_bytes)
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
                let Some((y_start, chunk)) = job else { break };
                modern_blur_horizontal_rows(src_rgba, chunk, w, y_start, radius, reciprocal, clamp);
            };
            std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(threads.saturating_sub(1));
                for _ in 0..threads.saturating_sub(1) {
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
    } else {
        let threads = threads.min(w).max(1);
        if threads <= 1 {
            modern_blur_vertical_band(&source.rgba, &mut output.rgba, w, h, 0, w, radius, reciprocal, clamp);
        } else {
            let cols_per_band = w.div_ceil(threads);
            let mut bands: Vec<(usize, usize, Vec<u8>)> = Vec::with_capacity(threads);
            let mut x = 0;
            while x < w {
                let bw = cols_per_band.min(w - x);
                bands.push((x, bw, vec![0u8; h * bw * 4]));
                x += bw;
            }
            let src_rgba = &source.rgba;
            let jobs: std::sync::Mutex<Vec<(usize, usize, &mut [u8])>> = std::sync::Mutex::new(
                bands
                    .iter_mut()
                    .map(|(x_start, bw, buf)| (*x_start, *bw, buf.as_mut_slice()))
                    .rev()
                    .collect(),
            );
            let run_worker = || loop {
                let job = {
                    let mut guard = jobs.lock().unwrap_or_else(|e| e.into_inner());
                    guard.pop()
                };
                let Some((x_start, bw, band_buf)) = job else { break };
                modern_blur_vertical_band(
                    src_rgba, band_buf, w, h, x_start, bw, radius, reciprocal, clamp,
                );
            };
            std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(threads.saturating_sub(1));
                for _ in 0..threads.saturating_sub(1) {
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
            for (x_start, bw, band_buf) in &bands {
                let bw_bytes = bw * 4;
                let x_byte = x_start * 4;
                for y in 0..h {
                    let src = &band_buf[y * bw_bytes..(y + 1) * bw_bytes];
                    let dst = &mut output.rgba[y * row_bytes + x_byte..y * row_bytes + x_byte + bw_bytes];
                    dst.copy_from_slice(src);
                }
            }
        }
    }
    output
}

/// 4169D0 prepares start/dx/dy as independently truncated signed 16.16.
/// 418500 samples nearest; 417ED0 uses four fractional bits and black borders.
fn effector_affine(source: &DecodedImage, t: [i32; 5], bilinear: bool) -> DecodedImage {
    native_inverse_affine(
        source,
        [source.width, source.height],
        [
            ((source.width & !1) << 15) as i32,
            ((source.height & !1) << 15) as i32,
        ],
        t,
        bilinear,
    )
}
pub(super) fn native_inverse_affine(
    source: &DecodedImage,
    size: [u32; 2],
    destination: [i32; 2],
    t: [i32; 5],
    bilinear: bool,
) -> DecodedImage {
    let [anchor_x, anchor_y, angle, scale_x, scale_y] = t;
    let mut out = crate::runtime::native_map_filter::blank(size[0], size[1]);
    if scale_x == 0 || scale_y == 0 {
        return out;
    }
    let theta = -(angle as f64) * std::f64::consts::PI / 11796480.;
    let (sin, cos) = theta.sin_cos();
    let (sx, sy) = (
        65536. / (scale_x as u32 as f64),
        65536. / (scale_y as u32 as f64),
    );
    let cx = destination[0] as f64 / 65536.;
    let cy = destination[1] as f64 / 65536.;
    let start = [
        (((-cx * cos - cy * sin) * sx + anchor_x as f64 / 65536.) * 65536.) as i64 as i32,
        ((anchor_y as f64 / 65536. - (cy * cos - cx * sin) * sy) * 65536.) as i64 as i32,
    ];
    let dx = [
        (cos * sx * 65536.) as i64 as i32,
        (-sin * sy * 65536.) as i64 as i32,
    ];
    let reverse = std::f64::consts::FRAC_PI_2 - angle as f64 * std::f64::consts::PI / 11796480.;
    let dy = [
        (-reverse.cos() * sx * 65536.) as i64 as i32,
        (reverse.sin() * sy * 65536.) as i64 as i32,
    ];
    if dx == [65536, 0]
        && dy == [0, 65536]
        && translate_rows(source, &mut out, start, bilinear)
    {
        return out;
    }
    let out_w = out.width as usize;
    let out_h = out.height as usize;
    let row_bytes = out_w * 4;
    let render_rows = |y_start: usize, chunk: &mut [u8]| {
        for (local_y, out_row) in chunk.chunks_exact_mut(row_bytes).enumerate() {
            let y = (y_start + local_y) as i32;
            let row_fx = start[0].wrapping_add(dy[0].wrapping_mul(y));
            let row_fy = start[1].wrapping_add(dy[1].wrapping_mul(y));
            for x in 0..out_w {
                let fx = row_fx.wrapping_add(dx[0].wrapping_mul(x as i32));
                let fy = row_fy.wrapping_add(dx[1].wrapping_mul(x as i32));
                let (px, py) = (
                    (fx >> 16).clamp(-32768, 32767),
                    (fy >> 16).clamp(-32768, 32767),
                );
                let color = crate::runtime::native_background_effect::sample_background_pixel(
                    source,
                    px,
                    py,
                    if bilinear {
                        (fx as u32 >> 12 & 15) as i32
                    } else {
                        0
                    },
                    if bilinear {
                        (fy as u32 >> 12 & 15) as i32
                    } else {
                        0
                    },
                    16,
                );
                let index = x * 4;
                out_row[index..index + 4].copy_from_slice(&color);
            }
        }
    };
    let threads = if out_w * out_h >= 65_536 {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(out_h)
    } else {
        1
    };
    if threads <= 1 {
        render_rows(0, &mut out.rgba);
    } else {
        let rows_per_chunk = out_h.div_ceil(threads);
        let chunk_bytes = rows_per_chunk * row_bytes;
        std::thread::scope(|scope| {
            for (idx, chunk) in out.rgba.chunks_mut(chunk_bytes).enumerate() {
                let y_start = idx * rows_per_chunk;
                scope.spawn(move || render_rows(y_start, chunk));
            }
        });
    }
    out
}

/// `native_inverse_affine` for an unrotated, unscaled transform (a pan).
/// Every destination pixel then shares one 4-bit fraction pair, so a row is
/// a constant-weight lerp between two source rows. Pixels whose taps leave
/// the source still go through `sample_background_pixel`; the result is the
/// same bit for bit. Returns false (leaving `out` untouched) when the 16.16
/// walk could wrap, which only the general loop reproduces.
fn translate_rows(
    source: &DecodedImage,
    out: &mut DecodedImage,
    start: [i32; 2],
    bilinear: bool,
) -> bool {
    let last = |s: i32, n: u32| i64::from(s) + 65536 * i64::from(n.saturating_sub(1));
    if last(start[0], out.width) > i64::from(i32::MAX) || last(start[1], out.height) > i64::from(i32::MAX) {
        return false;
    }
    let fraction = |f: i32| if bilinear { (f as u32 >> 12 & 15) as i32 } else { 0 };
    let (fx, fy) = (fraction(start[0]), fraction(start[1]));
    let (wx, wy) = (16 - fx, 16 - fy);
    let (sw, sh) = (source.width as i64, source.height as i64);
    let stride = source.width as usize * 4;
    let base_x = i64::from(start[0] >> 16);
    // Destination columns whose taps x and x+1 both lie inside the source.
    let x0 = (-base_x).clamp(0, i64::from(out.width));
    let x1 = (sw - 1 - base_x).clamp(x0, i64::from(out.width));
    for y in 0..out.height {
        let py = start[1].wrapping_add(65536 * y as i32) >> 16;
        let row = &mut out.rgba[y as usize * out.width as usize * 4..][..out.width as usize * 4];
        let edge = |x: u32, pixel: &mut [u8]| {
            let px = (start[0].wrapping_add(65536 * x as i32) >> 16).clamp(-32768, 32767);
            let color = crate::runtime::native_background_effect::sample_background_pixel(
                source,
                px,
                py.clamp(-32768, 32767),
                fx,
                fy,
                16,
            );
            pixel.copy_from_slice(&color);
        };
        if i64::from(py) < 0 || i64::from(py) + 1 >= sh || x0 >= x1 {
            for (x, pixel) in (0..).zip(row.chunks_exact_mut(4)) {
                edge(x, pixel);
            }
            continue;
        }
        let (x0, x1) = (x0 as usize, x1 as usize);
        let top = py as usize * stride + (base_x + x0 as i64) as usize * 4;
        let len = (x1 - x0) * 4;
        let (r0, r1) = (&source.rgba[top..top + len + 4], &source.rgba[top + stride..top + stride + len + 4]);
        let interior = &mut row[x0 * 4..x1 * 4];
        if fx == 0 && fy == 0 {
            interior.copy_from_slice(&r0[..len]);
        } else {
            for (i, value) in interior.iter_mut().enumerate() {
                let (a, b) = (i32::from(r0[i]), i32::from(r0[i + 4]));
                let (c, d) = (i32::from(r1[i]), i32::from(r1[i + 4]));
                let upper = b + ((a - b) * wx >> 4);
                let lower = d + ((c - d) * wx >> 4);
                *value = (lower + ((upper - lower) * wy >> 4)).clamp(0, 255) as u8;
            }
        }
        for x in (0..x0).chain(x1..out.width as usize) {
            edge(x as u32, &mut row[x * 4..x * 4 + 4]);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translation_fast_path_matches_the_per_pixel_walk() {
        let mut seed = 0x1234_5678u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let source = DecodedImage {
            width: 37,
            height: 23,
            rgba: (0..37 * 23 * 4).map(|_| next() as u8).collect(),
        };
        for bilinear in [false, true] {
            for anchor in [
                [0, 0],
                [5 << 16, 3 << 16],
                [0x2_9000, -0x1_3000],
                [-(7 << 16) + 0x4321, 0x7_ffff],
                [40 << 16, 30 << 16],
                [-(50 << 16), 12 << 16],
            ] {
                let destination = [0x3_8000, 0x1_c000];
                let size = [29, 19];
                let fast = native_inverse_affine(
                    &source,
                    size,
                    destination,
                    [anchor[0], anchor[1], 0, 65536, 65536],
                    bilinear,
                );
                // The general loop's walk for this transform.
                let cx = destination[0] as f64 / 65536.;
                let cy = destination[1] as f64 / 65536.;
                let start = [
                    ((-cx + anchor[0] as f64 / 65536.) * 65536.) as i64 as i32,
                    ((anchor[1] as f64 / 65536. - cy) * 65536.) as i64 as i32,
                ];
                for y in 0..size[1] {
                    for x in 0..size[0] {
                        let fx = start[0].wrapping_add(65536 * x as i32);
                        let fy = start[1].wrapping_add(65536 * y as i32);
                        let fraction = |f: i32| if bilinear { (f as u32 >> 12 & 15) as i32 } else { 0 };
                        let expected = crate::runtime::native_background_effect::sample_background_pixel(
                            &source,
                            (fx >> 16).clamp(-32768, 32767),
                            (fy >> 16).clamp(-32768, 32767),
                            fraction(fx),
                            fraction(fy),
                            16,
                        );
                        let i = ((y * size[0] + x) * 4) as usize;
                        assert_eq!(
                            &fast.rgba[i..i + 4],
                            &expected,
                            "bilinear={bilinear} anchor={anchor:?} at ({x},{y})"
                        );
                    }
                }
            }
        }
    }
    use crate::{NativeCallFrame, NativeOpcode, Value};
    #[test]
    fn modern_gradient_modes_follow_axis_edge_and_sse_rounding() {
        let mut source = DecodedImage { width: 3, height: 3, rgba: vec![0; 36] };
        source.rgba[..4].fill(255);
        let channel = |image: &DecodedImage| image.rgba.chunks_exact(4).map(|p| p[0]).collect::<Vec<_>>();
        for (mode, expected) in [
            (0, vec![84,84,0,0,0,0,0,0,0]),
            (1, vec![169,84,0,0,0,0,0,0,0]),
            (2, vec![84,0,0,84,0,0,0,0,0]),
            (3, vec![169,0,0,84,0,0,0,0,0]),
            (4, vec![28,28,0,28,28,0,0,0,0]),
            (5, vec![112,56,0,56,28,0,0,0,0]),
        ] { assert_eq!(channel(&modern_gradient_blur(&source, 1, mode)), expected, "mode {mode}"); }
        assert_eq!(modern_gradient_blur(&source, 0, 5), source);
        assert_eq!(modern_gradient_blur(&source, 256, 5), modern_gradient_blur(&source, 255, 5));
    }

    #[test]
    fn current_neutral_gradient_preserves_raw_prefix_and_live_owner() {
        let manager=ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api=RuntimeTraceApi::new(manager);
        api.native_host_plan_enabled=true;
        api.native_renderer_bgi_16562=true;
        api.screen_width=5;api.screen_height=3;
        let call=|api:&mut RuntimeTraceApi,g,id,args:&[i32]|GraphApi::call_graph(api,
            &mut NativeCallFrame::new(NativeOpcode{group:g,id},args.iter().copied().map(Value::Int).collect())).unwrap();
        let pixels:Vec<u8>=[[40,70,120,17],[238,19,52,18],[10,88,111,19],[200,117,77,20],
            [38,55,16,21],[34,100,88,22]].into_iter().flatten().collect();
        api.store_runtime_bitmap(100,DecodedImage{width:3,height:2,rgba:pixels},1);
        call(&mut api,0x90,0x4c,&[1,1]);
        call(&mut api,0x91,0x40,&[0,0,100,0,0,0,65536,65536,0]);
        let capture=|api:&mut RuntimeTraceApi,ox,oy,w,h| {
            call(api,0x90,0x11,&[102,w,h,1]);
            assert_eq!(call(api,0x91,0x05,&[102,ox,oy,32767]),Value::Int(0));
            api.graph_bitmap_pixels(102).unwrap().rgba.clone()
        };
        let extents=[(0,0,5,3),(1,-1,5,3),(-1,1,4,2)];
        let baseline:Vec<_>=extents.iter().map(|&(x,y,w,h)|capture(&mut api,x,y,w,h)).collect();
        assert!(baseline[0].chunks_exact(4).any(|p|p[..3]!=[0,0,0]));
        let effector=call(&mut api,0x91,0x60,&[]).as_i32();
        for edge in [0,1] {
            call(&mut api,0x91,0x66,&[effector,edge,0,100]);
            let raw=api.graph_draw_items().into_iter().find(|i|i.owner_object==Some(effector)).unwrap();
            assert!(api.native_effector_main_identity(&raw));
            assert!(api.graph_output_draw_items().iter().all(|i|i.owner_object!=Some(effector)));
            assert!(api.native_filter_base.is_none(),"neutral mode must not build a CPU prefix");
            assert!(api.native_filter_cache.is_none());
            let revision=api.graph_image_revision(&raw.key);
            for (n,(x,y,w,h)) in extents.into_iter().enumerate(){
                assert_eq!(capture(&mut api,x,y,w,h),baseline[n]);
            }
            api.refresh_native_filters();
            assert_eq!(api.graph_image_revision(&raw.key),revision);
            assert!(api.graph91_effectors.contains_key(&effector));
            assert!(api.graph_layers.contains_key(&effector));
        }
        // The same live owner can still be animated/reconfigured. A
        // nonzero radius is not silently relabeled as identity.
        call(&mut api,0x90,0x32,&[effector,1]);
        api.refresh_native_filters();
        let raw=api.graph_draw_items().into_iter().find(|i|i.owner_object==Some(effector)).unwrap();
        assert!(!api.native_effector_main_identity(&raw));
        assert!(api.graph_output_draw_items().iter().any(|i|i.owner_object==Some(effector)));
        assert!(api.native_filter_base.is_some());
        call(&mut api,0x90,0x32,&[effector,0]);
        assert!(api.graph_output_draw_items().iter().all(|i|i.owner_object!=Some(effector)));
        call(&mut api,0x90,0x32,&[effector,1]);
        assert!(api.graph_output_draw_items().iter().any(|i|i.owner_object==Some(effector)));
        call(&mut api,0x91,0x64,&[effector,0]);
        assert!(api.graph_output_draw_items().iter().all(|i|i.owner_object!=Some(effector)));
        call(&mut api,0x91,0x64,&[effector,1]);
        assert!(api.graph_output_draw_items().iter().any(|i|i.owner_object==Some(effector)));
        call(&mut api,0x91,0x61,&[effector]);
        assert!(!api.graph91_effectors.contains_key(&effector));
        assert!(!api.graph_layers.contains_key(&effector));
    }

    #[test]
    fn current_neutral_gradient_identity_is_not_foreign_target_or_other_mode() {
        let manager=ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api=RuntimeTraceApi::new(manager);
        api.native_host_plan_enabled=true;
        api.native_renderer_bgi_16562=true;
        api.screen_width=5;api.screen_height=3;
        let call=|api:&mut RuntimeTraceApi,g,id,args:&[i32]|GraphApi::call_graph(api,
            &mut NativeCallFrame::new(NativeOpcode{group:g,id},args.iter().copied().map(Value::Int).collect())).unwrap();
        let effector=call(&mut api,0x91,0x60,&[]).as_i32();
        call(&mut api,0x91,0x66,&[effector,0,0,100]);
        let raw=api.graph_draw_items().into_iter().find(|i|i.owner_object==Some(effector)).unwrap();
        assert!(api.native_effector_main_identity(&raw));
        api.native_renderer_bgi_16562=false;
        assert!(!api.native_effector_main_identity(&raw));
        api.native_renderer_bgi_16562=true;
        api.bitmap_formats.insert(NATIVE_SCREEN_BITMAP,2);
        assert!(!api.native_effector_main_identity(&raw));
        api.bitmap_formats.insert(NATIVE_SCREEN_BITMAP,1);
        call(&mut api,0x90,0x33,&[effector,1,0]);
        let moved=api.graph_draw_items().into_iter().find(|i|i.owner_object==Some(effector)).unwrap();
        assert!(!api.native_effector_main_identity(&moved));
        call(&mut api,0x90,0x33,&[effector,0,0]);
        api.graph_layers.get_mut(&effector).unwrap().target_surface=Some(42);
        assert!(!api.native_effector_main_identity(&raw));
        api.graph_layers.get_mut(&effector).unwrap().target_surface=None;
        api.graph_object_properties.get_mut(&effector).unwrap().mask_alpha=64;
        assert!(!api.native_effector_main_identity(&raw));
        api.graph_object_properties.get_mut(&effector).unwrap().mask_alpha=0;
        api.screen_width=6;
        assert!(!api.native_effector_main_identity(&raw));
        api.screen_width=5;
        assert!(api.native_effector_main_identity(&raw));
        call(&mut api,0x91,0x69,&[effector,0,100]);
        let feedback=api.graph_draw_items().into_iter().find(|i|i.owner_object==Some(effector)).unwrap();
        assert!(!api.native_effector_main_identity(&feedback),"live feedback remains a real stateful effect");
        assert!(api.graph_output_draw_items().iter().any(|i|i.owner_object==Some(effector)));
    }

    #[test]
    fn in_place_vector_map_updates_invalidate_effector_cache() {
        let manager = ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api = RuntimeTraceApi::new(manager);
        api.screen_width = 4;
        api.screen_height = 2;
        let call = |api: &mut RuntimeTraceApi, id, args: &[i32]| {
            GraphApi::call_graph(
                api,
                &mut NativeCallFrame::new(
                    NativeOpcode { group: 0x91, id },
                    args.iter().copied().map(Value::Int).collect(),
                ),
            )
            .unwrap()
        };
        api.store_runtime_bitmap(
            11,
            DecodedImage {
                width: 4,
                height: 2,
                rgba: vec![0; 32],
            },
            6,
        );
        api.effects.create_vector_map(11, 4, 2);
        api.effects
            .configure_compact_wave_table(&[2, 1, 0, 1, 0].map(Value::Int));
        let effector = call(&mut api, 0x60, &[]).as_i32();
        call(&mut api, 0x67, &[effector, 11, 1, 0, 0, 1]);
        let original = api.effector_cache_key(effector).unwrap();
        let revision = api.effects.vector_revision;
        assert!(api.effects.generate_axis_vector_map(11, 1));
        assert_ne!(api.effects.vector_revision, revision);
        assert_ne!(api.effector_cache_key(effector).unwrap(), original);
    }

    #[test]
    fn all_effector_modes_draw_and_transform_coefficients_wait_for_setter() {
        let manager = ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api = RuntimeTraceApi::new(manager);
        api.screen_width = 4;
        api.screen_height = 2;
        let call = |api: &mut RuntimeTraceApi, group, id, args: &[i32]| {
            GraphApi::call_graph(
                api,
                &mut NativeCallFrame::new(
                    NativeOpcode { group, id },
                    args.iter().copied().map(Value::Int).collect(),
                ),
            )
            .unwrap()
        };
        api.store_runtime_bitmap(
            10,
            DecodedImage {
                width: 4,
                height: 2,
                rgba: [0, 0, 0, 0].repeat(8),
            },
            4,
        );
        api.effects.create_displacement_map(10, 4, 2);
        api.store_runtime_bitmap(
            11,
            DecodedImage {
                width: 4,
                height: 2,
                rgba: [0, 0, 0, 0].repeat(8),
            },
            6,
        );
        api.effects.create_vector_map(11, 4, 2);
        api.effects
            .configure_compact_wave_table(&[2, 1, 0, 1, 0].map(Value::Int));
        let effector = call(&mut api, 0x91, 0x60, &[]).as_i32();
        let source = DecodedImage {
            width: 4,
            height: 2,
            rgba: [80, 40, 20, 255].repeat(8),
        };
        for (id, args) in [
            (0x65, vec![effector, 10, -1, 0, 0, 1]),
            (0x66, vec![effector, 1, 0, 1]),
            (0x67, vec![effector, 11, 1, 0, 0, 1]),
            (
                0x68,
                vec![effector, 2 << 16, 1 << 16, 0, 65536, 65536, 0, 256, 1],
            ),
        ] {
            call(&mut api, 0x91, id, &args);
            assert_eq!(
                api.render_native_effector(effector, &source).unwrap(),
                source,
                "mode {id:02X}"
            );
        }
        // 4208D0 stores coefficients; the native +80 setter rebuilds them.
        let before = api.native_effector_rasters[&effector].transform;
        call(&mut api, 0x90, 0x38, &[effector, 0x82, -32768, 0]);
        assert_eq!(api.native_effector_rasters[&effector].transform, before);
        call(&mut api, 0x90, 0x35, &[effector, 256]);
        assert_eq!(api.native_effector_rasters[&effector].transform[3], 32768);
        call(&mut api, 0x91, 0x69, &[effector, 128, 1]);
        let first = api.render_native_effector(effector, &source).unwrap();
        let second = api.render_native_effector(effector, &source).unwrap();
        assert_eq!(&first.rgba[..3], &[40, 20, 10]);
        assert_eq!(&second.rgba[..3], &[60, 30, 15]);
    }
}
