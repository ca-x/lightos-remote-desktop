// BT.709 studio range. Average all four pixels before 4:2:0 subsampling.
pub(super) fn convert(rgba: &[u8], nv12: &mut [u8], width: usize, height: usize) {
    assert!(width.is_multiple_of(2) && height.is_multiple_of(2));
    let size = width.checked_mul(height).unwrap();
    assert_eq!(rgba.len(), size.checked_mul(4).unwrap());
    let (y, uv) = nv12.split_at_mut(size);
    assert_eq!(uv.len(), size / 2);
    #[cfg(target_arch = "x86_64")]
    // SAFETY: x86-64 guarantees SSE2. Both slices span the validated, even
    // dimensions above. The vector loop processes complete 8x2 blocks only.
    let start = unsafe { vector_blocks(rgba, y, uv, width, height) };
    #[cfg(not(target_arch = "x86_64"))]
    let start = 0;
    if start == width {
        return;
    }
    for row in (0..height).step_by(2) {
        for col in (start..width).step_by(2) {
            let i = row * width + col;
            let (mut r, mut g, mut b) = (0, 0, 0);
            for p in [i, i + 1, i + width, i + width + 1] {
                let src = &rgba[4 * p..4 * p + 3];
                let (a, c, d) = (src[0] as i32, src[1] as i32, src[2] as i32);
                y[p] = (16 + ((47 * a + 157 * c + 16 * d + 128) >> 8)) as u8;
                r += a;
                g += c;
                b += d;
            }
            let j = row / 2 * width + col;
            uv[j] = (128 + ((-26 * r - 87 * g + 113 * b + 512) >> 10)) as u8;
            uv[j + 1] = (128 + ((112 * r - 102 * g - 10 * b + 512) >> 10)) as u8;
        }
    }
}

#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;

// Split eight RGBA pixels into 16-bit lanes. The largest luma sum, including
// rounding and black level, is 60,324. Use a logical shift on the unsigned sum.
#[cfg(target_arch = "x86_64")]
#[inline]
unsafe fn luma(src: *const u8, dst: *mut u8) -> [__m128i; 3] {
    unsafe {
        let lo = _mm_loadu_si128(src.cast());
        let hi = _mm_loadu_si128(src.add(16).cast());
        let mask = _mm_set1_epi32(255);
        let channel = |a, b| _mm_packs_epi32(_mm_and_si128(a, mask), _mm_and_si128(b, mask));
        let r = channel(lo, hi);
        let g = channel(_mm_srli_epi32::<8>(lo), _mm_srli_epi32::<8>(hi));
        let b = channel(_mm_srli_epi32::<16>(lo), _mm_srli_epi32::<16>(hi));
        let mul = |v, k| _mm_mullo_epi16(v, _mm_set1_epi16(k));
        let rg = _mm_add_epi16(mul(r, 47), mul(g, 157));
        let bias = _mm_add_epi16(mul(b, 16), _mm_set1_epi16(16 * 256 + 128));
        let y = _mm_srli_epi16::<8>(_mm_add_epi16(rg, bias));
        _mm_storel_epi64(dst.cast(), _mm_packus_epi16(y, y));
        [r, g, b]
    }
}

#[cfg(target_arch = "x86_64")]
unsafe fn vector_blocks(
    rgba: &[u8],
    y: &mut [u8],
    uv: &mut [u8],
    width: usize,
    height: usize,
) -> usize {
    let end = width / 8 * 8;
    unsafe {
        for row in (0..height).step_by(2) {
            for col in (0..end).step_by(8) {
                let i = row * width + col;
                let j = i + width;
                let a = luma(rgba.as_ptr().add(4 * i), y.as_mut_ptr().add(i));
                let b = luma(rgba.as_ptr().add(4 * j), y.as_mut_ptr().add(j));
                // Sum vertically, then multiply and add horizontal pairs in
                // 32-bit lanes. Round once per 2x2 block, as in the scalar tail.
                let [r, g, b] = std::array::from_fn(|n| _mm_add_epi16(a[n], b[n]));
                let pairs = |v, k| _mm_madd_epi16(v, _mm_set1_epi16(k));
                let chroma = |kr, kg, kb| {
                    let rg = _mm_add_epi32(pairs(r, kr), pairs(g, kg));
                    let bias = _mm_add_epi32(pairs(b, kb), _mm_set1_epi32(128 * 1024 + 512));
                    _mm_srli_epi32::<10>(_mm_add_epi32(rg, bias))
                };
                let u = chroma(-26, -87, 113);
                let v = chroma(112, -102, -10);
                let interleaved =
                    _mm_packs_epi32(_mm_unpacklo_epi32(u, v), _mm_unpackhi_epi32(u, v));
                let bytes = _mm_packus_epi16(interleaved, interleaved);
                _mm_storel_epi64(uv.as_mut_ptr().add(row / 2 * width + col).cast(), bytes);
            }
        }
    }
    end
}
