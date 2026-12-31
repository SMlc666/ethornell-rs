//! CDspObjBackD/DST/GRD/STR/RTT/MSC, from native_all.c and native_all.asm.
use super::*;
use crate::GraphApi;

#[derive(Debug,Clone,Copy)]
pub(super) struct NativeDisplacementSources{
    pub level:u16,
    pub map:Option<i32>,
    pub other:Option<i32>,
    pub bilinear:bool,
}

/// Source endpoint selection shared by BackDST and current main Effector.
pub(super) fn native_displacement_selection(level:u16,first:i32,second:Option<i32>,bilinear:bool)->NativeDisplacementSources{
    let (level,map,other)=match (level,second){
        (0,None)=>(0,None,None), (0,Some(_))=>(256,Some(first),None),
        (256,Some(second))=>(256,Some(second),None),
        (level,second)=>(level,Some(first),second),
    };
    NativeDisplacementSources{level,map,other,bilinear}
}

#[derive(Debug,Clone,Copy,PartialEq)]
pub(super) enum NativeAffineBackground{
    NoDraw,
    Copy(crate::render::shared::NativeRgbxFixed16Sample),
}

#[derive(Debug,Clone)]
pub(super) enum MosaicSecondary{
    Solid(u8),
    Bitmap{key:String,region:RuntimeClipRect},
}
impl MosaicSecondary{
    pub(super) fn key(&self)->&str{
        match self{
            Self::Solid(0)=>"runtime:backmsc:solid:black",
            Self::Solid(_)=>"runtime:backmsc:solid:white",
            Self::Bitmap{key,..}=>key,
        }
    }
}


#[derive(Debug, Clone)]
pub(crate) struct BackgroundEffect {
    selector: u16,
    args: Vec<i32>,
    bindings: Vec<(i32, u64)>,
    signature: Vec<u64>,
}

impl RuntimeTraceApi {
    pub(super) fn configure_background_effect(
        &mut self,
        selector: u16,
        args: &[i32],
        frames: &[i32],
    ) -> crate::VmResult<()> {
        let class = NativeBackgroundClass::for_graph90_selector(selector).unwrap();
        let object = self.graph90_prepare_current_background(class);
        // sub_47C580 / sub_47C6E0 / sub_47C7C0 check the transparency
        // (sub_498920) before anything else.
        if let Some(index) = match selector {
            0x45 => Some(3),
            0x46 => Some(2),
            0x47 => Some(4),
            _ => None,
        } {
            target_checks::effect_level(args[index])?;
        }
        let err = |message: String| crate::VmError::Runtime(message);
        let missing = |bitmap: i32| err(format!("指定されたビットマップ [ {bitmap} ] は存在しません"));
        let mut resources = if selector == 0x44 {
            frames.to_vec()
        } else {
            vec![args[0]]
        };
        if selector == 0x44 && !(2..=32).contains(&frames.len()) {
            return Err(err(format!("無効なビットマップ数 [ {} ] が指定されました", frames.len())));
        }
        match selector {
            0x45 => {
                resources.push(args[1]);
                if args[2] != -1 {
                    resources.push(args[2]);
                }
            }
            0x4A if !matches!(args[1], 0x7000 | 0x7001) => resources.push(args[1]),
            _ => {}
        }
        // The resources first (sub_4627xx checks them in argument order),
        // then the selector's own parameters.
        let mut bindings = Vec::new();
        let screen_format = self
            .query_bitmap_info(NATIVE_SCREEN_BITMAP)
            .map_or(1, |i| i.format);
        let invalid = |index: usize, bitmap: i32, exists: bool| -> crate::VmError {
            match selector {
                0x44 => {
                    let list = frames.iter().map(i32::to_string).collect::<Vec<_>>().join(" , ");
                    err(format!(
                        "指定されたビットマップ [ {list} ] の中に無効もしくは背景として表示できないものが含まれています"
                    ))
                }
                0x4A if index == 0 => err(format!(
                    "指定された表側ビットマップ [ {bitmap} ] は存在しないか、背景には使用できません"
                )),
                0x4A => err(format!(
                    "指定された裏側ビットマップ [ {bitmap} ] は存在しないか、背景には使用できません"
                )),
                _ if !exists => missing(bitmap),
                0x45 if index != 0 => err(format!(
                    "指定されたビットマップ [ {bitmap} ] はベクトルマップではない、\n\n或いはスクリーンサイズと一致していません"
                )),
                _ => err(format!("指定されたビットマップ [ {bitmap} ] はスクリーンサイズと一致していません")),
            }
        };
        for (index, bitmap) in resources.into_iter().enumerate() {
            let info = self.query_bitmap_info(bitmap).ok_or_else(|| invalid(index, bitmap, false))?;
            if !matches!(selector, 0x48 | 0x49) {
                let format = if selector == 0x45 && index != 0 {
                    4
                } else {
                    screen_format
                };
                if info.width != self.screen_width as u32
                    || info.height != self.screen_height as u32
                    || !(info.format == format
                        || (!(self.native_host_plan_enabled&&matches!(selector,0x44|0x45|0x46|0x4A))
                            &&matches!(info.format, 1 | 2) && matches!(format, 1 | 2)))
                {
                    return Err(invalid(index, bitmap, true));
                }
            }
            let generation = self
                .graph_resources
                .get(&bitmap)
                .ok_or_else(|| invalid(index, bitmap, false))?
                .generation;
            bindings.push((bitmap, generation));
        }
        match selector {
            0x46 if args[1] as u32 > 1 => {
                return Err(err(format!("無効なグラデーションタイプ [ {} ] が指定されました", args[1])));
            }
            0x48 if (args[3] as u32) < 2 || (args[4] as u32) < 2 => {
                return Err(err(format!("無効な参照範囲 [ {} , {} ] が指定されました", args[3], args[4])));
            }
            0x49 if args[1] == 0 => {
                return Err(err(format!("無効な伸縮倍率 [ {} ] が指定されました", args[1])));
            }
            0x4A if args[2] as u32 > 1 => {
                return Err(err(format!("無効なスタイル [ {} ] が指定されました", args[2])));
            }
            0x4A if args[2] == 1 && !self.native_host_plan_enabled => {
                // The standalone portable presenter still materializes
                // its old style-zero image. Do not silently admit style1
                // with that approximate implementation.
                return Err(err("Native BackMsc averaged style requires the exact resident render plan".into()));
            }
            0x4A if args[4] as u32 > 1 => {
                return Err(err(format!("無効な連動状態 [ {} ] が指定されました", args[4])));
            }
            _ => {}
        }
        if selector != 0x44 {
            self.graph_object_properties
                .entry(object)
                .or_default()
                .format_resource = Some(args[0]);
        }
        if selector == 0x48 {
            if let Some(background) = self
                .graph_object_properties
                .get_mut(&object)
                .and_then(|p| p.background.as_mut())
            {
                background.set_position(
                    args[1].wrapping_shl(16),
                    args[2].wrapping_shl(16),
                    self.screen_width,
                    self.screen_height,
                );
            }
        }
        if selector == 0x49 {
            let properties = self.graph_object_properties.get_mut(&object).unwrap();
            properties.properties.remove(&0x80);
            properties.properties.remove(&0x101);
        }
        self.background_effects.insert(
            object,
            BackgroundEffect {
                selector,
                args: args.to_vec(),
                bindings,
                signature: Vec::new(),
            },
        );
        if selector == 0x44 {
            self.graph_object_properties
                .entry(object)
                .or_default()
                .set_alpha_parameter(args[2]);
        }
        self.refresh_background_effect(object);
        Ok(())
    }

