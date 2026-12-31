//! BGI 1.622 DCParticleControl, DCPSnow, DCPFirefly and DCParticleEnvAir.
//! Raw evidence: 44DCE0,44E080..44F190,44F660..450740.
use super::*;

#[derive(Debug, Clone, Default)]
pub(super) struct ParticleBank {
    pub frames: Vec<DecodedImage>,
    pub format: i32,
    pub speed: [i32; 2],
    mips: Vec<Vec<Option<DecodedImage>>>,
}
impl ParticleBank {
    pub fn new(frames: Vec<DecodedImage>, format: i32, speed: [i32; 2], current_native_renderer: bool) -> Self {
        let mips = (0..32)
            .map(|shrink| {
                frames
                    .iter()
                    .map(|image| scale_particle_frame(image, format, shrink, current_native_renderer))
                    .collect()
            })
            .collect();
        Self {
            frames,
            format,
            speed,
            mips,
        }
    }
}
#[derive(Debug, Default)]
pub(super) struct ParticleBanks {
    pub primary: BTreeMap<(i32, i32), ParticleBank>,
    pub secondary: BTreeMap<i32, ParticleBank>,
    pub mix: BTreeMap<i32, i32>,
    pub snow: BTreeMap<i32, [i32; 11]>,
    pub firefly: BTreeMap<i32, [i32; 18]>,
}
#[derive(Debug, Clone)]
struct Particle {
    kind: i32,
    bank: i32,
    f: [i32; 30],
}
#[derive(Debug, Clone)]
pub(super) struct ParticleWorld {
    pub camera: [i32; 3],
    pub rotation: [f64; 3],
    pub focal: i32,
    pub center: [i32; 2],
    pub interval: u32,
    pub clock: u32,
    // Requested counts, current counts, emission intervals, next emission.
    pub count: [[i32; 64]; 2],
    pub active: [[i32; 64]; 2],
    pub spacing: [[u32; 64]; 2],
    pub next: [[u32; 64]; 2],
    pub emitter: [[i32; 14]; 64],
    env: [i32; 29],
    particles: Vec<Option<Particle>>,
}
impl Default for ParticleWorld {
    fn default() -> Self {
        Self {
            camera: [0; 3],
            rotation: [0.0; 3],
            focal: 0,
            center: [0; 2],
            interval: 10,
            clock: 0,
            count: [[0; 64]; 2],
            active: [[0; 64]; 2],
            spacing: [[0; 64]; 2],
            next: [[0; 64]; 2],
            emitter: {
                let mut e = [[0; 14]; 64];
                for row in &mut e {
                    row[10] = 1;
                }
                e
            },
            env: [0; 29],
            particles: Vec::new(),
        }
    }
}
fn add(a: i32, b: i32) -> i32 {
    a.wrapping_add(b)
}
fn sub(a: i32, b: i32) -> i32 {
    a.wrapping_sub(b)
}
fn mul(a: i32, b: i32) -> i32 {
    a.wrapping_mul(b)
}
fn div(a: i32, b: i32) -> i32 {
    if b == 0 { 0 } else { a.wrapping_div(b) }
}
fn random_range(base: i32, range: i32, rng: &mut impl FnMut(i32) -> i32) -> i32 {
    add(sub(base, range), rng(mul(2, range)))
}
fn env_target(env: &mut [i32; 29], at: usize, rng: &mut impl FnMut(i32) -> i32) {
    for i in 0..3 {
        env[at + i] = random_range(env[6 + i], env[9 + i], rng);
    }
}
fn env_segment(env: &mut [i32; 29], duration: i32, mode: i32) {
    env[20] = mode;
    env[21] = if duration == 0 { 1 } else { duration };
    env[22] = 0;
}
fn env_change(env: &mut [i32; 29], initial: bool, rng: &mut impl FnMut(i32) -> i32) {
    let duration = add(env[16], rng(env[17]));
    env_segment(env, duration, 0);
    if initial {
        env_target(env, 23, rng);
    } else {
        env[23] = env[26];
        env[24] = env[27];
        env[25] = env[28];
    }
    env_target(env, 26, rng);
}
impl ParticleWorld {
    pub fn reset(&mut self) {
        self.particles.clear();
        self.active = [[0; 64]; 2];
        self.next = [[0; 64]; 2];
    }
    pub fn configure_count(&mut self, kind: usize, bank: usize, count: i32, spacing: u32) -> bool {
        if kind >= 2 || bank >= 64 || count < 0 {
            return false;
        }
        let total: i64 = self.count.iter().flatten().map(|n| i64::from(*n)).sum();
        if total - i64::from(self.count[kind][bank]) + i64::from(count) > 32768 {
            return false;
        }
        self.count[kind][bank] = count;
        self.spacing[kind][bank] = spacing;
        true
    }
    pub fn configure_environment(&mut self, a: &[i32], rng: &mut impl FnMut(i32) -> i32) {
        for i in 0..3 {
            self.env[6 + i] = a[2 + i * 2] >> 8;
            self.env[9 + i] = a[3 + i * 2] >> 8;
        }
        self.env[12..16].copy_from_slice(&a[8..12]);
        self.retime_environment();
        self.env[2] = i32::from(a[1] != 0 && self.interval != 0);
        env_change(&mut self.env, true, rng);
    }
    pub fn retime_environment(&mut self) {
        self.env[1] = self.interval as i32;
        if self.interval != 0 {
            for i in 0..4 {
                self.env[16 + i] = ((self.env[12 + i] as u32) / self.interval) as i32;
            }
        }
    }
    fn step_env(&mut self, rng: &mut impl FnMut(i32) -> i32) -> [i32; 3] {
        let e = &mut self.env;
        if e[2] == 0 {
            e[3..6].fill(0);
            return [0; 3];
        }
        for i in 0..3 {
            e[3 + i] = if e[20] == 0 {
                e[23 + i]
            } else {
                div(
                    add(mul(sub(e[21], e[22]), e[23 + i]), mul(e[22], e[26 + i])),
                    e[21],
                )
            };
        }
        e[22] = e[22].wrapping_add(1);
        if e[22] as u32 >= e[21] as u32 {
            if e[20] == 0 {
                let duration = add(e[18], rng(e[19]));
                env_segment(e, duration, 1);
            } else {
                env_change(e, false, rng);
            }
        }
        [e[3], e[4], e[5]]
    }
    pub fn poll(&mut self, now: u32, banks: &ParticleBanks, rng: &mut impl FnMut(i32) -> i32) {
        if self.interval == 0 {
            return;
        }
        let caught_up = self.clock.wrapping_add(500) >= now;
        if !caught_up {
            self.clock = now;
        }
        while self.clock <= now {
            let wind = self.step_env(rng);
            for slot in &mut self.particles {
                let Some(p) = slot else {
                    continue;
                };
                for i in 0..3 {
                    p.f[4 + i] = add(p.f[4 + i], mul(p.f[7], wind[i]) >> 8);
                }
                if !p.step(banks, &self.emitter[p.bank as usize], rng) {
                    self.active[p.kind as usize][p.bank as usize] -= 1;
                    *slot = None;
                }
            }
            let advanced = self.clock.wrapping_add(self.interval);
            self.clock = advanced;
            if advanced < self.interval {
                break;
            }
        }
        for kind in 0..2 {
            for bank in 0..64 {
                if !caught_up {
                    self.next[kind][bank] = now;
                }
                if self.next[kind][bank] > now {
                    continue;
                }
                while self.active[kind][bank] < self.count[kind][bank] {
                    let particle =
                        Particle::new(kind as i32, bank as i32, banks, &self.emitter[bank], rng);
                    if let Some(slot) = self.particles.iter_mut().find(|p| p.is_none()) {
                        *slot = Some(particle);
                    } else if self.particles.len() < 32768 {
                        self.particles.push(Some(particle));
                    } else {
                        break;
                    }
                    self.active[kind][bank] += 1;
                    if self.next[kind][bank] == 0 {
                        self.next[kind][bank] = now;
                    }
                    self.next[kind][bank] =
                        self.next[kind][bank].wrapping_add(self.spacing[kind][bank]);
                    if self.next[kind][bank] > now {
                        break;
                    }
                }
                if self.active[kind][bank] >= self.count[kind][bank] {
                    self.next[kind][bank] = 0;
                }
            }
        }
    }
    pub fn warm_up(
        &mut self,
        count: u32,
        now: u32,
        banks: &ParticleBanks,
        rng: &mut impl FnMut(i32) -> i32,
    ) {
        let (clock, next) = (self.clock, self.next);
        for offset in 1..=count {
            self.poll(now.wrapping_add(offset), banks, rng);
        }
        self.clock = clock;
        self.next = next;
    }
    pub fn rebind_secondary(
        &mut self,
        bank: i32,
        banks: &ParticleBanks,
        rng: &mut impl FnMut(i32) -> i32,
    ) {
        let Some(animation) = banks.secondary.get(&bank) else {
            return;
        };
        for p in self
            .particles
            .iter_mut()
            .flatten()
            .filter(|p| p.kind == 1 && p.bank == bank)
        {
            p.f[11] = add(animation.speed[0], rng(animation.speed[1]));
            p.f[12] = animation.frames.len() as i32;
        }
    }
    pub fn raster(
        &mut self,
        width: u32,
        height: u32,
        first: &[i32],
        banks: &ParticleBanks,
        additive_coverage: bool,
        current_native_renderer: bool,
    ) -> Vec<DecodedImage> {
        let mut planes = first
            .iter()
            .map(|_| DecodedImage {
                width,
                height,
                rgba: vec![0; width as usize * height as usize * 4],
            })
            .collect::<Vec<_>>();
        if self.focal <= 0 || first.is_empty() {
            return planes;
        }
        let mut visible = Vec::new();
        // The current native staged rotations use SSE CVTTSD2SI: an
        // out-of-range or nonfinite coordinate is INT_MIN, not Rust's
        // saturating conversion. Preserve it into the next native-axis
        // stage; it can rotate to a visible point. Other versions keep
        // their prior independently unqualified conversion.
        let coordinate = |v: f64| {
            if current_native_renderer && !(v >= i32::MIN as f64 && v < (i32::MAX as f64) + 1.0) {
                i32::MIN
            } else {
                v as i32
            }
        };
        for (index, p) in self
            .particles
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.as_ref().map(|p| (i, p)))
        {
            let mut v = [
                sub(p.f[4], self.camera[0]),
                sub(p.f[5], self.camera[1]),
                sub(p.f[6], self.camera[2]),
            ];
            let (s, c) = self.rotation[0].sin_cos();
            let (y, z) = (v[1] as f64, v[2] as f64);
            v[1] = coordinate(c * y - s * z);
            v[2] = coordinate(c * z + s * y);
            let (s, c) = self.rotation[1].sin_cos();
            let (x, z) = (v[0] as f64, v[2] as f64);
            v[2] = coordinate(c * z - s * x);
            v[0] = coordinate(s * z + c * x);
            let (s, c) = self.rotation[2].sin_cos();
            let (x, y) = (v[0] as f64, v[1] as f64);
            v[0] = coordinate(c * x - s * y);
            v[1] = coordinate(s * x + c * y);
            if v[2] >= 0 {
                visible.push((v, index));
            }
        }
        visible.sort_by(|a, b| b.0[2].cmp(&a.0[2]));
        let mut limit = 0i32;
        let thresholds = first
            .iter()
            .map(|n| {
                limit = add(limit, n.wrapping_shl(8));
                limit
            })
            .collect::<Vec<_>>();
        for (v, index) in visible {
            let Some(plane) = thresholds.iter().position(|limit| v[2] <= *limit) else {
                continue;
            };
            let denom = add(v[2], self.focal.wrapping_shl(8));
            if denom == 0 {
                continue;
            }
            let shrink = (32 - div(mul(32, self.focal), add(self.focal, v[2] >> 8))).clamp(0, 32);
            if shrink >= 32 {
                continue;
            }
            let p = self.particles[index].as_mut().unwrap();
            let Some(image) = p.image(shrink, banks, current_native_renderer) else {
                continue;
            };
            let x = add(self.center[0], div(mul(self.focal, v[0]), denom)) - image.width as i32 / 2;
            let y =
                sub(self.center[1], div(mul(self.focal, v[1]), denom)) - image.height as i32 / 2;
            let transparency = if p.kind == 1 {
                let age = p.f[18] as u32;
                let remaining = (p.f[17] as u32).wrapping_sub(age);
                if remaining < p.f[28] as u32 {
                    256 - ((remaining << 8) / (p.f[28] as u32).max(1)) as i32
                } else if age < p.f[27] as u32 {
                    256 - ((age << 8) / (p.f[27] as u32).max(1)) as i32
                } else {
                    0
                }
            } else {
                0
            };
            let format = banks.primary.get(&(p.kind, p.bank)).map_or(2, |b| b.format);
            if current_native_renderer{
                crate::runtime::bitmap_blend::blit_bgi16562_retained_argb(
                    &mut planes[plane],&image,format,x,y,p.f[14],transparency,additive_coverage);
            }else{
                crate::runtime::bitmap_blend::blit_mode_with_options(
                    &mut planes[plane],2,&image,format,x,y,p.f[14],transparency,additive_coverage);
            }
        }
        planes
    }
}
impl Particle {
    fn new(
        kind: i32,
        bank: i32,
        banks: &ParticleBanks,
        emitter: &[i32; 14],
        rng: &mut impl FnMut(i32) -> i32,
    ) -> Self {
        let mut p = Self {
            kind,
            bank,
            f: [0; 30],
        };
        if let Some(animation) = banks.primary.get(&(kind, bank)) {
            p.f[10] = add(animation.speed[0], rng(animation.speed[1]));
            p.f[11] = p.f[10];
            p.f[12] = animation.frames.len() as i32;
        }
        if kind == 0 {
            if let Some(style) = banks.snow.get(&bank) {
                p.f[4] = sub(rng(mul(2, style[1])), style[1]);
                p.f[5] = style[2];
                p.f[6] = sub(rng(mul(2, style[3])), style[3]);
                for i in 0..3 {
                    p.f[16 + i] = random_range(style[4 + 2 * i], style[5 + 2 * i], rng);
                }
                p.f[7] = style[10];
                p.f[14] = 32;
                p.f[3] = 1;
            }
        } else if let Some(style) = banks.firefly.get(&bank) {
            p.f[17] = add(style[1], rng(style[2]));
            p.f[4] = random_range(emitter[0], style[3], rng);
            p.f[5] = add(sub(style[4], emitter[1]), rng(mul(2, emitter[1])));
            p.f[6] = random_range(emitter[2], style[5], rng);
            for i in 0..3 {
                p.f[20 + 2 * i] = random_range(style[6 + 2 * i], style[7 + 2 * i], rng);
            }
            p.normalize_velocity(emitter, true, rng);
            p.change_velocity(style, emitter, rng);
            p.f[7] = style[14];
            p.f[27] = style[15];
            p.f[28] = style[16];
            p.f[14] = style[17];
            p.f[3] = 1;
        }
        if kind == 1 {
            if let Some(animation) = banks.secondary.get(&bank) {
                p.f[11] = add(animation.speed[0], rng(animation.speed[1]));
                p.f[12] = animation.frames.len() as i32;
            }
        }
        p
    }
    fn normalize_velocity(
        &mut self,
        e: &[i32; 14],
        initial: bool,
        rng: &mut impl FnMut(i32) -> i32,
    ) {
        if e[3] == 0 {
            return;
        }
        let v = [self.f[20] as f64, self.f[22] as f64, self.f[24] as f64];
        let magnitude = (v.iter().map(|v| v * v).sum::<f64>()).sqrt().max(1.0);
        let mut factor = 1.0;
        for i in 0..3 {
            factor *= 1.0 - v[i].abs() / magnitude * (65536.0 - e[6 + i] as f64) / 65536.0;
        }
        let speed = add(e[4], rng(e[5])) as f64;
        for i in 0..3 {
            self.f[20 + 2 * i] = (v[i] * factor * speed / magnitude) as i32;
        }
        if initial && e[9] != 0 && e[4] > 0 && speed != 0.0 {
            self.f[17] = (self.f[17] as u32 as f64 * e[4] as f64 / speed) as i64 as i32;
        }
    }
    fn change_velocity(&mut self, s: &[i32; 18], e: &[i32; 14], rng: &mut impl FnMut(i32) -> i32) {
        let mut v = [self.f[20] as f64, self.f[22] as f64, self.f[24] as f64];
        for i in 0..3 {
            self.f[19 + 2 * i] = v[i] as i32;
        }
        if e[11] != 0 {
            let angle = random_range(e[12], e[13], rng) as f64 * std::f64::consts::PI / 11796480.0;
            let (sin, cos) = angle.sin_cos();
            let (y, z) = (v[1], v[2]);
            v[1] = cos * y - sin * z;
            v[2] = sin * y + cos * z;
            let (x, z) = (v[0], v[2]);
            v[2] = cos * z - sin * x;
            v[0] = sin * z + cos * x;
            let (x, y) = (v[0], v[1]);
            v[0] = cos * x - sin * y;
            v[1] = sin * x + cos * y;
            for i in 0..3 {
                self.f[20 + 2 * i] = v[i].round() as i32;
            }
        } else {
            for i in 0..3 {
                self.f[20 + 2 * i] = random_range(s[6 + 2 * i], s[7 + 2 * i], rng);
            }
            self.normalize_velocity(e, false, rng);
        }
        let segment = add(s[12], rng(s[13]));
        self.f[25] = if segment == 0 { 1 } else { segment };
        self.f[26] = 0;
    }
    fn step(
        &mut self,
        banks: &ParticleBanks,
        emitter: &[i32; 14],
        rng: &mut impl FnMut(i32) -> i32,
    ) -> bool {
        self.f[8] = add(self.f[8], self.f[10]);
        self.f[9] = add(self.f[9], self.f[11]);
        if let Some(bank) = banks.primary.get(&(self.kind, self.bank)) {
            let span = (bank.frames.len() as u32).wrapping_shl(16);
            if span != 0 {
                self.f[8] = ((self.f[8] as u32) % span) as i32;
            }
        }
        let span = (self.f[12] as u32).wrapping_shl(16);
        if span != 0 {
            self.f[9] = ((self.f[9] as u32) % span) as i32;
        }
        if self.f[3] == 0 {
            return false;
        }
        if self.kind == 0 {
            for i in 0..3 {
                self.f[4 + i] = add(self.f[4 + i], self.f[16 + i]);
            }
            return true;
        }
        let age = self.f[18] as u32;
        self.f[18] = add(self.f[18], 1);
        if age >= self.f[17] as u32 {
            return false;
        }
        for i in 0..3 {
            let velocity = add(
                self.f[19 + 2 * i],
                div(
                    mul(self.f[26], sub(self.f[20 + 2 * i], self.f[19 + 2 * i])),
                    self.f[25],
                ),
            );
            self.f[4 + i] = add(self.f[4 + i], velocity);
        }
        if self.f[26] as u32 >= self.f[25] as u32 {
            if let Some(style) = banks.firefly.get(&self.bank) {
                self.change_velocity(style, emitter, rng);
            }
        } else if emitter[10] != 0 {
            self.f[26] = add(self.f[26], 1);
        }
        true
    }
    fn image(&self, shrink: i32, banks: &ParticleBanks, current_native_renderer: bool) -> Option<DecodedImage> {
        fn scaled(bank: &ParticleBank, frame: i32, shrink: i32) -> Option<DecodedImage> {
            bank.mips
                .get(shrink as usize)?
                .get((frame as u32 >> 16) as usize)?
                .clone()
        }
        let primary = banks.primary.get(&(self.kind, self.bank))?;
        let image = scaled(primary, self.f[8], shrink)?;
        if self.kind != 1 || banks.mix.get(&self.bank).copied().unwrap_or(0) == 0 {
            return Some(image);
        }
        let secondary_bank=banks.secondary.get(&self.bank)?;
        let secondary = scaled(secondary_bank, self.f[9], shrink)?;
        let (w, h) = (
            image.width.max(secondary.width),
            image.height.max(secondary.height),
        );
        let mut out = DecodedImage {
            width: w,
            height: h,
            rgba: vec![0; w as usize * h as usize * 4],
        };
        graph::blit_decoded_image_raw_copy(
            &mut out,
            &image,
            (w - image.width) as i32 / 2,
            (h - image.height) as i32 / 2,
        );
        let current_mixed=current_native_renderer && primary.format!=secondary_bank.format;
        if current_mixed && (secondary.width,secondary.height)==(w,h) {
            // Native current Firefly passes this actual secondary descriptor
            // directly to its cache wrapper. A mismatched format returns
            // status9 without writing; the centered primary remains.
            return Some(out);
        }
        let mut other = DecodedImage {
            width: w,
            height: h,
            rgba: vec![0; out.rgba.len()],
        };
        let x=(w-secondary.width)as i32/2;
        let y=(h-secondary.height)as i32/2;
        if current_mixed {
            // If centering was necessary, the current native temporary is
            // allocated in PRIMARY format and populated by literal raw80.
            // Reuse the independently qualified existing conversions.
            let ok=match (primary.format,secondary_bank.format) {
                (1,2)=>crate::runtime::bitmap_blend::blit_bgi16562_argb_rgbx(
                    &mut other,&secondary,x,y,0x80,0),
                (2,1)=>crate::runtime::bitmap_blend::blit_copy(
                    &mut other,2,&secondary,1,x,y),
                _=>false,
            };
            if !ok{return None;}
        }else{
            graph::blit_decoded_image_raw_copy(&mut other,&secondary,x,y);
        }
        if current_native_renderer && primary.format==2 {
            // Current native Firefly GetImage centers both retained sources,
            // copies literal ARGB pixels and invokes the same 40D1D0 cache
            // as the native Sprite producer. Reuse the independently named
            // physical AMD raw-RCPPS reference, including hidden RGB.
            let mix=u16::try_from(banks.mix[&self.bank]).ok()?;
            for (p,s) in out.rgba.as_chunks_mut::<4>().0.iter_mut()
                .zip(other.rgba.as_chunks::<4>().0.iter()){
                *p=crate::runtime::perspective_blit::native_argb_dual_cache_pixel(*p,*s,mix)?;
            }
            return Some(out);
        }
        crate::runtime::bitmap_blend::crossfade_cache(&out, &other, primary.format, banks.mix[&self.bank])
    }
}

