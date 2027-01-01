//! Graph90:C8 (sub_404FE0 -> sub_40FA40): place a bitmap's corners in 3D,
//! rotate and project them, rasterize the quad with perspective-correct
//! texture coordinates (sub_40EB10) and sample the source bilinearly into the
//! destination (sub_40FC60, sub_410110, sub_4104F0).
//!
//! The target samples with SSE: `rcpps` plus one Newton step for 1/w and
//! 15-bit fractions for the bilinear weights. `rcpps` differs between CPU
//! vendors. The older portable path still uses f32 division; the strict
//! BGI 1.656.2 display path has an explicitly identified AMD Q12
//! reciprocal reference (not a claim of identical Intel/AMD output).
//! Its scanline receipt is coefficients only, never a prerendered frame.

use crate::image::DecodedImage;

const FIXED: f64 = 1.0 / 65536.0;
/// Angles are 16.16 degrees: pi / (180 << 16).
const ANGLE: f64 = std::f64::consts::PI / 11_796_480.0;
const SNAP: f64 = 1.0 / 1024.0;

/// Graph90:C8 operands after the destination and source handles, in the
/// order the script pushes them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PerspectiveBlit {
    pub dest_x: i32,
    pub dest_y: i32,
    pub anchor_x: i32,
    pub anchor_y: i32,
    pub scale_x: i32,
    pub scale_y: i32,
    pub translate_x: i32,
    pub translate_y: i32,
    pub translate_z: i32,
    pub pitch: i32,
    pub heading: i32,
    pub bank: i32,
    pub order: i32,
    pub distance: i32,
    pub mode: i32,
    pub parameter: i32,
}

/// One projected corner: x, y, w and the source u, v premultiplied by w.
type Corner = [f32; 5];

/// sub_40F700: the source corners (0,0), (0,h-1), (w-1,h-1), (w-1,0) around
/// the scaled anchor, rotated in the selected axis order and projected.
pub(crate) fn project_corners(width: u32, height: u32, blit: &PerspectiveBlit) -> [Corner; 4] {
    project_corners_impl(width,height,blit,false)
}

/// BGI 1.656.2's source-qualified projection callback retains its
/// f64 projection factor through both weighted texture-coordinate
/// products. The older portable route is intentionally unchanged.
pub(crate) fn project_corners_bgi16562(width:u32,height:u32,blit:&PerspectiveBlit)->[Corner;4]{
    project_corners_impl(width,height,blit,true)
}

fn project_corners_impl(width:u32,height:u32,blit:&PerspectiveBlit,bgi16562:bool)->[Corner;4]{
    let scale_x = blit.scale_x as u32 as f64 * FIXED;
    let scale_y = blit.scale_y as u32 as f64 * FIXED;
    let left = blit.anchor_x as f64 * FIXED * scale_x;
    let top = blit.anchor_y as f64 * FIXED * scale_y;
    let right = scale_x * width.wrapping_sub(1) as f64 - left;
    let bottom = scale_y * height.wrapping_sub(1) as f64 - top;
    let (last_u, last_v) = (width.wrapping_sub(1) as f32, height.wrapping_sub(1) as f32);
    let mut corners = [
        [-left as f32, -top as f32, 0.0, 0.0, 0.0],
        [-left as f32, bottom as f32, 0.0, 0.0, last_v],
        [right as f32, bottom as f32, 0.0, last_u, last_v],
        [right as f32, -top as f32, 0.0, last_u, 0.0],
    ];
    let order = ["phb", "pbh", "hpb", "hbp", "bph", "bhp"][(blit.order as u32 % 6) as usize];
    let angle=|v:i32|if bgi16562{f64::from(v)*std::f64::consts::PI/11_796_480.0}else{f64::from(v)*ANGLE};
    let pitch=angle(blit.pitch.wrapping_neg());
    let heading=angle(blit.heading);
    let bank=angle(blit.bank.wrapping_neg());
    let trig=|v:f64|if bgi16562{(libm::sin(v),libm::cos(v))}else{v.sin_cos()};
    let (translate_x, translate_y, translate_z) = (
        blit.translate_x as f64 * FIXED,
        blit.translate_y as f64 * FIXED,
        blit.translate_z as f64 * FIXED,
    );
    let (dest_x, dest_y) = (blit.dest_x as f64 * FIXED, blit.dest_y as f64 * FIXED);
    for corner in &mut corners {
        let (mut x, mut y, mut z) = (corner[0] as f64, corner[1] as f64, corner[2] as f64);
        for axis in order.bytes() {
            match axis {
                b'b' => {
                    let (sin, cos) = trig(bank);
                    (x, y) = (cos * x - sin * y, x * sin + y * cos);
                }
                b'h' => {
                    let (sin, cos) = trig(heading);
                    (z, x) = (cos * z - sin * x, z * sin + x * cos);
                }
                _ => {
                    let (sin, cos) = trig(pitch);
                    (y, z) = (cos * y - sin * z, y * sin + z * cos);
                }
            }
        }
        let depth = translate_z + z;
        let w = if depth == 0.0 || blit.distance == 0 {
            1.0
        } else {
            let distance = blit.distance as f64;
            if depth <= 0.0 {
                (distance - depth) / distance
            } else {
                distance / (depth + distance)
            }
        };
        corner[0] = ((translate_x + x) * w + dest_x) as f32;
        corner[1] = ((translate_y + y) * w + dest_y) as f32;
        corner[2] = w as f32;
        if bgi16562{
            corner[3]=(f64::from(corner[3])*w) as f32;
            corner[4]=(f64::from(corner[4])*w) as f32;
        }else{
            corner[3]*=w as f32;
            corner[4]*=w as f32;
        }
    }
    corners
}

/// One scanline: the covered pixel columns and w, u*w, v*w at `left` with
/// their per-pixel steps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Span {
    pub left: i32,
    pub right: i32,
    pub values: [f32; 3],
    pub steps: [f32; 3],
}