    /// BackD's original 421F60 checks only the currently selected table
    /// entry's allocation generation. The table is validated in full
    /// at configuration, but an unselected stale slot must not blank
    /// the active frame.
    pub(super) fn native_background_effect_source(&self,object:i32)->Option<i32>{
        let p=self.graph_object_properties.get(&object)?;
        if !self.native_host_plan_enabled{return None;}
        let state=self.background_effects.get(&object)?;
        let index=match (p.background?.class,state.selector){
            (NativeBackgroundClass::BackD,0x44)=>p.alpha_parameter() as u32 as usize,
            (NativeBackgroundClass::BackGrd,0x46)|(NativeBackgroundClass::BackMsc,0x4A)
            |(NativeBackgroundClass::BackStr,0x48)|(NativeBackgroundClass::BackRtt,0x49)=>0,
            (NativeBackgroundClass::BackDst,0x45)=>{
                if !state.bindings.iter().skip(1).all(|&(map,generation)|
                    self.graph_resources.get(&map).is_some_and(|r|r.generation==generation)
                    &&self.bitmap_formats.get(&map)==Some(&4)&&self.effects.native_displacement_revision(map).is_some()){
                    return None;
                }
                0
            },
            _=>return None,
        };
        let &(bitmap,generation)=state.bindings.get(index)?;
        if matches!(state.selector,0x48|0x49){
            let format=*self.bitmap_formats.get(&bitmap)?;
            return (self.graph_resources.get(&bitmap)?.generation==generation
                &&(format!=1||self.resource_image_region(bitmap).is_some())).then_some(bitmap);
        }
        (self.graph_resources.get(&bitmap)?.generation==generation&&self.bitmap_formats.get(&bitmap)==Some(&1)
            &&self.resource_image_region(bitmap).is_some()).then_some(bitmap)
    }