// 44DCE0 allocates floor(scale*size) but 495880 samples a rounded scaled
// footprint centered inside it. This is not equivalent to nearest resize.
fn scale_particle_frame(source: &DecodedImage, format: i32, shrink: i32, current_native_renderer: bool) -> Option<DecodedImage> {
    let scale = (32 - shrink) as u32 * 2048;
    let width = source.width.wrapping_mul(scale) >> 16;
    let height = source.height.wrapping_mul(scale) >> 16;
    if width == 0 || height == 0 {
        return None;
    }
    let w = source.width.wrapping_mul(scale).wrapping_add(32768) >> 16;
    let h = source.height.wrapping_mul(scale).wrapping_add(32768) >> 16;
    let mut out = DecodedImage {
        width,
        height,
        rgba: vec![0; width as usize * height as usize * 4],
    };
    let origin_x = width as i32 / 2 - w as i32 / 2;
    let origin_y = height as i32 / 2 - h as i32 / 2;
    let mut footprint = 65536 / (scale >> 8);
    // Current native mip resizer selects area at the exact half-scale
    // boundary too (the comparison is >=0x8000), unlike our prior
    // independently unqualified older-profile bilinear behavior.
    let kernel = if (scale > 32768 || current_native_renderer && scale == 32768) && scale < 65536 {
        1
    } else if scale < 32768 {
        2
    } else {
        0
    };
    let (mut start, shift) = (footprint << 7, 8);
    let excluded = if kernel == 0 {
        footprint = 512;
        start = 0;
        footprint >> 9
    } else {
        footprint >> shift
    };
    let span_x = source.width.saturating_sub(excluded) << 16;
    let span_y = source.height.saturating_sub(excluded) << 16;
    let step_x = span_x / w;
    let step_y = span_y / h;
    let pixel = |x: u32, y: u32| -> [u8; 4] {
        if x >= source.width || y >= source.height {
            [0; 4]
        } else {
            source.rgba[((y * source.width + x) * 4) as usize..][..4]
                .try_into()
                .unwrap()
        }
    };
    for y in 0..height {
        for x in 0..width {
            let sx = start.wrapping_add(step_x.wrapping_mul((x as i32 - origin_x) as u32));
            let sy = start.wrapping_add(step_y.wrapping_mul((y as i32 - origin_y) as u32));
            let mut color = [0u8; 4];
            match kernel {
                0 => {
                    let (ix, iy) = (sx >> 16, sy >> 16);
                    let (fx, fy) = ((sx >> 8) & 255, (sy >> 8) & 255);
                    let p = [
                        pixel(ix, iy),
                        pixel(ix + 1, iy),
                        pixel(ix, iy + 1),
                        pixel(ix + 1, iy + 1),
                    ];
                    for c in 0..4 {
                        color[c] = (((256 - fy)
                            * ((256 - fx) * p[0][c] as u32 + fx * p[1][c] as u32)
                            + fy * ((256 - fx) * p[2][c] as u32 + fx * p[3][c] as u32))
                            >> 16) as u8;
                    }
                }
                1 => {
                    let (left, top) = (sx >> 8, sy >> 8);
                    let right = (left + footprint).min(source.width << 8);
                    let bottom = (top + footprint).min(source.height << 8);
                    let area = right
                        .saturating_sub(left)
                        .wrapping_mul(bottom.saturating_sub(top))
                        >> 8;
                    let mut sum = [0u32; 4];
                    let mut py = top;
                    while py < bottom {
                        let ny = ((py + 256) & !255).min(bottom);
                        let mut px = left;
                        while px < right {
                            let nx = ((px + 256) & !255).min(right);
                            let weight = if area == 0 {
                                0
                            } else {
                                ((ny - py) * (nx - px) << 8) / area
                            } >> 8;
                            let p = pixel(px >> 8, py >> 8);
                            for c in 0..4 {
                                sum[c] = sum[c]
                                    .saturating_add((p[c] as u32 * weight) & 65535)
                                    .min(65535);
                            }
                            px = nx;
                        }
                        py = ny;
                    }
                    for c in 0..4 {
                        color[c] = (sum[c] >> 8) as u8;
                    }
                }
                _ => {
                    let (left, top) = (sx >> 16, sy >> 16);
                    let right = (left + ((footprint + 255) >> 8)).min(source.width);
                    let bottom = (top + ((footprint + 255) >> 8)).min(source.height);
                    let mut count = 0;
                    let mut total = 0;
                    let mut sum = [0u32; 4];
                    for py in top..bottom {
                        for px in left..right {
                            let p = pixel(px, py);
                            total += 1;
                            if p[3] != 0 || format == 1 {
                                count += 1;
                                for c in 0..4 {
                                    sum[c] = sum[c].wrapping_add(p[c] as u32);
                                }
                            }
                        }
                    }
                    for c in 0..3 {
                        color[c] = (sum[c] / count.max(1)) as u8;
                    }
                    color[3] = (sum[3] / total.max(1)) as u8;
                }
            }
            if format == 1 {
                color[3] = 255;
            }
            out.rgba[((y * width + x) * 4) as usize..][..4].copy_from_slice(&color);
        }
    }
    Some(out)
}

