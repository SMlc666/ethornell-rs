use super::*;
use crate::runtime::snapshot::TextNodeShadow;
use crate::render::TextGlow;

const MAX_FRAME_ITEMS: usize = 65_536;
const MAX_FRAME_TEXTURE_BYTES: usize = 256 * 1024 * 1024;
const MAX_FRAME_TEXT_BYTES: usize = 8 * 1024 * 1024;
const TEXTURE_CACHE_GRACE_FRAMES: u64 = 120;

/// Texture realization is independent of native frame planning. A renderer
/// may upload real device objects, or a host may retain immutable texture
/// revisions for its own compositor. The native draw tree is compiled once.
pub(crate) trait FrameTextureSink {
    fn insert_rgba(&mut self, image: &DecodedImage) -> Result<TextureHandle>;
    fn insert_opaque_rgba(&mut self, image: &DecodedImage) -> Result<TextureHandle>;
    fn update_rgba(&mut self, handle: &TextureHandle, image: &DecodedImage) -> Result<TextureHandle>;
    fn update_opaque_rgba(&mut self, handle: &TextureHandle, image: &DecodedImage) -> Result<TextureHandle>;
    fn remove_texture(&mut self, id: crate::render::TextureId);
    fn set_raster_wait(&mut self, enabled: bool);
    fn invalidate_presentation(&mut self);
    fn retained_invalidation(&self) -> bool;
    fn retain_idle_textures(&self) -> bool;
    fn requires_complete_resources(&self) -> bool;
    fn supports_direct_rgbx_transition(&self) -> bool { false }
    fn cache_byte_limit(&self) -> usize;
}

#[cfg(gpu_host)]
impl FrameTextureSink for Renderer<'_> {
    fn insert_rgba(&mut self, image: &DecodedImage) -> Result<TextureHandle> { Renderer::insert_rgba(self, image) }
    fn insert_opaque_rgba(&mut self, image: &DecodedImage) -> Result<TextureHandle> { Renderer::insert_opaque_rgba(self, image) }
    fn update_rgba(&mut self, handle: &TextureHandle, image: &DecodedImage) -> Result<TextureHandle> { Renderer::update_rgba(self, handle, image) }
    fn update_opaque_rgba(&mut self, handle: &TextureHandle, image: &DecodedImage) -> Result<TextureHandle> { Renderer::update_opaque_rgba(self, handle, image) }
    fn remove_texture(&mut self, id: crate::render::TextureId) { Renderer::remove_texture(self, id); }
    fn set_raster_wait(&mut self, enabled: bool) {
        #[cfg(not(console_backend))]
        Renderer::set_raster_wait(self, enabled);
        #[cfg(console_backend)]
        let _ = enabled;
    }
    fn invalidate_presentation(&mut self) {
        #[cfg(not(console_backend))]
        Renderer::invalidate_presentation(self);
    }
    fn retained_invalidation(&self) -> bool { !cfg!(console_backend) }
    fn retain_idle_textures(&self) -> bool { !cfg!(console_backend) }
    fn requires_complete_resources(&self) -> bool { false }
    fn cache_byte_limit(&self) -> usize { MAX_FRAME_TEXTURE_BYTES }
}

#[derive(Default)]
pub(crate) struct FramePresenter {
    schedule: presentation::FrameSchedule,
    scene: Vec<RenderCommand>,
    movie_texture: Option<(String, CachedGraphTexture)>,
    frame_counter: u64,
}

fn clear_frame() -> Vec<RenderCommand> {
    vec![RenderCommand::Clear { color: [0.0, 0.0, 0.0, 1.0] }]
}

/// Keep the last submitted scene while global DirectShow samples own the
/// presentation surface. Bitmap-backed samples remain ordinary scene inputs.
pub(crate) fn prepare_frame(
    renderer: &mut impl FrameTextureSink,
    api: &mut RuntimeTraceApi,
    textures: &mut BTreeMap<String, CachedGraphTexture>,
    presenter: &mut FramePresenter,
) -> Result<Option<Vec<RenderCommand>>> {
    if api.native_system.raster_wait == RasterWaitVariant::Reconfigure {
        renderer.set_raster_wait(api.native_system.raster_wait_enabled != 0);
    }
    let plan = presenter.schedule.plan(api);
    if !plan.present {
        return Ok(None);
    }
    if renderer.retained_invalidation() && !plan.movie_active && api.graph_force_present != 0 {
        renderer.invalidate_presentation();
        if !plan.refresh_scene && !presenter.schedule.showing_movie() {
            return Ok(None);
        }
    }
    if plan.refresh_scene {
        presenter.frame_counter = presenter.frame_counter.saturating_add(1);
        presenter.scene = prepare_scene_frame(renderer, api, textures, presenter.frame_counter)?;
    }
    let commands = if plan.movie_active {
        let mut commands = clear_frame();
        if let Some(item) = api.directshow_movie_draw_item() {
            let image = api.graph_images.get(&item.key).expect("movie draw image");
            check_frame_budget(2, image_bytes(image)?, 0)?;
            let revision = api.graph_image_revision(&item.key);
            if presenter.movie_texture.as_ref().is_some_and(|(key, _)| *key != item.key)
                && let Some((_, old)) = presenter.movie_texture.take()
            {
                renderer.remove_texture(old.handle.id);
            }
            match presenter.movie_texture.as_mut() {
                Some((_, cached)) if cached.revision != revision => {
                    cached.handle = renderer.update_opaque_rgba(&cached.handle, image)?;
                    cached.revision = revision;
                }
                Some(_) => {}
                None => {
                    presenter.movie_texture = Some((item.key.clone(), CachedGraphTexture {
                        handle: renderer.insert_opaque_rgba(image)?,
                        revision,
                        last_used_frame: presenter.frame_counter,
                        bytes: image.rgba.len(),
                    }));
                }
            }
            let (_, cached) = presenter.movie_texture.as_ref().expect("movie texture");
            commands.push(texture_command(&item, &cached.handle, graph_render_z(item.z), None));
        }
        commands
    } else {
        if let Some((_, old)) = presenter.movie_texture.take() {
            renderer.remove_texture(old.handle.id);
        }
        if presenter.scene.is_empty() { clear_frame() } else { presenter.scene.clone() }
    };
    presenter.schedule.commit(plan);
    Ok(Some(commands))
}

fn check_frame_budget(count: usize, texture_bytes: usize, text_bytes: usize) -> Result<()> {
    if count > MAX_FRAME_ITEMS
        || texture_bytes > MAX_FRAME_TEXTURE_BYTES
        || text_bytes > MAX_FRAME_TEXT_BYTES
    {
        return Err(EthornellError::Other(
            "frame presentation budget exceeded".into(),
        ));
    }
    Ok(())
}

fn image_bytes(image: &DecodedImage) -> Result<usize> {
    let bytes = (image.width as usize)
        .checked_mul(image.height as usize)
        .and_then(|n| n.checked_mul(4));
    match bytes {
        Some(bytes) if image.width > 0 && image.height > 0 && bytes == image.rgba.len() => {
            Ok(bytes)
        }
        _ => Err(EthornellError::Other(
            "invalid frame RGBA image dimensions".into(),
        )),
    }
}

fn validate_text(text: &str, size: f32) -> Result<()> {
    if !size.is_finite() || !(0.0..=1024.0).contains(&size) || text.len() > 256 * 1024 {
        return Err(EthornellError::Other(
            "frame text raster budget exceeded".into(),
        ));
    }
    Ok(())
}

/// One compositor for the window and host-driven frontends. Texture revisions,
/// flattened display priority, bitmap alpha/blending, clipped text and ruby all
/// originate in the same native display tree.
fn prepare_scene_frame(
    renderer: &mut impl FrameTextureSink,
    api: &mut RuntimeTraceApi,
    textures: &mut BTreeMap<String, CachedGraphTexture>,
    frame_counter: u64,
) -> Result<Vec<RenderCommand>> {
    // Validate source budgets before mutating source caches.
    check_frame_budget(api.graph_layers.len().saturating_add(api.text_nodes.len()),0,0)?;
    api.refresh_native_transition_sources();
    api.materialize_active_draw_images();
    let items=api.graph_output_draw_items();
    prepare_scene_items(renderer,api,textures,frame_counter,items,true)
}

/// Exact priority-qualified Graph90 work path. The caller has already
/// resolved the actual root draw order and materialized current sources.
/// Reuse the same source preparation and command compiler as ordinary draw.
pub(super) fn prepare_priority_work_scene(
    renderer:&mut impl FrameTextureSink,
    api:&mut RuntimeTraceApi,
    textures:&mut BTreeMap<String,CachedGraphTexture>,
    items:Vec<graph::RuntimeGraphDrawItem>,
)->Result<Vec<RenderCommand>>{
    check_frame_budget(items.len(),0,0)?;
    prepare_scene_items(renderer,api,textures,1,items,false)
}