impl Span {
    /// sub_40EB10 writes a NaN/-0.0 pair for an empty row, which every pixel
    /// loop rejects as left > right.
    const EMPTY: Span = Span {
        left: 0x7FC0_0000,
        right: i32::MIN,
        values: [0.0; 3],
        steps: [0.0; 3],
    };
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Spans {
    pub start: i32,
    pub rows: Vec<Span>,
}

/// sub_4010B0: snap to an integer within 1/1024.
fn snap(value: f64) -> f64 {
    let floor = value.floor();
    if 1.0 - SNAP <= value - floor {
        value.ceil()
    } else if SNAP < value - floor {
        value
    } else {
        floor
    }
}

/// 40EB10's snapped, inclusive raster bounds.
pub(crate) fn bounds(corners:&[Corner;4])->[i32;4] {
    let axis=|axis,minimum| {let values=corners.iter().map(|c|snap(c[axis] as f64));if minimum {values.fold(f64::INFINITY,f64::min).floor() as i32}else{values.fold(f64::NEG_INFINITY,f64::max).ceil() as i32}};
    [axis(0,true),axis(1,true),axis(0,false),axis(1,false)]
}

/// One side of the quad as sub_40EB10 walks it: the current edge's end
/// vertex and x, w, u*w, v*w at the top of the current row with their
/// per-row steps.
#[derive(Clone, Copy)]
struct EdgeWalk {
    end: usize,
    step: isize,
    values: [f64; 4],
    slopes: [f64; 4],
}

impl EdgeWalk {
    fn advance(&mut self,corners:&[Corner;4],row:i32,first_row:bool,last_row:i32,bgi16562:bool)->bool {
        let row_bottom = (row + 1) as f64;
        if corners[self.end][1] as f64 >= row_bottom || row >= last_row {
            return true;
        }
        let end_y = corners[self.end][1] as f64;
        if !first_row {
            let dy = end_y - row as f64;
            for (value, slope) in self.values.iter_mut().zip(self.slopes) {
                *value += dy * slope;
            }
        }
        let mut start;
        let mut taken = false;
        let mut turns=0;
        loop {
            turns+=1;
            if bgi16562&&turns>4{return false;}
            if taken {
                self.values = vertex_values(&corners[self.end]);
            }
            start = self.end;
            self.end = (self.end as isize + self.step).rem_euclid(4) as usize;
            let next_y = corners[self.end][1] as f64;
            if next_y < end_y || next_y >= row_bottom {
                break;
            }
            taken = true;
        }
        let (from, to) = (&corners[start], &corners[self.end]);
        let dy=if bgi16562{f64::from(to[1]-from[1])}else{f64::from(to[1])-f64::from(from[1])};
        let from_values = vertex_values(from);
        let to_values = vertex_values(to);
        for index in 0..4 {
            let delta=if bgi16562{f64::from(to_values[index] as f32-from_values[index] as f32)}else{to_values[index]-from_values[index]};
            self.slopes[index]=delta/dy;
        }
        let offset = row_bottom - from[1] as f64 - 1.0;
        for (value, slope) in self.values.iter_mut().zip(self.slopes) {
            *value += offset * slope;
        }
        true
    }

    fn next_row(&mut self) {
        for (value, slope) in self.values.iter_mut().zip(self.slopes) {
            *value += slope;
        }
    }
}

fn vertex_values(corner: &Corner) -> [f64; 4] {
    [
        corner[0] as f64,
        corner[2] as f64,
        corner[3] as f64,
        corner[4] as f64,
    ]
}

/// sub_40EB10: scanline spans of the projected quad for rows below `height`.
/// None when the quad has no height or width.
pub(crate) fn rasterize(corners: &[Corner; 4], height: i32) -> Option<Spans> {
    rasterize_impl(corners,height,false).expect("portable rasterizer has no new native qualification")
}

/// Native 1.656.2 scan conversion uses f32 edge differences before f64
/// slope division. A nondegenerate quad wholly within one raster row
/// does not reach a bounded native edge-walk return; reject that case.
pub(crate) fn rasterize_bgi16562(corners:&[Corner;4],height:i32)->Result<Option<Spans>,&'static str>{
    if !(1..=8192).contains(&height)||corners.iter().flatten().any(|v|!v.is_finite()){
        return Err("unqualified perspective span bounds");
    }
    rasterize_impl(corners,height,true)
}