#[cfg(test)]
mod current_projection_tests {
    use super::*;
    fn generated_extreme_snow(yaw: i32) -> DecodedImage {
        let mut banks = ParticleBanks::default();
        banks.primary.insert(
            (0, 0),
            ParticleBank::new(
                vec![DecodedImage {
                    width: 8,
                    height: 8,
                    rgba: [176, 96, 32, 255].repeat(64),
                }],
                2,
                [0, 0],
                true,
            ),
        );
        let mut world = ParticleWorld::default();
        world.rotation =
            [45 * 65536, yaw * 65536, 0].map(|n| n as f64 * std::f64::consts::PI / 11796480.0);
        world.focal = 8_000_000;
        world.center = [32, 24];
        let mut f = [0; 30];
        f[3] = 1;
        f[4] = 0;
        f[5] = 2_000_000_000;
        f[6] = 2_000_000_000;
        f[14] = 0x20;
        world.particles.push(Some(Particle {
            kind: 0,
            bank: 0,
            f,
        }));
        world
            .raster(64, 48, &[0x7fffff], &banks, false, true)
            .pop()
            .unwrap()
    }
    #[test]
    fn current_native_indefinite_coordinate_can_hide_actual_particle_geometry() {
        // Independent current native staged CVTT source: pitch45 overflows
        // Z to the native indefinite sentinel; yaw30 leaves final Z negative.
        let image = generated_extreme_snow(30);
        assert!(
            image.rgba.iter().all(|&v| v == 0),
            "native invisible projection must not publish a false live particle"
        );
    }
    #[test]
    fn current_native_indefinite_coordinate_can_rotate_to_visible_geometry() {
        // Same source point; yaw120 rotates the actual native sentinel
        // to (-1859775393,0,1073741823). Native projection geometry is
        // shrink12, source 5x5, destination (29,22). This is not a blanket
        // reject of any extreme point, nor proof of unspecified mip math.
        let image = generated_extreme_snow(120);
        let occupied: Vec<_> = image
            .rgba
            .chunks_exact(4)
            .enumerate()
            .filter(|(_, p)| p[3] != 0)
            .map(|(i, _)| [(i % 64) as i32, (i / 64) as i32])
            .collect();
        assert!(
            !occupied.is_empty(),
            "native sentinel rotation may yield visible geometry"
        );
        assert!(
            occupied
                .iter()
                .all(|p| (29..34).contains(&p[0]) && (22..27).contains(&p[1]))
        );
    }
}