fn prepare_scene_items(
    renderer:&mut impl FrameTextureSink,
    api:&mut RuntimeTraceApi,
    textures:&mut BTreeMap<String,CachedGraphTexture>,
    frame_counter:u64,
    mut items:Vec<graph::RuntimeGraphDrawItem>,
    ordinary:bool,
)->Result<Vec<RenderCommand>>{
    if api.native_host_plan_enabled {
        let current_effect=api.native_renderer_bgi_16562&&items.iter().any(|item|
            item.owner_object.is_some_and(|owner|api.native_effector_rasters.contains_key(&owner)));
        if current_effect&&items.iter().any(|item|api.destination_reading_effect(item)&&
            api.native_effector_main_gradient(item).is_none()&&api.native_effector_main_affine(item).is_none()
            &&api.native_effector_main_displacement(item).is_none()&&api.native_effector_main_ripple(item).is_none()&&api.native_effector_main_feedback(item).is_none()){
            return Err(EthornellError::UnsupportedFormat("unqualified native main Effector prefix or mixed destination-reading effects".into()));
        }
        for item in &items {
            if api.current_rain_draw(item)&&api.native_rain_rgbx_parameter(item).is_none(){
                return Err(EthornellError::UnsupportedFormat("unqualified native retained Rain screen".into()));
            }
            if api.current_particle_draw(item)&&api.native_particle_rgbx_parameter(item).is_none(){
                return Err(EthornellError::UnsupportedFormat("unqualified native retained Particle screen".into()));
            }
            if item.owner_object.is_some_and(|owner|matches!(api.display_tree.kind(owner),Some(NativeDisplayKind::BackN|NativeDisplayKind::BackS|NativeDisplayKind::BackD)))
                && item.key!=native_background::BACK_INACTIVE_FILL_KEY&&api.direct_background_copy_source_format(item).is_none() {
                return Err(EthornellError::UnsupportedFormat("unqualified native direct background copy source".into()));
            }
            if item.owner_object.is_some_and(|owner|api.native_mode1_route(owner))&&api.native_mode1_sources(item).is_none(){
                return Err(EthornellError::UnsupportedFormat(format!("unqualified native Sprite mode1 selector {}",item.blend_mode)));
            }
            if item.owner_object.is_some_and(|owner|api.display_tree.kind(owner)==Some(NativeDisplayKind::BackGrd))
                &&item.key!=native_background::BACK_INACTIVE_FILL_KEY&&api.native_backgrd_draw(item).is_none(){
                return Err(EthornellError::UnsupportedFormat("unqualified native BackGRD source".into()));
            }
            if item.owner_object.is_some_and(|owner|matches!(api.display_tree.kind(owner),Some(NativeDisplayKind::BackStr|NativeDisplayKind::BackRtt)))
                &&item.key!=native_background::BACK_INACTIVE_FILL_KEY&&api.native_affine_background_draw(item,[api.screen_width as u32,api.screen_height as u32]).is_none(){
                return Err(EthornellError::UnsupportedFormat("unqualified native affine background source".into()));
            }
            if item.owner_object.is_some_and(|owner|api.display_tree.kind(owner)==Some(NativeDisplayKind::BackDst))
                &&item.key!=native_background::BACK_INACTIVE_FILL_KEY&&api.native_backdst_draw(item).is_none(){
                return Err(EthornellError::UnsupportedFormat("unqualified native BackDST source".into()));
            }
            if item.owner_object.is_some_and(|owner|api.display_tree.kind(owner)==Some(NativeDisplayKind::BackMsc))
                &&item.key!=native_background::BACK_INACTIVE_FILL_KEY&&api.native_backmsc_draw(item).is_none(){
                return Err(EthornellError::UnsupportedFormat("unqualified native BackMsc source".into()));
            }
            if item.owner_object.is_some_and(|owner|api.display_tree.kind(owner)==Some(NativeDisplayKind::BackRpl))
                &&item.key!=native_background::BACK_INACTIVE_FILL_KEY&&api.native_backrpl_vector_draw(item).is_none(){
                return Err(EthornellError::UnsupportedFormat("unqualified native BackRPL source".into()));
            }
            if item.owner_object.is_some_and(|owner|api.current_plain_aux_route(owner))&&api.current_plain_aux_mask(item).is_none(){
                return Err(EthornellError::UnsupportedFormat("unqualified current native plain Sprite auxiliary mask".into()));
            }
            if item.owner_object.is_some_and(|owner|api.graph90_sprite_mode(owner)==Some(4))&&api.native_sprite_vector_draw(item).is_none(){
                return Err(EthornellError::UnsupportedFormat("unqualified native Sprite mode4 source".into()));
            }
            if item.owner_object.is_some_and(|owner|matches!(api.graph90_sprite_mode(owner),Some(0|2|5))
                &&!api.native_sprite_color_filters(owner).is_empty())&&api.native_sprite_fixed16_sample(item,true).is_none()&&api.native_mode1_sources(item).is_none()&&api.current_plain_aux_mask(item).is_none(){
                return Err(EthornellError::UnsupportedFormat("unqualified native fixed16 Sprite color filter source".into()));
            }
            if item.owner_object.is_some_and(|owner|api.graph90_sprite_mode(owner)==Some(6))&&api.native_mode6_draw(item).is_none(){
                return Err(EthornellError::UnsupportedFormat(format!("unqualified native Sprite mode6 selector {}",item.blend_mode)));
            }
            if item.owner_object.is_some_and(|owner|api.graph90_sprite_mode(owner)==Some(3))&&
                api.native_sprite_mask_draw(item).is_none()&&(api.native_rgbx_parameter_draw(item).is_none()
                    ||(item.owner_object.is_some_and(|owner|!api.native_sprite_color_filters(owner).is_empty())
                        &&api.native_sprite_fixed16_sample(item,true).is_none())){
                return Err(EthornellError::UnsupportedFormat(format!("unqualified native Sprite mode3 selector {}",item.blend_mode)));
            }
            if item.owner_object.and_then(|owner|api.graph_surfaces.get(&owner)).is_some_and(|surface|
                api.direct_native_window_buffer(surface)&&api.resolve_resource_key(surface.id).is_some_and(|key|key==item.key))
                &&matches!(item.blend_mode,0|1|0x20|2|3|4|5|6|7|8|9|0x21..=0x27|0x40|0x41|0x80|0xc0|0xc1|0xf0|0xff)
                &&api.native_rgbx_parameter_draw(item).is_none() {
                return Err(EthornellError::UnsupportedFormat(format!("unqualified native Window own-buffer selector {}",item.blend_mode)));
            }
        }
        items.retain(|item|api.current_plain_aux_mask(item).is_none_or(|mask|mask.visible())
            &&api.direct_background_copy_source_format(item).is_none_or(|format|matches!(format,1|2))
            &&api.native_mode1_sources(item).is_none_or(|sources|sources.kind!=graph::NativeTransitionKind::DirectNoop)
            &&api.native_affine_background_draw(item,[api.screen_width as u32,api.screen_height as u32])!=Some(native_background_effect::NativeAffineBackground::NoDraw)
            &&(!item.owner_object.is_some_and(|owner|api.display_tree.kind(owner)==Some(NativeDisplayKind::BackS))
                ||item.x+item.width>0.0&&item.y+item.height>0.0&&item.x<api.screen_width as f32&&item.y<api.screen_height as f32));
    }
    if ordinary {items.extend(api.native_control_draw_items());}
    for item in &items {
        if api.native_effector_main_gradient(item).is_some_and(|(r,_)|r>0)||api.native_effector_main_affine(item).is_some()||api.native_effector_main_feedback(item).is_some(){continue;}
        if let Some(displacement)=api.native_effector_main_displacement(item){
            api.prepare_native_displacement_sources(displacement).ok_or_else(||EthornellError::UnsupportedFormat("native main displacement source absent".into()))?;
            continue;
        }
        if let Some(ripple)=api.native_effector_main_ripple(item){
            api.prepare_native_effector_ripple_inputs(ripple).ok_or_else(||EthornellError::UnsupportedFormat("native main ripple source or wave phase absent".into()))?;
            continue;
        }
        if !api.graph_images.contains_key(&item.key) {
            api.ensure_graph_image_materialized(&item.key);
        }
    }
    let mut text_bytes = 0usize;
    let mut command_count = items.len().saturating_add(1);
    for node in api
        .text_nodes
        .values()
        .filter(|node| api.should_draw_text_node(node))
    {
        validate_text(&node.text, node.size)?;
        if node.style_spans.len() > MAX_FRAME_ITEMS || node.ruby_spans.len() > MAX_FRAME_ITEMS {
            return Err(EthornellError::Other(
                "frame text span budget exceeded".into(),
            ));
        }
        text_bytes = text_bytes.saturating_add(node.text.len());
        command_count = command_count
            .saturating_add(2)
            .saturating_add(node.ruby_spans.len().saturating_mul(2));
        for ruby in &node.ruby_spans {
            text_bytes = text_bytes.saturating_add(ruby.reading.len());
            if ruby.reading.len() > 256 * 1024 {
                return Err(EthornellError::Other(
                    "frame ruby text budget exceeded".into(),
                ));
            }
        }
    }
    // Selection planes are frame-local. Keep them out of the game's bitmap
    // registry and let normal unused-texture eviction retire them on release.
    let mut planes = BTreeMap::new();
    let mut masked_nodes = BTreeSet::new();
    for &window in api.graph_surfaces.keys().filter(|_|ordinary) {
        if let Some(plane) = snapshot::mask_window_text(api, window, false, None) {
            command_count = command_count.saturating_add(1);
            masked_nodes.extend(plane.nodes);
            planes.insert(plane.item.key.clone(), plane.image);
            items.push(plane.item);
        } else if let Some(item) = snapshot::window_text_bitmap_item(api, window, false) {
            command_count = command_count.saturating_add(1);
            items.push(item);
        }
    }
    // The external renderer owns the direct two-source native operation.
    // Bind each real bitmap allocation, not the CPU-combined cache. Standalone
    // renderers that have not implemented it retain their prior behavior.
    let direct = if renderer.supports_direct_rgbx_transition() {
        items.iter().filter_map(|item|{
            let owner=item.owner_object?;
            let sources=if api.native_host_plan_enabled{api.native_mode1_sources(item)}else{api.direct_rgbx_transition_sources(item)}?;
            (sources.kind!=graph::NativeTransitionKind::DirectNoop).then_some((owner,sources))
        }).collect::<BTreeMap<_,_>>()
    } else { BTreeMap::new() };
    for sources in direct.values() {
        api.ensure_graph_image_materialized(&sources.primary_key);
        api.ensure_graph_image_materialized(&sources.secondary_key);
    }
    // The strict plan selects the same exact BackF operation whether a
    // normal secondary or sentinel preceded it. No derived RGBA mask image.
    let masks=items.iter().filter_map(|item|api.direct_backf_mask_sources(item)
        .map(|sources|(item.owner_object.expect("qualified owner"),sources))).collect::<BTreeMap<_,_>>();
    if !masks.is_empty() {
        items.retain(|item|item.blend_mode!=1||item.owner_object.and_then(|owner|masks.get(&owner)).is_none_or(|m|m.visible()));
        for mask in masks.values().filter(|m|m.visible()) {
            api.ensure_graph_image_materialized(&mask.mask_key);
            let key=mask.coefficient_key();
            planes.entry(key).or_insert_with(||mask.coefficient_image());
        }
    }
    let aux_masks=items.iter().filter_map(|item|api.current_plain_aux_mask(item).map(|mask|(mask.owner,mask))).collect::<BTreeMap<_,_>>();
    for mask in aux_masks.values(){api.ensure_graph_image_materialized(&mask.key);}
    let mosaics=items.iter().filter_map(|item|api.native_backmsc_draw(item)
        .map(|sources|(item.owner_object.expect("qualified owner"),sources))).collect::<BTreeMap<_,_>>();
    for (_,secondary) in mosaics.values(){
        if let Some(secondary)=secondary{
            command_count=command_count.saturating_add(1);
            match secondary {
                native_background_effect::MosaicSecondary::Solid(channel)=>{
                    planes.entry(secondary.key().to_owned()).or_insert_with(||DecodedImage{
                        width:1,height:1,rgba:vec![*channel,*channel,*channel,255]});
                },
                native_background_effect::MosaicSecondary::Bitmap{key,..}=>{api.ensure_graph_image_materialized(key);},
            }
        }
    }
    let mut backml=BTreeMap::new();
    if api.native_host_plan_enabled{
        for owner in items.iter().filter_map(|item|item.owner_object){
            if api.display_tree.kind(owner)!=Some(NativeDisplayKind::BackMl){continue;}
            let layers=api.native_backml_layers(owner,[api.screen_width as u32,api.screen_height as u32],[0,0])
                .ok_or_else(||EthornellError::UnsupportedFormat("unqualified native BackML layer format or selector".into()))?;
            command_count=command_count.saturating_add(layers.layers.len());
            for layer in &layers.layers{api.ensure_graph_image_materialized(&layer.key);}
            backml.insert(owner,layers);
        }
    }
    // Filter slots are immutable coefficients, not a pre-baked sprite.
    let mut color_filters=BTreeMap::new();
    for item in &items{
        if api.native_mode6_draw(item).is_none()&&api.native_sprite_fixed16_sample(item,true).is_none()&&api.native_mode1_sources(item).is_none()
            &&api.native_sprite_mask_draw(item).is_none()&&api.current_plain_aux_mask(item).is_none(){continue;}
        let owner=item.owner_object.expect("qualified transformed Sprite owner");
        let filters=api.native_sprite_color_filters(owner);
        if let Some(packet)=native_sprite_filters::NativeColorFilterPacket::new(&filters){
            color_filters.insert(owner,(packet.key.clone(),packet.count));
            planes.entry(packet.key).or_insert(packet.image);
        }
    }
    let image_for = |key: &str| planes.get(key).or_else(|| api.graph_images.get(key));
    let mut used = BTreeSet::new();
    for item in &items {
        if api.native_effector_main_gradient(item).is_some_and(|(r,_)|r>0)||api.native_effector_main_affine(item).is_some()||api.native_effector_main_feedback(item).is_some(){continue;}
        if let Some(displacement)=api.native_effector_main_displacement(item){
            for bitmap in [displacement.map,displacement.other].into_iter().flatten(){
                let (key,_)=api.graph_images.get_key_value(&RuntimeTraceApi::native_displacement_key(bitmap))
                    .ok_or_else(||EthornellError::Other("native main displacement table absent".into()))?;
                used.insert(key.as_str());
            }
            continue;
        }
        if let Some(ripple)=api.native_effector_main_ripple(item){
            if let native_effector::NativeRippleSources::Draw{owner,..}=ripple{
                for role in ["map","waves"]{
                    let (key,_)=api.graph_images.get_key_value(&api.native_vector_input_key(owner,role))
                        .ok_or_else(||EthornellError::Other("native main ripple table absent".into()))?;
                    used.insert(key.as_str());
                }
            }
            continue;
        }
        if let Some(layers)=item.owner_object.and_then(|owner|backml.get(&owner)){
            if layers.clear_base{used.insert(item.key.as_str());}
            for layer in &layers.layers{used.insert(layer.key.as_str());}
            continue;
        }
        if let Some((primary,secondary))=item.owner_object.and_then(|owner|mosaics.get(&owner)){
            if primary.transparency<256{used.insert(item.key.as_str());}
            if let Some(source)=secondary{used.insert(source.key());}
        } else if let Some(mask)=item.owner_object.and_then(|owner|masks.get(&owner)).filter(|_|item.blend_mode==1) {
            used.insert(item.key.as_str());
            used.insert(mask.mask_key.as_str());
            // Immutable parameter table lives in this frame's bounded plane
            // registry, and shares the normal native texture leases.
            let (key,_)=planes.get_key_value(&mask.coefficient_key()).expect("registered table");
            used.insert(key.as_str());
        }else if let Some(sources)=transition_for_item(api,item,&direct) {
            used.insert(sources.primary_key.as_str());
            used.insert(sources.secondary_key.as_str());
            if matches!(sources.kind,graph::NativeTransitionKind::ArgbCache{..}){used.insert(perspective_blit::NATIVE_RCP_TEXTURE);}
            if let Some((key,_))=item.owner_object.and_then(|owner|color_filters.get(&owner)){used.insert(key.as_str());}
        } else {
            used.insert(item.key.as_str());
            if let Some((key,_))=item.owner_object.and_then(|owner|color_filters.get(&owner)){used.insert(key.as_str());}
            if let Some(receipt)=api.native_mode6_draw(item){
                let owner=item.owner_object.expect("qualified perspective owner");
                let rows=native_sprite_perspective::NativePerspectiveReceipt::row_key(owner);
                let (key,_)=api.graph_images.get_key_value(&rows).ok_or_else(||EthornellError::Other("native perspective row table absent".into()))?;
                used.insert(key.as_str());
                used.insert(perspective_blit::NATIVE_RCP_TEXTURE);
                if let Some((secondary,_,_))=&receipt.source_mix{used.insert(secondary.as_str());}
                if receipt.deformation.is_some(){
                    let key=native_sprite_perspective::NativePerspectiveReceipt::deform_key(owner);
                    let (key,_)=api.graph_images.get_key_value(&key).ok_or_else(||EthornellError::Other("native perspective row deformation absent".into()))?;
                    used.insert(key.as_str());
                }
            }
            if let Some(displacement)=api.native_backdst_draw(item){
                for bitmap in [displacement.map,displacement.other].into_iter().flatten(){
                    let (key,_)=api.graph_images.get_key_value(&RuntimeTraceApi::native_displacement_key(bitmap))
                        .ok_or_else(||EthornellError::Other("native displacement map absent".into()))?;
                    used.insert(key.as_str());
                }
            }
            if api.native_sprite_vector_draw(item).is_some()||api.native_backrpl_vector_draw(item).is_some(){
                let owner=item.owner_object.expect("vector owner");
                for role in ["map","waves"]{
                    let (key,_)=api.graph_images.get_key_value(&api.native_vector_input_key(owner,role))
                        .ok_or_else(||EthornellError::Other("native Sprite vector input absent".into()))?;
                    used.insert(key.as_str());
                }
            }
            if let Some(mask)=item.owner_object.and_then(|owner|aux_masks.get(&owner)){used.insert(mask.key.as_str());}
            if let Some(mask)=api.native_rain_mask_sources(item){
                let (key,_)=api.graph_images.get_key_value(&mask.key).ok_or_else(||EthornellError::Other("native Rain mask absent".into()))?;
                used.insert(key.as_str());
            }
            if let Some(mask)=api.native_sprite_mask_draw(item){
                let (key,_)=api.graph_images.get_key_value(&format!("runtime:sprite-mask-source:{}",mask.owner))
                    .ok_or_else(||EthornellError::Other("native Sprite retained mask absent".into()))?;
                used.insert(key.as_str());
            }
            if let Some(owner)=item.owner_object.filter(|owner|api.graph_mode5_render_states.get(owner).is_some_and(|s|s.native_deform_extent.is_some())){
                let (key,_)=api.graph_images.get_key_value(&format!("runtime:sprite-mode5-deform:{owner}"))
                    .ok_or_else(||EthornellError::Other("native row coefficient table absent".into()))?;
                used.insert(key.as_str());
            }
            if let Some(owner)=item.owner_object.filter(|owner|api.graph_mode5_render_states.get(owner).is_some_and(|s|s.native_dual.is_some())){
                let (key,_)=api.graph_images.get_key_value(&format!("runtime:sprite-mode5-dual:{owner}:secondary"))
                    .ok_or_else(||EthornellError::Other("native retained dual source absent".into()))?;
                used.insert(key.as_str());
                if api.graph_mode5_render_states[&owner].native_dual.is_some_and(|(receipt,_,_)|receipt.profile.source_format()==2){
                    used.insert(perspective_blit::NATIVE_RCP_TEXTURE);
                }
            }
        }
    }
    let mut texture_bytes = 0usize;
    for key in &used {
        if let Some(image) = image_for(key) {
            texture_bytes = texture_bytes.saturating_add(image_bytes(image)?);
        } else if renderer.requires_complete_resources() {
            return Err(EthornellError::Other("native frame draw resource is absent".into()));
        }
    }
    check_frame_budget(command_count, texture_bytes, text_bytes.saturating_mul(2))?;
    let cache_byte_limit = renderer.cache_byte_limit().min(MAX_FRAME_TEXTURE_BYTES);
    if texture_bytes > cache_byte_limit {
        return Err(EthornellError::Other("host texture budget exceeded".into()));
    }
    // Console backends have finite texture slots that can fill before the
    // byte budget is reached. Free unused slots before uploading this scene.
    // The desktop grace window avoids reuploading sprites that flicker.
    let retain_idle_textures = renderer.retain_idle_textures();
    let obsolete = textures
        .iter()
        .filter(|(k, cached)| {
            !used.contains(k.as_str())
                && (!retain_idle_textures
                    || !api.graph_images.contains_key(k.as_str())
                    || frame_counter.saturating_sub(cached.last_used_frame)
                        > TEXTURE_CACHE_GRACE_FRAMES)
        })
        .map(|(k, _)| k.clone())
        .collect::<Vec<_>>();
    for key in obsolete {
        if let Some(cached) = textures.remove(&key) {
            renderer.remove_texture(cached.handle.id);
        }
    }
    // External strict stores reserve before allocating. Preserve the
    // standalone GPU's established cache/deferred reclamation timing.
    let mut cached_bytes = texture_bytes.saturating_add(textures.iter()
        .filter(|(key, _)| !used.contains(key.as_str())).map(|(_, c)| c.bytes)
        .fold(0usize, usize::saturating_add));
    if renderer.requires_complete_resources() && cached_bytes > cache_byte_limit {
        let mut unused_lru = textures.iter()
            .filter(|(key, _)| !used.contains(key.as_str()))
            .map(|(key, c)| (c.last_used_frame, key.clone()))
            .collect::<Vec<_>>();
        unused_lru.sort_unstable_by_key(|(frame, _)| *frame);
        for (_, key) in unused_lru {
            if cached_bytes <= cache_byte_limit { break; }
            if let Some(cached) = textures.remove(&key) {
                cached_bytes = cached_bytes.saturating_sub(cached.bytes);
                renderer.remove_texture(cached.handle.id);
            }
        }
    }
    for key in &used {
        let Some(image) = image_for(key) else {
            continue;
        };
        let revision = if key.starts_with("runtime:native-backf-coeff:")||key.starts_with("runtime:native-sprite-color-filter:") {
            1 // all coefficient bytes are derived from this immutable key
        }else if planes.contains_key(*key) {
            frame_counter
        } else {
            api.graph_image_revision(key)
        };
        let bytes = image.rgba.len();
        match textures.get_mut(*key) {
            Some(cached) if cached.revision != revision => {
                cached.handle = renderer.update_rgba(&cached.handle, image)?;
                cached.revision = revision;
                cached.last_used_frame = frame_counter;
                cached.bytes = bytes;
            }
            Some(cached) => {
                cached.last_used_frame = frame_counter;
            }
            None => {
                textures.insert(
                    (*key).to_owned(),
                    CachedGraphTexture {
                        handle: renderer.insert_rgba(image)?,
                        revision,
                        last_used_frame: frame_counter,
                        bytes,
                    },
                );
            }
        }
    }
    // Existing standalone cache retirement after actual device uploads.
    let mut actual_cached_bytes: usize = textures.values().map(|c| c.bytes).sum();
    if actual_cached_bytes > cache_byte_limit {
        let mut unused_lru = textures.iter()
            .filter(|(key, _)| !used.contains(key.as_str()))
            .map(|(key, c)| (c.last_used_frame, key.clone()))
            .collect::<Vec<_>>();
        unused_lru.sort_unstable_by_key(|(frame, _)| *frame);
        for (_, key) in unused_lru {
            if actual_cached_bytes <= cache_byte_limit { break; }
            if let Some(cached) = textures.remove(&key) {
                actual_cached_bytes = actual_cached_bytes.saturating_sub(cached.bytes);
                renderer.remove_texture(cached.handle.id);
            }
        }
    }
    compose_commands(api, items, textures, &masked_nodes, &direct, &masks, &backml)
}