    /// The native STR / RTT subclasses write the target bitmap directly.
    /// Their original wrapper disregards capture X/Y translation and uses
    /// the actual destination descriptor's extent, not the screen extent.
    pub(super) fn native_affine_background(&self,object:i32,size:[u32;2])->Option<NativeAffineBackground>{
        let p=self.graph_object_properties.get(&object)?;
        let state=self.background_effects.get(&object)?;
        let bitmap=self.native_background_effect_source(object)?;
        if !matches!(state.selector,0x48|0x49){return None;}
        // A valid nonmatching format makes the same-format native kernel
        // return without touching the target; stale binding is different.
        if self.bitmap_formats.get(&bitmap)!=Some(&1){return Some(NativeAffineBackground::NoDraw);}
        if !size.iter().all(|n|(1..=8192).contains(n))||[p.alpha_parameter(),p.mask_alpha,p.alpha_multiplier]
            .iter().any(|v|!(0..=256).contains(v)){return None;}
        let level=p.transparency_parameter();let t=f64::from(level)/256.0;
        let a=&state.args;
        let (_,region)=self.resource_image_region(bitmap)?;
        let source_extent=[region.width,region.height];
        if !source_extent.iter().all(|v|v.is_finite()&&v.fract()==0.0&&(1.0..=8192.0).contains(v)){return None;}
        let (pivot,scales,rotation,bilinear)=if state.selector==0x48{
            let (x,y)=p.background?.integer_position()?;
            // Target property is separately configured by the actual
            // subclass. At p=0 its prior content is never used.
            let target=p.properties.get(&0x102).copied();
            if level!=0&&target.is_none(){return None;}
            let (tx,ty,tw,th)=target.map(|(xy,wh)|((xy as i16) as i32,(xy>>16) as i16 as i32,
                (wh as u16) as u32,(wh as u32)>>16)).unwrap_or((x>>16,y>>16,a[3] as u32,a[4] as u32));
            let width=f64::from(a[3] as u32)+f64::from(tw.wrapping_sub(a[3] as u32) as i32)*t;
            let height=f64::from(a[4] as u32)+f64::from(th.wrapping_sub(a[4] as u32) as i32)*t;
            let extent=[width,height];
            let dims=extent.map(|v|(v*65536.0).trunc());
            if dims.iter().any(|v|*v<131072.0){return Some(NativeAffineBackground::NoDraw);}
            if dims.iter().any(|v|*v>f64::from(u32::MAX)){return None;}
            let scale=|c:usize|((f64::from(size[c].wrapping_mul(0x10004))/extent[c]).trunc()) as u32;
            let scales=[scale(0),scale(1)];
            if scales.contains(&0){return Some(NativeAffineBackground::NoDraw);}
            let pos=[f64::from(x)+f64::from(tx.wrapping_shl(16).wrapping_sub(x))*t,
                f64::from(y)+f64::from(ty.wrapping_shl(16).wrapping_sub(y))*t];
            if pos.iter().any(|v|*v<f64::from(i32::MIN)||*v>f64::from(i32::MAX)){return None;}
            let center=|c:usize|{
                let correction=if scales[c]<65536{((65536.0/f64::from(scales[c])-1.0)*32768.0).trunc() as i32}else{0};
                (pos[c] as i32).wrapping_add((dims[c] as u32>>1) as i32).wrapping_add(correction)
            };
            ([center(0),center(1)],scales,0,true)
        }else{
            let (base,angle)=p.properties.get(&0x101).copied().unwrap_or((a[1],a[2]));
            let (delta,rotation_delta)=p.properties.get(&0x80).copied().unwrap_or_default();
            let mut scale=base as u32;
            if delta!=0&&level!=0{
                if delta==i32::MIN{return None;}
                let wave=libm::sin(f64::from(level)*std::f64::consts::PI/512.0)*256.0;
                let sign=if delta<0{1.0}else{-1.0};let magnitude=f64::from(delta.unsigned_abs());
                let ratio=sign*(256.0-wave)/256.0+f64::from(delta)/(magnitude-(magnitude-65536.0)*wave/256.0);
                let v=ratio*65536.0+f64::from(scale);
                if !v.is_finite()||v.abs()>f64::from(u32::MAX){return None;}
                scale=v.trunc() as i64 as u32;
            }
            if scale==0{return Some(NativeAffineBackground::NoDraw);}
            let rotation=angle.wrapping_add(((i64::from(rotation_delta)*i64::from(level))>>8) as i32);
            (source_extent.map(|v|(v*32768.0) as i32),[scale,scale],rotation,false)
        };
        let dest=[0,0,size[0] as i32,size[1] as i32];
        let offset=[-f64::from(size[0])*0.5,-f64::from(size[1])*0.5];
        graph::native_fixed16_inverse(dest,pivot,offset,rotation,scales,bilinear,1,false,true).map(NativeAffineBackground::Copy)
    }

    /// Effective native BackDST wrapper dispatch. At either dual-map
    /// endpoint only the selected full-map kernel is sampled, while the
    /// original subclass still validates every bound map generation.
    pub(super) fn native_backdst_parameters(&self,object:i32)->Option<NativeDisplacementSources>{
        let p=self.graph_object_properties.get(&object)?;
        let state=self.background_effects.get(&object)?;
        if p.background?.class!=NativeBackgroundClass::BackDst||state.selector!=0x45
            ||[p.alpha_parameter(),p.mask_alpha,p.alpha_multiplier].iter().any(|v|!(0..=256).contains(v)){return None;}
        let level=p.transparency_parameter() as u16;
        let first=state.args[1];
        let second=(state.args[2]!=-1).then_some(state.args[2]);
        Some(native_displacement_selection(level,first,second,state.args[4]!=0))
    }

    pub(super) fn native_displacement_key(bitmap:i32)->String{format!("runtime:displacement-map:{bitmap}")}

    fn prepare_native_displacement_inputs(&mut self,object:i32)->Option<Vec<u64>>{
        let sources=self.native_backdst_parameters(object)?;
        self.prepare_native_displacement_sources(sources)
    }

    pub(super) fn prepare_native_displacement_sources(&mut self,sources:NativeDisplacementSources)->Option<Vec<u64>>{
        let mut receipt=vec![u64::from(sources.level),u64::from(sources.bilinear)];
        for bitmap in [sources.map,sources.other].into_iter().flatten(){
            let key=Self::native_displacement_key(bitmap);
            let revision=self.effects.native_displacement_revision(bitmap)?;
            if self.graph_image_revisions.get(&key)!=Some(&revision){
                let image=self.effects.native_displacement_table(bitmap)?;
                self.store_graph_image_at_revision(key.clone(),image,revision);
            }
            receipt.extend([bitmap as u64,revision]);
        }
        Some(receipt)
    }

    pub(super) fn native_backgrd_parameters(&self,object:i32)->Option<crate::render::shared::NativeRgbxHorizontalFilter>{
        let p=self.graph_object_properties.get(&object)?;
        let state=self.background_effects.get(&object)?;
        if p.background?.class!=NativeBackgroundClass::BackGrd||state.selector!=0x46
            ||[p.alpha_parameter(),p.mask_alpha,p.alpha_multiplier].iter().any(|v|!(0..=256).contains(v))
            ||!matches!(state.args[1],0|1){return None;}
        // Native 420810 GetMaskAlpha's mode-specific selector, not
        // generic opacity or the unscaled stored alpha.
        Some(crate::render::shared::NativeRgbxHorizontalFilter{
            level:p.transparency_parameter() as u16,clamp_edges:state.args[1]==1})
    }

    /// Native BackMsc checks the primary generation first. It checks
    /// the independent secondary only for linkage, and skips a stale
    /// secondary instead of invalidating the primary draw.
    pub(super) fn native_backmsc_parameters(&self,object:i32)->Option<(u16,bool,bool)>{
        let p=self.graph_object_properties.get(&object)?;
        let state=self.background_effects.get(&object)?;
        if p.background?.class!=NativeBackgroundClass::BackMsc||state.selector!=0x4A
            ||[p.alpha_parameter(),p.mask_alpha,p.alpha_multiplier].iter().any(|v|!(0..=256).contains(v))
            ||!matches!(state.args[2],0|1)||!matches!(state.args[4],0|1){return None;}
        Some((p.transparency_parameter() as u16,state.args[2]==1,state.args[4]==1))
    }