fn rasterize_impl(corners:&[Corner;4],height:i32,bgi16562:bool)->Result<Option<Spans>,&'static str>{
    let snapped = |index: usize, axis: usize| snap(corners[index][axis] as f64);
    let (mut top, mut min_y, mut max_y) = (0, snapped(0, 1), snapped(0, 1));
    let (mut min_x, mut max_x) = (snapped(0, 0), snapped(0, 0));
    for index in 1..4 {
        let (x, y) = (snapped(index, 0), snapped(index, 1));
        if y < min_y {
            top = index;
            min_y = y;
        }
        max_y = max_y.max(y);
        min_x = min_x.min(x);
        max_x = max_x.max(x);
    }
    if max_y == min_y || min_x == max_x {
        return Ok(None);
    }
    let top_row = min_y.floor() as i32;
    if bgi16562&&max_y<f64::from(top_row)+1.0{return Err("unqualified native single-row perspective edge walk");}
    let last_row = max_y.ceil() as i32;
    if last_row < 0 {
        return Ok(None);
    }
    let (min_column, max_column) = (min_x.floor() as i32, max_x.ceil() as i32);
    let start = top_row.max(0);
    let end = last_row.min(height - 1);
    let mut rows = Vec::with_capacity((end - start + 1).max(0) as usize);

    let origin = vertex_values(&corners[top]);
    let mut first = EdgeWalk {
        end: top,
        step: 1,
        values: origin,
        slopes: [0.0; 4],
    };
    let mut second = EdgeWalk {
        end: top,
        step: -1,
        ..first
    };
    let (mut previous_left, mut previous_right) = (i32::MAX, i32::MIN);
    let mut gradient = [0.0f64; 3];
    let mut row = start;
    while row <= last_row && row < height {
        let first_row = row == top_row;
        if !first.advance(corners,row,first_row,last_row,bgi16562)||!second.advance(corners,row,first_row,last_row,bgi16562){
            return Err("unqualified native perspective edge cycle");
        }

        let (mut left_x, mut left_values) = (
            first.values[0],
            [first.values[1], first.values[2], first.values[3]],
        );
        let (mut right_x, mut right_values) = (
            second.values[0],
            [second.values[1], second.values[2], second.values[3]],
        );
        if first_row && right_x == left_x {
            // A single top vertex: take the gradient one row lower.
            let next_left = left_x + first.slopes[0];
            let next_right = right_x + second.slopes[0];
            let width = next_right - next_left;
            if width != 0.0 {
                let mut next_gradient = [0.0; 3];
                for index in 0..3 {
                    next_gradient[index] = (second.values[index + 1] + second.slopes[index + 1]
                        - (first.values[index + 1] + first.slopes[index + 1]))
                        / width;
                }
                for index in 0..3 {
                    left_values[index] =
                        next_gradient[index] * first.slopes[0] + first.values[index + 1];
                    right_values[index] =
                        next_gradient[index] * second.slopes[0] + second.values[index + 1];
                }
                (left_x, right_x) = (next_left, next_right);
            }
        }
        if right_x < left_x {
            std::mem::swap(&mut left_x, &mut right_x);
            std::mem::swap(&mut left_values, &mut right_values);
        }
        let width = right_x - left_x;
        if width <= 0.0 {
            rows.push(if bgi16562{Span{left:i32::MAX,..Span::EMPTY}}else{Span::EMPTY});
        } else {
            if first_row || width >= 2.0 {
                for index in 0..3 {
                    gradient[index] = (right_values[index] - left_values[index]) / width;
                }
            }
            let left_snapped = snap(left_x);
            let left_column = left_snapped.floor() as i32;
            let right_column = snap(right_x).ceil() as i32;
            let (mut next_left_column, mut next_right_column) = (left_column, right_column);
            if row < last_row {
                let mut next_left = first.values[0] + first.slopes[0];
                let mut next_right = second.values[0] + second.slopes[0];
                if next_right < next_left {
                    std::mem::swap(&mut next_left, &mut next_right);
                }
                if next_right - next_left > 0.0 {
                    next_left_column = snap(next_left).floor() as i32;
                    next_right_column = snap(next_right).ceil() as i32;
                }
            }
            let left = previous_left
                .min(left_column)
                .min(next_left_column)
                .max(min_column);
            let right = previous_right
                .max(right_column)
                .max(next_right_column)
                .min(max_column);
            previous_left = left_column;
            previous_right = right_column;
            let offset = left_snapped - left as f64;
            let mut values = [0.0f32; 3];
            let mut steps = [0.0f32; 3];
            for index in 0..3 {
                values[index] = (left_values[index] - offset * gradient[index]) as f32;
                steps[index] = gradient[index] as f32;
            }
            rows.push(Span {
                left,
                right,
                values,
                steps,
            });
        }
        first.next_row();
        second.next_row();
        row += 1;
    }
    Ok(Some(Spans { start, rows }))
}

