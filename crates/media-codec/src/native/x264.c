// Optional Linux system codec. Keep x264's version-specific layouts in C,
// and load only the ABI we compiled against. No runtime dependency for
// installations with just a hardware encoder or OpenH264.
#include <stdint.h>
#include <stdlib.h>
#include <dlfcn.h>
#include <unistd.h>
#include <x264.h>

#define STRINGIFY_(symbol) #symbol
#define STRINGIFY(symbol) STRINGIFY_(symbol)

typedef struct {
    void *lib;
    x264_t *encoder;
    x264_param_t params;
    int64_t pts;
    x264_picture_t input;
    int source_width;
    int offsets[3840];
    __typeof__(&x264_picture_clean) clean;
    __typeof__(&x264_encoder_encode) encode;
    __typeof__(&x264_encoder_reconfig) reconfig;
    __typeof__(&x264_encoder_close) close;
} desktop_avc;

void desktop_avc_free(desktop_avc *c) {
    if (!c) return;
    if (c->encoder) c->close(c->encoder);
    if (c->input.img.plane[0]) c->clean(&c->input);
    if (c->lib) dlclose(c->lib);
    free(c);
}

static void set_bitrate(x264_param_t *p, int kbps) {
    // Damage-driven input can jump from an idle page to a complete repaint.
    // Target a consistent quantizer for text rather than amortizing the
    // repaint over a long sequence of frames which may never arrive.
    p->rc.i_rc_method = X264_RC_CRF;
    p->rc.f_rf_constant = 12.0f;
    p->rc.i_vbv_max_bitrate = kbps;
    p->rc.i_vbv_buffer_size = kbps > 800 ? kbps / 4 : 200;
}

desktop_avc *desktop_avc_new(int width, int height, int fps, int kbps) {
    desktop_avc *c = calloc(1, sizeof(*c));
    if (!c) return NULL;
    c->lib = dlopen("libx264.so." STRINGIFY(X264_BUILD), RTLD_NOW | RTLD_LOCAL);
    if (!c->lib) goto fail;
    __typeof__(&x264_param_default_preset) preset = dlsym(c->lib, "x264_param_default_preset");
    __typeof__(&x264_param_apply_profile) profile = dlsym(c->lib, "x264_param_apply_profile");
    __typeof__(&x264_encoder_open) open_encoder = dlsym(c->lib, STRINGIFY(x264_encoder_open));
    __typeof__(&x264_picture_alloc) alloc = dlsym(c->lib, "x264_picture_alloc");
    c->clean = dlsym(c->lib, "x264_picture_clean");
    c->encode = dlsym(c->lib, "x264_encoder_encode");
    c->reconfig = dlsym(c->lib, "x264_encoder_reconfig");
    c->close = dlsym(c->lib, "x264_encoder_close");
    if (!preset || !profile || !open_encoder || !alloc || !c->clean || !c->encode || !c->reconfig || !c->close)
        goto fail;

    x264_param_t *p = &c->params;
    if (preset(p, "ultrafast", "zerolatency") < 0) goto fail;
    p->i_width = width;
    p->i_height = height;
    p->i_csp = X264_CSP_I420;
    p->i_bitdepth = 8;
    long cpus = sysconf(_SC_NPROCESSORS_ONLN);
    p->i_threads = cpus < 1 ? 1 : cpus > 4 ? 4 : (int)cpus;
    p->i_fps_num = fps;
    p->i_fps_den = 1;
    p->b_vfr_input = 0;
    p->i_keyint_max = X264_KEYINT_MAX_INFINITE;
    p->i_scenecut_threshold = 0;
    p->i_bframe = 0;
    p->b_repeat_headers = 1;
    p->b_annexb = 1;
    p->b_aud = 0;
    p->i_log_level = X264_LOG_ERROR;
    // The desktop input is sRGB. Signal the same limited range BT.709
    // matrix we use to convert its pixels.
    p->vui.i_colorprim = 1;
    p->vui.i_transfer = 13;
    p->vui.i_colmatrix = 1;
    p->vui.b_fullrange = 0;
    set_bitrate(p, kbps);
    if (profile(p, "baseline") < 0) goto fail;
    if (alloc(&c->input, X264_CSP_I420, width, height) < 0) goto fail;
    c->encoder = open_encoder(p);
    if (c->encoder) return c;
fail:
    desktop_avc_free(c);
    return NULL;
}