    /// Source role derives from the configure-time handle and generation,
    /// never from texture-key equality (front and back can alias).
    pub(super) fn native_backmsc_secondary(&self,object:i32)->Option<MosaicSecondary>{
        let (_,_,linked)=self.native_backmsc_parameters(object)?;
        if !linked{return None;}
        let state=self.background_effects.get(&object)?;
        match state.args[1] {
            id @ (0x7000|0x7001)=>Some(MosaicSecondary::Solid(if id==0x7001{255}else{0})),
            bitmap=>{
                let &(id,generation)=state.bindings.get(1)?;
                if id!=bitmap||self.graph_resources.get(&id)?.generation!=generation||self.bitmap_formats.get(&id)!=Some(&1){return None;}
                let (key,region)=self.resource_image_region(id)?;
                Some(MosaicSecondary::Bitmap{key:key.to_owned(),region})
            }
        }
    }

    pub(super) fn background_effect_bindings_current(&self, object: i32) -> bool {
        if self.native_host_plan_enabled&&matches!(self.graph90_background_class(object),Some(NativeBackgroundClass::BackD|NativeBackgroundClass::BackDst|NativeBackgroundClass::BackGrd|NativeBackgroundClass::BackStr|NativeBackgroundClass::BackRtt|NativeBackgroundClass::BackMsc)){
            return self.native_background_effect_source(object).is_some();
        }
        self.background_effects.get(&object).is_none_or(|state| {
            state.bindings.iter().all(|&(bitmap, generation)| {
                self.graph_resources
                    .get(&bitmap)
                    .is_some_and(|r| r.generation == generation)
            })
        })
    }

    /// The VM can replace a native source after its timeline tick.
    /// Refresh exact direct source receipts before the same presentation
    /// boundary so no extra idle frame is submitted one callback later.
    pub(super) fn refresh_native_selected_backgrounds(&mut self){
        if !self.native_host_plan_enabled{return;}
        self.refresh_native_backs_sources();
        let owners=self.background_effects.iter().filter_map(|(&owner,state)|
            matches!(state.selector,0x44|0x45|0x46|0x48|0x49|0x4A).then_some(owner)).collect::<Vec<_>>();
        for owner in owners{self.refresh_background_effect(owner);}
    }

