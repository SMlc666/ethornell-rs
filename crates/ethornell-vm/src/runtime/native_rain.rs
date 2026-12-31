//! Current BGI retained rain generator: an ARGB source bitmap owns the
//! ordered line overwrites. It is not a list of alpha-blended sprites.
use super::*;
use crate::{GraphApi, Value, VmError, VmResult};

const HANDLE_BASE: i32 = 0xc1000000u32 as i32;
const MAX_PIXELS: usize = 16 * 1024 * 1024;
const MAX_TOTAL_PIXELS: usize = 64 * 1024 * 1024;
const MAX_DROPS: usize = 262_144;
const MAX_LINES_PER_COMMIT: usize = 16 * 1024 * 1024;
const LINE_BOUND: i32 = 1 << 17;
fn err(s: impl Into<String>) -> VmError {
    VmError::Runtime(s.into())
}
fn plane_key(id: i32) -> String {
    format!("runtime:native-rain:{id}")
}

#[derive(Debug, Clone)]
struct Config {
    volume: [i32; 6],
    velocity: [i32; 3],
    distance: i32,
    length: i32,
    color: u32,
    density: i32,
    interval: u32,
    origin: [i32; 3],
    angles: [i32; 3],
    focal: i32,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            volume: [-6000, -4000, -2000, 6000, 4000, 2000],
            velocity: [0, -1, 0],
            distance: 60 << 8,
            length: 350 << 8,
            color: 0xffffffff,
            density: 20,
            interval: 50,
            origin: [0; 3],
            angles: [0; 3],
            focal: 100,
        }
    }
}
impl Config {
    fn coefficients(&self) -> VmResult<([i32; 3], [i32; 3], [i32; 6])> {
        let [x, _, z, x1, _, z1] = self.volume;
        if x1.checked_sub(x).is_none_or(|n| n <= 0)
            || z1.checked_sub(z).is_none_or(|n| n <= 0)
            || self.interval == 0
            || self.focal <= 0
            || self
                .angles
                .iter()
                .any(|&v| !(-360000..=360000).contains(&v))
        {
            return Err(err("unqualified native rain generator geometry"));
        }
        let advance = self
            .velocity
            .map(|v| v.wrapping_mul(((self.distance as u32) >> 8) as i32));
        let segment = self
            .velocity
            .map(|v| v.wrapping_mul(((self.length as u32) >> 8) as i32));
        let mut trig = [0; 6];
        for (index, angle) in self.angles.into_iter().enumerate() {
            let theta = f64::from(angle) * 0.017453292519444445 / 10.0;
            trig[index * 2] = (libm::sin(theta) * 256.0) as i32;
            trig[index * 2 + 1] = (libm::cos(theta) * 256.0) as i32;
        }
        Ok((advance, segment, trig))
    }
}
#[derive(Debug, Clone)]
struct Drop {
    head: [i32; 3],
    tail: [i32; 3],
}
#[derive(Debug, Clone)]
struct Generator {
    config: Config,
    advance: [i32; 3],
    segment: [i32; 3],
    trig: [i32; 6],
    last: u32,
    drops: Vec<Drop>,
}
impl Generator {
    fn new(config: Config, last: u32) -> VmResult<Self> {
        let (advance, segment, trig) = config.coefficients()?;
        Ok(Self {
            config,
            advance,
            segment,
            trig,
            last,
            drops: Vec::new(),
        })
    }
    fn poll(&mut self, now: u32, random: &mut impl FnMut() -> i32) -> VmResult<()> {
        let elapsed = now.wrapping_sub(self.last);
        if elapsed >= 500 {
            self.last = now;
            return Ok(());
        }
        let steps = elapsed / self.config.interval;
        if steps == 0 {
            return Ok(());
        }
        let density = self.config.density.max(0) as usize;
        // A large valid source count is not silently clamped into a different
        // effect. Reject before consuming any random numbers or changing list.
        if (steps as usize)
            .checked_mul(density)
            .and_then(|n| n.checked_add(self.drops.len()))
            .is_none_or(|n| n > MAX_DROPS)
            || (steps as usize)
                .checked_mul(
                    self.drops
                        .len()
                        .saturating_add(density.saturating_mul(steps as usize)),
                )
                .is_none_or(|n| n > MAX_LINES_PER_COMMIT)
        {
            return Err(err("native rain stage work exceeds retained-source budget"));
        }
        let [x, y, z, x1, cut, z1] = self.config.volume;
        for _ in 0..steps {
            for drop in &mut self.drops {
                for i in 0..3 {
                    drop.head[i] = drop.head[i].wrapping_add(self.advance[i]);
                    drop.tail[i] = drop.tail[i].wrapping_add(self.advance[i]);
                }
            }
            self.drops.retain(|d| d.head[1] > cut);
            for _ in 0..density {
                let tail = [
                    x.wrapping_add(random() % (x1 - x)),
                    y.wrapping_sub(random() % 100),
                    z.wrapping_add(random() % (z1 - z)),
                ];
                let head = std::array::from_fn(|i| tail[i].wrapping_sub(self.segment[i]));
                self.drops.push(Drop { head, tail });
            }
        }
        self.last = self
            .last
            .wrapping_add(steps.wrapping_mul(self.config.interval));
        Ok(())
    }
    fn rotate(&self, p: [i32; 3]) -> [i32; 3] {
        let [mut x, mut y, mut z] =
            std::array::from_fn(|i| p[i].wrapping_sub(self.config.origin[i]));
        let [s0, c0, s1, c1, s2, c2] = self.trig;
        let a =
            |c: i32, x: i32, s: i32, y: i32| c.wrapping_mul(x).wrapping_add(s.wrapping_mul(y)) >> 8;
        // The first native update intentionally reuses the just-written X.
        x = a(c2, x, -s2, y);
        y = a(c2, y, s2, x);
        (y, z) = (a(c1, y, -s1, z), a(s1, y, c1, z));
        (x, z) = (a(c0, x, s0, z), a(c0, z, -s0, x));
        [x, y, z]
    }
    fn geometry(&self, d: &Drop, w: i32, h: i32) -> VmResult<Option<([i32; 2], [i32; 2], u32)>> {
        let [head, tail] = [self.rotate(d.head), self.rotate(d.tail)];
        let f = self.config.focal;
        if head[2] <= f || tail[2] <= f {
            return Ok(None);
        }
        let div = |a: i32, b: i32| {
            a.checked_div(b)
                .ok_or_else(|| err("undefined native rain projection"))
        };
        let project = |[x, y, z]: [i32; 3]| -> VmResult<[i32; 2]> {
            Ok([
                (w / 2).wrapping_add(div(f.wrapping_mul(x), z)?),
                (h / 2).wrapping_sub(div(f.wrapping_mul(y), z)?),
            ])
        };
        let c = self.config.color;
        let alpha = (c >> 24) as i32;
        let alpha = alpha.min(div(alpha.wrapping_mul(f), head[2] / 8)?);
        if !(0..=255).contains(&alpha) {
            return Err(err("unqualified native rain line alpha"));
        }
        Ok(Some((
            project(head)?,
            project(tail)?,
            (c & 0x00ff_ffff) | ((alpha as u32) << 24),
        )))
    }
    fn render(&self, w: i32, h: i32) -> VmResult<DecodedImage> {
        let mut image = blank(w, h);
        let mut work = 0usize;
        for drop in &self.drops {
            if let Some((a, b, color)) = self.geometry(drop, w, h)? {
                line(&mut image, a, b, color, &mut work)?;
            }
        }
        Ok(image)
    }
}
fn blank(w: i32, h: i32) -> DecodedImage {
    DecodedImage {
        width: w as u32,
        height: h as u32,
        rgba: vec![0; w as usize * h as usize * 4],
    }
}
/// Native inclusive Q12 line; same-side rejection and x-major last-row
/// admission are deliberate. No source-over: each point overwrites ARGB.
fn line(
    out: &mut DecodedImage,
    mut a: [i32; 2],
    mut b: [i32; 2],
    color: u32,
    work: &mut usize,
) -> VmResult<()> {
    let (w, h) = (out.width as i32, out.height as i32);
    if (a[0] < 0 && b[0] < 0)
        || (a[0] >= w && b[0] >= w)
        || (a[1] < 0 && b[1] < 0)
        || (a[1] >= h && b[1] >= h)
    {
        return Ok(());
    }
    if a.into_iter()
        .chain(b)
        .any(|v| !(-LINE_BOUND..=LINE_BOUND).contains(&v))
    {
        return Err(err(
            "native rain line exceeds qualified Q12 coordinate range",
        ));
    }
    if a[1] > b[1] {
        std::mem::swap(&mut a, &mut b);
    }
    let [x, y] = a;
    let [x2, y2] = b;
    let dx = (x2 - x).abs() + 1;
    let dy = y2 - y + 1;
    *work = work
        .checked_add(dx.max(dy) as usize)
        .ok_or_else(|| err("native rain line work overflow"))?;
    if *work > MAX_LINES_PER_COMMIT {
        return Err(err("native rain line work exceeds retained-source budget"));
    }
    let pixel = [
        (color >> 16) as u8,
        (color >> 8) as u8,
        color as u8,
        (color >> 24) as u8,
    ];
    let mut put = |x: i32, y: i32| {
        if (0..w).contains(&x) && (0..h).contains(&y) {
            let n = (y as usize * w as usize + x as usize) * 4;
            out.rgba[n..n + 4].copy_from_slice(&pixel);
        }
    };
    let sign = if x2 < x { -1 } else { 1 };
    if dx > dy {
        let step = (dy << 12) / dx;
        let mut q = y << 12;
        let mut started = false;
        for i in 0..dx {
            let x = x + sign * i;
            let y = q >> 12;
            q = q.wrapping_add(step);
            if !started {
                if !(0..w).contains(&x) || y < 0 {
                    continue;
                }
                if y >= h - 1 {
                    return Ok(());
                }
                started = true;
            }
            put(x, y);
        }
    } else {
        let step = sign * ((dx << 12) / dy);
        let mut q = x << 12;
        for i in 0..dy {
            put(q >> 12, y + i);
            q = q.wrapping_add(step);
        }
    }
    Ok(())
}
#[derive(Debug, Clone)]
pub(super) struct RainMaskSources {
    pub(super) key: String,
    pub(super) region: RuntimeClipRect,
    pub(super) direct: bool,
}

