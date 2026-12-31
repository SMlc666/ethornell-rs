//! Backend-neutral, immutable host presentation packets. The ordinary native
//! frame compiler, scheduling, text layout and glyph rasterizer are shared
//! with the standalone renderer. Only concrete texture realization differs.
use super::*;
use crate::render::{FontFallback, HostPlanBlend, TextureId, shared::*};
use ab_glyph::FontArc;

// Same logical source memory budget as the ordinary frame compiler. This
// limits the producer's own texture store and complete frame views, not
// allocations retained by an external consumer of old immutable packets.
const MAX_TEXTURE_BYTES: usize = 256 * 1024 * 1024;
const MAX_TEXTURE_DIMENSION: u32 = 16384;

fn error(message: &str) -> EthornellError {
    EthornellError::Other(message.into())
}

fn checked_texture_bytes(width: u32, height: u32) -> Result<usize> {
    if width == 0 || height == 0 || width > MAX_TEXTURE_DIMENSION || height > MAX_TEXTURE_DIMENSION
    {
        return Err(error("host render plan texture dimensions unsupported"));
    }
    (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .filter(|&bytes| bytes <= MAX_TEXTURE_BYTES)
        .ok_or_else(|| error("host render plan texture bytes exceeded"))
}

/// Metadata for a texture realization owned by the embedding host. The
/// caller owns the immutable bytes and revision, never a VM/device pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostPlanTexture {
    pub stream: u64,
    pub id: TextureId,
    pub revision: u64,
    pub width: u32,
    pub height: u32,
    pub opaque: bool,
}

/// Bitmap data is borrowed during a native graph update, or transferred
/// when the native font rasterizer has just generated a new owned glyph
/// image. A host can retain its own immutable allocation without another
/// copy of the latter.
pub enum HostTexturePixels<'a> {
    Borrowed(&'a DecodedImage),
    Owned(DecodedImage),
}

impl HostTexturePixels<'_> {
    pub fn image(&self) -> &DecodedImage {
        match self {
            Self::Borrowed(image) => image,
            Self::Owned(image) => image,
        }
    }
}

/// Embedding-host capability, not a second texture cache inside the VM.
/// Implementations own their texture bytes/leases, IDs, revisions, budgets
/// and exact descriptor lookup. In-place updates retain the supplied ID.
/// The VM invokes this only on its creating thread; external immutable
/// pixel snapshots can have a different consumer lifetime.
pub trait HostTextureSink {
    fn stream_id(&self) -> u64;
    fn cache_byte_limit(&self) -> usize;
    /// Check the host budget before native glyph/halo scratch is allocated.
    fn reserve_texture_bytes(&self, bytes: usize, temporary_bytes: usize) -> Result<()>;
    fn put_texture(
        &mut self,
        previous: Option<&TextureHandle>,
        pixels: HostTexturePixels<'_>,
        known_opaque: bool,
    ) -> Result<TextureHandle>;
    fn remove_texture(&mut self, id: TextureId);
    fn texture_info(&self, id: TextureId) -> Option<HostPlanTexture>;
}

/// Draws retain the actual native source rectangle, affine quad, rotation,
/// clip, opacity, sampling and raw blend selector. Text has already been
/// rasterized into its own native font-derived bitmap; no text string is
/// exported. Clear has no blend. An unrecovered native blend is explicit.
#[derive(Debug, Clone, PartialEq)]
pub struct HostPlanCommand {
    pub draw: RenderCommand,
    pub blend: Option<HostPlanBlend>,
    /// False for native bitmap draws; true for a lowered DrawText command.
    /// Text's explicit source-over is not a claim about native selector 1.
    pub rasterized_text: bool,
}

#[derive(Clone)]
pub struct HostRenderPlan {
    stream: u64,
    sequence: u64,
    size: [u32; 2],
    forced: bool,
    retained_scene:bool,
    scene_sequence:u64,
    feedback_owners:Arc<[(i32,u64)]>,
    raster_wait: bool,
    commands: Arc<[HostPlanCommand]>,
    textures: Arc<[HostPlanTexture]>,
}

impl HostRenderPlan {
    pub fn stream_id(&self) -> u64 {
        self.stream
    }
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
    pub fn size(&self) -> [u32; 2] {
        self.size
    }
    pub fn forced(&self) -> bool {
        self.forced
    }
    pub fn retained_scene(&self)->bool{self.retained_scene}
    pub fn scene_sequence(&self)->u64{self.scene_sequence}
    /// Complete configured feedback owner roster, including hidden owners.
    pub fn feedback_owners(&self)->&[(i32,u64)]{&self.feedback_owners}
    pub fn raster_wait(&self) -> bool {
        self.raster_wait
    }
    /// Complete draw order (stable within the native z value).
    pub fn commands(&self) -> &[HostPlanCommand] {
        &self.commands
    }
    /// Complete set of used texture revisions, not a delta. The host
    /// resolves each exact ID/revision through its own immutable store
    /// before another step; a stale descriptor must not bind newer pixels.
    pub fn textures(&self) -> &[HostPlanTexture] {
        &self.textures
    }
    /// A strict external renderer must refuse these or explicitly fall back.
    pub fn has_unrecovered_blend(&self) -> bool {
        self.commands
            .iter()
            .any(|command| matches!(command.blend, Some(HostPlanBlend::Unrecovered(_))))
    }
}