/// Both roles are owner-qualified. A second normal draw sharing the
/// primary bitmap, or a separate overlay owned by the Sprite, cannot
/// accidentally borrow the transition descriptor.
fn transition_for_item<'a>(api:&RuntimeTraceApi,item:&graph::RuntimeGraphDrawItem,
    direct:&'a BTreeMap<i32,graph::NativeMode1Sources>)->Option<&'a graph::NativeMode1Sources>{
    let owner=item.owner_object?;
    let source=direct.get(&owner)?;
    let matches=if api.native_host_plan_enabled{
        item.hit_id==owner&&item.key==source.primary_key&&item.src_x==source.primary_rect.x&&item.src_y==source.primary_rect.y
            &&item.src_width==source.primary_rect.width&&item.src_height==source.primary_rect.height
            &&item.width==source.primary_rect.width&&item.height==source.primary_rect.height
            &&item.destination_quad.is_none()&&item.rotation_degrees==0.0
    }else{api.graph_layers.get(&owner).is_some_and(|layer|layer.key==item.key)};
    matches.then_some(source)
}

fn compose_commands(
    api: &RuntimeTraceApi,
    items: Vec<crate::runtime::graph::RuntimeGraphDrawItem>,
    textures: &BTreeMap<String, CachedGraphTexture>,
    masked_nodes: &BTreeSet<i32>,
    direct: &BTreeMap<i32, graph::NativeMode1Sources>,
    masks:&BTreeMap<i32,graph::DirectBackfMaskSources>,
    backml:&BTreeMap<i32,native_backml::NativeBackMlPlan>,
) -> Result<Vec<RenderCommand>> {
    let mut commands = vec![RenderCommand::Clear {
        color: [0.0, 0.0, 0.0, 1.0],
    }];
    let mut flattened_z = i32::MIN;
    for mut item in items {
        if let Some((radius,clamp_edges))=api.native_effector_main_gradient(&item){
            flattened_z=item.z.max(flattened_z);
            if radius!=0{
                commands.push(RenderCommand::NativeRgbxPrefixGradient{
                    radius,clamp_edges,z:graph_render_z(flattened_z),
                });
            }
            continue;
        }
        if let Some(axis)=api.native_effector_main_affine(&item){
            flattened_z=item.z.max(flattened_z);
            commands.push(RenderCommand::NativeRgbxPrefixAffine{axis,z:graph_render_z(flattened_z)});
            continue;
        }
        if let Some(displacement)=api.native_effector_main_displacement(&item){
            flattened_z=item.z.max(flattened_z);
            let input=|id|textures.get(&RuntimeTraceApi::native_displacement_key(id)).map(|cached|cached.handle.id)
                .ok_or_else(||EthornellError::Other("native main displacement texture absent".into()));
            if let Some(map)=displacement.map{
                commands.push(RenderCommand::NativeRgbxPrefixDisplacement{
                    displacement:crate::render::shared::NativeRgbxDisplacement{map_texture:input(map)?,
                        second_texture:displacement.other.map(input).transpose()?,level:displacement.level,bilinear:displacement.bilinear},
                    z:graph_render_z(flattened_z),
                });
            }
            continue;
        }
        if let Some(ripple)=api.native_effector_main_ripple(&item){
            flattened_z=item.z.max(flattened_z);
            if let native_effector::NativeRippleSources::Draw{owner,extent,wave_count,clip_xy,bilinear,..}=ripple{
                let input=|role|textures.get(&api.native_vector_input_key(owner,role)).map(|cached|cached.handle.id)
                    .ok_or_else(||EthornellError::Other("native main ripple texture absent".into()));
                commands.push(RenderCommand::NativeRgbxPrefixRipple{vector:crate::render::shared::NativeRgbxVectorSample{
                    map_texture:input("map")?,wave_texture:input("waves")?,wave_count,clip_xy,
                    background:Some(crate::render::shared::NativeRgbxBackgroundVector{source_translation:[0,0],map_extent:extent,bilinear})},z:graph_render_z(flattened_z)});
            }
            continue;
        }
        if let Some((owner,epoch,alpha))=api.native_effector_main_feedback(&item){
            flattened_z=item.z.max(flattened_z);
            commands.push(RenderCommand::NativeRgbxPrefixFeedback{owner,epoch,alpha,z:graph_render_z(flattened_z)});
            continue;
        }
        if let Some(layers)=item.owner_object.and_then(|owner|backml.get(&owner)){
            flattened_z=item.z.max(flattened_z);
            let z=graph_render_z(flattened_z);
            if layers.clear_base{
                let texture=&textures.get(&item.key).ok_or_else(||EthornellError::Other("native BackML black source absent".into()))?.handle;
                commands.push(texture_command(&item,texture,z,None));
            }
            for layer in &layers.layers{
                let texture=&textures.get(&layer.key).ok_or_else(||EthornellError::Other("native BackML layer source absent".into()))?.handle;
                let mut draw_item=item.clone();
                draw_item.key=layer.key.clone();draw_item.src_x=layer.region.x;draw_item.src_y=layer.region.y;
                draw_item.src_width=layer.region.width;draw_item.src_height=layer.region.height;
                draw_item.blend_mode=layer.mode;draw_item.opacity=f32::from(256-layer.parameter)/256.0;
                draw_item.ignore_source_alpha=layer.axis.source_format==1;
                let mut draw=texture_command(&draw_item,texture,z,Some(layer.parameter));
                let RenderCommand::DrawTexture{native_rgbx_fixed16_sample,..}=&mut draw else{unreachable!()};
                *native_rgbx_fixed16_sample=Some(layer.axis);commands.push(draw);
            }
            continue;
        }
        if let Some((primary,secondary))=api.native_backmsc_draw(&item){
            use native_background_effect::MosaicSecondary;
            flattened_z=item.z.max(flattened_z);
            let z=graph_render_z(flattened_z);
            // Each subpass borrows the current frame's immutable source.
            // They share a single native chain position; the actual back
            // role precedes front even when both refer to the same key.
            if let Some(source)=secondary {
                let mut back=item.clone();
                let texture=&textures.get(source.key()).ok_or_else(||EthornellError::Other("native BackMsc secondary absent".into()))?.handle;
                let filter=match source{
                    MosaicSecondary::Solid(_)=>{
                        back.src_x=0.0;back.src_y=0.0;back.src_width=1.0;back.src_height=1.0;
                        None
                    },
                    MosaicSecondary::Bitmap{region,..}=>{
                        back.src_x=region.x;back.src_y=region.y;back.src_width=region.width;back.src_height=region.height;
                        let level=256-primary.level;
                        (level!=0).then_some(crate::render::shared::NativeRgbxMosaic{level,average:primary.average,transparency:0})
                    },
                };
                let mut draw=texture_command(&back,texture,z,filter.map(|_|0));
                let RenderCommand::DrawTexture{native_rgbx_mosaic,linear_sampling,..}=&mut draw else{unreachable!()};
                *native_rgbx_mosaic=filter;*linear_sampling=false;
                commands.push(draw);
            }
            if primary.transparency<256 {
                let texture=&textures.get(&item.key).ok_or_else(||EthornellError::Other("native BackMsc primary absent".into()))?.handle;
                let filter=(primary.level!=0||primary.transparency!=0).then_some(primary);
                let mut draw=texture_command(&item,texture,z,filter.map(|_|0));
                let RenderCommand::DrawTexture{native_rgbx_mosaic,linear_sampling,..}=&mut draw else{unreachable!()};
                *native_rgbx_mosaic=filter;*linear_sampling=false;
                commands.push(draw);
            }
            continue;
        }
        if let Some(mask)=item.owner_object.and_then(|owner|masks.get(&owner)).filter(|_|item.blend_mode==1) {
            debug_assert!(mask.visible());
            let primary=&textures.get(&item.key).ok_or_else(||EthornellError::Other("native masked primary absent".into()))?.handle;
            let mask_texture=&textures.get(&mask.mask_key).ok_or_else(||EthornellError::Other("native mask texture absent".into()))?.handle;
            let coefficients=&textures.get(&mask.coefficient_key()).ok_or_else(||EthornellError::Other("native mask coefficient table absent".into()))?.handle;
            flattened_z=item.z.max(flattened_z);
            item.x=mask.destination.x;item.y=mask.destination.y;
            item.width=mask.destination.width;item.height=mask.destination.height;
            item.src_x=mask.primary_rect.x;item.src_y=mask.primary_rect.y;
            item.src_width=mask.primary_rect.width;item.src_height=mask.primary_rect.height;
            let mut draw=texture_command(&item,primary,graph_render_z(flattened_z),None);
            let RenderCommand::DrawTexture {native_rgbx_mask,linear_sampling,..}=&mut draw else {unreachable!()};
            *native_rgbx_mask=Some(crate::render::shared::NativeRgbxMask{mask_texture:mask_texture.id,
                mask_src:[mask.mask_rect.x/mask_texture.width as f32,mask.mask_rect.y/mask_texture.height as f32,
                    mask.mask_rect.width/mask_texture.width as f32,mask.mask_rect.height/mask_texture.height as f32],kind:crate::render::shared::NativeRgbxMaskKind::Backf{coefficient_texture:coefficients.id}});
            *linear_sampling=false;
            commands.push(draw);continue;
        }
        if let Some(sources)=transition_for_item(api,&item,direct) {
            let primary=&textures.get(&sources.primary_key).ok_or_else(||EthornellError::Other("native direct RGBX source absent".into()))?.handle;
            let secondary=&textures.get(&sources.secondary_key).ok_or_else(||EthornellError::Other("native direct RGBX second source absent".into()))?.handle;
            flattened_z=item.z.max(flattened_z);
            use crate::render::shared::{NativeRgbxRawProfile,NativeRgbxTransitionKind};
            let kind=match sources.kind{
                graph::NativeTransitionKind::RgbCache=>NativeRgbxTransitionKind::RgbCache,
                graph::NativeTransitionKind::DirectArgb=>NativeRgbxTransitionKind::DirectArgb,
                graph::NativeTransitionKind::ArgbCache{..}=>NativeRgbxTransitionKind::ArgbCache{
                    reciprocal_texture:textures.get(perspective_blit::NATIVE_RCP_TEXTURE)
                        .ok_or_else(||EthornellError::Other("Native mode1 ARGB cache profile absent".into()))?.handle.id},
                graph::NativeTransitionKind::DirectNoop=>unreachable!("native no-op filtered"),
            };
            let mut draw=texture_command(&item,primary,graph_render_z(flattened_z),(kind!=NativeRgbxTransitionKind::DirectArgb).then_some(sources.parameter));
            let RenderCommand::DrawTexture {src_x,src_y,src_width,src_height,native_rgbx_transition,native_rgbx_raw_profile,linear_sampling,..}=&mut draw else {unreachable!()};
            if matches!(kind,NativeRgbxTransitionKind::ArgbCache{..}){*native_rgbx_raw_profile=Some(NativeRgbxRawProfile::Bgi16562ArgbToRgbx);}
            let normalized=|region:RuntimeClipRect, texture:&TextureHandle| [region.x/texture.width as f32,region.y/texture.height as f32,
                region.width/texture.width as f32,region.height/texture.height as f32];
            [*src_x,*src_y,*src_width,*src_height]=normalized(sources.primary_rect,primary);
            let color_filters=item.owner_object.and_then(|owner|native_sprite_filters::NativeColorFilterPacket::new(&api.native_sprite_color_filters(owner)))
                .map(|packet|textures.get(&packet.key).map(|c|crate::render::shared::NativeColorFilters{coefficient_texture:c.handle.id,count:packet.count})
                    .ok_or_else(||EthornellError::Other("Native Mode1 filter coefficients absent".into()))).transpose()?;
            *native_rgbx_transition=Some(crate::render::shared::NativeRgbxTransition {secondary_texture:secondary.id,
                secondary_src:normalized(sources.secondary_rect,secondary),mix:sources.mix,parameter:sources.parameter,kind,color_filters});
            *linear_sampling=false;
            commands.push(draw);
            continue;
        }
        let Some(cached) = textures.get(&item.key) else {
            continue;
        };
        let texture = &cached.handle;
        if item.key.starts_with(snapshot::MASKED_WINDOW_TEXT_PREFIX)
            || item.key.starts_with(snapshot::WINDOW_TEXT_BITMAP_PREFIX)
        {
            commands.push(texture_command(&item, texture, text_render_z(item.z), None));
            continue;
        }
        // Preserve the recovered BackF exception for projected Sprite 5/6:
        // stable renderer z sorting must not undo native display-tree order.
        flattened_z = item.z.max(flattened_z);
        let vector=api.native_sprite_vector_draw(&item).map(|(state,p)|(state,p,None))
            .or_else(||api.native_backrpl_vector_draw(&item).map(|(state,bg)|(state,0,Some(bg))));
        if let Some((state,parameter,background))=vector{
            let owner=item.owner_object.expect("vector owner");
            let input=|role|textures.get(&api.native_vector_input_key(owner,role))
                .map(|cached|cached.handle.id).ok_or_else(||EthornellError::Other("native Sprite vector input absent".into()));
            let mut draw=texture_command(&item,texture,graph_render_z(flattened_z),Some(parameter));
            let RenderCommand::DrawTexture{native_rgbx_vector_sample,native_rgbx_raw_profile,linear_sampling,..}=&mut draw else{unreachable!()};
            if background.is_none()&&api.native_renderer_bgi_16562&&!item.ignore_source_alpha{
                *native_rgbx_raw_profile=Some(crate::render::shared::NativeRgbxRawProfile::Bgi16562ArgbToRgbx);
            }
            *native_rgbx_vector_sample=Some(crate::render::shared::NativeRgbxVectorSample{
                map_texture:input("map")?,wave_texture:input("waves")?,wave_count:state.wave_count,clip_xy:state.clip_xy,background});
            *linear_sampling=false;
            commands.push(draw);continue;
        }
        if let Some(background)=api.native_affine_background_draw(&item,[api.screen_width as u32,api.screen_height as u32]){
            if let native_background_effect::NativeAffineBackground::Copy(axis)=background{
                let mut draw=texture_command(&item,texture,graph_render_z(flattened_z),Some(0));
                let RenderCommand::DrawTexture{native_rgbx_fixed16_sample,linear_sampling,..}=&mut draw else{unreachable!()};
                *native_rgbx_fixed16_sample=Some(axis);*linear_sampling=false;commands.push(draw);
            }
            continue;
        }
        if let Some(displacement)=api.native_backdst_draw(&item){
            let mut draw=texture_command(&item,texture,graph_render_z(flattened_z),displacement.map.map(|_|0));
            let RenderCommand::DrawTexture{native_rgbx_displacement,linear_sampling,..}=&mut draw else{unreachable!()};
            if let Some(bitmap)=displacement.map{
                let input=|id|textures.get(&RuntimeTraceApi::native_displacement_key(id)).map(|cached|cached.handle.id)
                    .ok_or_else(||EthornellError::Other("native displacement input absent".into()));
                *native_rgbx_displacement=Some(crate::render::shared::NativeRgbxDisplacement{
                    map_texture:input(bitmap)?,second_texture:displacement.other.map(input).transpose()?,
                    level:displacement.level,bilinear:displacement.bilinear});
            }
            *linear_sampling=false;
            commands.push(draw);continue;
        }
        if let Some(filter)=api.native_backgrd_draw(&item){
            let mut draw=texture_command(&item,texture,graph_render_z(flattened_z),(filter.level!=0).then_some(0));
            let RenderCommand::DrawTexture{native_rgbx_horizontal_filter,linear_sampling,..}=&mut draw else{unreachable!()};
            *native_rgbx_horizontal_filter=(filter.level!=0).then_some(filter);
            *linear_sampling=false;
            commands.push(draw);continue;
        }
        if let Some(mask)=api.current_plain_aux_mask(&item){
            let retained=&textures.get(&mask.key).ok_or_else(||EthornellError::Other("current native Sprite auxiliary source absent".into()))?.handle;
            let d=mask.destination;let s=mask.source;let m=mask.mask;
            (item.x,item.y,item.width,item.height)=(d.x,d.y,d.width,d.height);
            (item.src_x,item.src_y,item.src_width,item.src_height)=(s.x,s.y,s.width,s.height);
            item.ignore_source_alpha=false;item.clip=None;
            let mut draw=texture_command(&item,texture,graph_render_z(flattened_z),Some(mask.parameter));
            let RenderCommand::DrawTexture{native_rgbx_mask,native_rgbx_raw_profile,linear_sampling,..}=&mut draw else{unreachable!()};
            let filters=native_sprite_filters::NativeColorFilterPacket::new(&api.native_sprite_color_filters(mask.owner))
                .map(|packet|textures.get(&packet.key).map(|source|crate::render::shared::NativeColorFilters{coefficient_texture:source.handle.id,count:packet.count})
                    .ok_or_else(||EthornellError::Other("native auxiliary Sprite filter coefficients absent".into()))).transpose()?;
            *native_rgbx_raw_profile=Some(crate::render::shared::NativeRgbxRawProfile::Bgi16562ArgbToRgbx);
            *native_rgbx_mask=Some(crate::render::shared::NativeRgbxMask{mask_texture:retained.id,
                mask_src:[m.x/retained.width as f32,m.y/retained.height as f32,m.width/retained.width as f32,m.height/retained.height as f32],
                kind:crate::render::shared::NativeRgbxMaskKind::PlainAux{source_format:mask.source_format,mask_format:mask.mask_format,color_filters:filters}});
            *linear_sampling=false;commands.push(draw);continue;
        }
        if let Some(mask)=api.native_rain_mask_sources(&item){
            let retained=&textures.get(&mask.key).ok_or_else(||EthornellError::Other("native Rain mask absent".into()))?.handle;
            let parameter=api.native_rain_rgbx_parameter(&item).ok_or_else(||EthornellError::UnsupportedFormat("unqualified native Rain mask".into()))?;
            let mut draw=texture_command(&item,texture,graph_render_z(flattened_z),Some(parameter));
            let RenderCommand::DrawTexture{native_rgbx_mask,native_rgbx_raw_profile,linear_sampling,..}=&mut draw else{unreachable!()};
            if !mask.direct{*native_rgbx_raw_profile=Some(crate::render::shared::NativeRgbxRawProfile::Bgi16562ArgbToRgbx);}
            *native_rgbx_mask=Some(crate::render::shared::NativeRgbxMask{mask_texture:retained.id,
                mask_src:[mask.region.x/retained.width as f32,mask.region.y/retained.height as f32,mask.region.width/retained.width as f32,mask.region.height/retained.height as f32],
                kind:crate::render::shared::NativeRgbxMaskKind::BinaryArgbGate{direct:mask.direct}});
            *linear_sampling=false;commands.push(draw);continue;
        }
        if let Some(mask)=api.native_sprite_mask_draw(&item){
            let retained=&textures.get(&format!("runtime:sprite-mask-source:{}",mask.owner))
                .ok_or_else(||EthornellError::Other("native Sprite retained mask absent".into()))?.handle;
            if !mask.direct{item.ignore_source_alpha=false;}
            let mut draw=texture_command(&item,texture,graph_render_z(flattened_z),Some(mask.parameter));
            let RenderCommand::DrawTexture{native_rgbx_mask,native_rgbx_raw_profile,linear_sampling,..}=&mut draw else{unreachable!()};
            if mask.current_raw{*native_rgbx_raw_profile=Some(crate::render::shared::NativeRgbxRawProfile::Bgi16562ArgbToRgbx);}
            let filters=native_sprite_filters::NativeColorFilterPacket::new(&api.native_sprite_color_filters(mask.owner))
                .map(|packet|textures.get(&packet.key).map(|source|
                    crate::render::shared::NativeColorFilters{coefficient_texture:source.handle.id,count:packet.count})
                    .ok_or_else(||EthornellError::Other("native Sprite mask color filter coefficients absent".into()))).transpose()?;
            *native_rgbx_mask=Some(crate::render::shared::NativeRgbxMask{
                mask_texture:retained.id,mask_src:[0.0,0.0,1.0,1.0],
                kind:crate::render::shared::NativeRgbxMaskKind::Sprite{
                    source_format:mask.source_format,threshold:mask.threshold,shift:mask.shift,direct:mask.direct,color_filters:filters}});
            *linear_sampling=false;
            commands.push(draw);continue;
        }
        if let Some(receipt)=api.native_mode6_draw(&item){
            let owner=item.owner_object.expect("qualified perspective owner");
            let rows=native_sprite_perspective::NativePerspectiveReceipt::row_key(owner);
            let input=|key:&str|textures.get(key).map(|c|c.handle.id)
                .ok_or_else(||EthornellError::Other("native perspective coefficient texture absent".into()));
            let source_mix=receipt.source_mix.as_ref().map(|(key,_,mix)|{
                let profile=receipt.source_mix_profile.ok_or_else(||EthornellError::Other("native perspective dual profile absent".into()))?;
                let reciprocal_texture=if profile.source_format()==2{Some(input(perspective_blit::NATIVE_RCP_TEXTURE)?)}else{None};
                Ok::<_,EthornellError>(crate::render::shared::NativeRgbxSourceMix{secondary_texture:input(key)?,mix:*mix,reciprocal_texture})
            }).transpose()?;
            let deform=receipt.deformation.map(|(virtual_extent,_)|
                input(&native_sprite_perspective::NativePerspectiveReceipt::deform_key(owner))
                    .map(|coefficient_texture|crate::render::shared::NativeRgbxRowDeform{coefficient_texture,virtual_extent})).transpose()?;
            let filters=native_sprite_filters::NativeColorFilterPacket::new(&api.native_sprite_color_filters(owner))
                .map(|packet|input(&packet.key).map(|coefficient_texture|
                    crate::render::shared::NativeColorFilters{coefficient_texture,count:packet.count})).transpose()?;
            let mut draw=texture_command(&item,texture,graph_render_z(flattened_z),api.native_rgbx_parameter(&item));
            let RenderCommand::DrawTexture{native_rgbx_perspective,linear_sampling,..}=&mut draw else{unreachable!()};
            *native_rgbx_perspective=Some(crate::render::shared::NativeRgbxPerspective{
                rows_texture:input(&rows)?,reciprocal_texture:input(perspective_blit::NATIVE_RCP_TEXTURE)?,
                extent:receipt.extent,source_format:receipt.source_format as u8,direct:native_sprite_perspective::native_mode6_direct(item.blend_mode,filters.is_none()),
                span_rows:receipt.spans.as_ref().map_or([0,0],|s|[s.start as u32,s.rows.len() as u32]),
                row_deform:deform,source_mix,color_filters:filters});
            *linear_sampling=false;
            commands.push(draw);continue;
        }
        let native_parameter=api.native_rgbx_parameter_draw(&item);
        let affine_sample=api.native_sprite_fixed16_sample(&item,true);
        if api.native_host_plan_enabled&&native_parameter.is_none()
            && item.owner_object.is_some_and(|owner|
                api.graph_mode5_render_states.get(&owner).is_some_and(|state|state.native_fixed_raster.is_some())
                ||(api.graph90_sprite_mode(owner)==Some(2)
                    &&api.graph_object_properties.get(&owner).and_then(|p|p.format_resource)
                    .and_then(|id|api.resolve_resource_key(id)).is_some_and(|key|key==item.key)))
        {
            // A qualified raw transformed Sprite must not fall through to the
            // portable replace/source-over router when the original
            // transformed semantics are not qualified.
            return Err(EthornellError::UnsupportedFormat(format!(
                "unrecovered native blend selector {} (draw {}): native Sprite fixed16 transform",
                item.blend_mode,commands.len())));
        }
        let mut draw=texture_command(&item,texture,graph_render_z(flattened_z),native_parameter);
        if api.current_rain_draw(&item)||api.current_particle_draw(&item)||api.current_native_plain_argb_draw(&item){
            let RenderCommand::DrawTexture{native_rgbx_raw_profile,linear_sampling,..}=&mut draw else{unreachable!()};
            *native_rgbx_raw_profile=Some(crate::render::shared::NativeRgbxRawProfile::Bgi16562ArgbToRgbx);*linear_sampling=false;
        }
        if let Some(mut sample)=affine_sample{
            if let Some(packet)=item.owner_object.and_then(|owner|native_sprite_filters::NativeColorFilterPacket::new(&api.native_sprite_color_filters(owner))){
                let coefficients=&textures.get(&packet.key).ok_or_else(||EthornellError::Other("native fixed16 color filter coefficients absent".into()))?.handle;
                sample.color_filters=Some(crate::render::shared::NativeColorFilters{coefficient_texture:coefficients.id,count:packet.count});
            }
            if let Some((owner,extent))=item.owner_object.and_then(|owner|api.graph_mode5_render_states.get(&owner)
                .and_then(|s|s.native_deform_extent).map(|extent|(owner,extent))){
                let coefficients=&textures.get(&format!("runtime:sprite-mode5-deform:{owner}"))
                    .ok_or_else(||EthornellError::Other("native row coefficient table absent".into()))?.handle;
                sample.row_deform=Some(crate::render::shared::NativeRgbxRowDeform{coefficient_texture:coefficients.id,virtual_extent:extent});
            }
            if let Some((owner,receipt))=item.owner_object.and_then(|owner|api.graph_mode5_render_states.get(&owner)
                .and_then(|s|s.native_dual).map(|(receipt,_,_)|(owner,receipt))){
                let secondary=&textures.get(&format!("runtime:sprite-mode5-dual:{owner}:secondary"))
                    .ok_or_else(||EthornellError::Other("native retained dual source absent".into()))?.handle;
                let reciprocal_texture=if receipt.profile.source_format()==2{
                    Some(textures.get(perspective_blit::NATIVE_RCP_TEXTURE).ok_or_else(||EthornellError::Other("native ARGB dual profile texture absent".into()))?.handle.id)
                }else{None};
                sample.source_mix=Some(crate::render::shared::NativeRgbxSourceMix{secondary_texture:secondary.id,mix:receipt.mix,reciprocal_texture});
            }
            let RenderCommand::DrawTexture{native_rgbx_fixed16_sample,native_rgbx_raw_profile,linear_sampling,ignore_source_alpha,..}=&mut draw else{unreachable!()};
            // BGI1.656.2 42B310 / 42BAD2 / 42BE80 all route the
            // format2 temporary through current 40B6B0. The scaled
            // direct 419BF0 LUT is a separate source operation.
            if api.native_renderer_bgi_16562&&!sample.direct_alpha{
                *native_rgbx_raw_profile=Some(crate::render::shared::NativeRgbxRawProfile::Bgi16562ArgbToRgbx);
            }
            *native_rgbx_fixed16_sample=Some(sample);
            *linear_sampling=false;
            // The actual source1 DIB is promoted to format2 by the
            // transformed intermediate, with genuine coverage outside it.
            *ignore_source_alpha=false;
        }
        commands.push(draw);
    }
    for node in api
        .text_nodes
        .iter()
        .filter(|(id, n)| !masked_nodes.contains(*id) && api.should_draw_text_node(n))
        .flat_map(|(&id, node)| api.presentation_text_nodes(id, node))
    {
        // compose_commands is also exercised without a GPU in regression tests.
        validate_text(&node.text, node.size)?;
        let parent = node
            .target_surface
            .filter(|s| api.graph_surfaces.contains_key(s))
            .map(|s| {
                let (x, y) = api.surface_world_position(s);
                (x, y, api.surface_display_opacity(s))
            })
            .unwrap_or((0.0, 0.0, 1.0));
        let layout = api.formatted_text_layout(&node);
        // Laid-out (window) text starts a line every `layout.line_height`,
        // as the CPU compositor and the ruby above it do.
        let node_line_height = node.formatted_layout.then_some(layout.line_height);
        let x = parent.0 + node.x;
        let cursor_y = parent.1 + node.y;
        let y = cursor_y + layout.body_y_offset;
        let clip = node
            .target_surface
            .and_then(|s| api.surface_chain_clip(s))
            .map(|c| [c.x, c.y, c.width, c.height]);
        let size = node.size.max(12.0);
        let mut color = node.color;
        color[3] *= parent.2;
        let z = text_render_z(node.z);
        let styles = api
            .text_node_style_spans(&node)
            .iter()
            .map(|s| TextStyleSpan {
                start_char: s.start_char,
                end_char: s.end_char,
                packed_rgb: s.style.packed_rgb,
                bold: s.style.bold,
                italic: s.style.italic,
            })
            .collect::<Vec<_>>();
        let shadow_styles = styles
            .iter()
            .map(|s| TextStyleSpan {
                packed_rgb: None,
                ..*s
            })
            .collect::<Vec<_>>();
        let node_shadow = api.text_node_shadow(&node);
        let mut glow = None;
        match node_shadow {
            TextNodeShadow::Message(Some(effect)) if effect.mode == 2 => {
                glow = Some(TextGlow {
                    radius_x: effect.dx.max(0) as u32,
                    radius_y: effect.dy.max(0) as u32,
                    rgb: [
                        (effect.rgb >> 16) as u8,
                        (effect.rgb >> 8) as u8,
                        effect.rgb as u8,
                    ],
                    concentration: effect.concentration.max(0) as u32,
                });
            }
            TextNodeShadow::Message(Some(effect)) => {
                commands.push(RenderCommand::DrawText {
                    text: node.text.clone(),
                    x: x + effect.dx as f32,
                    y: y + effect.dy as f32,
                    color: [
                        ((effect.rgb >> 16) & 0xff) as f32 / 255.0,
                        ((effect.rgb >> 8) & 0xff) as f32 / 255.0,
                        (effect.rgb & 0xff) as f32 / 255.0,
                        color[3] * effect.concentration as f32 / 256.0,
                    ],
                    size,
                    line_height: node_line_height,
                    styles: shadow_styles,
                    glow: None,
                    clip,
                    z,
                });
            }
            TextNodeShadow::Message(None) => {}
            TextNodeShadow::Default(_) => {
                if let Some((dx, dy, alpha)) = api.graph_defaults.shadow_for_height(size) {
                    commands.push(RenderCommand::DrawText {
                        text: node.text.clone(),
                        x: x + dx as f32,
                        y: y + dy as f32,
                        color: [0.0, 0.0, 0.0, color[3] * alpha],
                        size,
                        line_height: node_line_height,
                        styles: shadow_styles,
                        glow: None,
                        clip,
                        z,
                    });
                }
            }
        }
        commands.push(RenderCommand::DrawText {
            text: node.text.clone(),
            x,
            y,
            color,
            size,
            line_height: node_line_height,
            styles,
            glow,
            clip,
            z,
        });
        let mut positioned = (*node).clone();
        positioned.x = x;
        positioned.y = cursor_y;
        for (ruby, x, y, size) in text::ruby_draw_runs(&positioned, layout) {
            validate_text(&ruby, size)?;
            if let TextNodeShadow::Default(_) = node_shadow
                && let Some((dx, dy, alpha)) = api.graph_defaults.shadow_for_height(size)
            {
                commands.push(RenderCommand::DrawText {
                    text: ruby.clone(),
                    x: x + dx as f32,
                    y: y + dy as f32,
                    color: [0.0, 0.0, 0.0, color[3] * alpha],
                    size,
                    line_height: None,
                    styles: Vec::new(),
                    glow: None,
                    clip,
                    z,
                });
            }
            commands.push(RenderCommand::DrawText {
                text: ruby,
                x,
                y,
                color,
                size,
                line_height: None,
                styles: Vec::new(),
                glow: None,
                clip,
                z,
            });
        }
    }
    for (text, x, y, size) in api.user_modeless_dialog_text_lines() {
        validate_text(&text, size)?;
        check_frame_budget(commands.len().saturating_add(2), 0, 0)?;
        commands.push(RenderCommand::DrawText {
            text: text.clone(),
            x: x + 2.0,
            y: y + 2.0,
            color: [0.0, 0.0, 0.0, 0.9],
            size,
            line_height: None,
            styles: Vec::new(),
            glow: None,
            clip: None,
            z: 29_999,
        });
        commands.push(RenderCommand::DrawText {
            text,
            x,
            y,
            color: [0.95, 0.95, 0.95, 1.0],
            size,
            line_height: None,
            styles: Vec::new(),
            glow: None,
            clip: None,
            z: 30_000,
        });
    }
    // Count generated shadows/ruby as well, before Renderer clones/rasterizes.
    let mut text_bytes = 0usize;
    for command in &commands {
        if let RenderCommand::DrawText { text, size, .. } = command {
            validate_text(text, *size)?;
            text_bytes = text_bytes.saturating_add(text.len());
        }
    }
    check_frame_budget(commands.len(), 0, text_bytes)?;
    Ok(commands)
}

