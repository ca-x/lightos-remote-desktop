//! Copy packed little-endian capture pixels directly to the published RGBA slot.
//! The source may be a padded row or a whole tightly packed frame.
pub(super) fn copy<const SWAP_RB: bool, const ALPHA: bool>(input: &[u8], output: &mut [u8]) {
    debug_assert_eq!(input.len(), output.len());
    debug_assert_eq!(input.len() % 4, 0);
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: Runtime feature detection guards this specialization.
        return unsafe { copy_avx2::<SWAP_RB, ALPHA>(input, output) };
    }
    copy_pixels::<SWAP_RB, ALPHA>(input, output);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn copy_avx2<const SWAP_RB: bool, const ALPHA: bool>(input: &[u8], output: &mut [u8]) {
    copy_pixels::<SWAP_RB, ALPHA>(input, output);
}

// Keep byte offsets constant so LLVM can emit packed byte shuffles.
#[inline(always)]
fn copy_pixels<const SWAP_RB: bool, const ALPHA: bool>(input: &[u8], output: &mut [u8]) {
    let pixels = input.as_chunks::<4>().0;
    let target = output.as_chunks_mut::<4>().0;
    for (pixel, out) in pixels.iter().zip(target) {
        let alpha = if ALPHA { pixel[3] } else { 255 };
        *out = if SWAP_RB {
            [pixel[2], pixel[1], pixel[0], alpha]
        } else {
            [pixel[0], pixel[1], pixel[2], alpha]
        };
    }
}