#[cfg(test)]
mod current_firefly_cache_tests {
    use super::*;
    #[test]
    fn current_firefly_retained_cache_matches_named_native_source() {
        // Authored uniform source texels isolate the native 40D1D0 cache
        // from still-unqualified nonuniform particle mip reconstruction.
        // Full cache/plane references independently use physical AMD EPYC
        // raw RCPPS/CVTT and the native literal format2 raw80 priming.
        let cases=[
            ([22, 176, 52, 0],[116, 152, 86, 0],[7, 5],[7, 5],0,0x172841798f967a67,0x6a0219e022e97097),
            ([213, 17, 145, 1],[16, 225, 44, 1],[7, 5],[7, 5],128,0xcb403c5f2088e275,0x685f915c8ea5a1a5),
            ([231, 19, 63, 0],[17, 199, 151, 0],[7, 5],[7, 5],128,0x365ce12000832dfa,0x3a3da6d212d56d6a),
            ([62, 136, 244, 7],[96, 24, 51, 7],[7, 5],[7, 5],64,0x1ff26d5c9a0672b9,0xd553ade976f45189),
            ([252, 204, 231, 31],[162, 181, 48, 31],[7, 3],[3, 5],128,0x9b26c3aa8593cff0,0xd8c9bce259044f40),
            ([35, 28, 187, 64],[81, 135, 31, 64],[7, 3],[9, 1],192,0x0a7a1bb829fcafdb,0xed475b8d3ad3676b),
            ([78, 157, 215, 127],[124, 31, 128, 127],[7, 5],[7, 5],255,0xe9cd41ea232f8281,0x04a7045201af3771),
            ([119, 228, 30, 128],[100, 185, 167, 128],[7, 3],[3, 5],256,0x9a6f2ecdb27297d9,0xc3fc3cc99cc21fc9),
            ([9, 145, 186, 191],[186, 232, 151, 191],[7, 3],[9, 1],0,0xcd5d69050a93c5d8,0x89d025b7959503b8),
            ([109, 57, 55, 254],[191, 248, 227, 254],[7, 5],[7, 5],1,0xd71a9f040b363e3c,0x11801146d7e7a88c),
            ([102, 83, 216, 255],[93, 109, 40, 255],[7, 3],[3, 5],27,0xdb12e7fb501580fe,0x63643e288f0f0d2e),
            ([57, 35, 233, 0],[137, 36, 79, 1],[7, 3],[9, 1],64,0x3f6e7705cdb616a7,0x9df3071740804237),
            ([214, 101, 66, 1],[98, 95, 34, 2],[7, 5],[7, 5],128,0xdfb03ef5ae508a06,0x1c5065caed08c8f6),
            ([115, 93, 232, 2],[136, 4, 247, 7],[7, 3],[3, 5],192,0x8df1e9a392779398,0x385ecc973d942968),
            ([137, 132, 45, 7],[168, 60, 158, 31],[7, 3],[9, 1],255,0xcaedd01fa60a7c39,0x6b6936e1eaec4129),
            ([160, 112, 157, 31],[22, 78, 75, 64],[7, 5],[7, 5],256,0xabd06b50f942640a,0x99cf38f3516eba5a),
            ([50, 213, 37, 64],[0, 194, 40, 127],[7, 3],[3, 5],0,0x1dd4de7404e0840d,0xda7e7a756ed8847d),
            ([82, 83, 190, 127],[168, 66, 29, 128],[7, 3],[9, 1],1,0x7b76911d7794f54c,0x039e713a2530ee3c),
            ([137, 227, 246, 128],[137, 255, 16, 191],[7, 5],[7, 5],27,0x0c1e4a5b6fd28315,0xe8c365ff730ca345),
            ([224, 169, 165, 191],[205, 254, 141, 254],[7, 3],[3, 5],64,0x509a3d456c2fd839,0x8bf9d8f1924add09),
            ([137, 76, 47, 254],[162, 218, 59, 255],[7, 3],[9, 1],128,0xfc0bd632daab0753,0x0b98a1292ff348c3),
            ([33, 54, 48, 255],[124, 154, 210, 0],[7, 5],[7, 5],192,0xebf1fe6a9c9f1f96,0x50e932bdaf50ed66),
            ([143, 135, 248, 0],[153, 44, 106, 2],[7, 3],[3, 5],255,0xb27d21f14480ad25,0x99cd1f902a6d4695),
            ([211, 96, 216, 1],[165, 206, 2, 7],[7, 3],[9, 1],256,0xb8ede3790da3fbcd,0xd6e8b137c3bd6add),
            ([4, 164, 54, 2],[220, 176, 38, 31],[7, 5],[7, 5],0,0x87c06a1455228f91,0x45792d969af71981),
            ([47, 31, 160, 7],[204, 234, 35, 64],[7, 3],[3, 5],1,0x14db1c3660402748,0xedf2f33cdad872b8),
            ([18, 59, 127, 31],[46, 60, 31, 127],[7, 3],[9, 1],27,0x7bfef77b898b2a83,0xb28ee2381e40e073),
            ([234, 124, 252, 64],[103, 197, 201, 128],[7, 5],[7, 5],64,0x60829e382c24a9e9,0x506ebd0d4a434ed9),
            ([63, 109, 162, 127],[149, 49, 84, 191],[7, 3],[3, 5],128,0xf119d72903459729,0xc9451cdcee08fc99),
            ([116, 15, 131, 128],[68, 50, 123, 254],[7, 3],[9, 1],192,0xd9e2f171a57a9d22,0x08f1a932a2274e32),
            ([3, 151, 57, 191],[143, 191, 198, 255],[7, 5],[7, 5],255,0x0b7e1459f1fe386f,0x0e5da463c4510e3f),
            ([178, 163, 108, 254],[89, 227, 218, 0],[7, 3],[3, 5],256,0xa13052ecae116eb3,0x4292212b89a68143),
            ([192, 18, 127, 255],[222, 88, 188, 1],[7, 3],[9, 1],0,0xbdd9793a624ceaa5,0x4c7b767424513055),
            ([130, 57, 46, 0],[226, 191, 86, 7],[7, 5],[7, 5],1,0x617a4ac717c7bc80,0x7ddf8acad26f7370),
            ([55, 54, 85, 1],[210, 46, 131, 31],[7, 3],[3, 5],27,0x0082fa5b8fb14e28,0x356ccaad27b089d8),
            ([34, 77, 24, 2],[161, 155, 120, 64],[7, 3],[9, 1],64,0xb5a0766c2c572779,0x4dede6c599a23ce9),
            ([118, 115, 176, 7],[142, 251, 183, 127],[7, 5],[7, 5],128,0xcb8e7a8c0ba9957a,0xc7c4e4b84cadb16a),
            ([78, 37, 90, 31],[203, 144, 171, 128],[7, 3],[3, 5],192,0x188aeda2b483b89b,0xfd23fdff5c81d92b),
            ([177, 247, 96, 64],[212, 96, 41, 191],[7, 3],[9, 1],255,0xc314aec12d6a0c3e,0xc7503af85e75472e),
            ([75, 197, 137, 127],[240, 46, 96, 254],[7, 5],[7, 5],256,0xff0aa3fe282e9f15,0xa738ce41c51e5c25),
            ([254, 78, 95, 128],[186, 2, 186, 255],[7, 3],[3, 5],0,0xa3959c0fd544ed6a,0x07c142370c4ba46a),
            ([6, 70, 191, 191],[243, 88, 156, 0],[7, 3],[9, 1],1,0x19f23b15553e3640,0xf6758c08924517b0),
            ([176, 45, 115, 254],[34, 91, 232, 1],[7, 5],[7, 5],27,0x2c53060fb9c7686e,0x1ae746541852fd3e),
            ([35, 95, 81, 255],[83, 230, 238, 2],[7, 3],[3, 5],64,0xd4c363f8f545f0a1,0xb5a8aa5e77d6dbb1),
        ];
        let hash=|b:&[u8]| b.iter().fold(0xcbf29ce484222325u64,|h,&x|(h^u64::from(x)).wrapping_mul(0x100000001b3));
        let mut failures=Vec::new();
        for (index,(pc,sc,ps,ss,mix,expected_cache,expected_plane)) in cases.into_iter().enumerate(){
            let image=|color:[u8;4],size:[u32;2]|DecodedImage{width:size[0],height:size[1],rgba:color.repeat((size[0]*size[1])as usize)};
            let mut banks=ParticleBanks::default();
            banks.primary.insert((1,0),ParticleBank::new(vec![image(pc,ps)],2,[0,0],true));
            banks.secondary.insert(0,ParticleBank::new(vec![image(sc,ss)],2,[0,0],true));
            banks.mix.insert(0,mix);
            let mut f=[0;30];f[3]=1;f[14]=0x80;f[17]=10;f[18]=5;
            let firefly=Particle{kind:1,bank:0,f};
            let cache=firefly.image(0,&banks,true).expect("actual native firefly retained cache");
            if let Some(legacy)=match index{1=>Some(0xc8c889417145d70du64),2=>Some(0x7b71c07e2c060e95),_=>None}{
                assert_eq!(hash(&firefly.image(0,&banks,false).unwrap().rgba),legacy,
                    "unqualified older renderer keeps its prior independently distinct cache");
            }
            let size=if mix==0{ps}else{[ps[0].max(ss[0]),ps[1].max(ss[1])]};
            assert_eq!([cache.width,cache.height],size);
            // The actual product raster consumes the same cache; literal
            // raw80 p0 exposes every retained byte, including hidden RGB.
            let mut world=ParticleWorld::default();world.focal=80;world.center=[8,6];
            world.particles.push(Some(firefly));
            let plane=world.raster(16,12,&[0x7fffff],&banks,false,true).pop().unwrap();
            let (cache_hash,plane_hash)=(hash(&cache.rgba),hash(&plane.rgba));
            if (cache_hash,plane_hash)!=(expected_cache,expected_plane){failures.push((index,cache_hash==expected_cache,plane_hash==expected_plane));}
            if std::env::var_os("URG_TEST_GENERATED_FIREFLY_CACHE").is_some(){
                let hex=|b:&[u8]|b.iter().map(|x|format!("{x:02x}")).collect::<String>();
                eprintln!("FIREFLY_CACHE {}",serde_json::json!({"index":index,"cache":hex(&cache.rgba),"plane":hex(&plane.rgba)}));
            }
        }
        assert!(failures.is_empty(),"actual native firefly cache/retained plane mismatch: {failures:?}");
    }
    #[test]
    fn current_firefly_mixed_format_direct_refusal_vs_converted_centered_temp(){
        // Actual native wrapper returns status9 without modifying the
        // centered primary when the secondary descriptor already fills the
        // maximum extent but has another format. Otherwise the native
        // centered temporary is first converted through literal raw80.
        let cases=[
            ([199, 115, 115, 0],[152, 237, 104, 254],[7, 5],[7, 5],1,2,128,0x73f48047052b45b9,0x315c3023986799e9),
            ([48, 29, 122, 0],[44, 149, 188, 254],[7, 5],[7, 5],2,1,128,0x971814a01bc998b8,0x0f77a09e9e681e88),
            ([122, 118, 220, 1],[145, 205, 137, 254],[3, 3],[7, 5],1,2,128,0x3a64bd4d850810c8,0xd5d375776220ee5c),
            ([213, 8, 13, 1],[100, 206, 81, 254],[3, 3],[7, 5],2,1,128,0x9163319b2c34542a,0x12b458bdfe5bd03a),
            ([126, 135, 182, 64],[81, 232, 61, 255],[7, 3],[3, 5],1,2,128,0x037ada740371e493,0xfd1bbc524aff653b),
            ([76, 123, 71, 64],[67, 11, 222, 255],[7, 3],[3, 5],2,1,128,0xc92b9ea6bc1bbf7c,0xbcbabde813e6d9cc),
            ([109, 101, 55, 128],[252, 114, 12, 255],[7, 5],[3, 3],1,2,128,0x94ce2be506d3c5bc,0x23e9a1cf7faf0e2c),
            ([68, 16, 118, 128],[199, 63, 242, 255],[7, 5],[3, 3],2,1,128,0xa2b6d19abbe67b6c,0xd50e09368ca1afdc),
            ([24, 166, 25, 254],[81, 244, 205, 0],[7, 3],[9, 1],1,2,128,0xc1d374e941dd12a9,0x6ff31dcba9f0fa29),
            ([216, 85, 18, 254],[84, 61, 218, 0],[7, 3],[9, 1],2,1,128,0x9dfdada611442cc0,0xc59b87d55880e3d0),
            ([241, 30, 76, 255],[205, 162, 114, 0],[3, 3],[3, 5],1,2,128,0x7e4e9fd0e3fe0603,0x3ee4c796e9882d9b),
            ([64, 14, 8, 255],[177, 197, 31, 0],[3, 3],[3, 5],2,1,128,0x93fac6a5a70ef8da,0x362e5db255f2048a),
            ([4, 147, 188, 0],[20, 48, 220, 1],[7, 5],[7, 5],1,2,27,0x1cdf6275792589f1,0xff5bd57098326121),
            ([21, 243, 171, 0],[116, 49, 182, 1],[7, 5],[7, 5],2,1,27,0xd05fce8c553bf7c6,0xf3ab04509f07bbb6),
            ([2, 252, 148, 1],[107, 120, 97, 1],[3, 3],[7, 5],1,2,27,0xba3e8129a8d538a6,0x442ffaf614485ea2),
            ([206, 186, 30, 1],[181, 122, 21, 1],[3, 3],[7, 5],2,1,27,0x64123e17b8e68cc4,0x0522f0775792a7f4),
            ([151, 45, 177, 64],[217, 112, 212, 128],[7, 3],[3, 5],1,2,27,0x7541d7ae166aab34,0x36fc078f45f59f11),
            ([109, 209, 91, 64],[45, 239, 161, 128],[7, 3],[3, 5],2,1,27,0x79aaabd8cd9b785e,0xb3050e504ffeef8e),
            ([81, 42, 1, 128],[251, 162, 139, 128],[7, 5],[3, 3],1,2,64,0x1992706da9713b7b,0x526bba3d30b1b84b),
            ([155, 43, 162, 128],[217, 83, 178, 128],[7, 5],[3, 3],2,1,64,0xef4c42e0c9b67bb1,0xa97df556819fa7a1),
            ([198, 63, 99, 254],[69, 108, 212, 64],[7, 3],[9, 1],1,2,64,0xf3dbebf5798eb2c1,0xaa2ced198abd3775),
            ([49, 149, 153, 254],[240, 100, 44, 64],[7, 3],[9, 1],2,1,64,0x2c3acb1d7f83ea69,0x9b25b5d375e46279),
            ([114, 196, 64, 255],[65, 80, 49, 64],[3, 3],[3, 5],1,2,64,0xacc6c7df605e9432,0x61cfb0f77746924e),
            ([100, 109, 248, 255],[202, 140, 252, 64],[3, 3],[3, 5],2,1,64,0x2ff71d17639b893b,0x29a54198cf37bb8b),
            ([164, 181, 139, 0],[127, 40, 60, 254],[7, 5],[7, 5],1,2,128,0xfb55b115b160d460,0x50f0493ffd885ad0),
            ([43, 142, 130, 0],[181, 14, 150, 254],[7, 5],[7, 5],2,1,128,0x07981170d4e8121a,0x2c76c06aefa1c2ca),
            ([14, 115, 95, 1],[221, 45, 72, 254],[3, 3],[7, 5],1,2,128,0x687f4daa5f39a39c,0x0dda578b2efc1a3c),
            ([93, 203, 24, 1],[85, 77, 69, 254],[3, 3],[7, 5],2,1,128,0x3165c0bc063f8696,0xefca40042997fec6),
            ([94, 200, 29, 64],[160, 134, 143, 255],[7, 3],[3, 5],1,2,128,0xf480cfd137ad086c,0x7470ab930c323548),
            ([108, 148, 134, 64],[249, 247, 193, 255],[7, 3],[3, 5],2,1,128,0x3c761efed157ea99,0x1ee8a380966119c9),
            ([17, 13, 54, 128],[47, 186, 118, 255],[7, 5],[3, 3],1,2,192,0x44744efd310a476b,0xfee09310a436a41b),
            ([9, 169, 27, 128],[214, 227, 204, 255],[7, 5],[3, 3],2,1,192,0x1b4451da6ad724c8,0xb9aeee10c28e2eb8),
            ([250, 90, 24, 254],[52, 30, 117, 0],[7, 3],[9, 1],1,2,192,0x2c7f182e2de29502,0x0853f5fe7973aeca),
            ([214, 217, 88, 254],[92, 192, 171, 0],[7, 3],[9, 1],2,1,192,0x056b05cc5d609f0a,0x5c2e8424fe1108ba),
            ([100, 27, 68, 255],[2, 116, 240, 0],[3, 3],[3, 5],1,2,192,0x3c1ea7e77dfdc3d1,0xeef62cc6fbc3f371),
            ([64, 49, 236, 255],[36, 113, 237, 0],[3, 3],[3, 5],2,1,192,0xd897a8d2434cebf7,0xa814368541310f47),
            ([173, 132, 48, 0],[24, 81, 72, 1],[7, 5],[7, 5],1,2,255,0xa2a1b566a7b2b5e9,0x2895f92de5e293f9),
            ([63, 36, 214, 0],[46, 250, 43, 1],[7, 5],[7, 5],2,1,255,0x053810e2e60ae350,0xc679d2452b720640),
            ([168, 166, 94, 1],[37, 40, 99, 1],[3, 3],[7, 5],1,2,255,0xb185cd3100c353e8,0x077314616a65106c),
            ([2, 122, 185, 1],[106, 200, 129, 1],[3, 3],[7, 5],2,1,255,0x397bab457ac3d597,0x085425834256d3e7),
            ([223, 242, 194, 64],[91, 191, 241, 128],[7, 3],[3, 5],1,2,255,0x5bd413199daac151,0x2e4d99db01965fec),
            ([6, 190, 99, 64],[210, 7, 164, 128],[7, 3],[3, 5],2,1,255,0xe3a94508ba84c854,0x6ac9e353b9d57804),
            ([67, 30, 110, 128],[150, 192, 233, 128],[7, 5],[3, 3],1,2,256,0x29667145666a5f2a,0xd80a9eb8eaed4b77),
            ([58, 248, 110, 128],[191, 103, 121, 128],[7, 5],[3, 3],2,1,256,0x11f3296c70bf7bab,0x437107fc9f4eb31b),
            ([175, 126, 169, 254],[219, 106, 93, 64],[7, 3],[9, 1],1,2,256,0x43f18fb4589a2e4e,0xfcdf56558179705f),
            ([127, 51, 71, 254],[168, 23, 121, 64],[7, 3],[9, 1],2,1,256,0x2b938eaad1a8421c,0xb20a6de59f03292c),
            ([224, 220, 109, 255],[110, 62, 126, 64],[3, 3],[3, 5],1,2,256,0xc28ce20a81434c39,0x215d812f8d56c709),
            ([101, 17, 39, 255],[141, 87, 59, 64],[3, 3],[3, 5],2,1,256,0x6c2781c3d429d989,0x40cf08fdd61fc059),
            ([43, 229, 114, 0],[124, 215, 44, 254],[7, 5],[7, 5],1,2,0,0x4955b65734569c4a,0x7f332a2b4b8d81ba),
            ([55, 20, 165, 0],[187, 126, 98, 254],[7, 5],[7, 5],2,1,0,0xdc96470903daaa73,0x3938615ac4fefe83),
        ];
        let hash=|b:&[u8]| b.iter().fold(0xcbf29ce484222325u64,|h,&x|(h^u64::from(x)).wrapping_mul(0x100000001b3));
        let mut failures=Vec::new();
        for (index,(pc,sc,ps,ss,pf,sf,mix,expected_cache,expected_plane)) in cases.into_iter().enumerate(){
            let image=|color:[u8;4],size:[u32;2]|DecodedImage{width:size[0],height:size[1],rgba:color.repeat((size[0]*size[1])as usize)};
            let mut banks=ParticleBanks::default();
            banks.primary.insert((1,0),ParticleBank::new(vec![image(pc,ps)],pf,[0,0],true));
            banks.secondary.insert(0,ParticleBank::new(vec![image(sc,ss)],sf,[0,0],true));
            banks.mix.insert(0,mix);
            let mut f=[0;30];f[3]=1;f[14]=0x80;f[17]=10;f[18]=5;
            let firefly=Particle{kind:1,bank:0,f};
            let cache=firefly.image(0,&banks,true).expect("actual native mixed-format Firefly cache");
            if let Some(legacy)=match index{0=>Some(0x18af16bf74cec021u64),1=>Some(0x3fc983ee728d050f),_=>None}{
                assert_eq!(hash(&firefly.image(0,&banks,false).unwrap().rgba),legacy,"legacy mix remains unchanged");
            }
            let size=if mix==0{ps}else{[ps[0].max(ss[0]),ps[1].max(ss[1])]};
            assert_eq!([cache.width,cache.height],size);
            let mut world=ParticleWorld::default();world.focal=80;world.center=[8,6];
            world.particles.push(Some(firefly));
            let plane=world.raster(16,12,&[0x7fffff],&banks,false,true).pop().unwrap();
            let (cache_hash,plane_hash)=(hash(&cache.rgba),hash(&plane.rgba));
            if (cache_hash,plane_hash)!=(expected_cache,expected_plane){failures.push((index,cache_hash==expected_cache,plane_hash==expected_plane));}
            if std::env::var_os("URG_TEST_GENERATED_FIREFLY_MIXED_CACHE").is_some(){
                let hex=|b:&[u8]|b.iter().map(|x|format!("{x:02x}")).collect::<String>();
                eprintln!("FIREFLY_MIXED {}",serde_json::json!({"index":index,"cache":hex(&cache.rgba),"plane":hex(&plane.rgba)}));
            }
        }
        assert!(failures.is_empty(),"actual native mixed Firefly cache/retained plane mismatch: {failures:?}");
    }

}