    pub(super) fn refresh_background_effect(&mut self, object: i32) -> bool {
        let Some(state) = self.background_effects.get(&object).cloned() else {
            return false;
        };
        if self.graph90_background_class(object)
            != NativeBackgroundClass::for_graph90_selector(state.selector)
        {
            return false;
        }
        let Some(properties) = self.graph_object_properties.get(&object) else {
            return false;
        };
        let alpha = properties.alpha_parameter();
        if self.native_host_plan_enabled&&matches!(state.selector,0x44|0x45|0x46|0x48|0x49|0x4A){
            let Some(bitmap)=self.native_background_effect_source(object) else{
                if self.graph_layers.remove(&object).is_some(){self.graph_redraw_requested.get_or_insert(false);}
                return false;
            };
            if matches!(state.selector,0x48|0x49)&&self.bitmap_formats.get(&bitmap)!=Some(&1){
                if self.graph_layers.remove(&object).is_some(){self.graph_redraw_requested.get_or_insert(false);}
                return true;
            }
            let displacement=if state.selector==0x45{
                self.prepare_native_displacement_inputs(object).unwrap_or_else(||vec![u64::MAX])
            }else{Vec::new()};
            let receipt=|layer:&RuntimeGraphLayer|(layer.key.clone(),layer.src_x,layer.src_y,layer.width,layer.height);
            let prior=self.graph_layers.get(&object).map(receipt);
            let retained_position=(state.selector==0x48).then(|| self.graph_object_properties.get(&object).and_then(|p|p.background).map(|b|b.position)).flatten();
            if !self.graph90_sync_primary_layer(object,bitmap,0,0){return false;}
            if let Some(position)=retained_position{if let Some(background)=self.graph_object_properties.get_mut(&object).and_then(|p|p.background.as_mut()){background.position=position;}}
            if self.graph_layers.get(&object).map(receipt)!=prior{self.graph_redraw_requested.get_or_insert(false);}
            // Only selected native texture bytes and actual filter/input
            // parameters dirty a frame. Unselected table edits are quiet.
            let mut signature=vec![self.graph_layers.get(&object).and_then(|l|self.graph_image_revisions.get(&l.key)).copied().unwrap_or(0)];
            signature.extend(displacement);
            if matches!(state.selector,0x48|0x49){
                match self.native_affine_background(object,[self.screen_width as u32,self.screen_height as u32]){
                    Some(NativeAffineBackground::Copy(axis))=>{
                        signature.extend(axis.start_q16.into_iter().chain(axis.step_x_q16).chain(axis.step_y_q16).map(|v|v as u64));
                        signature.push(u64::from(axis.bilinear_q4));
                    },
                    Some(NativeAffineBackground::NoDraw)=>signature.push(u64::MAX-1),
                    None=>signature.push(u64::MAX),
                }
            }
            if state.selector==0x46{
                signature.extend(self.native_backgrd_parameters(object).map_or([u64::MAX,0],|filter|
                    [u64::from(filter.level),u64::from(filter.clamp_edges)]));
            }
            if state.selector==0x4A{
                signature.extend(self.native_backmsc_parameters(object).map_or([u64::MAX,0,0],|(level,style,linked)|
                    [u64::from(level),u64::from(style),u64::from(linked)]));
                match self.native_backmsc_secondary(object){
                    Some(MosaicSecondary::Solid(value))=>signature.extend([1,u64::from(value)]),
                    Some(MosaicSecondary::Bitmap{key,..})=>signature.extend([2,self.graph_image_revisions.get(&key).copied().unwrap_or(0)]),
                    None=>signature.push(0),
                }
            }
            if signature!=state.signature{
                self.background_effects.get_mut(&object).unwrap().signature=signature;
                self.graph_redraw_requested.get_or_insert(false);
            }
            return true;
        }
        let mut signature = vec![
            alpha as u64,
            self.effects.vector_revision,
            self.screen_width as u64,
            self.screen_height as u64,
        ];
        for &(bitmap, generation) in &state.bindings {
            let Some(resource) = self.graph_resources.get(&bitmap) else {
                self.graph_layers.remove(&object);
                return false;
            };
            if resource.generation != generation {
                self.graph_layers.remove(&object);
                return false;
            }
            signature.push(*self.graph_image_revisions.get(&resource.key).unwrap_or(&0));
        }
        for &property in &[0x80u32, 0x101, 0x102] {
            let (a, b) = properties
                .properties
                .get(&property)
                .copied()
                .unwrap_or_default();
            signature.extend([a as u64, b as u64]);
        }
        if let Some((x, y)) = properties.background.and_then(|b| b.integer_position()) {
            signature.extend([x as u64, y as u64]);
        }
        if state.signature == signature {
            return true;
        }
        let a = &state.args;
        let primary = if state.selector == 0x44 {
            let Some(&(bitmap, _)) = state.bindings.get(alpha as u32 as usize) else {
                self.graph_layers.remove(&object);
                return false;
            };
            self.graph_bitmap_image(bitmap)
        } else {
            self.graph_bitmap_image(a[0])
        };
        let Some(primary) = primary else {
            return false;
        };
        let z = properties.native.priority as i32;
        let mut image = match state.selector {
            0x44 => primary,
            0x45 => {
                let Some(image) = self.effects.warp_background_displacement(
                    &primary,
                    a[1],
                    (a[2] != -1).then_some(a[2]),
                    alpha,
                    a[4] != 0,
                ) else {
                    return false;
                };
                image
            }
            0x46 => native_horizontal_q16(&primary, alpha as u16, a[1] != 0),
            0x48 => {
                let (x, y) = properties
                    .background
                    .and_then(|b| b.integer_position())
                    .unwrap_or((a[1].wrapping_shl(16), a[2].wrapping_shl(16)));
                let target = properties.properties.get(&0x102).copied();
                let (tx, ty, tw, th) = target
                    .map(|(xy, wh)| {
                        (
                            (xy as i16) as i32,
                            (xy >> 16) as i16 as i32,
                            (wh as u16) as i32,
                            (wh as u32 >> 16) as i32,
                        )
                    })
                    .unwrap_or((x >> 16, y >> 16, a[3], a[4]));
                let t = alpha as u32 as f64 / 256.0;
                let w = a[3] as u32 as f64 + tw.wrapping_sub(a[3]) as f64 * t;
                let h = a[4] as u32 as f64 + th.wrapping_sub(a[4]) as f64 * t;
                let ox = (x as f64 + (tx.wrapping_shl(16).wrapping_sub(x)) as f64 * t) / 65536.0;
                let oy = (y as f64 + (ty.wrapping_shl(16).wrapping_sub(y)) as f64 * t) / 65536.0;
                native_stretch_background(
                    &primary,
                    [self.screen_width as u32, self.screen_height as u32],
                    [ox, oy, w, h],
                )
            }
            0x49 => {
                let (scale, angle) = properties
                    .properties
                    .get(&0x101)
                    .copied()
                    .unwrap_or((a[1], a[2]));
                let (delta_scale, delta_angle) = properties
                    .properties
                    .get(&0x80)
                    .copied()
                    .unwrap_or_default();
                let alpha = alpha as u32;
                let mut scale = scale as u32;
                if delta_scale != 0 && alpha != 0 {
                    let wave = (alpha as f64 * std::f64::consts::PI / 512.0).sin() * 256.0;
                    let sign = if delta_scale < 0 { 1.0 } else { -1.0 };
                    let magnitude = delta_scale.unsigned_abs() as f64;
                    let ratio = sign * (256.0 - wave) / 256.0
                        + delta_scale as f64 / (magnitude - (magnitude - 65536.0) * wave / 256.0);
                    scale = (ratio * 65536.0 + scale as f64) as i64 as u32;
                }
                let angle = angle.wrapping_add(
                    ((delta_angle as u64).wrapping_mul(u64::from(alpha)) >> 8) as i32,
                );
                native_rotate_background(
                    &primary,
                    [self.screen_width as u32, self.screen_height as u32],
                    scale,
                    angle,
                )
            }
            0x4A => {
                let mut image = DecodedImage {
                    width: primary.width,
                    height: primary.height,
                    rgba: vec![0; primary.rgba.len()],
                };
                if a[4] == 1 {
                    match a[1] {
                        0x7000 => image
                            .rgba
                            .as_chunks_mut::<4>()
                            .0
                            .iter_mut()
                            .for_each(|p| *p = [0, 0, 0, 255]),
                        0x7001 => image.rgba.fill(255),
                        bitmap => {
                            if let Some(other) = self.graph_bitmap_image(bitmap) {
                                native_mosaic_into(&mut image, &other, 256 - alpha, 0);
                            }
                        }
                    }
                }
                native_mosaic_into(
                    &mut image,
                    &primary,
                    alpha,
                    if a[4] == 1 { alpha } else { 0 },
                );
                image
            }
            _ => return false,
        };
        // These subclasses write the destination directly. Their alpha
        // selects an effect state, rather than ordinary sprite transparency.
        for pixel in image.rgba.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        let key = format!("runtime:background-effect:{object}");
        let width = image.width as f32;
        let height = image.height as f32;
        self.store_graph_image(key.clone(), image);
        self.graph_layers.insert(
            object,
            RuntimeGraphLayer {
                hit_id: object,
                owner_object: Some(object),
                key,
                target_surface: None,
                x: 0.0,
                y: 0.0,
                width,
                height,
                src_x: 0.0,
                src_y: 0.0,
                opacity: 1.0,
                z,
                enabled: true,
                draw_enabled: true,
                transform_x: 0.0,
                transform_y: 0.0,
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
        self.background_effects.get_mut(&object).unwrap().signature = signature;
        self.graph_redraw_requested.get_or_insert(false);
        true
    }
}

/// 414540/414700: exact signed-window address with unsigned lane sum
/// and unsigned high16 multiply. Level zero is the wrapper's literal
/// copy. Each tap truncates its low bit *before* summation.
pub(super) fn native_horizontal_q16(source:&DecodedImage,level:u16,clamp:bool)->DecodedImage{
    if level==0||source.width==0||source.height==0{return source.clone();}
    let radius=i32::from(level.min(255));let count=(2*radius+1) as u32;
    let reciprocal=(131072/count+2)&65535;
    let width=source.width as i32;
    let mut output=source.clone();
    for y in 0..source.height as usize{
        let fetch=|x:i32|-> [u32;4]{
            let x=if clamp{x.clamp(0,width-1)}else if !(0..width).contains(&x){return [0;4];}else{x};
            let at=(y*width as usize+x as usize)*4;
            std::array::from_fn(|i|u32::from(source.rgba[at+i])>>1)
        };
        let mut sum=[0u32;4];
        for x in -radius..=radius{
            let v=fetch(x);for i in 0..4{sum[i]+=v[i];}
        }
        for x in 0..width{
            let at=(y*width as usize+x as usize)*4;
            let old=fetch(x-radius);let next=fetch(x+radius+1);
            for i in 0..4{
                output.rgba[at+i]=(((sum[i]&65535)*reciprocal)>>16).min(255) as u8;
                sum[i]=sum[i]-old[i]+next[i];
            }
        }
    }
    output
}

pub(super) fn native_horizontal_blur(source: &DecodedImage, alpha: i32, clamp: bool) -> DecodedImage {
    let radius = (alpha as u32).min(255) as i32;
    if radius == 0 {
        return source.clone();
    }
    let count = 2 * radius + 1;
    let shift = if count < 64 {
        0
    } else if count < 128 {
        1
    } else {
        2
    };
    let reciprocal = 0x10003 / count;
    let mut output = source.clone();
    for y in 0..source.height as usize {
        let sample = |x: i32, c: usize| -> i32 {
            let x = if clamp {
                x.clamp(0, source.width as i32 - 1)
            } else if x < 0 || x >= source.width as i32 {
                return 0;
            } else {
                x
            };
            i32::from(source.rgba[(y * source.width as usize + x as usize) * 4 + c]) >> shift
        };
        let mut sums = [0i32; 4];
        for dx in -radius..=radius {
            for c in 0..4 {
                sums[c] += sample(dx, c);
            }
        }
        for x in 0..source.width as i32 {
            for c in 0..4 {
                output.rgba[(y * source.width as usize + x as usize) * 4 + c] =
                    ((((sums[c] as i16 as i32) * reciprocal) >> 16) << shift).clamp(0, 255) as u8;
                sums[c] -= sample(x - radius, c);
                sums[c] += sample(x + radius + 1, c);
            }
        }
    }
    output
}

/// Script-visible snapshot of one source-qualified native mosaic pass.
/// Work is proportional to actual pixels, not a per-output block scan.
/// The source starts at its own descriptor origin, independent of the
/// destination clip; alpha is the unused byte of the RGBX target.
pub(super) fn native_mosaic_rgbx(
    destination:&mut DecodedImage,source:&DecodedImage,source_rect:RuntimeClipRect,
    dest_rect:RuntimeClipRect,filter:crate::render::shared::NativeRgbxMosaic,
)->bool{
    let src=[source_rect.x,source_rect.y,source_rect.width,source_rect.height];
    let dst=[dest_rect.x,dest_rect.y,dest_rect.width,dest_rect.height];
    if src.into_iter().chain(dst).any(|v|!v.is_finite()||v.fract()!=0.0||v<0.0){return false;}
    let [sx,sy,sw,sh]=src.map(|v|v as usize);
    let [dx,dy,dw,dh]=dst.map(|v|v as usize);
    if sx+sw>source.width as usize||sy+sh>source.height as usize
        ||dx+dw>destination.width as usize||dy+dh>destination.height as usize
        ||filter.level>256||filter.transparency>256{return false;}
    if filter.transparency==256{return true;}
    // Native p0 delegates to the copy/Q7 kernel that processes the entire
    // source. Do not derive that semantics from the bounded mosaic branch.
    if filter.level==0&&(dw<sw||dh<sh){return false;}
    let (w,h)=(dw.min(sw),dh.min(sh));
    let block=usize::from(filter.level)+1;
    let average=|sum:u32,count:usize| -> u32 {
        let coefficient=(65536/count as u32+1).min(65535);
        (sum*coefficient+coefficient+1)>>16
    };
    let pixel=|x:usize,y:usize,c:usize|u32::from(source.rgba[((sy+y)*source.width as usize+sx+x)*4+c]);
    let (weight,shift)=if block==1{(i32::from(filter.transparency)>>1,7)}else{(i32::from(filter.transparency),8)};
    for y in (0..h).step_by(block){for x in (0..w).step_by(block){
        let (bw,bh)=(block.min(w-x),block.min(h-y));
        let color:[i32;3]=if filter.average&&block>1{
            std::array::from_fn(|c|{
                let vertical=(0..bh).map(|row|{
                    let sum=(0..bw).map(|col|pixel(x+col,y+row,c)).sum::<u32>()&65535;
                    average(sum,bw)
                }).sum::<u32>().min(32767);
                average(vertical,bh) as i32
            })
        }else{std::array::from_fn(|c|pixel(x,y,c) as i32)};
        for row in 0..bh{for col in 0..bw{
            let i=((dy+y+row)*destination.width as usize+dx+x+col)*4;
            for (c,value) in color.into_iter().enumerate(){
                let d=i32::from(destination.rgba[i+c]);
                destination.rgba[i+c]=(value+(((d-value)*weight)>>shift)).clamp(0,255) as u8;
            }
            destination.rgba[i+3]=255;
        }}
    }}
    true
}

#[cfg(test)]
#[test]
fn exact_mosaic_native_unsigned_word_and_signed_vertical_boundaries(){
    use crate::render::shared::NativeRgbxMosaic;
    let rect=|w,h|RuntimeClipRect{x:0.0,y:0.0,width:w as f32,height:h as f32};
    let source=DecodedImage{width:257,height:1,rgba:[255,255,255,255].repeat(257)};
    let mut dst=DecodedImage{width:257,height:1,rgba:[0,0,0,255].repeat(257)};
    assert!(native_mosaic_rgbx(&mut dst,&source,rect(257,1),rect(257,1),
        NativeRgbxMosaic{level:256,average:true,transparency:128}));
    // 257 taps at255 yield intermediate256. Do not saturate before
    // Q8 destination interpolation; the correct result is 128, not127.
    assert_eq!(dst.rgba,[128,128,128,255].repeat(257));
    let source=DecodedImage{width:257,height:257,rgba:[255,253,199,255].repeat(257*257)};
    let mut dst=DecodedImage{width:257,height:257,rgba:[0,0,0,255].repeat(257*257)};
    assert!(native_mosaic_rgbx(&mut dst,&source,rect(257,257),rect(257,257),
        NativeRgbxMosaic{level:256,average:true,transparency:0}));
    // Native 32767 vertical packed-word saturation: all three
    // high channels map to128, unlike mathematical average.
    assert_eq!(dst.rgba,[128,128,128,255].repeat(257*257));
    let source=DecodedImage{width:1,height:1,rgba:vec![0,255,200,255]};
    let mut dst=DecodedImage{width:1,height:1,rgba:vec![255,0,1,255]};
    assert!(native_mosaic_rgbx(&mut dst,&source,rect(1,1),rect(1,1),
        NativeRgbxMosaic{level:0,average:true,transparency:27}));
    assert_eq!(dst.rgba,vec![25,229,179,255]);
}

fn native_mosaic_into(
    destination: &mut DecodedImage,
    source: &DecodedImage,
    block_parameter: i32,
    transparency: i32,
) {
    let block = (block_parameter as u32).saturating_add(1).max(1);
    for y in 0..destination.height {
        for x in 0..destination.width {
            let sx = (x / block * block).min(source.width - 1);
            let sy = (y / block * block).min(source.height - 1);
            let src = (sy as usize * source.width as usize + sx as usize) * 4;
            let dst = (y as usize * destination.width as usize + x as usize) * 4;
            for c in 0..4 {
                let s = i32::from(source.rgba[src + c]);
                let d = i32::from(destination.rgba[dst + c]);
                destination.rgba[dst + c] = (s + ((d - s) * transparency >> 8)).clamp(0, 255) as u8;
            }
        }
    }
}

pub(super) fn native_rotate_background(
    source: &DecodedImage,
    size: [u32; 2],
    scale: u32,
    angle: i32,
) -> DecodedImage {
    let mut image = DecodedImage {
        width: size[0],
        height: size[1],
        rgba: vec![0; size[0] as usize * size[1] as usize * 4],
    };
    if scale == 0 {
        return image;
    }
    let theta = -(angle as f64) * std::f64::consts::PI / (180.0 * 65536.0);
    let (sin, cos) = theta.sin_cos();
    let inverse = 65536.0 / scale as f64;
    let left = -((size[0] - 1) as f64) * 0.5;
    let top = (size[1] - 1) as f64 * 0.5;
    let start_x = ((left * cos - top * sin) * inverse * 65536.0 + source.width as f64 * 32768.0)
        as i64 as i32;
    let start_y = ((top * cos + left * sin) * -inverse * 65536.0 + source.height as f64 * 32768.0)
        as i64 as i32;
    let dx = [
        (cos * inverse * 65536.0) as i64 as i32,
        (-sin * inverse * 65536.0) as i64 as i32,
    ];
    let dy = [
        (sin * inverse * 65536.0) as i64 as i32,
        (cos * inverse * 65536.0) as i64 as i32,
    ];
    for y in 0..size[1] {
        for x in 0..size[0] {
            let sx = start_x
                .wrapping_add(dx[0].wrapping_mul(x as i32))
                .wrapping_add(dy[0].wrapping_mul(y as i32));
            let sy = start_y
                .wrapping_add(dx[1].wrapping_mul(x as i32))
                .wrapping_add(dy[1].wrapping_mul(y as i32));
            if sx >= 0
                && sy >= 0
                && (sx >> 16) < source.width as i32
                && (sy >> 16) < source.height as i32
            {
                let src = ((sy as usize >> 16) * source.width as usize + (sx as usize >> 16)) * 4;
                let dst = (y as usize * size[0] as usize + x as usize) * 4;
                image.rgba[dst..dst + 4].copy_from_slice(&source.rgba[src..src + 4]);
            }
        }
    }
    image
}

fn native_stretch_background(
    source: &DecodedImage,
    size: [u32; 2],
    rect: [f64; 4],
) -> DecodedImage {
    let mut image = DecodedImage {
        width: size[0],
        height: size[1],
        rgba: vec![0; size[0] as usize * size[1] as usize * 4],
    };
    let [x, y, w, h] = rect;
    if w < 2.0 || h < 2.0 {
        return image;
    }
    let scale_x = (source.width.wrapping_mul(0x10004) as f64 / w) as u32;
    let scale_y = (source.height.wrapping_mul(0x10004) as f64 / h) as u32;
    if scale_x == 0 || scale_y == 0 {
        return image;
    }
    let ix = 65536.0 / scale_x as f64;
    let iy = 65536.0 / scale_y as f64;
    let start = [
        (x * 65536.0 + w * 32768.0 - size[0] as f64 * 32768.0 * ix
            + if scale_x < 65536 {
                (ix * 0.5 - 0.5) * 65536.0
            } else {
                0.0
            }) as i64 as i32,
        (y * 65536.0 + h * 32768.0 - size[1] as f64 * 32768.0 * iy
            + if scale_y < 65536 {
                (iy * 0.5 - 0.5) * 65536.0
            } else {
                0.0
            }) as i64 as i32,
    ];
    let step = [(ix * 65536.0) as i32, (iy * 65536.0) as i32];
    for y in 0..size[1] {
        for x in 0..size[0] {
            let sx = start[0].wrapping_add(step[0].wrapping_mul(x as i32));
            let sy = start[1].wrapping_add(step[1].wrapping_mul(y as i32));
            let p = sample_background_pixel(
                source,
                sx >> 16,
                sy >> 16,
                ((sx as u32 >> 9) & 127) as i32,
                ((sy as u32 >> 9) & 127) as i32,
                128,
            );
            let dst = (y as usize * size[0] as usize + x as usize) * 4;
            image.rgba[dst..dst + 4].copy_from_slice(&p);
        }
    }
    image
}

#[inline]
pub(super) fn sample_background_pixel(
    source: &DecodedImage,
    x: i32,
    y: i32,
    fx: i32,
    fy: i32,
    denominator: i32,
) -> [u8; 4] {
    let (width, height) = (source.width as i32, source.height as i32);
    let pixel = |x: i32, y: i32| -> [u8; 4] {
        if x < 0 || y < 0 || x >= width || y >= height {
            return [0; 4];
        }
        let i = (y as usize * source.width as usize + x as usize) * 4;
        source.rgba[i..i + 4].try_into().unwrap()
    };
    // With no fraction both lerps return the top-left tap exactly
    // (`b + ((a - b) * d >> log2 d) == a`), whatever its neighbours hold.
    if fx == 0 && fy == 0 {
        return pixel(x, y);
    }
    let (a, b, c, d) = if x >= 0 && y >= 0 && x + 1 < width && y + 1 < height {
        let i = (y as usize * source.width as usize + x as usize) * 4;
        let j = i + source.width as usize * 4;
        let row0: &[u8; 8] = source.rgba[i..i + 8].try_into().unwrap();
        let row1: &[u8; 8] = source.rgba[j..j + 8].try_into().unwrap();
        let tap = |row: &[u8; 8], k: usize| -> [u8; 4] { [row[k], row[k + 1], row[k + 2], row[k + 3]] };
        (tap(row0, 0), tap(row0, 4), tap(row1, 0), tap(row1, 4))
    } else {
        (pixel(x, y), pixel(x + 1, y), pixel(x, y + 1), pixel(x + 1, y + 1))
    };
    let shift = denominator.trailing_zeros();
    std::array::from_fn(|i| {
        let top =
            i32::from(b[i]) + ((i32::from(a[i]) - i32::from(b[i])) * (denominator - fx) >> shift);
        let bottom =
            i32::from(d[i]) + ((i32::from(c[i]) - i32::from(d[i])) * (denominator - fx) >> shift);
        (bottom + ((top - bottom) * (denominator - fy) >> shift)).clamp(0, 255) as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn background_families_materialize_and_keep_effect_alpha_separate() {
        let manager = ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api = RuntimeTraceApi::new(manager);
        api.screen_width = 2;
        api.screen_height = 2;
        let pixels = vec![10, 0, 0, 255, 20, 0, 0, 255, 30, 0, 0, 255, 40, 0, 0, 255];
        for (bitmap, key, format) in [
            (1, "test:bg-primary", 1),
            (2, "test:bg-second", 1),
            (3, "test:bg-map", 4),
        ] {
            api.store_graph_image(
                key.into(),
                DecodedImage {
                    width: 2,
                    height: 2,
                    rgba: if bitmap == 2 {
                        vec![255; 16]
                    } else {
                        pixels.clone()
                    },
                },
            );
            api.graph_resources
                .insert(bitmap, RuntimeGraphResource::whole(key.into()));
            api.bitmap_formats.insert(bitmap, format);
            api.bitmap_dimensions.insert(bitmap, (2, 2));
        }
        api.effects.create_displacement_map(3, 2, 2);
        for (selector, args) in [
            (0x44, vec![2, 0, 0]),
            (0x45, vec![1, 3, -1, 0, 0]),
            (0x46, vec![1, 0, 0]),
            (0x48, vec![1, 0, 0, 2, 2]),
            (0x49, vec![1, 65536, 0]),
            (0x4A, vec![1, 0x7000, 0, 0, 1]),
        ] {
            api.configure_background_effect(selector, &args, &[1, 2])
                .unwrap();
            let object = *api.background_effects.keys().next().unwrap();
            let layer = &api.graph_layers[&object];
            // 414EA0 uses 0x10004 scale and truncates its 7-bit bilinear
            // weights, so the nominal identity stretch loses these low bits.
            let expected = if selector == 0x48 {
                vec![10, 0, 0, 255, 19, 0, 0, 255, 29, 0, 0, 255, 38, 0, 0, 255]
            } else {
                pixels.clone()
            };
            assert_eq!(
                api.graph_images[&layer.key].rgba, expected,
                "selector {selector:02X}"
            );
            assert_eq!(api.graph_object_properties[&object].opacity(), 1.0);
        }
    }
}
