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
            self.lower_commands(commands, font, fallback, size, sequence)?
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
        for cmd in commands {
            let (draw, blend, rasterized_text) = match cmd {
                RenderCommand::Clear { .. } => (cmd, None, false),
                RenderCommand::DrawTexture {
                    texture,
                    opacity,
                    ignore_source_alpha,
                    blend_mode,
                    ..
                } => {
                    let image = self
                        .sink
                        .texture_info(texture)
                        .ok_or_else(|| error("host render texture absent"))?;
                    let blend =
                        native_plan_blend(blend_mode, opacity, image.opaque || ignore_source_alpha);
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
            RenderCommand::DrawTexture { z, .. } => z,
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
            raster_wait: self.raster_wait,
            commands: lowered.into(),
            textures: textures.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{RenderCommand, TextGlow, TextStyleSpan, TextureHandle, TextureId};

    #[derive(Default)]
    struct Recorder {
        next: u64,
        textures: BTreeMap<TextureId, (HostPlanTexture, DecodedImage)>,
    }
    struct TestSink(std::rc::Rc<std::cell::RefCell<Recorder>>);

    impl HostTextureSink for TestSink {
        fn stream_id(&self) -> u64 {
            91
        }
        fn cache_byte_limit(&self) -> usize {
            1024 * 1024
        }
        fn reserve_texture_bytes(&self, bytes: usize, temporary: usize) -> Result<()> {
            if temporary > self.cache_byte_limit() || bytes > self.cache_byte_limit() {
                return Err(error("test glyph budget"));
            }
            Ok(())
        }
        fn put_texture(
            &mut self,
            previous: Option<&TextureHandle>,
            pixels: HostTexturePixels<'_>,
            opaque: bool,
        ) -> Result<TextureHandle> {
            let mut state = self.0.borrow_mut();
            let image = match pixels {
                HostTexturePixels::Owned(image) => image,
                HostTexturePixels::Borrowed(image) => image.clone(),
            };
            let (id, revision) = if let Some(previous) = previous {
                (previous.id, state.textures[&previous.id].0.revision + 1)
            } else {
                state.next += 1;
                (state.next, 1)
            };
            let descriptor = HostPlanTexture {
                stream: self.stream_id(),
                id,
                revision,
                width: image.width,
                height: image.height,
                opaque,
            };
            state.textures.insert(id, (descriptor, image));
            Ok(TextureHandle {
                id,
                width: descriptor.width,
                height: descriptor.height,
            })
        }
        fn remove_texture(&mut self, id: TextureId) {
            self.0.borrow_mut().textures.remove(&id);
        }
        fn texture_info(&self, id: TextureId) -> Option<HostPlanTexture> {
            self.0.borrow().textures.get(&id).map(|pair| pair.0)
        }
    }

    fn example_image() -> DecodedImage {
        // Tiny authored nonuniform alpha+color bitmap to expose sampling,
        // clipping, rotation, XRGB and blend differences.
        let rgba = (0..8)
            .flat_map(|y| {
                (0..8).flat_map(move |x| {
                    [
                        12 + x * 28,
                        10 + y * 30,
                        3 + (x + y) * 14,
                        if (x + y) % 3 == 0 { 35 } else { 240 },
                    ]
                })
            })
            .collect();
        DecodedImage {
            width: 8,
            height: 8,
            rgba,
        }
    }
    fn draws(texture: TextureId) -> Vec<RenderCommand> {
        let bitmap =
            |mode, z, x, y, angle, quad, linear, opaque, opacity| RenderCommand::DrawTexture {
                texture,
                x,
                y,
                width: 24.,
                height: 20.,
                src_x: 0.125,
                src_y: 0.,
                src_width: 0.75,
                src_height: 1.,
                opacity,
                ignore_source_alpha: opaque,
                blend_mode: mode,
                rotation_degrees: angle,
                destination_quad: quad,
                linear_sampling: linear,
                clip: Some([4., 4., 56., 56.]),
                z,
            };
        vec![
            RenderCommand::Clear {
                color: [0.08, 0.16, 0.32, 1.],
            },
            bitmap(128, 0, 0., 0., 0., None, false, true, 1.),
            bitmap(128, 1, 8., 8., 17., None, true, false, 0.75),
            bitmap(
                2,
                3,
                18.,
                4.,
                0.,
                Some([[18., 4.], [12., 26.], [43., 28.], [40., 8.]]),
                true,
                false,
                0.8,
            ),
            bitmap(3, 2, 12., 12., -13., None, false, false, 0.4),
            bitmap(0xf0, 4, 26., 12., 0., None, false, false, 0.5),
            RenderCommand::DrawText {
                text: "Aa\nfi".into(),
                x: 12.,
                y: 23.,
                color: [0.8, 0.9, 0.6, 0.9],
                size: 12.,
                line_height: Some(14.),
                styles: vec![TextStyleSpan {
                    start_char: 0,
                    end_char: 2,
                    packed_rgb: Some(0xff8800),
                    bold: true,
                    italic: true,
                }],
                glow: Some(TextGlow {
                    radius_x: 2,
                    radius_y: 2,
                    rgb: [10, 50, 200],
                    concentration: 100,
                }),
                clip: Some([8., 20., 40., 33.]),
                z: 4,
            },
        ]
    }

    #[test]
    fn typed_plan_preserves_order_revisions_and_unrecovered_blend() {
        let font = crate::render::load_system_cjk_font().unwrap();
        let fallback = FontFallback::default();
        let state = std::rc::Rc::new(std::cell::RefCell::new(Recorder::default()));
        let mut presenter = PacketPresenter::new(Box::new(TestSink(state.clone())));
        let image = example_image();
        let handle = put_texture_checked(
            presenter.sink.as_mut(),
            None,
            HostTexturePixels::Borrowed(&image),
            false,
        )
        .unwrap();
        let commands = draws(handle.id);
        let first = presenter
            .lower_commands(commands.clone(), &font, &fallback, [64, 64], 1)
            .unwrap();
        assert_eq!(first.textures().len(), 2);
        assert!(!first.has_unrecovered_blend());
        assert_eq!(
            first.commands().iter().map(|c| c.blend).collect::<Vec<_>>(),
            [
                None,
                Some(HostPlanBlend::Replace),
                Some(HostPlanBlend::SourceOver),
                Some(HostPlanBlend::Subtractive),
                Some(HostPlanBlend::Additive),
                Some(HostPlanBlend::ConstantInterpolation),
                Some(HostPlanBlend::SourceOver),
            ]
        );
        assert!(first.commands().last().unwrap().rasterized_text);
        assert!(
            first
                .commands()
                .iter()
                .all(|c| !matches!(c.draw, RenderCommand::DrawText { .. }))
        );
        let repeat = presenter
            .lower_commands(commands.clone(), &font, &fallback, [64, 64], 2)
            .unwrap();
        assert_eq!(first.textures(), repeat.textures());
        let mut unknown = commands.clone();
        if let RenderCommand::DrawTexture { blend_mode, .. } = &mut unknown[1] {
            *blend_mode = 777;
        }
        let unknown = presenter
            .lower_commands(unknown, &font, &fallback, [64, 64], 3)
            .unwrap();
        assert!(unknown.has_unrecovered_blend());
        assert_eq!(
            unknown.commands()[1].blend,
            Some(HostPlanBlend::Unrecovered(777))
        );
        let mut bad = commands;
        if let RenderCommand::DrawTexture { x, .. } = &mut bad[1] {
            *x = f32::NAN;
        }
        assert!(
            presenter
                .lower_commands(bad, &font, &fallback, [64, 64], 4)
                .is_err()
        );
        assert!(checked_texture_bytes(16385, 1).is_err());
        assert!(checked_texture_bytes(16384, 16384).is_err());
        assert!(
            put_texture_checked(
                presenter.sink.as_mut(),
                Some(&TextureHandle {
                    id: 999,
                    width: 8,
                    height: 8
                }),
                HostTexturePixels::Borrowed(&image),
                false
            )
            .is_err()
        );
    }

    #[cfg(all(gpu_host, not(console_backend)))]
    #[test]
    fn wgpu_original_commands_and_lowered_texture_plan_match_real_pixels() {
        use crate::render::Renderer;
        let font = crate::render::load_system_cjk_font().unwrap();
        let fallback = FontFallback::default();
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default())).unwrap();
        const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
        const SIZE: wgpu::Extent3d = wgpu::Extent3d {
            width: 64,
            height: 64,
            depth_or_array_layers: 1,
        };
        let readback = |renderer: &mut Renderer<'_>| -> Vec<u8> {
            renderer.set_virtual_size(64., 64.);
            let target = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("native-draw-plan-oracle"),
                size: SIZE,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                view_formats: &[],
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            });
            let read = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("typed-plan-readback"),
                size: 64 * 64 * 4,
                mapped_at_creation: false,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            renderer
                .encode_frame(
                    &target.create_view(&Default::default()),
                    &mut encoder,
                    false,
                )
                .unwrap();
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &target,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &read,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(256),
                        rows_per_image: Some(64),
                    },
                },
                SIZE,
            );
            queue.submit([encoder.finish()]);
            let (tx, rx) = std::sync::mpsc::channel();
            read.slice(..)
                .map_async(wgpu::MapMode::Read, move |result| tx.send(result).unwrap());
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            rx.recv().unwrap().unwrap();
            let output = read.slice(..).get_mapped_range().unwrap().to_vec();
            read.unmap();
            output
        };
        let mut original = Renderer::offscreen(
            &device,
            &queue,
            FORMAT,
            64,
            64,
            font.clone(),
            fallback.clone(),
        )
        .unwrap();
        let mut lowered = Renderer::offscreen(
            &device,
            &queue,
            FORMAT,
            64,
            64,
            font.clone(),
            fallback.clone(),
        )
        .unwrap();
        let image = example_image();
        let direct = original.insert_rgba(&image).unwrap();
        // No renderer or framebuffer participates in construction of the plan.
        let state = std::rc::Rc::new(std::cell::RefCell::new(Recorder::default()));
        let mut presenter = PacketPresenter::new(Box::new(TestSink(state.clone())));
        let id = put_texture_checked(
            presenter.sink.as_mut(),
            None,
            HostTexturePixels::Borrowed(&image),
            false,
        )
        .unwrap()
        .id;
        let output =
            std::env::var_os("ETHORNELL_HOST_PLAN_FIXTURE_DIR").map(std::path::PathBuf::from);
        if let Some(dir) = &output {
            std::fs::create_dir_all(dir).unwrap();
            assert!(
                std::fs::read_dir(dir).unwrap().next().is_none(),
                "fixture output must be empty"
            );
        }
        let mut manifest = Vec::new();
        let cases: [(&str, &[usize]); 7] = [
            ("replace-nearest-crop", &[0, 1]),
            ("source-over-linear-rotation", &[0, 2]),
            ("additive-affine", &[0, 3]),
            ("subtractive-rotation", &[0, 4]),
            ("constant-interpolation", &[0, 5]),
            ("native-styled-text-glow", &[0, 6]),
            ("ordered-composite", &[0, 1, 2, 3, 4, 5, 6]),
        ];
        for (case_index, (name, rows)) in cases.into_iter().enumerate() {
            let select = |commands: Vec<RenderCommand>| {
                rows.iter()
                    .map(|&i| commands[i].clone())
                    .collect::<Vec<_>>()
            };
            original.submit(&select(draws(direct.id)));
            let expected = readback(&mut original);
            let plan = presenter
                .lower_commands(
                    select(draws(id)),
                    &font,
                    &fallback,
                    [64, 64],
                    case_index as u64 + 1,
                )
                .unwrap();
            assert!(!plan.has_unrecovered_blend());
            let mut remap = BTreeMap::new();
            for descriptor in plan.textures() {
                let source = &state.borrow().textures[&descriptor.id].1;
                let actual = if descriptor.opaque {
                    lowered.insert_opaque_rgba(source)
                } else {
                    lowered.insert_rgba(source)
                }
                .unwrap();
                remap.insert(descriptor.id, actual.id);
            }
            let commands = plan
                .commands()
                .iter()
                .map(|entry| {
                    let mut command = entry.draw.clone();
                    if let RenderCommand::DrawTexture { texture, .. } = &mut command {
                        *texture = remap[texture];
                    }
                    command
                })
                .collect::<Vec<_>>();
            lowered.submit(&commands);
            let actual = readback(&mut lowered);
            assert_eq!(actual.len(), 64 * 64 * 4);
            let colors = expected.chunks_exact(4).collect::<BTreeSet<_>>();
            assert!(
                colors.len() > if name == "ordered-composite" { 75 } else { 3 },
                "meaningful oracle coverage for {name}"
            );
            let unequal = actual.iter().zip(&expected).filter(|(a, b)| a != b).count();
            assert_eq!(
                unequal, 0,
                "original and lowered draw pixels differ for {name}"
            );
            if let Some(dir) = &output {
                // Only these source-authored synthetic bitmap/text commands;
                // never write a game session, real resource, or media artifact.
                manifest.push(write_generated_oracle(
                    dir,
                    name,
                    &plan,
                    &state.borrow(),
                    &expected,
                ));
            }
        }
        if let Some(dir) = &output {
            let data = serde_json::json!({"schema":"ethornell.host-render-plan-oracle.v1","cases":manifest});
            std::fs::write(
                dir.join("matrix.json"),
                serde_json::to_vec_pretty(&data).unwrap(),
            )
            .unwrap();
        }
    }

    #[cfg(all(gpu_host, not(console_backend)))]
    fn write_generated_oracle(
        dir: &std::path::Path,
        name: &str,
        plan: &HostRenderPlan,
        state: &Recorder,
        expected: &[u8],
    ) -> serde_json::Value {
        use serde_json::json;
        let mut keys = BTreeMap::new();
        let textures = plan
            .textures()
            .iter()
            .map(|desc| {
                let image = &state.textures[&desc.id].1;
                let file = format!("{name}-texture-{}.rgba", desc.id);
                std::fs::write(dir.join(&file), &image.rgba).unwrap();
                // Independently recomputable content name; the actual host is
                // free to use a different immutable key scheme.
                let mut hash = 0xcbf2_9ce4_8422_2325u64;
                for byte in desc
                    .width
                    .to_le_bytes()
                    .into_iter()
                    .chain(desc.height.to_le_bytes())
                    .chain(image.rgba.iter().copied())
                {
                    hash = (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
                }
                let key = format!("img_{hash:016x}");
                keys.insert(desc.id, key.clone());
                json!({"id":desc.id,"revision":desc.revision.to_string(),"key":key,
                "width":desc.width,"height":desc.height,"file":file})
            })
            .collect::<Vec<_>>();
        let commands = plan.commands().iter().map(|entry| match &entry.draw {
            RenderCommand::Clear { color } => json!({"op":"clear","color":color}),
            RenderCommand::DrawTexture { texture,x,y,width,height,src_x,src_y,src_width,src_height,
                opacity,ignore_source_alpha,rotation_degrees,destination_quad,linear_sampling,clip,blend_mode,.. } => {
                let blend = match entry.blend.unwrap() {
                    HostPlanBlend::Replace=>"replace", HostPlanBlend::SourceOver=>"source_over",
                    HostPlanBlend::Additive=>"additive",HostPlanBlend::Subtractive=>"subtractive",
                    HostPlanBlend::ConstantInterpolation=>"constant_interpolation",
                    HostPlanBlend::Unrecovered(_)=>panic!("test fixture must use recovered blends"),
                };
                let desc = state.textures[texture].0;
                json!({"op":"texture","texture":keys[texture],"texture_id":texture,"revision":desc.revision.to_string(),
                    "rect":[x,y,width,height],"src":[src_x,src_y,src_width,src_height],"quad":destination_quad,
                    "rotation_degrees":rotation_degrees,"clip":clip,"opacity":opacity,
                    "ignore_source_alpha":ignore_source_alpha,"sampling":if *linear_sampling {"linear"} else {"nearest"},
                    "blend":blend,"native_blend":blend_mode,"rasterized_text":entry.rasterized_text})
            }
            _ => panic!("native text was not lowered"),
        }).collect::<Vec<_>>();
        let frame = format!("{name}-wgpu.rgba");
        std::fs::write(dir.join(&frame), expected).unwrap();
        json!({"name":name,"width":plan.size()[0],"height":plan.size()[1],
            "sequence":plan.sequence().to_string(),"stream":plan.stream_id().to_string(),
            "textures":textures,"commands":commands,"expected":frame})
    }
}