pub(super) fn texture_command(
    item: &crate::runtime::graph::RuntimeGraphDrawItem,
    texture: &TextureHandle,
    z: i32,
    native_rgbx_parameter: Option<u16>,
) -> RenderCommand {
    RenderCommand::DrawTexture {
        texture: texture.id,
        x: item.x,
        y: item.y,
        width: item.width,
        height: item.height,
        src_x: item.src_x / texture.width as f32,
        src_y: item.src_y / texture.height as f32,
        src_width: item.src_width / texture.width as f32,
        src_height: item.src_height / texture.height as f32,
        opacity: item.opacity,
        ignore_source_alpha: item.ignore_source_alpha,
        blend_mode: item.blend_mode,
        native_rgbx_parameter,
        native_rgbx_raw_profile: None,
        native_rgbx_transition: None,
        native_rgbx_mask: None,
        native_rgbx_fixed16_sample: None,
        native_rgbx_vector_sample: None,
        native_rgbx_horizontal_filter: None,
        native_rgbx_mosaic: None,
        native_rgbx_displacement: None,
        native_rgbx_perspective: None,
        rotation_degrees: item.rotation_degrees,
        destination_quad: item.destination_quad,
        linear_sampling: item.linear_sampling,
        clip: item.clip.map(|c| [c.x, c.y, c.width, c.height]),
        z,
    }
}