#[derive(Debug)]
struct Screen {
    width: i32,
    height: i32,
    config: Config,
    generator: Option<Generator>,
    mask: Option<(i32, u64)>,
}
#[derive(Debug)]
pub(super) struct NativeRainState {
    screens: BTreeMap<i32, Screen>,
    enabled: bool,
    period: u32,
    deadline: u32,
}
impl NativeRainState {
    // Graph92:31 resolves the native class through the common release
    // owner. A direct class release and generic release retire the same
    // retained generator and cannot leave an invisible slot consuming RNG.
    pub(super) fn remove(&mut self, id: i32) -> bool {
        self.screens.remove(&id).is_some()
    }
}
impl Default for NativeRainState {
    fn default() -> Self {
        Self {
            screens: BTreeMap::new(),
            enabled: true,
            period: 50,
            deadline: 0,
        }
    }
}

impl RuntimeTraceApi {
    pub(super) fn dispatch_current_native_rain(
        &mut self,
        id: u16,
        popped: &[Value],
    ) -> VmResult<Value> {
        let a = popped.iter().rev().map(value_to_i32).collect::<Vec<_>>();
        let now = self.clock_base_ms.wrapping_add(self.engine_time_ms as u32);
        let state = &mut self.native_effect.rain;
        if id == 0x40 {
            let [w, h] = [a[0], a[1]];
            let pixels = (w as usize)
                .checked_mul(h as usize)
                .filter(|&n| w > 0 && h > 0 && n <= MAX_PIXELS)
                .ok_or_else(|| err("invalid native rain size"))?;
            let total = state
                .screens
                .values()
                .map(|s| s.width as usize * s.height as usize)
                .sum::<usize>();
            if total
                .checked_add(pixels)
                .is_none_or(|n| n > MAX_TOTAL_PIXELS)
            {
                return Err(err("native retained rain bitmap budget exceeded"));
            }
            let handle = (0..8)
                .map(|i| HANDLE_BASE | i)
                .find(|h| !state.screens.contains_key(h))
                .ok_or_else(|| err("native rain slots exhausted"))?;
            state.screens.insert(
                handle,
                Screen {
                    width: w,
                    height: h,
                    config: Config::default(),
                    generator: None,
                    mask: None,
                },
            );
            self.display_tree.register_inferred(handle);
            self.graph_object_enabled.insert(handle, true);
            self.graph_object_properties.entry(handle).or_default();
            self.graph90_initialize_native_constructor_sort(handle, NativeDisplayKind::RainScreen);
            let key = plane_key(handle);
            self.store_graph_image(key.clone(), blank(w, h));
            self.graph_layers.insert(
                handle,
                RuntimeGraphLayer {
                    hit_id: handle,
                    owner_object: Some(handle),
                    key,
                    target_surface: None,
                    x: 0.0,
                    y: 0.0,
                    width: w as f32,
                    height: h as f32,
                    src_x: 0.0,
                    src_y: 0.0,
                    opacity: 1.0,
                    z: 0,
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
            return Ok(Value::Int(handle));
        }
        if id == 0x4f {
            if !(1..=1000).contains(&a[1]) {
                return Err(err("invalid native rain commit frame rate"));
            }
            state.enabled = a[0] != 0;
            state.period = 1000 / a[1] as u32;
            state.deadline = 0;
            return Ok(Value::None);
        }
        let handle = a[0];
        let screen = state
            .screens
            .get_mut(&handle)
            .ok_or_else(|| err("invalid native rain handle"))?;
        match id {
            0x41 => {
                state.screens.remove(&handle);
                self.remove_graph_object(handle);
                self.evict_graph_image_if_unreferenced(&plane_key(handle));
            }
            0x42 => {
                screen.generator = Some(Generator::new(
                    screen.config.clone(),
                    now.wrapping_sub(a[1] as u32),
                )?);
            }
            0x43 => {
                if a[1] == -1 {
                    screen.mask = None;
                } else {
                    let dims = (screen.width as u32, screen.height as u32);
                    let info = self
                        .query_bitmap_info(a[1])
                        .ok_or_else(|| err("native rain mask missing"))?;
                    if (info.width, info.height) != dims || info.format != 3 {
                        return Err(err(
                            "native rain mask must match its retained screen size and format3",
                        ));
                    }
                    let generation = self
                        .graph_resources
                        .get(&a[1])
                        .ok_or_else(|| err("native rain mask missing generation"))?
                        .generation;
                    self.native_effect
                        .rain
                        .screens
                        .get_mut(&handle)
                        .unwrap()
                        .mask = Some((a[1], generation));
                }
            }
            0x44 => self.set_graph_object_enabled(handle, a[1] != 0),
            0x45 => {
                target_checks::priority(a[5])?;
                target_checks::effect_level(a[4])?;
                target_checks::effect_mode(a[3])?;
                self.graph90_set_common_state(
                    handle,
                    Some((a[1], a[2])),
                    Some(a[3]),
                    Some(a[4]),
                    Some(a[5]),
                );
            }
            0x46 => screen.config.volume.copy_from_slice(&a[1..7]),
            0x47 | 0x48 => {
                if a[1] == 0 {
                    return Err(err("invalid native rain distance/length"));
                }
                if id == 0x47 {
                    screen.config.distance = a[1].wrapping_shl(8);
                } else {
                    screen.config.length = a[1].wrapping_shl(8);
                }
            }
            0x49 => screen.config.color = a[1] as u32,
            0x4a => screen.config.density = a[1],
            0x4b => {
                if a[1] == 0 {
                    return Err(err("invalid native rain stage interval"));
                }
                screen.config.interval = a[1] as u32;
            }
            0x4c => screen.config.origin.copy_from_slice(&a[1..4]),
            0x4d => screen.config.angles.copy_from_slice(&a[1..4]),
            0x4e => {
                if a[1] == 0 {
                    return Err(err("invalid native rain focal length"));
                }
                screen.config.focal = a[1];
            }
            _ => unreachable!(),
        }
        Ok(Value::None)
    }
    pub(super) fn tick_current_native_rain(&mut self, state: &mut NativeRainState) {
        let now = self.clock_base_ms.wrapping_add(self.engine_time_ms as u32);
        let tick = (|| -> VmResult<()> {
            // Ordered by native slot, independent of display visibility.
            for screen in state.screens.values_mut() {
                if let Some(generator) = &mut screen.generator {
                    generator.poll(now, &mut || self.next_native_crt_rand())?;
                }
            }
            if !state.enabled || state.deadline > now {
                return Ok(());
            }
            state.deadline = state.deadline.wrapping_add(
                state
                    .period
                    .wrapping_mul(now.wrapping_sub(state.deadline) / state.period + 1),
            );
            for (&id, screen) in &state.screens {
                if let Some(generator) = &screen.generator {
                    let image = generator.render(screen.width, screen.height)?;
                    let key = plane_key(id);
                    if self
                        .graph_images
                        .get(&key)
                        .is_none_or(|old| old.rgba != image.rgba)
                    {
                        self.store_graph_image(key, image);
                    }
                    self.graph_redraw_requested.get_or_insert(false);
                }
            }
            Ok(())
        })();
        if let Err(error) = tick {
            snapshot::record_raster_error(&error.to_string());
        }
    }
    pub(super) fn current_rain_draw(&self, item: &RuntimeGraphDrawItem) -> bool {
        self.native_renderer_bgi_16562
            && item
                .owner_object
                .is_some_and(|o| self.display_tree.kind(o) == Some(NativeDisplayKind::RainScreen))
    }
    pub(super) fn native_rain_stale_mask(&self, item: &RuntimeGraphDrawItem) -> bool {
        self.current_rain_draw(item)
            && item
                .owner_object
                .and_then(|o| self.native_effect.rain.screens.get(&o))
                .and_then(|s| s.mask)
                .is_some_and(|(id, g)| {
                    self.graph_resources
                        .get(&id)
                        .is_none_or(|r| r.generation != g)
                })
    }
    pub(super) fn native_rain_rgbx_parameter(&self, item: &RuntimeGraphDrawItem) -> Option<u16> {
        if !self.current_rain_draw(item)
            || self
                .bitmap_formats
                .get(&NATIVE_SCREEN_BITMAP)
                .copied()
                .unwrap_or(1)
                != 1
        {
            return None;
        }
        let owner = item.owner_object?;
        let screen = self.native_effect.rain.screens.get(&owner)?;
        if self.display_tree.parent(owner).is_some()
            || self.graph_links.parent(owner).is_some()
            || self.graph_native_owners.contains_key(&owner)
        {
            return None;
        }
        let layer = self.graph_layers.get(&owner)?;
        if layer.owner_object != Some(owner)
            || layer.hit_id != owner
            || item.hit_id != owner
            || layer.target_surface.is_some()
            || layer.key != item.key
            || item.key != plane_key(owner)
            || item.ignore_source_alpha
            || item.rotation_degrees != 0.0
            || item.destination_quad.is_some()
            || [layer.transform_x, layer.transform_y, layer.rotation_degrees] != [0.0; 3]
            || [layer.scale_x, layer.scale_y, layer.opacity] != [1.0; 3]
            || ![
                item.x,
                item.y,
                item.src_x,
                item.src_y,
                item.width,
                item.height,
            ]
            .iter()
            .all(|v| v.is_finite() && v.fract() == 0.0)
            || item.clip.is_some_and(|r| {
                ![r.x, r.y, r.width, r.height]
                    .iter()
                    .all(|v| v.is_finite() && v.fract() == 0.0)
            })
            || [item.src_x, item.src_y] != [0.0; 2]
            || [item.width, item.height, item.src_width, item.src_height]
                != [
                    screen.width as f32,
                    screen.height as f32,
                    screen.width as f32,
                    screen.height as f32,
                ]
            || !matches!(
                item.blend_mode,
                0 | 1 | 0x20 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 0x21
                    ..=0x27 | 0x40 | 0x41 | 0x80 | 0xc0 | 0xc1 | 0xf0 | 0xff
            )
        {
            return None;
        }
        let parameter = self.native_rgbx_parameter(item)?;
        if screen.mask.is_some() && self.native_rain_mask_sources(item).is_none() {
            return None;
        }
        Some(parameter)
    }
    pub(super) fn native_rain_mask_sources(
        &self,
        item: &RuntimeGraphDrawItem,
    ) -> Option<RainMaskSources> {
        if !self.current_rain_draw(item) {
            return None;
        }
        let screen = self.native_effect.rain.screens.get(&item.owner_object?)?;
        let (id, generation) = screen.mask?;
        if !self
            .graph_resources
            .get(&id)
            .is_some_and(|r| r.generation == generation)
            || self.bitmap_formats.get(&id) != Some(&3)
        {
            return None;
        }
        let (key, region) = self.resource_image_region(id)?;
        let image = self.graph_images.get(key)?;
        if key == item.key
            || ![region.x, region.y, region.width, region.height]
                .iter()
                .all(|v| v.is_finite() && v.fract() == 0.0)
            || region.x < 0.0
            || region.y < 0.0
            || region.width != screen.width as f32
            || region.height != screen.height as f32
            || region.x + region.width > image.width as f32
            || region.y + region.height > image.height as f32
        {
            return None;
        }
        Some(RainMaskSources {
            key: key.into(),
            region,
            direct: matches!(item.blend_mode, 0 | 1 | 0x20),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn hash(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf29ce484222325u64, |h, &b| {
            (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
        })
    }
    fn random(seed: &mut u32) -> i32 {
        *seed = seed.wrapping_mul(214013).wrapping_add(2531011);
        ((*seed >> 16) & 0x7fff) as i32
    }
    fn fixture() -> Config {
        Config {
            volume: [-100, 300, 1000, 100, -1000, 2000],
            density: 4,
            interval: 20,
            color: 0xffc05a28,
            ..Config::default()
        }
    }
    #[test]
    fn rain_trig_exact_source_domain() {
        // Independent exhaustive native CRT Q8 table, 720001 signed angles.
        let mut bytes = Vec::with_capacity(720001 * 4);
        for angle in -360000..=360000 {
            let a = f64::from(angle) * 0.017453292519444445 / 10.0;
            bytes.extend(((libm::sin(a) * 256.0) as i16).to_le_bytes());
            bytes.extend(((libm::cos(a) * 256.0) as i16).to_le_bytes());
        }
        assert_eq!(hash(&bytes), 0x2d7a77474c1fe353);
    }
    #[test]
    fn rain_raw_plane_clock_remainder_and_stall() {
        // Independent source-driven raw-plane hashes of ordered 1..9 stages.
        let expected = [
            0xbcbbb2d2fafa3ab7,
            0x8034abb30ffe2146,
            0x65304116f5e5f4a7,
            0xfb1c09fe92504da8,
            0xc3f9c56086fba5ca,
            0xa0c986aff587eaa5,
            0xe092ae2fe5f83d82,
            0x5f945540d27ffa2c,
            0xefc5670981266133,
        ];
        let mut seed = 1;
        let mut g = Generator::new(fixture(), u32::MAX - 9).unwrap();
        for (i, h) in expected.into_iter().enumerate() {
            let n = (i as u32 + 1) * 20 - 10;
            g.poll(n, &mut || random(&mut seed)).unwrap();
            assert_eq!(g.drops.len(), (i + 1) * 4);
            assert_eq!(hash(&g.render(64, 48).unwrap().rgba), h);
            let prior_seed = seed;
            g.poll(n + 19, &mut || random(&mut seed)).unwrap();
            assert_eq!(seed, prior_seed, "remainder must not spawn a duplicate");
        }
        let old = hash(&g.render(64, 48).unwrap().rgba);
        let old_seed = seed;
        g.poll(g.last.wrapping_add(500), &mut || random(&mut seed))
            .unwrap();
        assert_eq!(seed, old_seed);
        assert_eq!(hash(&g.render(64, 48).unwrap().rgba), old);
        assert_eq!(seed, 0x890252dd);
    }
    fn call(api: &mut RuntimeTraceApi, id: u16, a: &[i32]) -> VmResult<Value> {
        api.dispatch_current_native_rain(
            id,
            &a.iter().rev().copied().map(Value::Int).collect::<Vec<_>>(),
        )
    }
    #[test]
    fn rain_two_slot_rng_independent_visibility_and_global_commit() {
        let manager = ResourceManager::open_game(env!("CARGO_MANIFEST_DIR")).unwrap();
        let mut api = RuntimeTraceApi::new(manager);
        api.native_renderer_bgi_16562 = true;
        api.native_host_plan_enabled = true;
        api.seed_native_crt_rng(1);
        let mut ids = Vec::new();
        for _ in 0..2 {
            let id = call(&mut api, 0x40, &[64, 48]).unwrap().as_i32();
            ids.push(id);
            for (op, args) in [
                (0x46, vec![id, -100, 300, 1000, 100, -1000, 2000]),
                (0x49, vec![id, 0xffc05a28u32 as i32]),
                (0x4a, vec![id, 4]),
                (0x4b, vec![id, 20]),
                (0x42, vec![id, 40]),
                (0x45, vec![id, 5, -2, 1, 128, 100]),
            ] {
                call(&mut api, op, &args).unwrap();
            }
        }
        assert_eq!(ids, [HANDLE_BASE, HANDLE_BASE + 1]);
        call(&mut api, 0x4f, &[1, 50]).unwrap();
        api.tick_native_effect_state(0);
        assert_eq!(
            hash(&api.graph_images[&plane_key(ids[0])].rgba),
            0x8034abb30ffe2146
        );
        let first = api
            .graph_output_draw_items()
            .into_iter()
            .find(|i| i.owner_object == Some(ids[0]))
            .unwrap();
        assert_eq!([first.x, first.y], [5.0, -2.0]);
        assert_eq!(api.native_rain_rgbx_parameter(&first), Some(128));
        let old = ids
            .iter()
            .map(|id| hash(&api.graph_images[&plane_key(*id)].rgba))
            .collect::<Vec<_>>();
        assert_eq!(old, [0x8034abb30ffe2146, 0x3627e30405f56006]);
        call(&mut api, 0x44, &[ids[1], 0]).unwrap();
        call(&mut api, 0x4f, &[0, 50]).unwrap();
        api.engine_time_ms = 20;
        api.tick_native_effect_state(20);
        assert_eq!(
            ids.iter()
                .map(|id| hash(&api.graph_images[&plane_key(*id)].rgba))
                .collect::<Vec<_>>(),
            old
        );
        for id in ids.iter() {
            assert_eq!(
                api.native_effect.rain.screens[id]
                    .generator
                    .as_ref()
                    .unwrap()
                    .drops
                    .len(),
                12
            );
        }
        assert!(
            !api.graph_output_draw_items()
                .iter()
                .any(|i| i.owner_object == Some(ids[1]))
        );
        call(&mut api, 0x4f, &[1, 50]).unwrap();
        api.engine_time_ms = 40;
        api.tick_native_effect_state(20);
        for (id, h) in ids.iter().zip([0xfec88be9b8711c2b, 0xed9a260aa08b1dcc]) {
            assert_eq!(hash(&api.graph_images[&plane_key(*id)].rgba), h);
            assert_eq!(
                api.native_effect.rain.screens[id]
                    .generator
                    .as_ref()
                    .unwrap()
                    .drops
                    .len(),
                16
            );
        }
        call(&mut api, 0x44, &[ids[1], 1]).unwrap();
        assert!(
            api.graph_output_draw_items()
                .iter()
                .any(|i| i.owner_object == Some(ids[1]))
        );
        // A mask owns its descriptor generation and its *rain* dimensions.
        api.store_runtime_bitmap(30, blank(65, 48), 3);
        assert!(call(&mut api, 0x43, &[ids[0], 30]).is_err());
        api.store_runtime_bitmap(30, blank(64, 48), 3);
        call(&mut api, 0x43, &[ids[0], 30]).unwrap();
        let item = api
            .graph_output_draw_items()
            .into_iter()
            .find(|i| i.owner_object == Some(ids[0]))
            .unwrap();
        assert_eq!(api.native_rain_rgbx_parameter(&item), Some(128));
        assert!(api.native_rain_mask_sources(&item).is_some());
        api.graph_resources.get_mut(&30).unwrap().generation += 1;
        assert!(
            !api.graph_output_draw_items()
                .iter()
                .any(|i| i.owner_object == Some(ids[0]))
        );
        call(&mut api, 0x43, &[ids[0], -1]).unwrap();
        assert!(
            api.graph_output_draw_items()
                .iter()
                .any(|i| i.owner_object == Some(ids[0]))
        );
        call(&mut api, 0x41, &[ids[0]]).unwrap();
        assert!(!api.graph_images.contains_key(&plane_key(ids[0])));
        assert_eq!(call(&mut api, 0x40, &[64, 48]).unwrap().as_i32(), ids[0]);
        assert!(
            api.graph_images[&plane_key(ids[0])]
                .rgba
                .iter()
                .all(|&b| b == 0)
        );
        call(&mut api, 0x46, &[ids[0], -100, 300, 1000, 100, -1000, 2000]).unwrap();
        call(&mut api, 0x42, &[ids[0], 40]).unwrap();
        assert!(api.release_native_display_object(ids[0]).unwrap());
        assert!(!api.native_effect.rain.screens.contains_key(&ids[0]));
        api.engine_time_ms = 60;
        api.tick_native_effect_state(20);
        assert!(!api.graph_images.contains_key(&plane_key(ids[0])));
        assert_eq!(call(&mut api, 0x40, &[64, 48]).unwrap().as_i32(), ids[0]);
    }
    #[test]
    fn rain_current_raw_and_masked_source_reference_all_25_selectors() {
        // Independent generated original native arithmetic frames:
        // 25 selectors x 6 parameters x plain/binary mask. Each value
        // hashes six complete normalized RGBX frames, including clipping.
        let expected = [
            0xdf3ee25075e7ce90,
            0xe45cf48eb978ce62,
            0xe45cf48eb978ce62,
            0x27102be48d7be6fa,
            0xd5ab490fbfc74dda,
            0x7fd54583e736fc35,
            0x4db97d58d4244a7c,
            0xca3b0e1de57fdefe,
            0x3f418e4b4f2da703,
            0x15bd1478a25e89ef,
            0xdadbffdba5020425,
            0x36f3cff31db0abf7,
            0xff5fd4419ce8f9fb,
            0xc8930149fd1bc033,
            0x33f56311d5881217,
            0xfe173c7cae9856e9,
            0x7895dcf7196fec10,
            0x6660130ef2114b9a,
            0x03460ff9f499bd3a,
            0x5e9438394f2df0be,
            0x89586cf9312f2b40,
            0x4db97d58d4244a7c,
            0xde3450a012437849,
            0xdd9b9fda8682182d,
            0x3e87203fd248e813,
            0x779ed5f361db7e47,
            0x2e69d47d88b26a26,
            0x2e69d47d88b26a26,
            0xb2acdaeccdedada2,
            0xd881707168b4e804,
            0x82469dc066fc78e1,
            0xfec10717f42f70e4,
            0x1f529832484a43a0,
            0x07a52b76ea0af601,
            0x1b95f031d136212e,
            0x7d0a93c7ca8cf91f,
            0xe694da077d561865,
            0x8f1ca7d4d81ae939,
            0xde3305482287d7dd,
            0x90b0c0e741393141,
            0xc6bd548dbc4a6583,
            0x5faef999a8bb9c02,
            0x1e9f0cb095709d93,
            0x30dc0d8db4b98c7a,
            0x5e9438394f2df0be,
            0xf8efac1df099c55d,
            0xfec10717f42f70e4,
            0xde3450a012437849,
            0x83c598b14b98d4c1,
            0xa67f1fda5b6589aa,
        ];
        let modes = [
            0, 1, 0x20, 2, 3, 4, 5, 6, 7, 8, 9, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x40,
            0x41, 0x80, 0xc0, 0xc1, 0xf0, 0xff,
        ];
        for (masked, offset) in [(false, 0usize), (true, 25)] {
            for (j, mode) in modes.into_iter().enumerate() {
                let mut digest = 0xcbf29ce484222325u64;
                for (k, p) in [0, 1, 128, 255, 256, if mode == 0xff { 3 } else { 27 }]
                    .into_iter()
                    .enumerate()
                {
                    let source = DecodedImage {
                        width: 9,
                        height: 5,
                        rgba: (0..45)
                            .flat_map(|i| {
                                [
                                    ((i * 29 + k * 17 + 3) % 256) as u8,
                                    ((i * 63 + k * 11 + 101) % 256) as u8,
                                    ((i * 83 + k * 23 + 57) % 256) as u8,
                                    [0, 1, 2, 127, 128, 253, 254, 255][(i + k) % 8],
                                ]
                            })
                            .collect(),
                    };
                    let mut target = DecodedImage {
                        width: 12,
                        height: 9,
                        rgba: (0..108)
                            .flat_map(|i| {
                                [
                                    ((i * 13 + k * 37 + 17) % 256) as u8,
                                    ((i * 57 + k * 3 + 91) % 256) as u8,
                                    ((i * 89 + k * 19 + 43) % 256) as u8,
                                    255,
                                ]
                            })
                            .collect(),
                    };
                    let mask = DecodedImage {
                        width: 13,
                        height: 8,
                        rgba: (0..104)
                            .flat_map(|i| [[0, 1, 255, 128][(i + k) % 4], 0, 0, 255])
                            .collect(),
                    };
                    let (sx, sy) = ((k % 3) as u32, (k % 2) as u32);
                    let source = super::super::graph::crop_decoded_image(
                        &source,
                        RuntimeClipRect {
                            x: sx as f32,
                            y: sy as f32,
                            width: (9 - sx) as f32,
                            height: (5 - sy) as f32,
                        },
                    );
                    let ok = if masked {
                        super::super::bitmap_blend::blit_bgi16562_binary_argb_gate_rgbx(
                            &mut target,
                            &source,
                            &mask,
                            [sx + 2, sy + 1],
                            1,
                            2,
                            mode,
                            p,
                        )
                    } else {
                        super::super::bitmap_blend::blit_bgi16562_argb_rgbx(
                            &mut target,
                            &source,
                            1,
                            2,
                            mode,
                            p,
                        )
                    };
                    assert!(ok, "selector {mode:x} p={p} masked={masked}");
                    // RGBX spare-byte payload is explicitly not captured alpha.
                    for pixel in target.rgba.chunks_exact_mut(4) {
                        pixel[3] = 255;
                    }
                    for b in target.rgba {
                        digest = (digest ^ u64::from(b)).wrapping_mul(0x100000001b3);
                    }
                }
                assert_eq!(
                    digest,
                    expected[offset + j],
                    "current native selector {mode:x} masked={masked}"
                );
            }
        }
    }
    #[test]
    fn rain_source_invalid_inputs_refuse_without_rng_debt() {
        for config in [
            Config {
                volume: [0; 6],
                ..fixture()
            },
            Config {
                focal: 0,
                ..fixture()
            },
            Config {
                angles: [360001, 0, 0],
                ..fixture()
            },
            Config {
                interval: 0,
                ..fixture()
            },
        ] {
            assert!(Generator::new(config, 0).is_err());
        }
        let mut g = Generator::new(
            Config {
                density: i32::MAX,
                interval: 1,
                ..fixture()
            },
            0,
        )
        .unwrap();
        let mut calls = 0;
        assert!(
            g.poll(1, &mut || {
                calls += 1;
                0
            })
            .is_err()
        );
        assert_eq!(calls, 0);
        assert!(g.drops.is_empty());
        assert_eq!(g.last, 0);
        let mut image = blank(5, 5);
        let mut work = 0;
        assert!(line(&mut image, [-200000, 0], [1, 1], 0xffff0000, &mut work).is_err());
        assert!(image.rgba.iter().all(|&x| x == 0));
    }
}