fn put_texture_checked(
    sink: &mut dyn HostTextureSink,
    previous: Option<&TextureHandle>,
    pixels: HostTexturePixels<'_>,
    known_opaque: bool,
) -> Result<TextureHandle> {
    let image = pixels.image();
    validate_rgba(image)?;
    checked_texture_bytes(image.width, image.height)?;
    let dimensions = [image.width, image.height];
    let previous_info = previous
        .map(|handle| {
            sink.texture_info(handle.id)
                .filter(|info| {
                    info.stream == sink.stream_id()
                        && info.width == handle.width
                        && info.height == handle.height
                        && info.revision != 0
                })
                .ok_or_else(|| error("stale host texture before update"))
        })
        .transpose()?;
    let handle = sink.put_texture(previous, pixels, known_opaque)?;
    if handle.id == 0
        || [handle.width, handle.height] != dimensions
        || previous.is_some_and(|h| h.id != handle.id)
    {
        return Err(error("host texture realization returned invalid identity"));
    }
    let info = sink
        .texture_info(handle.id)
        .ok_or_else(|| error("host returned missing texture descriptor"))?;
    if info.stream != sink.stream_id()
        || info.stream == 0
        || info.id != handle.id
        || [info.width, info.height] != dimensions
        || info.revision == 0
        || previous_info.is_some_and(|old| info.revision <= old.revision)
        || (known_opaque && !info.opaque)
    {
        return Err(error(
            "host texture realization returned stale or invalid revision",
        ));
    }
    Ok(handle)
}

struct PlanSink<'a> {
    textures: &'a mut dyn HostTextureSink,
    forced: &'a mut bool,
    raster_wait: &'a mut bool,
}

impl frame_presenter::FrameTextureSink for PlanSink<'_> {
    fn insert_rgba(&mut self, image: &DecodedImage) -> Result<TextureHandle> {
        put_texture_checked(
            self.textures,
            None,
            HostTexturePixels::Borrowed(image),
            false,
        )
    }
    fn insert_opaque_rgba(&mut self, image: &DecodedImage) -> Result<TextureHandle> {
        put_texture_checked(
            self.textures,
            None,
            HostTexturePixels::Borrowed(image),
            true,
        )
    }
    fn update_rgba(
        &mut self,
        handle: &TextureHandle,
        image: &DecodedImage,
    ) -> Result<TextureHandle> {
        put_texture_checked(
            self.textures,
            Some(handle),
            HostTexturePixels::Borrowed(image),
            false,
        )
    }
    fn update_opaque_rgba(
        &mut self,
        handle: &TextureHandle,
        image: &DecodedImage,
    ) -> Result<TextureHandle> {
        put_texture_checked(
            self.textures,
            Some(handle),
            HostTexturePixels::Borrowed(image),
            true,
        )
    }
    fn remove_texture(&mut self, id: TextureId) {
        self.textures.remove_texture(id);
    }
    fn set_raster_wait(&mut self, enabled: bool) {
        *self.raster_wait = enabled;
    }
    fn invalidate_presentation(&mut self) {
        *self.forced = true;
    }
    fn retained_invalidation(&self) -> bool {
        true
    }
    fn retain_idle_textures(&self) -> bool {
        true
    }
    fn requires_complete_resources(&self) -> bool {
        true
    }
    fn supports_direct_rgbx_transition(&self) -> bool { true }
    fn cache_byte_limit(&self) -> usize {
        self.textures.cache_byte_limit().min(MAX_TEXTURE_BYTES)
    }
}

pub(super) struct PacketPresenter {
    scene: frame_presenter::FramePresenter,
    graph_textures: BTreeMap<String, CachedGraphTexture>,
    sink: Box<dyn HostTextureSink>,
    glyph_textures: BTreeMap<TextCacheKey, TextureHandle>,
    last: Option<HostRenderPlan>,
    failed: bool,
    forced: bool,
    raster_wait: bool,
}

impl PacketPresenter {
    pub(super) fn new(sink: Box<dyn HostTextureSink>) -> Self {
        Self {
            scene: frame_presenter::FramePresenter::default(),
            graph_textures: BTreeMap::new(),
            sink,
            glyph_textures: BTreeMap::new(),
            last: None,
            failed: false,
            forced: false,
            raster_wait: false,
        }
    }
}