#[cfg(test)]
mod current_native_mip_tests {
    use super::*;
    #[test]
    fn current_nonuniform_particle_bank_matches_native_mip_source() {
        let shapes=[[1u32,1u32],[1,8],[8,1],[3,7],[7,5],[8,6],[9,9],[15,13],[32,32],[33,31]];
        let expected=[
            0x57718a89e31392e1,0x57725389e314e86c,0xddb9a3c936a988d6,0x663ed935d3ee12e0,
            0x925a5f865c6cb044,0xef703f8fd998787c,0xa457dfae38d731b6,0xe2c4bd404f568c50,
            0xcfb7bb378b89ccdb,0x1ef00ea3af1fa999,0x8e4f6a4cb45ade3c,0x47884acee87f6c6e,
            0xeb24b0ab3c67dd02,0x4f3a858785b6d37c,0x3fdff86b5c46c9a5,0x7c0395a0b11d3b09,
            0x3ec26dc62fa5f59b,0x8c87420e7d640c29,0x6187de03f6b02641,0x846ea0949af0e862
        ];
        let mut failed=Vec::new();
        for (index,[w,h]) in shapes.into_iter().enumerate(){
            for fmt in [1,2]{
                let image=DecodedImage{width:w,height:h,rgba:(0..(w*h)as usize).flat_map(|i|[
                    ((i*29+index*17+3)%256)as u8,((i*63+index*11+101)%256)as u8,((i*83+index*23+57)%256)as u8,
                    if fmt==1{255}else{[0,1,2,127,128,253,254,255][(i+index)%8]}
                ]).collect()};
                if index==5{
                    let old=ParticleBank::new(vec![image.clone()],fmt,[0,0],false);
                    let hash=old.mips[16][0].as_ref().unwrap().rgba.iter().fold(0xcbf29ce484222325u64,|h,&b|(h^u64::from(b)).wrapping_mul(0x100000001b3));
                    assert_eq!(hash,if fmt==1{0x5b2aa9302126fdeb}else{0xd9e91b119f321d61});
                }
                let bank=ParticleBank::new(vec![image],fmt,[0,0],true);
                let mut hash=0xcbf29ce484222325u64;
                for shrink in 0..32{
                    let image=bank.mips[shrink][0].as_ref();
                    let scale=(32-shrink)as u32*2048;
                    let extent=[w.wrapping_mul(scale)>>16,h.wrapping_mul(scale)>>16];
                    assert_eq!(image.is_none(),extent.contains(&0));
                    if let Some(image)=image{
                        assert_eq!([image.width,image.height],extent);
                        hash=image.rgba.iter().fold(hash,|h,&b|(h^u64::from(b)).wrapping_mul(0x100000001b3));
                    }
                    if std::env::var_os("URG_TEST_GENERATED_PARTICLE_MIPS").is_some(){
                        let rgba=image.map(|im|im.rgba.iter().map(|b|format!("{b:02x}")).collect::<String>());
                        eprintln!("PARTICLE_MIP {}",serde_json::json!({"index":index,"fmt":fmt,"shrink":shrink,"rgba":rgba}));
                    }
                }
                if hash!=expected[index*2+(fmt-1)as usize]{failed.push((index,fmt));}
            }
        }
        assert!(failed.is_empty(),"actual particle mip bank mismatches: {failed:?}");
    }
}