/// Hardware-reference table. All 8,388,608 normalized input mantissas
/// were measured with RCPPS on AMD EPYC 9V45. The estimate is constant
/// over each top-12-mantissa-bit bucket. This is numeric calibration,
/// not engine-binary data. Other CPU profiles remain unqualified.
const AMD_RCP_Q12: &[u16;4096] = &include!("perspective_rcp_amd_q12.rs");
pub(crate) const NATIVE_RCP_TEXTURE: &str = "runtime:perspective-rcp-amd-q12";
fn reciprocal_word(i:usize)->u32{
    0x3f00_0000|(u32::from(AMD_RCP_Q12[i])<<11)
}
pub(crate) fn native_reciprocal_texture()->DecodedImage{
    DecodedImage{width:4096,height:1,rgba:(0..4096).flat_map(|i|reciprocal_word(i).to_le_bytes()).collect()}
}
/// Same measured raw RCPPS words also feed the straight ARGB2 Q7 cache.
/// Do not accept a differently shaped/replaced table under the shared key.
pub(crate) fn native_reciprocal_texture_matches(image:&DecodedImage)->bool{
    image.width==4096&&image.height==1&&image.rgba.len()==4096*4
        &&image.rgba.as_chunks::<4>().0.iter().enumerate().all(|(i,word)|u32::from_le_bytes(*word)==reciprocal_word(i))
}
/// BGI1.656.2 straight-ARGB cache uses the raw AMD reference RCPPS,
/// then binary32 multiplication and CVTT truncation, *not* Newton.
/// The same exact coefficient can be computed without floating-point
/// controls: wp*128 and total fit exact binary32, raw reciprocal has a
/// 13-bit significand, and wp*significand fits 29 bits. Round its
/// product numerator to 24 significant bits, tie-to-even, before
/// shifting out the binary fraction. This also maps the native zero
/// total's CVTT integer-indefinite low word to zero.
fn native_argb_dual_q7_coefficient(wp:u32,total:u32)->u32{
    if wp==0||total==0{return 0;}
    debug_assert!(wp<=total&&total<=65280);
    let n=total.ilog2();
    let bucket=(((total<<(23-n))&0x007f_ffff)>>11) as usize;
    let numerator=wp*(4096+u32::from(AMD_RCP_Q12[bucket]));
    let drop=numerator.ilog2().saturating_sub(23);
    let rounded=if drop==0{numerator}else{
        let q=numerator>>drop;
        let remainder=numerator&((1<<drop)-1);
        let half=1<<(drop-1);
        (q+u32::from(remainder>half||(remainder==half&&q&1!=0)))<<drop
    };
    rounded>>(6+n)
}
/// Named reference cache pixel, independent of RGB component ordering.
/// This is not the direct Mode1 ARGB-over-RGBX presentation kernel.
pub(crate) fn native_argb_dual_cache_pixel(primary:[u8;4],secondary:[u8;4],mix:u16)->Option<[u8;4]>{
    if mix>256{return None;}
    let wp=u32::from(256-mix)*u32::from(primary[3]);
    let total=wp+u32::from(mix)*u32::from(secondary[3]);
    let q=native_argb_dual_q7_coefficient(wp,total) as i32;
    debug_assert!((0..=128).contains(&q));
    let mut result=[0;4];
    for i in 0..3{
        let p=i32::from(primary[i]);let s=i32::from(secondary[i]);
        result[i]=(s+(((p-s)*q)>>7)).clamp(0,255) as u8;
    }
    result[3]=(total>>8) as u8;
    Some(result)
}
#[cfg(all(test,target_arch="x86_64"))]
#[test]
#[ignore="Named physical AMD EPYC9V45 RCPPS reference witness, default MXCSR"]
fn native_argb_dual_integer_q7_matches_named_physical_sse_exhaustive(){
    use std::arch::x86_64::*;
    let mut cases=0u64;let mut zero=0u64;let mut rational_diff=0u64;
    for pa in 0..=255u32{for sa in 0..=255u32{for base in (0..=256u32).step_by(4){
        let t=std::array::from_fn::<_,4,_>(|i|(base+i as u32).min(256));
        let wp=t.map(|m|((256-m)*pa) as i32);
        let total=std::array::from_fn::<_,4,_>(|i|wp[i]+(t[i]*sa) as i32);
        let q=unsafe{
            let w=_mm_loadu_si128(wp.as_ptr().cast());let sum=_mm_loadu_si128(total.as_ptr().cast());
            let v=_mm_cvttps_epi32(_mm_mul_ps(_mm_cvtepi32_ps(_mm_slli_epi32::<7>(w)),_mm_rcp_ps(_mm_cvtepi32_ps(sum))));
            let mut q=[0i32;4];_mm_storeu_si128(q.as_mut_ptr().cast(),v);q
        };
        for i in 0..4{
            if base+i as u32>256{break;}
            let expected=(q[i]&65535) as u32;
            if total[i]==0{assert_eq!(q[i],i32::MIN);zero+=1;}
            assert_eq!(native_argb_dual_q7_coefficient(wp[i] as u32,total[i] as u32),expected);
            // Signed channel arithmetic and alpha cover both extreme directions.
            let pixel=native_argb_dual_cache_pixel([255,0,128,pa as u8],[0,255,0,sa as u8],t[i] as u16).unwrap();
            let expected_q=expected as i32;
            assert_eq!(pixel,[((255*expected_q)>>7) as u8,(255+((-255*expected_q)>>7)) as u8,
                expected as u8,(total[i]>>8) as u8]);
            if total[i]!=0{rational_diff+=u64::from(expected!=((wp[i]<<7)/total[i]) as u32);}
            cases+=1;
        }
    }}}
    assert_eq!((cases,zero,rational_diff),(16_842_752,767,219_021));
    eprintln!("ARGB_Q7_AMD_PHYSICAL_EXACT cases={cases} zero_indefinite={zero} rational_diff={rational_diff}");
}
/// Raw named-AMD RCPPS for the already-qualified positive-normal
/// perspective interval and the retained ARGB2 alpha-pair total. Zero
/// input produces positive infinity, as on the named native SSE profile.
/// The raw alpha-pair branch does not apply perspective's Newton step.
pub(crate) fn native_raw_reciprocal(value:f32)->f32{
    if value==0.0{return f32::INFINITY;}
    let bits=value.to_bits();
    let exponent=(bits>>23)&255;
    debug_assert!((1..=252).contains(&exponent)&&bits>>31==0);
    let mantissa=reciprocal_word(((bits&0x7f_ffff)>>11) as usize)&0x7f_ffff;
    f32::from_bits(((253-exponent)<<23)|mantissa)
}
fn native_inverse(value:f32)->f32{
    let bits=value.to_bits();
    debug_assert!((1..=252).contains(&((bits>>23)&255))&&bits>>31==0);
    let r=native_raw_reciprocal(value);
    let squared=r*r;
    let correction=squared*value;
    (r+r)-correction
}
pub(crate) fn native_fixed_coordinates(values:[f32;3])->[i32;2]{
    let inv=native_inverse(values[0]);
    [to_fixed((inv*values[1])*65536.0),to_fixed((inv*values[2])*65536.0)]
}