// 8-bit studio range BT.709. Round the four-pixel chroma sample once.
// Frame dimensions and packed RGBA length are checked by the caller.
static inline uint8_t luma(const uint8_t *p, int r, int b) {
    return (uint8_t)(16 + ((47*p[r] + 157*p[1] + 16*p[b] + 128) >> 8));
}

static inline void packed_to_i420(const uint8_t *restrict src, desktop_avc *c, int sw, int sh, int r, int blue_idx, int native) {
    x264_image_t *image = &c->input.img;
    const int w = c->params.i_width, h = c->params.i_height;
    // Fold nearest-neighbour sampling into conversion, without a second
    // full-size RGBA allocation. Width is validated on the Rust side.
    if (!native && c->source_width != sw) {
        for (int i = 0; i < w; ++i) c->offsets[i] = 4 * ((i * sw) / w);
        c->source_width = sw;
    }
    for (int j = 0; j < h; j += 2) {
        const uint8_t *row = src + (native ? j : (j * sh) / h) * sw * 4;
        const uint8_t *next = native ? row + sw * 4 : src + (((j+1) * sh) / h) * sw * 4;
        uint8_t *top = image->plane[0] + j * image->i_stride[0];
        uint8_t *bottom = top + image->i_stride[0];
        uint8_t *cb = image->plane[1] + (j / 2) * image->i_stride[1];
        uint8_t *cr = image->plane[2] + (j / 2) * image->i_stride[2];
        for (int i = 0; i < w; i += 2) {
            const int left = native ? i * 4 : c->offsets[i];
            const int right = native ? left + 4 : c->offsets[i+1];
            const uint8_t *a = row + left;
            const uint8_t *b = row + right;
            const uint8_t *d = next + left;
            const uint8_t *e = next + right;
            top[i] = luma(a, r, blue_idx);
            top[i+1] = luma(b, r, blue_idx);
            bottom[i] = luma(d, r, blue_idx);
            bottom[i+1] = luma(e, r, blue_idx);
            int red = (a[r] + b[r] + d[r] + e[r] + 2) / 4;
            int green = (a[1] + b[1] + d[1] + e[1] + 2) / 4;
            int blue = (a[blue_idx] + b[blue_idx] + d[blue_idx] + e[blue_idx] + 2) / 4;
            cb[i/2] = (uint8_t)((32896 + 112*blue - 86*green - 26*red) >> 8);
            cr[i/2] = (uint8_t)((32896 + 112*red - 102*green - 10*blue) >> 8);
        }
    }
}

// The output remains valid until the next call on the same encoder.
int desktop_avc_frame(desktop_avc *c, const uint8_t *rgba, int bgra, int sw, int sh, int kbps, int idr, const uint8_t **out) {
    if (kbps != c->params.rc.i_vbv_max_bitrate) {
        set_bitrate(&c->params, kbps);
        if (c->reconfig(c->encoder, &c->params) < 0) return -1;
    }
    x264_picture_t output;
    c->input.i_pts = c->pts++;
    c->input.i_type = idr ? X264_TYPE_IDR : X264_TYPE_AUTO;
    // Specialize the common full-resolution path so the compiler sees
    // consecutive pixel loads instead of four indexed gathers per block.
    if (sw == c->params.i_width && sh == c->params.i_height) {
        if (bgra) packed_to_i420(rgba, c, sw, sh, 2, 0, 1);
        else packed_to_i420(rgba, c, sw, sh, 0, 2, 1);
    } else {
        if (bgra) packed_to_i420(rgba, c, sw, sh, 2, 0, 0);
        else packed_to_i420(rgba, c, sw, sh, 0, 2, 0);
    }
    x264_nal_t *nals = NULL;
    int count = 0;
    int size = c->encode(c->encoder, &nals, &count, &c->input, &output);
    if (size <= 0 || !nals || count <= 0) return -1;
    *out = nals[0].p_payload;
    return size;
}