#[cfg(test)]
mod current_internal_argb_particle_tests {
    use super::*;
    #[test]
    fn current_firefly_internal_native_argb_selector_full_planes() {
        // Actual retained source plane uses native per-particle fade
        // parameter and clipped pair/tail; distinct depth orders background
        // before cut-out. Expected full planes are independent native math.
        let cases=[
            (vec![(2,0,1,[100,200,50,1])],0x5e85f3eb8af7a175u64),
            (vec![(0x21,1,1,[100,200,50,1])],0x5e85f3eb8af7a175),
            (vec![(0x80,5,1,[80,90,100,2]),(7,255,256,[25,35,45,1])],0xbb8de4b8964692f0),
            (vec![(0x80,5,1,[80,90,100,2]),(0x25,1,256,[25,35,45,1])],0xbb8de4b8964692f0),
            (vec![(0xc1,1,2,[84,48,16,1])],0x1e2f921f8d7cfd99),
        ];
        let mut failures=Vec::new();
        for (case,(ops,expected)) in cases.into_iter().enumerate(){
            let mut world=ParticleWorld::default();world.focal=80;world.center=[8,6];
            let mut banks=ParticleBanks::default();
            for (i,(mode,age,fade,color)) in ops.into_iter().enumerate(){
                banks.primary.insert((1,i as i32),ParticleBank::new(vec![DecodedImage{width:3,height:1,rgba:color.repeat(3)}],2,[0,0],true));
                let mut f=[0;30];f[3]=1;f[6]=1-i as i32;f[14]=mode;f[17]=1000;f[18]=age;f[27]=fade;f[28]=1;
                world.particles.push(Some(Particle{kind:1,bank:i as i32,f}));
            }
            let legacy=world.raster(16,12,&[0x7fffff],&banks,false,false).pop().unwrap();
            if matches!(case,0|1|4){assert!(legacy.rgba.iter().all(|&b|b==0));}
            else{assert_eq!(&legacy.rgba[(6*16+7)*4..(6*16+10)*4],&[80,90,100,2,80,90,100,2,80,90,100,2]);}
            let plane=world.raster(16,12,&[0x7fffff],&banks,false,true).pop().unwrap();
            let hash=plane.rgba.iter().fold(0xcbf29ce484222325u64,|h,&b|(h^u64::from(b)).wrapping_mul(0x100000001b3));
            if hash!=expected{failures.push(case);}
        }
        assert!(failures.is_empty(),"actual current retained internal particle selector differences: {failures:?}");
    }
    #[test]
    fn current_firefly_internal_named_amd_alpha_full_planes() {
        let cases=[
            (vec![(0,5,1,[176,96,32,254])],0xf9670ab78c4de663u64),
            (vec![(1,1,2,[176,96,32,254])],0x0e139500982894c0),
            (vec![(0x20,1,2,[176,96,32,254])],0x0e139500982894c0),
            (vec![(0x80,5,1,[41,73,113,127]),(0,5,1,[191,127,63,1])],0x0bab5445c7a2a041),
            (vec![(0,5,1,[176,96,32,255])],0x7aa69656ab224968),
            (vec![(0,5,1,[176,96,32,0])],0x9fa9e040e0eedf25),
        ];
        let mut failures=Vec::new();
        for (case,(ops,expected)) in cases.into_iter().enumerate(){
            let mut world=ParticleWorld::default();world.focal=80;world.center=[8,6];
            let mut banks=ParticleBanks::default();
            for (i,(mode,age,fade,color)) in ops.into_iter().enumerate(){
                banks.primary.insert((1,i as i32),ParticleBank::new(vec![DecodedImage{width:3,height:1,rgba:color.repeat(3)}],2,[0,0],true));
                let mut f=[0;30];f[3]=1;f[6]=1-i as i32;f[14]=mode;f[17]=1000;f[18]=age;f[27]=fade;f[28]=1;
                world.particles.push(Some(Particle{kind:1,bank:i as i32,f}));
            }
            let plane=world.raster(16,12,&[0x7fffff],&banks,false,true).pop().unwrap();
            let hash=plane.rgba.iter().fold(0xcbf29ce484222325u64,|h,&b|(h^u64::from(b)).wrapping_mul(0x100000001b3));
            if hash!=expected{failures.push((case,hash));}
        }
        assert!(failures.is_empty(),"actual current retained Firefly paired alpha mismatch: {failures:?}");
    }

}