/// One immutable, bounded scanline coefficient packet. Row zero carries
/// the first raw span's increments; subsequent rows contain inclusive
/// left/right, three values and three row-local increments. Each u32 is
/// transported losslessly as little-endian RGBA8 bytes.
pub(crate) fn native_row_texture(spans:Option<&Spans>,extent:[u32;2])->Result<DecodedImage,&'static str>{
    let [width,height]=extent;
    if !(1..=8192).contains(&width)||!(1..=8191).contains(&height)||u64::from(width)*u64::from(height)>16*1024*1024{
        return Err("unqualified native perspective extent");
    }
    let mut words=vec![0u32;8*(height as usize+1)];
    for row in words[8..].chunks_exact_mut(8){row[0]=i32::MAX as u32;row[1]=i32::MIN as u32;}
    if let Some(spans)=spans{
        if spans.start<0||spans.start as usize+spans.rows.len()>height as usize{return Err("invalid native perspective row range");}
        if let Some(first)=spans.rows.first(){
            if first.steps.iter().any(|v|!v.is_finite()){return Err("nonfinite native perspective increments");}
            for (word,step) in words.iter_mut().zip(first.steps){*word=step.to_bits();}
            for (y,row) in spans.rows.iter().enumerate(){
                let at=(1+spans.start as usize+y)*8;
                if row.steps.iter().any(|v|!v.is_finite()){return Err("invalid native perspective raw row steps");}
                for (i,v) in row.steps.iter().enumerate(){words[at+5+i]=v.to_bits();}
                if row.left>row.right||row.left>=width as i32||row.right<0{continue;}
                if row.left < -8192||row.right>16384||row.steps.iter().chain(&row.values).any(|v|!v.is_finite()){
                    return Err("invalid native perspective row coefficients");
                }
                words[at]=row.left as u32;words[at+1]=row.right as u32;
                for (i,v) in row.values.iter().chain(&row.steps).enumerate(){words[at+2+i]=v.to_bits();}
            }
        }
    }
    Ok(DecodedImage{width:8,height:height+1,rgba:words.into_iter().flat_map(u32::to_le_bytes).collect()})
}

/// The direct projector uses row-local increments, whereas the temporary
/// replace callback uses the first raw span remaining after top clipping.
pub(crate) fn native_clip_qualified(spans:Option<&Spans>,crop:[u32;4],direct:bool)->bool{
    let [cx,cy,w,h]=crop.map(|v|v as i32);
    let Some(spans)=spans else{return true;};
    let first=(cy-spans.start).max(0) as usize;
    let Some(initial)=spans.rows.get(first) else{return true;};
    for (index,row) in spans.rows.iter().enumerate().skip(first){
        let y=spans.start+index as i32;
        if y>=cy+h{break;}
        let l=row.left.saturating_sub(cx);let r=row.right.saturating_sub(cx);
        if l>r||l>=w||r<0{continue;}
        let mut value=row.values;
        if l<1{for (i,v) in value.iter_mut().enumerate(){*v-=row.steps[i]*l as f32;}}
        let delta=if direct{row.steps}else{initial.steps};
        let count=(r.min(w-1)-l.max(0)+1) as f64;
        let interval=|i:usize|{
            let start=f64::from(value[i]);let step=f64::from(delta[i]);let end=start+count*step;
            let error=(start.abs()+count*step.abs()+1.0)*(count+1.0)*f64::from(f32::EPSILON);
            (start.min(end)-error,start.max(end)+error)
        };
        let (min,max)=interval(0);
        if !min.is_finite()||min<2f64.powi(-24)||max>2f64.powi(24)
            ||(1..=2).any(|i|{let (a,b)=interval(i);!a.is_finite()||!b.is_finite()||a.abs().max(b.abs())/min>32000.0}){return false;}
    }
    true
}

/// Only actual script bitmap capture materializes the exact sampled
/// descriptor on CPU. Direct RGB1 marks whether any source tap was
/// valid, while temporary replace retains the native same-format bytes.
pub(crate) fn native_projected_capture(source:&DecodedImage,region:[u32;4],source_format:i32,crop:[u32;4],direct:bool,
    spans:Option<&Spans>,deformation:Option<([u32;2],&DecodedImage)>,source_mix:Option<(u16,&DecodedImage,super::native_projected_source::HostProjectedDualProfile)>)->Option<DecodedImage>{
    if !native_clip_qualified(spans,crop,direct){return None;}
    let [cx,cy,w,h]=crop;let [sx,sy,sw,sh]=region;
    let mut result=DecodedImage{width:w,height:h,rgba:vec![0;w as usize*h as usize*4]};
    let Some(spans)=spans else{return Some(result);};
    let first=(cy as i32-spans.start).max(0) as usize;
    let Some(initial)=spans.rows.get(first) else{return Some(result);};
    let raw_fetch=|x:i32,y:i32|{
        if x<0||y<0||x>=sw as i32||y>=sh as i32{return [0;4];}
        let i=((sy as usize+y as usize)*source.width as usize+sx as usize+x as usize)*4;
        let primary:[u8;4]=source.rgba[i..i+4].try_into().unwrap();
        let pixel=if let Some((mix,secondary,profile))=source_mix{
            let second:[u8;4]=secondary.rgba[i..i+4].try_into().unwrap();
            profile.mix_pixel(primary,second,mix).expect("qualified native perspective dual pixel")
        }else{primary};
        pixel.map(i32::from)
    };
    let fetch=|x:i32,y:i32|{
        let [vw,vh]=deformation.map_or([sw,sh],|(extent,_)|extent);
        if x<0||y<0||x>=vw as i32||y>=vh as i32{return [0;4];}
        let p=if let Some((_,table))=deformation{
            let at=y as usize*4;let offset=i32::from_le_bytes(table.rgba[at..at+4].try_into().unwrap());
            let left=x+(offset>>16);let fraction=(offset>>12)&15;
            let a=raw_fetch(left,y);let b=raw_fetch(left+1,y);
            std::array::from_fn(|c|a[c]+(((b[c]-a[c])*fraction)>>4))
        }else{raw_fetch(x,y)};
        p
    };
    let [vw,vh]=deformation.map_or([sw,sh],|(extent,_)|extent);
    for (row,span) in spans.rows.iter().enumerate().skip(first){
        let y=spans.start+row as i32-cy as i32;
        let left=span.left.saturating_sub(cx as i32);let right=span.right.saturating_sub(cx as i32);
        if y<0||y>=h as i32||left>right||left>=w as i32||right<0{continue;}
        let mut values=span.values;
        if left<1{for (i,v) in values.iter_mut().enumerate(){*v-=span.steps[i]*left as f32;}}
        let delta=if direct{span.steps}else{initial.steps};
        for x in left.max(0)..=right.min(w as i32-1){
            let [u,v]=native_fixed_coordinates(values);
            let (ix,iy)=(u>>16,v>>16);let (fx,fy)=((u&65535)>>1,(v&65535)>>1);
            let top=lerp(fetch(ix,iy),fetch(ix+1,iy),fx);
            let bottom=lerp(fetch(ix,iy+1),fetch(ix+1,iy+1),fx);
            let at=(y as usize*w as usize+x as usize)*4;
            let mut pixel=pack(lerp(top,bottom,fy));
            if direct&&source_format==1{
                pixel[3]=if ix>=-1&&ix<vw as i32&&iy>=-1&&iy<vh as i32{255}else{0};
            }
            result.rgba[at..at+4].copy_from_slice(&pixel);
            for (i,value) in values.iter_mut().enumerate(){*value+=delta[i];}
        }
    }
    Some(result)
}