/// Renderer depth of a graph object at native priority `z`; depths 0 and 1
/// are below every graph object.
fn graph_render_z(z: i32) -> i32 {
    2i32.saturating_add(z)
}

/// Renderer depth of a text node at priority `z`: the depth of the images at
/// that priority. Text is submitted after the images and the renderer sorts
/// stably, so a window's text lands on its own background and under objects
/// of higher priority, as in the target, where a window composes its text
/// into its own surface. Shadows and ruby keep their order by submission.
fn text_render_z(z: i32) -> i32 {
    graph_render_z(z)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::graph::{RuntimeClipRect, RuntimeGraphDrawItem};

    #[test]
    fn window_text_is_drawn_over_its_window_and_under_higher_priorities() {
        // A message window at priority 117: its background is an image at
        // that priority and its text a node at the same priority. The text
        // was drawn at depth 117, under the background at 119; through a
        // half-transparent background black text vanished.
        let window_priority = 117;
        let background = graph_render_z(window_priority);
        let text = text_render_z(window_priority);
        // Equal depth: the text, submitted later, is drawn after it.
        assert_eq!(text, background);
        assert!(text > graph_render_z(window_priority - 1));
        assert!(text < graph_render_z(window_priority + 1));
    }

    fn api() -> RuntimeTraceApi {
        RuntimeTraceApi::new(ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap())
    }

    fn item(z: i32) -> RuntimeGraphDrawItem {
        RuntimeGraphDrawItem {
            owner_object: None,
            key: "test".into(),
            x: 10.0,
            y: 20.0,
            width: 12.0,
            height: 14.0,
            src_x: 2.0,
            src_y: 3.0,
            src_width: 6.0,
            src_height: 7.0,
            opacity: 0.5,
            ignore_source_alpha: true,
            rotation_degrees: 30.0,
            destination_quad: Some([[1.0, 2.0], [1.0, 4.0], [3.0, 4.0], [3.0, 2.0]]),
            linear_sampling: false,
            clip: Some(RuntimeClipRect {
                x: 1.0,
                y: 2.0,
                width: 3.0,
                height: 4.0,
            }),
            z,
            blend_mode: 3,
            order_serial: 0,
            hit_id: 0,
        }
    }

    #[test]
    fn window_punch_submits_one_plane_and_keeps_the_highlight() {
        use crate::native_selection::{NativeSelectionData, NativeSelectionRequest};
        let mut api = api();
        let font = crate::render::FontProvider::load_system_cjk_font().unwrap();
        let _session = snapshot::enter_font_session(&font);
        let window = api.alloc_window_surface(320, 96).unwrap();
        api.graph_surfaces.get_mut(&window).unwrap().punch_items = true;
        api.surface_text_states.entry(window).or_default().font_size = 20;
        let selection = api.start_selection(NativeSelectionRequest {
            owner_thread_id: 1,
            opcode: crate::NativeOpcode { group: 0x90, id: 0xa0 },
            window,
            allow_cancel: true,
            data: NativeSelectionData::Items {
                text: vec!["First".into(), "Second".into()],
                columns: 1,
                centered: false,
                color: 0xffffff,
                initial: 0,
                overlays: None,
                blink_confirmation: false,
            },
        }).unwrap();
        assert!(api.poll_selection(selection, &[], false).is_none());
        let plane = snapshot::mask_window_text(&api, window, false, None).unwrap();
        let textures = BTreeMap::from([(
            plane.item.key.clone(),
            CachedGraphTexture {
                handle: TextureHandle { id: 73, width: 320, height: 96 },
                revision: 1,
                last_used_frame: 1,
                bytes: plane.image.rgba.len(),
            },
        )]);
        let nodes = plane.nodes.into_iter().collect();
        let commands = compose_commands(&api, vec![plane.item], &textures, &nodes, &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new()).unwrap();
        let mut textures = 0;
        let mut highlights = 0;
        for command in commands {
            match command {
                RenderCommand::DrawTexture { texture: 73, .. } => textures += 1,
                RenderCommand::DrawText { text, .. } => {
                    assert_eq!(text, "First");
                    highlights += 1;
                }
                _ => {}
            }
        }
        assert_eq!(textures, 1);
        assert!(highlights > 0);
    }

    #[test]
    fn shared_commands_preserve_native_order_sampling_clip_and_blend() {
        let textures = BTreeMap::from([(
            "test".into(),
            CachedGraphTexture {
                handle: TextureHandle {
                    id: 7,
                    width: 20,
                    height: 30,
                },
                revision: 1,
                last_used_frame: 0,
                bytes: 20 * 30 * 4,
            },
        )]);
        let commands =
            compose_commands(&api(), vec![item(100), item(40), item(i32::MAX)], &textures, &BTreeSet::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new()).unwrap();
        let mut zs = Vec::new();
        for command in commands.into_iter().skip(1) {
            let RenderCommand::DrawTexture {
                texture,
                x,
                y,
                src_x,
                src_y,
                src_width,
                src_height,
                opacity,
                ignore_source_alpha,
                blend_mode,
                rotation_degrees,
                destination_quad,
                linear_sampling,
                clip,
                z,
                ..
            } = command
            else {
                panic!("texture command");
            };
            assert_eq!((texture, x, y), (7, 10.0, 20.0));
            assert_eq!(
                (src_x, src_y, src_width, src_height),
                (0.1, 0.1, 0.3, 7.0 / 30.0)
            );
            assert_eq!(
                (opacity, ignore_source_alpha, blend_mode, rotation_degrees),
                (0.5, true, 3, 30.0)
            );
            assert_eq!(destination_quad, item(0).destination_quad);
            assert!(!linear_sampling);
            assert_eq!(clip, Some([1.0, 2.0, 3.0, 4.0]));
            zs.push(z);
        }
        assert_eq!(zs, vec![102, 102, i32::MAX]);
    }

    #[test]
    fn malformed_images_and_frame_budgets_are_errors() {
        assert!(
            image_bytes(&DecodedImage {
                width: u32::MAX,
                height: u32::MAX,
                rgba: vec![]
            })
            .is_err()
        );
        assert!(
            image_bytes(&DecodedImage {
                width: 1,
                height: 1,
                rgba: vec![0; 3]
            })
            .is_err()
        );
        assert!(check_frame_budget(MAX_FRAME_ITEMS + 1, 0, 0).is_err());
        assert!(check_frame_budget(0, MAX_FRAME_TEXTURE_BYTES + 1, 0).is_err());
        assert!(check_frame_budget(0, 0, MAX_FRAME_TEXT_BYTES + 1).is_err());
        assert!(validate_text("test", f32::NAN).is_err());
        assert!(validate_text("test", f32::INFINITY).is_err());
    }

    #[test]
    fn window_text_lines_are_the_window_pitch_apart() {
        // Wonderful Everyday's message window: font 28 and Graph91:89
        // spacing 25 make a line every 35 pixels (sub_42C4C0); the GPU drew
        // lines at the font's own height (about 28 pixels).
        let mut api = api();
        let window = api.alloc_window_surface(1280, 300).unwrap();
        api.set_graph_object_draw_enabled(window, true);
        api.graph_surfaces.get_mut(&window).unwrap().line_spacing_percent = 25;
        api.surface_text_states.entry(window).or_default().font_size = 28;
        api.start_native_message("ab\ncd".into(), Some(window));
        api.reveal_text_on_input();
        let commands = compose_commands(&api, Vec::new(), &BTreeMap::new(), &BTreeSet::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new()).unwrap();
        let pitches = commands
            .iter()
            .filter_map(|command| match command {
                RenderCommand::DrawText {
                    text, line_height, ..
                } if text == "ab\ncd" => Some(*line_height),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(!pitches.is_empty());
        assert!(pitches.iter().all(|pitch| *pitch == Some(35.0)));
    }

    #[test]
    fn shared_text_keeps_surface_position_opacity_clip_shadow_and_ruby() {
        let mut api = api();
        let mut surface = crate::runtime::graph::RuntimeSurface::bitmap(1, 200.0, 100.0);
        surface.display_attached = true;
        surface.x = 10.0;
        surface.y = 20.0;
        surface.opacity = 0.5;
        api.graph_surfaces.insert(1, surface);
        api.graph_defaults.shadow_enabled = true;
        api.graph_defaults.configure_shadow(10, 10, 128);
        api.graph_defaults.text_style.ruby_height = 8;
        let node = crate::runtime::text::RuntimeTextNode {
            text: "日本".into(),
            enabled: true,
            owner_object: None,
            screen_attached: false,
            target_surface: Some(1),
            x: 4.0,
            y: 6.0,
            size: 20.0,
            line_height: 24.0,
            formatted_layout: true,
            reserve_ruby_band: false,
            color: [1.0, 0.8, 0.6, 0.8],
            z: 400,
            ruby_spans: vec![crate::runtime::text_anim::RuntimeRubySpan {
                start_char: 0,
                end_char: 2,
                reading: "にほん".into(),
            }],
            style_spans: Vec::new(),
        };
        let layout = api.formatted_text_layout(&node);
        api.text_nodes.insert(2, node.clone());
        let commands = compose_commands(&api, Vec::new(), &BTreeMap::new(), &BTreeSet::new(), &BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new()).unwrap();
        assert_eq!(commands.len(), 5);
        let RenderCommand::DrawText {
            text,
            x,
            y,
            color,
            clip,
            z,
            ..
        } = &commands[2]
        else {
            panic!("body command");
        };
        assert_eq!(text, "日本");
        assert_eq!((*x, *y), (14.0, 26.0 + layout.body_y_offset));
        assert_eq!(color[3], 0.4);
        assert_eq!(*clip, Some([10.0, 20.0, 200.0, 100.0]));
        // Text, its shadow and its ruby share the depth of the images at
        // its priority and keep their order by submission.
        assert_eq!(*z, text_render_z(400));
        assert!(matches!(
            &commands[1],
            RenderCommand::DrawText { z: 402, .. }
        ));
        assert!(matches!(
            &commands[3],
            RenderCommand::DrawText { z: 402, .. }
        ));
        let RenderCommand::DrawText {
            text,
            color,
            clip,
            z,
            size,
            ..
        } = &commands[4]
        else {
            panic!("ruby command");
        };
        assert_eq!(text, "にほん");
        assert_eq!(color[3], 0.4);
        assert_eq!(*clip, Some([10.0, 20.0, 200.0, 100.0]));
        assert_eq!((*z, *size), (402, 8.0));
    }
}

#[cfg(all(test, console_backend))]
mod native_texture_cache_tests {
    use super::*;
    use crate::render::{FontProvider, NativeDraw, NativeGpu};
    use std::cell::Cell;

    const SWITCH_TEXTURE_SLOTS: u64 = 4096;
    thread_local! {
        static LIVE: Cell<u64> = const { Cell::new(0) };
        static NEXT: Cell<u64> = const { Cell::new(1) };
    }

    unsafe extern "C" fn create(_: u32, _: u32, _: *const u8) -> u64 {
        if LIVE.get() >= SWITCH_TEXTURE_SLOTS {
            return 0;
        }
        LIVE.set(LIVE.get() + 1);
        let current = NEXT.get();
        NEXT.set(current + 1);
        current
    }

    unsafe extern "C" fn update(_: u64, _: u32, _: u32, _: *const u8) -> i32 {
        0
    }
    unsafe extern "C" fn destroy(_: u64) {
        LIVE.set(LIVE.get() - 1);
    }
    unsafe extern "C" fn begin(_: *const f32) -> i32 {
        0
    }
    unsafe extern "C" fn draw(_: *const NativeDraw) -> i32 {
        0
    }
    unsafe extern "C" fn end() -> i32 {
        0
    }

    #[test]
    fn reclaims_idle_native_textures_before_upload_when_backend_is_full() {
        let manager = ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api = RuntimeTraceApi::new(manager);
        let font = FontProvider::load_system_cjk_font().unwrap();
        let backend = NativeGpu {
            create,
            update,
            destroy,
            begin,
            draw,
            end,
        };
        let mut renderer = Renderer::new_native(1, 1, font, backend).unwrap();
        let mut textures = BTreeMap::new();
        let image = DecodedImage {
            width: 1,
            height: 1,
            rgba: vec![16, 32, 64, 255],
        };

        for id in 0..SWITCH_TEXTURE_SLOTS {
            let key = format!("verify:old:{id}");
            textures.insert(
                key.clone(),
                CachedGraphTexture {
                    handle: renderer.insert_rgba(&image).unwrap(),
                    revision: api.graph_image_revision(&key),
                    last_used_frame: 1,
                    bytes: 4,
                },
            );
            api.store_graph_image(key, image.clone());
        }

        api.store_graph_image("verify:new".into(), image);
        api.install_native_map_filter_layer(42, "verify:new".into(), 1, 1);
        assert_eq!(api.graph_output_draw_items().len(), 1);
        let commands = prepare_scene_frame(&mut renderer, &api, &mut textures, 2).unwrap();
        assert!(!commands.is_empty());
        assert!(textures.contains_key("verify:new"));
        assert_eq!(LIVE.get(), 1);
    }
}