impl PacketPresenter {
    pub(super) fn frame(
        &mut self,
        api: &mut RuntimeTraceApi,
        font: &FontArc,
        fallback: &FontFallback,
        sequence: u64,
    ) -> Result<Option<HostRenderPlan>> {
        if self.failed {
            return Err(error("host render plan session failed; restart required"));
        }
        let result = self.frame_inner(api, font, fallback, sequence);
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    fn frame_inner(
        &mut self,
        api: &mut RuntimeTraceApi,
        font: &FontArc,
        fallback: &FontFallback,
        sequence: u64,
    ) -> Result<Option<HostRenderPlan>> {
        self.forced = false;
        let feedback_owners=api.native_feedback_owners();
        if !feedback_owners.is_empty()&&api.active_global_movie_handle().is_some_and(|handle|api.graph_effects.state(handle)==0){
            return Err(error("native feedback history with global movie requires independent owner synchronization"));
        }
        let size = [
            api.screen_width.max(1) as u32,
            api.screen_height.max(1) as u32,
        ];
        let commands = frame_presenter::prepare_frame(
            &mut PlanSink {
                textures: self.sink.as_mut(),
                forced: &mut self.forced,
                raster_wait: &mut self.raster_wait,
            },
            api,
            &mut self.graph_textures,
            &mut self.scene,
        )?;
        let packet = if let Some(commands) = commands {
            self.lower_commands(commands, font, fallback, size, sequence,feedback_owners)?
        } else if self.forced {
            // Graph91:00 may present the already retained scene without
            // consuming a scene refresh. Do not fabricate a texture revision.
            let mut packet = self
                .last
                .clone()
                .ok_or_else(|| error("missing retained host frame"))?;
            if packet.size != size {
                return Err(error("retained host frame size changed"));
            }
            packet.sequence = sequence;
            packet.forced = true;
            packet.retained_scene=true;
            packet.raster_wait = self.raster_wait;
            packet
        } else {
            return Ok(None);
        };
        self.last = Some(packet.clone());
        Ok(Some(packet))
    }

    fn lower_commands(
        &mut self,
        commands: Vec<RenderCommand>,
        font: &FontArc,
        fallback: &FontFallback,
        size: [u32; 2],
        sequence: u64,
        feedback_owners:Vec<(i32,u64)>,
    ) -> Result<HostRenderPlan> {
        let active_text = commands
            .iter()
            .filter_map(|cmd| match cmd {
                RenderCommand::DrawText {
                    text,
                    size,
                    line_height,
                    color,
                    styles,
                    glow,
                    ..
                } => Some(TextCacheKey::new(
                    text,
                    *size,
                    *line_height,
                    *color,
                    styles,
                    *glow,
                )),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        let stale = self
            .glyph_textures
            .keys()
            .filter(|key| !active_text.contains(*key))
            .cloned()
            .collect::<Vec<_>>();
        for key in stale {
            if let Some(handle) = self.glyph_textures.remove(&key) {
                self.sink.remove_texture(handle.id);
            }
        }
        let mut lowered = Vec::with_capacity(commands.len());
        let mut used = BTreeSet::new();
        let mut used_feedback=BTreeSet::new();
        for cmd in commands {
            let (draw, blend, rasterized_text) = match cmd {
                RenderCommand::Clear { .. } => (cmd, None, false),
                RenderCommand::NativeRgbxPrefixGradient{radius,..} if (1..=256).contains(&radius)=>(cmd,None,false),
                RenderCommand::NativeRgbxPrefixGradient{..}=>return Err(error("invalid native prefix gradient radius")),
                RenderCommand::NativeRgbxPrefixAffine{axis,..}=>{
                    if axis.destination!=[0,0,size[0] as i32,size[1] as i32]||axis.source_format!=1||axis.direct_alpha
                        ||axis.kind!=crate::render::shared::NativeFixed16Kind::BackgroundCopy||axis.row_deform.is_some()||axis.source_mix.is_some()||axis.color_filters.is_some(){
                        return Err(error("invalid native prefix affine source geometry"));
                    }
                    (cmd,None,false)
                },
                RenderCommand::NativeRgbxPrefixDisplacement{displacement,..}=>{
                    let map=self.sink.texture_info(displacement.map_texture).ok_or_else(||error("native main displacement map absent"))?;
                    if !(1..=256).contains(&displacement.level)||map.width<size[0]||map.height<size[1]{
                        return Err(error("invalid native main displacement target extent"));
                    }
                    used.insert(displacement.map_texture);
                    if let Some(second)=displacement.second_texture{
                        let other=self.sink.texture_info(second).ok_or_else(||error("native main second displacement map absent"))?;
                        if displacement.level==256||map.width!=other.width||map.height!=other.height{
                            return Err(error("invalid native main dual displacement geometry"));
                        }
                        used.insert(second);
                    }
                    (cmd,None,false)
                },
                RenderCommand::NativeRgbxPrefixRipple{vector,..}=>{
                    let map=self.sink.texture_info(vector.map_texture).ok_or_else(||error("native main ripple map absent"))?;
                    let waves=self.sink.texture_info(vector.wave_texture).ok_or_else(||error("native main ripple waves absent"))?;
                    let pixels=u64::from(size[0])*u64::from(size[1])*2;
                    let map_width=pixels.min(8192);
                    let wave_width=vector.wave_count.min(256);
                    if vector.background.is_none_or(|bg|bg.source_translation!=[0,0]||bg.map_extent!=size)
                        ||vector.map_texture==vector.wave_texture||!(1..=65536).contains(&vector.wave_count)
                        ||map_width==0||u64::from(map.width)!=map_width||u64::from(map.height)!=pixels.div_ceil(map_width)
                        ||waves.width!=wave_width||waves.height!=vector.wave_count.div_ceil(wave_width){
                        return Err(error("invalid current native main ripple input geometry"));
                    }
                    used.insert(vector.map_texture);used.insert(vector.wave_texture);
                    (cmd,None,false)
                },
                RenderCommand::NativeRgbxPrefixFeedback{owner,epoch,alpha,..}=>{
                    if alpha>256||epoch==0||!feedback_owners.contains(&(owner,epoch))||!used_feedback.insert(owner){
                        return Err(error("invalid current native feedback owner or reset epoch"));
                    }
                    (cmd,None,false)
                },
                RenderCommand::DrawTexture {
                    texture,
                    opacity,
                    ignore_source_alpha,
                    blend_mode,
                    native_rgbx_parameter,
                    native_rgbx_raw_profile,
                    native_rgbx_transition,
                    native_rgbx_mask,
                    native_rgbx_fixed16_sample,
                    native_rgbx_vector_sample,
                    native_rgbx_horizontal_filter,
                    native_rgbx_mosaic,
                    native_rgbx_displacement,
                    native_rgbx_perspective,
                    width,height,rotation_degrees,destination_quad,linear_sampling,
                    ..
                } => {
                    let image = self
                        .sink
                        .texture_info(texture)
                        .ok_or_else(|| error("host render texture absent"))?;
                    if let Some(perspective)=native_rgbx_perspective{
                        let rows=self.sink.texture_info(perspective.rows_texture).ok_or_else(||error("native perspective row table absent"))?;
                        let reciprocal=self.sink.texture_info(perspective.reciprocal_texture).ok_or_else(||error("native perspective reference absent"))?;
                        let [w,h]=perspective.extent;
                        if !(1..=8192).contains(&w)||!(1..=8191).contains(&h)||u64::from(w)*u64::from(h)>16*1024*1024
                            ||[width,height]!=[w as f32,h as f32]||rotation_degrees!=0.0||destination_quad.is_some()||linear_sampling
                            ||!matches!(perspective.source_format,1|2)||!matches!(blend_mode,0|1|0x20|2|3|4|5|6|7|8|9|0x21..=0x27|0x40|0x41|0x80|0xc0|0xc1|0xf0|0xff)||ignore_source_alpha
                            ||perspective.direct!=super::native_sprite_perspective::native_mode6_direct(blend_mode,perspective.color_filters.is_none())
                            ||perspective.source_format==1&&blend_mode==0xff&&native_rgbx_parameter==Some(3)
                            ||perspective.span_rows[0].checked_add(perspective.span_rows[1]).is_none_or(|end|end>h)
                            ||native_rgbx_parameter.is_none()||native_rgbx_transition.is_some()||native_rgbx_mask.is_some()
                            ||native_rgbx_fixed16_sample.is_some()||native_rgbx_vector_sample.is_some()
                            ||native_rgbx_horizontal_filter.is_some()||native_rgbx_mosaic.is_some()||native_rgbx_displacement.is_some()
                            ||rows.width!=8||rows.height!=h+1||reciprocal.width!=4096||reciprocal.height!=1
                            ||perspective.rows_texture==texture||perspective.reciprocal_texture==texture
                            ||perspective.rows_texture==perspective.reciprocal_texture{
                            return Err(error("invalid native projector coefficient ownership or geometry"));
                        }
                        used.insert(perspective.rows_texture);used.insert(perspective.reciprocal_texture);
                        if let Some(deform)=perspective.row_deform{
                            let input=self.sink.texture_info(deform.coefficient_texture).ok_or_else(||error("native perspective deformation absent"))?;
                            let [vw,vh]=deform.virtual_extent;
                            if input.width!=1||input.height!=vh||!(1..=8192).contains(&vw)||!(1..=8192).contains(&vh)
                                ||u64::from(vw)*u64::from(vh)>16*1024*1024
                                ||[texture,perspective.rows_texture,perspective.reciprocal_texture].contains(&deform.coefficient_texture){
                                return Err(error("invalid native perspective deformation ownership or geometry"));
                            }
                            used.insert(deform.coefficient_texture);
                        }
                        if let Some(mix)=perspective.source_mix{
                            let second=self.sink.texture_info(mix.secondary_texture).ok_or_else(||error("native perspective secondary absent"))?;
                            if (perspective.source_format==2)!=mix.reciprocal_texture.is_some()||
                                mix.reciprocal_texture.is_some_and(|profile|profile!=perspective.reciprocal_texture)
                                ||mix.mix>256||second.width!=image.width||second.height!=image.height
                                ||[perspective.rows_texture,perspective.reciprocal_texture].contains(&mix.secondary_texture)
                                ||perspective.row_deform.is_some_and(|row|row.coefficient_texture==mix.secondary_texture){
                                return Err(error("invalid native perspective qualified dual source"));
                            }
                            used.insert(mix.secondary_texture);
                        }
                        if let Some(filters)=perspective.color_filters{
                            let coefficients=self.sink.texture_info(filters.coefficient_texture)
                                .ok_or_else(||error("native perspective color filters absent"))?;
                            if !(1..=16).contains(&filters.count)||coefficients.width!=2||coefficients.height!=u32::from(filters.count)
                                ||[texture,perspective.rows_texture,perspective.reciprocal_texture].contains(&filters.coefficient_texture)
                                ||perspective.row_deform.is_some_and(|row|row.coefficient_texture==filters.coefficient_texture)
                                ||perspective.source_mix.is_some_and(|mix|mix.secondary_texture==filters.coefficient_texture){
                                return Err(error("invalid native perspective color filter ownership"));
                            }
                            used.insert(filters.coefficient_texture);
                        }
                    }
                    if let Some(axis)=native_rgbx_fixed16_sample {
                        use crate::render::shared::NativeFixed16Kind;
                        let plain_filter=axis.kind==NativeFixed16Kind::SpritePlainColorFilter;
                        let background=!matches!(axis.kind,NativeFixed16Kind::Sprite|NativeFixed16Kind::SpritePlainColorFilter);
                        let versioned=axis.kind==NativeFixed16Kind::BackgroundLayerBgi16562;
                        let argb_bg=matches!(axis.kind,NativeFixed16Kind::BackgroundDirectArgbScaled|NativeFixed16Kind::BackgroundDirectArgbFull)||(versioned&&axis.source_format==2);
                        let scaled_alpha=axis.source_format==2&&matches!(blend_mode,0|1|0x20)&&axis.kind!=NativeFixed16Kind::BackgroundDirectArgbFull&&axis.color_filters.is_none();
                        if axis.destination[2]<0||axis.destination[3]<0||ignore_source_alpha!=(background&&!argb_bg)
                            ||!matches!(axis.source_format,1|2)||axis.direct_alpha!=scaled_alpha
                            ||native_rgbx_parameter.is_none()||native_rgbx_mask.is_some()||native_rgbx_transition.is_some()||native_rgbx_vector_sample.is_some()
                            ||!matches!(blend_mode,0|1|0x20|2|3|4|5|6|7|8|9|0x21..=0x27|0x40|0x41|0x80|0xc0|0xc1|0xf0|0xff){
                            return Err(error("invalid native fixed16 RGBX source"));
                        }
                        if background&&(axis.source_format!=(if argb_bg{2}else{1})
                            ||match axis.kind {
                                NativeFixed16Kind::BackgroundCopy=>blend_mode!=0x80||native_rgbx_parameter!=Some(0)||opacity!=1.0,
                                NativeFixed16Kind::BackgroundLayer=>!matches!(blend_mode,2|4|5|6|0x21|0x41|0x80|0xc0|0xc1|0xf0),
                                NativeFixed16Kind::BackgroundLayerBgi16562=>axis.direct_alpha||!matches!(blend_mode,2..=9|0x21..=0x27|0x40|0x41|0x80|0xc0|0xc1|0xf0|0xff)
                                    ||(axis.source_format==1&&blend_mode==0xff&&native_rgbx_parameter==Some(3)),
                                NativeFixed16Kind::BackgroundDirectLayer=>blend_mode!=1,
                                NativeFixed16Kind::BackgroundDirectArgbScaled=>blend_mode!=1||!axis.direct_alpha,
                                NativeFixed16Kind::BackgroundDirectArgbFull=>blend_mode!=1||axis.direct_alpha||axis.bilinear_q4
                                    ||axis.step_x_q16!=[65536,0]||axis.step_y_q16!=[0,65536]
                                    ||axis.start_q16.iter().any(|v|*v<0||v&65535!=0),
                                NativeFixed16Kind::Sprite|NativeFixed16Kind::SpritePlainColorFilter=>true,
                            }||axis.row_deform.is_some()||axis.source_mix.is_some()
                            ||native_rgbx_displacement.is_some()||native_rgbx_horizontal_filter.is_some()||native_rgbx_mosaic.is_some()){
                            return Err(error("invalid native direct background affine source"));
                        }
                        if let Some(row)=axis.row_deform{
                            let table=self.sink.texture_info(row.coefficient_texture).ok_or_else(||error("native row coefficient table absent"))?;
                            if row.coefficient_texture==texture||table.width!=1||table.height!=row.virtual_extent[1]
                                ||!(1..=8192).contains(&row.virtual_extent[0])||!(1..=8192).contains(&row.virtual_extent[1]){
                                return Err(error("invalid native row deformation source"));
                            }
                            used.insert(row.coefficient_texture);
                        }
                        if let Some(mix)=axis.source_mix{
                            let second=self.sink.texture_info(mix.secondary_texture).ok_or_else(||error("native retained dual source absent"))?;
                            if (axis.source_format==2)!=mix.reciprocal_texture.is_some()||mix.mix>256||second.width!=image.width||second.height!=image.height{
                                return Err(error("invalid native projected dual sources"));
                            }
                            if let Some(profile)=mix.reciprocal_texture{
                                let table=self.sink.texture_info(profile).ok_or_else(||error("native ARGB dual reciprocal absent"))?;
                                if table.width!=4096||table.height!=1||[texture,mix.secondary_texture].contains(&profile)
                                    ||axis.row_deform.is_some_and(|row|row.coefficient_texture==profile){
                                    return Err(error("invalid native ARGB dual profile ownership"));
                                }
                                used.insert(profile);
                            }
                            used.insert(mix.secondary_texture);
                        }
                        if plain_filter&&(axis.source_format!=2||axis.color_filters.is_none()||axis.direct_alpha||axis.bilinear_q4
                            ||(!matches!(blend_mode,0|1|0x20)&&native_rgbx_raw_profile.is_none())
                            ||axis.step_x_q16!=[65536,0]||axis.step_y_q16!=[0,65536]
                            ||axis.start_q16.iter().any(|v|*v<0||v&65535!=0)
                            ||axis.row_deform.is_some()||axis.source_mix.is_some()){
                            return Err(error("invalid native plain ARGB color filter source"));
                        }
                        if let Some(filters)=axis.color_filters{
                            let coefficients=self.sink.texture_info(filters.coefficient_texture)
                                .ok_or_else(||error("native fixed16 color filters absent"))?;
                            if !matches!(axis.kind,NativeFixed16Kind::Sprite|NativeFixed16Kind::SpritePlainColorFilter)||axis.direct_alpha
                                ||(!matches!(blend_mode,0|1|0x20)&&native_rgbx_raw_profile.is_none())||!(1..=16).contains(&filters.count)
                                ||coefficients.width!=2||coefficients.height!=u32::from(filters.count)
                                ||filters.coefficient_texture==texture
                                ||axis.row_deform.is_some_and(|row|row.coefficient_texture==filters.coefficient_texture)
                                ||axis.source_mix.is_some_and(|mix|mix.secondary_texture==filters.coefficient_texture||mix.reciprocal_texture==Some(filters.coefficient_texture)){
                                return Err(error("invalid native fixed16 color filter ownership or source"));
                            }
                            used.insert(filters.coefficient_texture);
                        }
                    }
                    if let Some(filter)=native_rgbx_horizontal_filter{
                        if !(1..=256).contains(&filter.level)||blend_mode!=0x80||!ignore_source_alpha||opacity!=1.0
                            ||native_rgbx_parameter!=Some(0)||native_rgbx_fixed16_sample.is_some()
                            ||native_rgbx_mask.is_some()||native_rgbx_transition.is_some()||native_rgbx_vector_sample.is_some()||native_rgbx_mosaic.is_some()||native_rgbx_displacement.is_some(){
                            return Err(error("invalid native horizontal RGBX filter"));
                        }
                    }
                    if let Some(mosaic)=native_rgbx_mosaic{
                        if mosaic.level>256||mosaic.transparency>255||blend_mode!=0x80||!ignore_source_alpha||opacity!=1.0
                            ||native_rgbx_parameter!=Some(0)||native_rgbx_fixed16_sample.is_some()
                            ||native_rgbx_mask.is_some()||native_rgbx_transition.is_some()||native_rgbx_vector_sample.is_some()
                            ||native_rgbx_horizontal_filter.is_some()||native_rgbx_displacement.is_some(){
                            return Err(error("invalid native RGBX mosaic filter"));
                        }
                    }
                    if let Some(displacement)=native_rgbx_displacement{
                        let map=self.sink.texture_info(displacement.map_texture).ok_or_else(||error("native displacement map absent"))?;
                        if !(1..=256).contains(&displacement.level)||blend_mode!=0x80||!ignore_source_alpha||opacity!=1.0
                            ||native_rgbx_parameter!=Some(0)||native_rgbx_fixed16_sample.is_some()||native_rgbx_mask.is_some()
                            ||native_rgbx_transition.is_some()||native_rgbx_vector_sample.is_some()||native_rgbx_horizontal_filter.is_some()
                            ||native_rgbx_mosaic.is_some()||displacement.map_texture==texture||map.width!=image.width||map.height!=image.height{
                            return Err(error("invalid native RGBX displacement"));
                        }
                        used.insert(displacement.map_texture);
                        if let Some(second)=displacement.second_texture{
                            let other=self.sink.texture_info(second).ok_or_else(||error("native second displacement map absent"))?;
                            if displacement.level==256||second==texture||map.width!=other.width||map.height!=other.height{
                                return Err(error("invalid native dual displacement geometry"));
                            }
                            used.insert(second);
                        }
                    }
                    if let Some(vector)=native_rgbx_vector_sample{
                        let map=self.sink.texture_info(vector.map_texture).ok_or_else(||error("native vector map absent"))?;
                        let waves=self.sink.texture_info(vector.wave_texture).ok_or_else(||error("native vector waves absent"))?;
                        let distinct=vector.map_texture!=texture&&vector.wave_texture!=texture&&vector.map_texture!=vector.wave_texture;
                        if native_rgbx_fixed16_sample.is_some()||native_rgbx_mask.is_some()||native_rgbx_transition.is_some()
                            ||native_rgbx_parameter.is_none()||!distinct||vector.wave_count==0||vector.wave_count>65536
                            ||match vector.background {
                                None=>blend_mode!=1,
                                Some(bg)=>blend_mode!=0x80||native_rgbx_parameter!=Some(0)||!ignore_source_alpha||opacity!=1.0
                                    ||bg.source_translation.iter().any(|&v|!(-8192..=8192).contains(&v))
                                    ||bg.map_extent.iter().any(|&v|!(1..=8192).contains(&v)),
                            }
                            ||u64::from(waves.width)*u64::from(waves.height)<u64::from(vector.wave_count)
                            ||map.width==0||map.height==0{
                            return Err(error("invalid native vector input ownership"));
                        }
                        used.insert(vector.map_texture);used.insert(vector.wave_texture);
                    }
                    use crate::render::shared::NativeRgbxMaskKind;
                    let mut direct_sprite_mask=false;
                    let mut direct_binary_gate=false;
                    let mut backf_mask=false;
                    if let Some(mask)=native_rgbx_mask{
                        let source=self.sink.texture_info(mask.mask_texture).ok_or_else(||error("native mask source absent"))?;
                        if native_rgbx_transition.is_some()||native_rgbx_fixed16_sample.is_some()||mask.mask_texture==texture
                            ||!mask.mask_src.iter().all(|v|v.is_finite()){
                            return Err(error("invalid native mask ownership"));
                        }
                        used.insert(mask.mask_texture);
                        match mask.kind{
                            NativeRgbxMaskKind::Backf{coefficient_texture}=>{
                                let table=self.sink.texture_info(coefficient_texture).ok_or_else(||error("native mask coefficient table absent"))?;
                                if native_rgbx_parameter.is_some()||blend_mode!=1||!ignore_source_alpha||opacity!=1.0||table.width!=256||table.height!=1{
                                    return Err(error("invalid native RGBX mask sources"));
                                }
                                used.insert(coefficient_texture);backf_mask=true;
                            }
                            NativeRgbxMaskKind::Sprite{source_format,threshold,shift,direct,color_filters}=>{
                                if native_rgbx_parameter.is_none()||!matches!(source_format,1|2)||threshold>=256
                                    ||shift>if direct{31}else{6}||direct!=(matches!(blend_mode,0|1|0x20)&&color_filters.is_none())
                                    ||ignore_source_alpha!=(direct&&source_format==1)||source.width==0||source.height==0
                                    ||mask.mask_src!=[0.0,0.0,1.0,1.0]{
                                    return Err(error("invalid native Sprite mask sources"));
                                }
                                if let Some(filters)=color_filters{
                                    let table=self.sink.texture_info(filters.coefficient_texture).ok_or_else(||error("Native Sprite mask filters absent"))?;
                                    if native_rgbx_raw_profile.is_none()||direct||!(1..=16).contains(&filters.count)
                                        ||table.width!=2||table.height!=u32::from(filters.count)
                                        ||[texture,mask.mask_texture].contains(&filters.coefficient_texture){
                                        return Err(error("Invalid native Sprite mask filter coefficients"));
                                    }
                                    used.insert(filters.coefficient_texture);
                                }
                                direct_sprite_mask=direct;
                            }
                            NativeRgbxMaskKind::BinaryArgbGate{direct}=>{
                                if native_rgbx_parameter.is_none_or(|p|p>256)||ignore_source_alpha||linear_sampling||rotation_degrees!=0.0||destination_quad.is_some()||source.width==0||source.height==0
                                    ||direct!=matches!(blend_mode,0|1|0x20)||native_rgbx_vector_sample.is_some()
                                    ||native_rgbx_horizontal_filter.is_some()||native_rgbx_mosaic.is_some()
                                    ||native_rgbx_displacement.is_some()||native_rgbx_perspective.is_some()
                                    ||mask.mask_src[0]<0.0||mask.mask_src[1]<0.0||mask.mask_src[2]<=0.0||mask.mask_src[3]<=0.0
                                    ||mask.mask_src[0]+mask.mask_src[2]>1.000001||mask.mask_src[1]+mask.mask_src[3]>1.000001{
                                    return Err(error("invalid native binary ARGB gate sources"));
                                }
                                direct_binary_gate=direct;
                            }
                        }
                    }
                    if native_rgbx_raw_profile.is_some(){
                        // The current raw router may follow a qualified Sprite
                        // format2 temporary, never a direct sampler/other domain.
                        if native_rgbx_parameter.is_none_or(|p|p>256)||ignore_source_alpha||linear_sampling||rotation_degrees!=0.0||destination_quad.is_some()
                            ||native_rgbx_transition.is_some_and(|t|!matches!(t.kind,NativeRgbxTransitionKind::ArgbCache{..}))
                            ||native_rgbx_fixed16_sample.is_some_and(|sample|sample.direct_alpha||!matches!(sample.kind,crate::render::shared::NativeFixed16Kind::Sprite|crate::render::shared::NativeFixed16Kind::SpritePlainColorFilter))
                            ||native_rgbx_vector_sample.is_some_and(|v|v.background.is_some()||blend_mode!=1)||native_rgbx_horizontal_filter.is_some()
                            ||native_rgbx_mosaic.is_some()||native_rgbx_displacement.is_some()||native_rgbx_perspective.is_some()
                            ||native_rgbx_mask.is_some_and(|m|!matches!(m.kind,NativeRgbxMaskKind::BinaryArgbGate{direct:false}|NativeRgbxMaskKind::Sprite{direct:false,..})){
                            return Err(error("invalid current native ordinary raw profile"));
                        }
                    }
                    let mut direct_transition=false;
                    if let Some(transition)=native_rgbx_transition{
                        if transition.mix>256 || transition.parameter>256 || !transition.secondary_src.iter().all(|v|v.is_finite())
                            ||self.sink.texture_info(transition.secondary_texture).is_none()||native_rgbx_mask.is_some()
                            ||native_rgbx_fixed16_sample.is_some()||native_rgbx_vector_sample.is_some()
                            ||match transition.kind{
                                NativeRgbxTransitionKind::DirectArgb=>!matches!(blend_mode,0|1|0x20)||ignore_source_alpha||native_rgbx_parameter.is_some()||native_rgbx_raw_profile.is_some()||transition.color_filters.is_some(),
                                NativeRgbxTransitionKind::RgbCache|NativeRgbxTransitionKind::ArgbCache{..}=>{
                                    let argb=matches!(transition.kind,NativeRgbxTransitionKind::ArgbCache{..});
                                    ignore_source_alpha==argb||native_rgbx_parameter!=Some(transition.parameter)
                                        ||native_rgbx_raw_profile.is_some()!=argb
                                        ||!matches!(blend_mode,0|1|0x20|2|3|4|5|6|7|8|9|0x21..=0x27|0x40|0x41|0x80|0xc0|0xc1|0xf0|0xff)
                                        ||(matches!(blend_mode,0|1|0x20)&&transition.color_filters.is_none())
                                }
                            }{
                            return Err(error("invalid native RGBX two-source transition"));
                        }
                        if let NativeRgbxTransitionKind::ArgbCache{reciprocal_texture}=transition.kind{
                            let table=self.sink.texture_info(reciprocal_texture).ok_or_else(||error("native mode1 ARGB cache profile absent"))?;
                            if table.width!=4096||table.height!=1||[texture,transition.secondary_texture].contains(&reciprocal_texture){
                                return Err(error("invalid native mode1 ARGB cache profile ownership"));
                            }
                            used.insert(reciprocal_texture);
                        }
                        if let Some(filters)=transition.color_filters{
                            let table=self.sink.texture_info(filters.coefficient_texture).ok_or_else(||error("Native Mode1 filters absent"))?;
                            if !(1..=16).contains(&filters.count)||table.width!=2||table.height!=u32::from(filters.count)
                                ||[texture,transition.secondary_texture].contains(&filters.coefficient_texture)
                                ||matches!(transition.kind,NativeRgbxTransitionKind::ArgbCache{reciprocal_texture} if reciprocal_texture==filters.coefficient_texture){
                                return Err(error("Invalid native Mode1 filter coefficients"));
                            }
                            used.insert(filters.coefficient_texture);
                        }
                        used.insert(transition.secondary_texture);
                        direct_transition=transition.kind==NativeRgbxTransitionKind::DirectArgb;
                    }
                    let blend=if backf_mask{HostPlanBlend::LegacyRgbxMasked}
                    else if direct_binary_gate{HostPlanBlend::LegacyRgbxBinaryArgbGate}
                    else if direct_sprite_mask{HostPlanBlend::LegacyRgbxSpriteMask}
                    else if direct_transition{HostPlanBlend::LegacyRgbxTransition}
                    else if native_rgbx_parameter.is_some() && matches!(blend_mode, 0 | 1 | 0x20) {
                        HostPlanBlend::LegacyRgbAlpha7
                    } else if native_rgbx_parameter.is_some() && matches!(blend_mode, 2|3|4|6|7|8|9|0x21..=0x27) {
                        HostPlanBlend::LegacyRgbxArithmetic
                    } else if native_rgbx_parameter.is_some() && matches!(blend_mode,0x80|0xf0) {
                        HostPlanBlend::LegacyRgbxCopyInterpolation
                    } else if native_rgbx_parameter.is_some() && matches!(blend_mode,5|0xc0|0xc1) {
                        HostPlanBlend::LegacyRgbxFade
                    } else if native_rgbx_parameter.is_some() && matches!(blend_mode,0x40|0x41|0xff) {
                        HostPlanBlend::LegacyRgbxMaskChannel
                    } else {
                        native_plan_blend(blend_mode, opacity, image.opaque || ignore_source_alpha)
                    };
                    used.insert(texture);
                    (cmd, Some(blend), false)
                }
                RenderCommand::DrawText {
                    text,
                    x,
                    y,
                    color,
                    size,
                    line_height,
                    styles,
                    glow,
                    clip,
                    z,
                } => {
                    if !size.is_finite()
                        || !(0.0..=1024.0).contains(&size)
                        || !color.iter().all(|value| value.is_finite())
                    {
                        return Err(error("invalid host text raster parameters"));
                    }
                    let key = TextCacheKey::new(&text, size, line_height, color, &styles, glow);
                    let handle = if let Some(handle) = self.glyph_textures.get(&key) {
                        handle.clone()
                    } else {
                        // The same glyph rasterization as actual wgpu at
                        // logical resolution (HiDPI is explicitly gated).
                        fallback.require_coverage(font, &text)?;
                        let layout =
                            text_raster_layout(font, fallback, &text, size, line_height, &styles);
                        // Apply actual raster and glow output budgets before
                        // their allocations; do not silently clip oversized text.
                        let raw = checked_texture_bytes(layout.width, layout.height)?;
                        let [rx, ry] = glow.map_or([0, 0], |g| [g.radius_x, g.radius_y]);
                        let width = rx
                            .checked_mul(2)
                            .and_then(|v| layout.width.checked_add(v))
                            .ok_or_else(|| error("text glow width overflow"))?;
                        let height = ry
                            .checked_mul(2)
                            .and_then(|v| layout.height.checked_add(v))
                            .ok_or_else(|| error("text glow height overflow"))?;
                        let final_bytes = checked_texture_bytes(width, height)?;
                        // A glow additionally owns the original RGBA bitmap
                        // and its summed-area alpha table during composition.
                        let temporary = if glow.is_some() {
                            raw.checked_add(final_bytes).and_then(|v| {
                                (layout.width as usize + 1)
                                    .checked_mul(layout.height as usize + 1)
                                    .and_then(|table| table.checked_mul(4))
                                    .and_then(|table| v.checked_add(table))
                            })
                        } else {
                            Some(final_bytes)
                        };
                        let temporary = temporary
                            .filter(|&v| v <= MAX_TEXTURE_BYTES)
                            .ok_or_else(|| error("host render glyph budget exceeded"))?;
                        self.sink.reserve_texture_bytes(final_bytes, temporary)?;
                        let mut image = rasterize_text_with_layout(
                            font, fallback, &text, size, color, &styles, layout, None,
                        );
                        if let Some(glow) = glow {
                            image = apply_text_glow(&image, glow);
                        }
                        let handle = put_texture_checked(
                            self.sink.as_mut(),
                            None,
                            HostTexturePixels::Owned(image),
                            false,
                        )?;
                        self.glyph_textures.insert(key, handle.clone());
                        handle
                    };
                    used.insert(handle.id);
                    (
                        RenderCommand::DrawTexture {
                            texture: handle.id,
                            x,
                            y,
                            width: handle.width as f32,
                            height: handle.height as f32,
                            src_x: 0.0,
                            src_y: 0.0,
                            src_width: 1.0,
                            src_height: 1.0,
                            opacity: 1.0,
                            ignore_source_alpha: false,
                            blend_mode: 1,
                            native_rgbx_parameter: None,
                            native_rgbx_raw_profile: None,
                            native_rgbx_transition: None,
                            native_rgbx_mask: None,
                            native_rgbx_fixed16_sample: None,
                            native_rgbx_vector_sample: None,
                            native_rgbx_horizontal_filter: None,
                            native_rgbx_mosaic: None,
                            native_rgbx_displacement: None,
                            native_rgbx_perspective: None,
                            rotation_degrees: 0.0,
                            destination_quad: None,
                            linear_sampling: true,
                            clip,
                            z,
                        },
                        Some(HostPlanBlend::SourceOver),
                        true,
                    )
                }
            };
            let finite = match &draw {
                RenderCommand::Clear { color } => color.iter().all(|v| v.is_finite()),
                RenderCommand::NativeRgbxPrefixGradient{..}|RenderCommand::NativeRgbxPrefixAffine{..}|RenderCommand::NativeRgbxPrefixDisplacement{..}|RenderCommand::NativeRgbxPrefixRipple{..}|RenderCommand::NativeRgbxPrefixFeedback{..}=>true,
                RenderCommand::DrawTexture {
                    x,
                    y,
                    width,
                    height,
                    src_x,
                    src_y,
                    src_width,
                    src_height,
                    opacity,
                    rotation_degrees,
                    destination_quad,
                    clip,
                    ..
                } => {
                    [
                        x,
                        y,
                        width,
                        height,
                        src_x,
                        src_y,
                        src_width,
                        src_height,
                        opacity,
                        rotation_degrees,
                    ]
                    .into_iter()
                    .all(|v| v.is_finite())
                        && destination_quad
                            .as_ref()
                            .is_none_or(|q| q.iter().flatten().all(|v| v.is_finite()))
                        && clip
                            .as_ref()
                            .is_none_or(|r| r.iter().all(|v| v.is_finite()))
                }
                RenderCommand::DrawText { .. } => false,
            };
            if !finite {
                return Err(error("invalid host render plan draw coordinates"));
            }
            lowered.push(HostPlanCommand {
                draw,
                blend,
                rasterized_text,
            });
        }
        // Wgpu's stable native z sort is preserved, including equal-priority
        // display-chain order and text shadow/ruby ordering.
        lowered.sort_by_key(|command| match command.draw {
            RenderCommand::Clear { .. } => i32::MIN,
            RenderCommand::DrawTexture { z, .. }|RenderCommand::NativeRgbxPrefixGradient{z,..}|RenderCommand::NativeRgbxPrefixAffine{z,..}|RenderCommand::NativeRgbxPrefixDisplacement{z,..}|RenderCommand::NativeRgbxPrefixRipple{z,..}|RenderCommand::NativeRgbxPrefixFeedback{z,..}=>z,
            RenderCommand::DrawText { .. } => unreachable!("text was lowered"),
        });
        let textures = used
            .into_iter()
            .map(|id| {
                self.sink
                    .texture_info(id)
                    .filter(|t| t.stream == self.sink.stream_id() && t.id == id && t.revision != 0)
                    .ok_or_else(|| error("missing complete host texture descriptor"))
            })
            .collect::<Result<Vec<_>>>()?;
        let bytes = textures.iter().try_fold(0usize, |sum, t| {
            let size = checked_texture_bytes(t.width, t.height)?;
            sum.checked_add(size)
                .ok_or_else(|| error("complete host frame texture bytes overflow"))
        })?;
        if bytes > MAX_TEXTURE_BYTES.min(self.sink.cache_byte_limit()) {
            return Err(error("complete host frame exceeds texture budget"));
        }
        Ok(HostRenderPlan {
            stream: self.sink.stream_id(),
            sequence,
            size,
            forced: self.forced,
            retained_scene:false,scene_sequence:sequence,feedback_owners:feedback_owners.into(),
            raster_wait: self.raster_wait,
            commands: lowered.into(),
            textures: textures.into(),
        })
    }
}

#[cfg(test)]
mod tests;