/// Bitmap in the target's 32-bit layout with its registry format (1 opaque,
/// 2 alpha).
pub(crate) struct Surface<'a> {
    pub image: &'a DecodedImage,
    pub format: i32,
}

fn texel(image: &DecodedImage, x: i32, y: i32) -> Option<[i32; 4]> {
    (x >= 0 && y >= 0 && x < image.width as i32 && y < image.height as i32).then(|| {
        let offset = (y as usize * image.width as usize + x as usize) * 4;
        let pixel = &image.rgba[offset..offset + 4];
        [pixel[0], pixel[1], pixel[2], pixel[3]].map(i32::from)
    })
}

/// `a + mulhi((b - a) << 1, fraction)` on four 16-bit lanes.
fn lerp(a: [i32; 4], b: [i32; 4], fraction: i32) -> [i32; 4] {
    std::array::from_fn(|lane| {
        a[lane] + ((((b[lane] - a[lane]) << 1) as i16 as i32 * fraction) >> 16)
    })
}

/// cvtps2dq in the default round-to-nearest mode.
fn to_fixed(value: f32) -> i32 {
    let rounded = value.round_ties_even();
    if rounded >= -2_147_483_648.0 && rounded < 2_147_483_648.0 {
        rounded as i32
    } else {
        i32::MIN
    }
}

struct Sample {
    /// The two source rows, or None where the row is out of range.
    rows: [[i32; 4]; 2],
    vertical: i32,
    /// sub_410110 writes only after it read at least one texel.
    any_texel: bool,
}

fn sample(source: &DecodedImage, values: [f32; 3]) -> Sample {
    let inverse = 1.0 / values[0];
    let u = to_fixed(inverse * values[1] * 65536.0);
    let v = to_fixed(inverse * values[2] * 65536.0);
    let (x, y) = (u >> 16, v >> 16);
    let horizontal = (u & 0xFFFF) >> 1;
    let vertical = (v & 0xFFFF) >> 1;
    let mut any_texel = false;
    let mut row = |y: i32| {
        if y >= source.height as i32 {
            return [0; 4];
        }
        let left = texel(source, x, y);
        let right = texel(source, x + 1, y);
        any_texel |= left.is_some() || right.is_some();
        lerp(left.unwrap_or([0; 4]), right.unwrap_or([0; 4]), horizontal)
    };
    let rows = [row(y), row(y + 1)];
    Sample {
        rows,
        vertical,
        any_texel,
    }
}

fn pack(lanes: [i32; 4]) -> [u8; 4] {
    lanes.map(|lane| lane.clamp(0, 255) as u8)
}

