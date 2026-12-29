// Offline PTX generation (no CUDA toolkit needed):
// clang++ -O3 -S -nocudainc -nocudalib --cuda-device-only --cuda-gpu-arch=sm_52 resize.cu -o resize.ptx
// Packed RGBA downscale. The encoder converts ABGR words to 4:2:0.
extern "C" __attribute__((global)) void resize(const unsigned char *src,
    unsigned char *dst, unsigned sw, unsigned sh, unsigned dw, unsigned dh,
    unsigned pitch) {
  unsigned x = __nvvm_read_ptx_sreg_ctaid_x() * 16 + __nvvm_read_ptx_sreg_tid_x();
  unsigned y = __nvvm_read_ptx_sreg_ctaid_y() * 16 + __nvvm_read_ptx_sreg_tid_y();
  if (x >= dw || y >= dh) return;
  float u = (x + .5f) * sw / dw - .5f, v = (y + .5f) * sh / dh - .5f;
  unsigned i = (unsigned)u, j = (unsigned)v;
  float fx = u - i, fy = v - j;
  unsigned a = (j * sw + i) * 4, b = a + (i + 1 < sw ? 4 : 0);
  unsigned dy = j + 1 < sh ? sw * 4 : 0;
  unsigned out = y * pitch + x * 4;
  for (int ch = 0; ch < 3; ++ch) {
    float top = src[a+ch] * (1-fx) + src[b+ch] * fx;
    float bottom = src[a+dy+ch] * (1-fx) + src[b+dy+ch] * fx;
    dst[out+ch] = (unsigned char)(top * (1-fy) + bottom * fy + .5f);
  }
  dst[out+3] = 255;
}