/// sub_40FB20 for one destination: mode 0 replaces the destination with the
/// projected source (matching formats 1 or 2); mode 1 blends into a format-1
/// destination, by `parameter`/256 for an opaque source or by source alpha
/// scaled by (256 - parameter) for an alpha source. Returns whether the
/// destination changed.
pub(crate) fn draw(
    destination: &mut DecodedImage,
    destination_format: i32,
    source: &Surface<'_>,
    spans: Option<&Spans>,
    blit: &PerspectiveBlit,
) -> bool {
    let Some(spans) = spans else {
        // sub_40FA40 clears the whole destination in mode 0 when the quad is
        // degenerate, whatever the formats.
        if blit.mode == 0 {
            destination.rgba.fill(0);
            return true;
        }
        return false;
    };
    let kernel = match (blit.mode, destination_format, source.format) {
        (0, 1, 1) | (0, 2, 2) => Kernel::Replace,
        (1, 1, 1) => Kernel::Constant,
        (1, 1, 2) => Kernel::SourceAlpha,
        _ => return false,
    };
    let width = destination.width as i32;
    let height = destination.height as i32;
    let row_bytes = destination.width as usize * 4;
    let clear_rows = |destination: &mut DecodedImage, from: i32, to: i32| {
        let (from, to) = (from.clamp(0, height) as usize, to.clamp(0, height) as usize);
        if from < to {
            destination.rgba[from * row_bytes..to * row_bytes].fill(0);
        }
    };
    let first = spans.start.max(0);
    let end = if spans.rows.is_empty() {
        0
    } else {
        (spans.start + spans.rows.len() as i32).min(height)
    };
    if kernel == Kernel::Replace && spans.start >= 1 {
        clear_rows(destination, 0, spans.start);
    }
    for y in first..end {
        let span = spans.rows[(y - spans.start) as usize];
        let row = y as usize * row_bytes;
        if span.left > span.right || span.left >= width || span.right < 0 {
            if kernel == Kernel::Replace {
                destination.rgba[row..row + row_bytes].fill(0);
            }
            continue;
        }
        let (start, mut values) = if span.left < 1 {
            let left = span.left as f32;
            (
                0,
                std::array::from_fn(|index| span.values[index] - span.steps[index] * left),
            )
        } else {
            (span.left, span.values)
        };
        if kernel == Kernel::Replace {
            destination.rgba[row..row + start as usize * 4].fill(0);
        }
        let stop = if span.right >= width {
            width
        } else {
            span.right + 1
        };
        for x in start..stop {
            let offset = row + x as usize * 4;
            let sample = sample(source.image, values);
            let pixel = &mut destination.rgba[offset..offset + 4];
            match kernel {
                Kernel::Replace => {
                    let [top, bottom] = sample.rows;
                    let value = if top.iter().chain(&bottom).any(|lane| *lane != 0) {
                        pack(lerp(top, bottom, sample.vertical))
                    } else {
                        [0; 4]
                    };
                    pixel.copy_from_slice(&value);
                }
                Kernel::Constant if sample.any_texel => {
                    let color = lerp(sample.rows[0], sample.rows[1], sample.vertical);
                    let weight = (blit.parameter.wrapping_mul(16)) as i16 as i32;
                    let blended: [i32; 4] = std::array::from_fn(|lane| {
                        let difference =
                            ((i32::from(pixel[lane]) - color[lane]) << 4) as i16 as i32;
                        color[lane] + ((difference * weight) >> 16)
                    });
                    pixel.copy_from_slice(&pack(blended));
                }
                Kernel::SourceAlpha if sample.rows[0][3] | sample.rows[1][3] != 0 => {
                    let color = lerp(sample.rows[0], sample.rows[1], sample.vertical);
                    let opacity = 256i32.wrapping_sub(blit.parameter) as i16 as u16;
                    let weight = ((color[3] as u16).wrapping_mul(opacity) >> 1) as i16 as i32;
                    let blended: [i32; 4] = std::array::from_fn(|lane| {
                        let current = i32::from(pixel[lane]);
                        let difference = ((color[lane] - current) << 1) as i16 as i32;
                        current + ((difference * weight) >> 16)
                    });
                    pixel.copy_from_slice(&pack(blended));
                }
                _ => {}
            }
            for index in 0..3 {
                values[index] += span.steps[index];
            }
        }
        if kernel == Kernel::Replace && stop < width {
            destination.rgba[row + stop as usize * 4..row + row_bytes].fill(0);
        }
    }
    if kernel == Kernel::Replace && end < height && first < height {
        clear_rows(destination, end, height);
    }
    true
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kernel {
    Replace,
    Constant,
    SourceAlpha,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_bgi16562_projection_float_lanes_match_synthetic_native_digest(){
        let mut state=16562u64;
        let mut pick=|n:u32|{state=state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);((state>>32) as u32%n) as i32};
        let mut hash=0xcbf29ce484222325u64;
        let mut span_hash=0xcbf29ce484222325u64;let mut counts=[0,0,0];
        let rot=[0,65536,45*65536,-90*65536,180*65536,270*65536,360*65536];
        let scale=[32768,65536,98304,131072];
        for _ in 0..800{
            let (w,h)=(2+pick(48),2+pick(36));
            let (dest_x,dest_y,anchor_x,anchor_y)=(pick(600000)-300000,pick(600000)-300000,pick(600000)-300000,pick(600000)-300000);
            let (scale_x,scale_y)=(scale[pick(4) as usize],scale[pick(4) as usize]);
            let (translate_x,translate_y,translate_z)=(pick(600000)-300000,pick(600000)-300000,pick(600000)-300000);
            let (pitch,heading,bank)=(rot[pick(7) as usize],rot[pick(7) as usize],rot[pick(7) as usize]);
            let order=pick(6);let distance=[0,100,300,1000][pick(4) as usize];
            let blit=PerspectiveBlit{dest_x,dest_y,anchor_x,anchor_y,scale_x,scale_y,translate_x,translate_y,translate_z,
                pitch,heading,bank,order,distance,mode:0,parameter:0};
            let mut corners=project_corners_bgi16562(w as u32,h as u32,&blit);
            for corner in corners{for v in corner{for byte in v.to_le_bytes(){hash=(hash^u64::from(byte)).wrapping_mul(0x100000001b3);}}}
            let [left,top,_,bottom]=bounds(&corners);
            for corner in &mut corners{corner[0]-=left as f32;corner[1]-=top as f32;}
            let mut receipt=Vec::new();
            match rasterize_bgi16562(&corners,bottom-top+1){
                Ok(None)=>{counts[0]+=1;receipt.extend_from_slice(&0u32.to_le_bytes());}
                Ok(Some(s))=>{counts[1]+=1;receipt.extend_from_slice(&1u32.to_le_bytes());receipt.extend_from_slice(&s.start.to_le_bytes());
                    receipt.extend_from_slice(&(s.rows.len() as u32).to_le_bytes());
                    for r in s.rows{receipt.extend_from_slice(&r.left.to_le_bytes());receipt.extend_from_slice(&r.right.to_le_bytes());
                        for v in r.values.into_iter().chain(r.steps){receipt.extend_from_slice(&v.to_le_bytes());}}
                }
                Err(_)=>{counts[2]+=1;receipt.extend_from_slice(&2u32.to_le_bytes());}
            }
            for byte in receipt{span_hash=(span_hash^u64::from(byte)).wrapping_mul(0x100000001b3);}
        }
        // Independently observed native callback output on synthetic inputs.
        assert_eq!(hash,0x4f2591d3eaa67e38);
        assert_eq!(counts,[52,641,107]);
        assert_eq!(span_hash,0xbb7f0b0fe4f5f14b);
    }

    fn identity(_width: u32, _height: u32) -> PerspectiveBlit {
        PerspectiveBlit {
            scale_x: 0x10000,
            scale_y: 0x10000,
            ..Default::default()
        }
    }

    fn image(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> DecodedImage {
        let mut rgba = Vec::new();
        for y in 0..height {
            for x in 0..width {
                rgba.extend_from_slice(&pixel(x, y));
            }
        }
        DecodedImage {
            width,
            height,
            rgba,
        }
    }

    #[test]
    fn identity_transform_keeps_corners_on_source_pixels() {
        let corners = project_corners(4, 3, &identity(4, 3));
        assert_eq!(corners[0], [0.0, 0.0, 1.0, 0.0, 0.0]);
        assert_eq!(corners[2], [3.0, 2.0, 1.0, 3.0, 2.0]);
    }

    #[test]
    fn heading_of_180_degrees_mirrors_x() {
        let blit = PerspectiveBlit {
            heading: 180 << 16,
            ..identity(4, 3)
        };
        let corners = project_corners(4, 3, &blit);
        assert!((corners[2][0] + 3.0).abs() < 1e-5);
        assert!((corners[2][1] - 2.0).abs() < 1e-5);
    }

    #[test]
    fn perspective_shrinks_points_behind_the_plane() {
        let blit = PerspectiveBlit {
            translate_z: 100 << 16,
            distance: 100,
            ..identity(4, 3)
        };
        let corners = project_corners(4, 3, &blit);
        assert!((corners[2][2] - 0.5).abs() < 1e-6);
        assert!((corners[2][0] - 1.5).abs() < 1e-5);
    }

    #[test]
    fn replace_mode_copies_an_untransformed_bitmap_and_clears_the_rest() {
        let source = image(4, 3, |x, y| [x as u8 * 10 + 1, y as u8 * 10 + 1, 7, 255]);
        let mut destination = image(6, 5, |_, _| [9, 9, 9, 9]);
        let blit = identity(4, 3);
        let spans = rasterize(&project_corners(4, 3, &blit), 5);
        let surface = Surface {
            image: &source,
            format: 2,
        };
        assert!(draw(&mut destination, 2, &surface, spans.as_ref(), &blit));
        for y in 0..5u32 {
            for x in 0..6u32 {
                let offset = ((y * 6 + x) * 4) as usize;
                let expected = if x < 4 && y < 3 {
                    [x as u8 * 10 + 1, y as u8 * 10 + 1, 7, 255]
                } else {
                    [0; 4]
                };
                assert_eq!(
                    &destination.rgba[offset..offset + 4],
                    &expected,
                    "pixel {x},{y}"
                );
            }
        }
    }

    #[test]
    fn bank_of_90_degrees_rotates_around_the_anchor() {
        let source = image(3, 3, |x, y| [x as u8 * 3 + y as u8 + 1, 0, 0, 255]);
        let mut destination = image(8, 8, |_, _| [0; 4]);
        let blit = PerspectiveBlit {
            dest_x: 4 << 16,
            dest_y: 4 << 16,
            anchor_x: 1 << 16,
            anchor_y: 1 << 16,
            bank: 90 << 16,
            ..identity(3, 3)
        };
        let spans = rasterize(&project_corners(3, 3, &blit), 8);
        let surface = Surface {
            image: &source,
            format: 2,
        };
        assert!(draw(&mut destination, 2, &surface, spans.as_ref(), &blit));
        for sy in 0..3u32 {
            for sx in 0..3u32 {
                let (x, y) = (3 + sy, 5 - sx);
                let offset = ((y * 8 + x) * 4) as usize;
                assert_eq!(
                    destination.rgba[offset],
                    sx as u8 * 3 + sy as u8 + 1,
                    "source {sx},{sy}"
                );
            }
        }
    }

    #[test]
    fn degenerate_quad_clears_only_in_replace_mode() {
        let source = image(4, 3, |_, _| [1, 2, 3, 255]);
        let blit = PerspectiveBlit {
            scale_x: 0,
            ..identity(4, 3)
        };
        let corners = project_corners(4, 3, &blit);
        assert!(rasterize(&corners, 5).is_none());
        let surface = Surface {
            image: &source,
            format: 1,
        };
        let mut destination = image(2, 2, |_, _| [5; 4]);
        assert!(!draw(
            &mut destination,
            1,
            &surface,
            None,
            &PerspectiveBlit { mode: 1, ..blit }
        ));
        assert_eq!(destination.rgba, vec![5; 16]);
        assert!(draw(&mut destination, 1, &surface, None, &blit));
        assert_eq!(destination.rgba, vec![0; 16]);
    }

    #[test]
    fn constant_blend_keeps_parameter_share_of_the_destination() {
        let source = image(2, 2, |_, _| [200, 200, 200, 255]);
        let mut destination = image(2, 2, |_, _| [100, 100, 100, 255]);
        let blit = PerspectiveBlit {
            mode: 1,
            parameter: 128,
            ..identity(2, 2)
        };
        let spans = rasterize(&project_corners(2, 2, &blit), 2);
        let surface = Surface {
            image: &source,
            format: 1,
        };
        assert!(draw(&mut destination, 1, &surface, spans.as_ref(), &blit));
        assert_eq!(&destination.rgba[0..4], &[150, 150, 150, 255]);
    }

    #[test]
    fn source_alpha_blend_skips_transparent_texels() {
        let source = image(2, 1, |x, _| {
            if x == 0 {
                [200, 0, 0, 0]
            } else {
                [200, 0, 0, 255]
            }
        });
        let mut destination = image(2, 1, |_, _| [0, 0, 0, 255]);
        let blit = PerspectiveBlit {
            mode: 1,
            ..identity(2, 1)
        };
        let corners = [
            [0.0, 0.0, 1.0, 0.0, 0.0],
            [0.0, 1.0, 1.0, 0.0, 0.0],
            [2.0, 1.0, 1.0, 1.0, 0.0],
            [2.0, 0.0, 1.0, 1.0, 0.0],
        ];
        let spans = rasterize(&corners, 1);
        let surface = Surface {
            image: &source,
            format: 2,
        };
        assert!(draw(&mut destination, 1, &surface, spans.as_ref(), &blit));
        assert_eq!(&destination.rgba[0..4], &[0, 0, 0, 255]);
        assert!(destination.rgba[4] > 0);
    }
}
