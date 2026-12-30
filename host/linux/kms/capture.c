/*
 * DRM/KMS scanout capture: compositor-independent (Weston, GNOME, KDE, X11, console).
 * Replaces the upstream Wayland/PipeWire capture behind tr_capture.h. Needs root
 * (CAP_SYS_ADMIN) for drmModeGetFB2 handles.
 *
 * Env: TAILREMOTE_CAPTURE=test   animated test pattern, no DRM device needed
 *      TAILREMOTE_ROTATE=0|90|180|270   clockwise rotation applied to the stream
 *
 * ponytail: primary plane only — hardware cursor and overlay planes are not
 * composited. Use a writeback connector or compositor capture if that matters.
 */
#include "tr_capture.h"
#include "kms.h"

#include <errno.h>
#include <fcntl.h>
#include <linux/dma-buf.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#include <drm_fourcc.h>
#include <xf86drm.h>
#include <xf86drmMode.h>

#define MAX_CARDS 8
/* In-place framebuffer updates are invisible to KMS, so keep sampling a static
 * screen: full rate for one second after a flip, then 10 Hz. */
#define IDLE_AFTER_US 1000000
#define IDLE_PERIOD_US 100000

struct tr_capture {
    tr_frame_cb cb;
    void *userdata;
    atomic_int fps;
    atomic_bool stop, settle, no_dmabuf, active;
    pthread_t thread;
    bool started;
    int rotate;

    char id[64];
    char error[160];
    int drm_fd;          /* -1 for the test pattern */
    uint32_t crtc_id, crtc_index, plane_id;

    uint8_t *shm;        /* rotated / tightly packed copy for software encoders */
    size_t shm_cap;
};

int tr_kms_rotation(void) {
    const char *env = getenv("TAILREMOTE_ROTATE");
    int deg = env ? atoi(env) : 0;
    return deg == 90 || deg == 180 || deg == 270 ? deg : 0;
}

static bool test_mode(void) {
    const char *env = getenv("TAILREMOTE_CAPTURE");
    return env && strcmp(env, "test") == 0;
}

static int64_t now_us(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000000 + ts.tv_nsec / 1000;
}

static int open_card(int card) {
    char path[32];
    snprintf(path, sizeof(path), "/dev/dri/card%d", card);
    int fd = open(path, O_RDWR | O_CLOEXEC);
    if (fd >= 0) drmSetClientCap(fd, DRM_CLIENT_CAP_UNIVERSAL_PLANES, 1);
    return fd;
}

static void fill_display(tr_display_t *d, const char *id, int index, int x, int y,
                         int width, int height, int refresh) {
    int rot = tr_kms_rotation();
    memset(d, 0, sizeof(*d));
    snprintf(d->id, sizeof(d->id), "%s", id);
    snprintf(d->name, sizeof(d->name), "Display %d", index + 1);
    d->x = x;
    d->y = y;
    d->width = rot == 90 || rot == 270 ? height : width;
    d->height = rot == 90 || rot == 270 ? width : height;
    d->refresh_hz = refresh ? refresh : 60;
    d->scale = 1.0f;
    d->primary = index == 0;
}

int tr_capture_list_displays(tr_display_t *out, int max_out) {
    if (!out || max_out <= 0) return 0;
    if (test_mode()) {
        fill_display(out, "test", 0, 0, 0, 1280, 720, 60);
        return 1;
    }
    int n = 0;
    for (int card = 0; card < MAX_CARDS && n < max_out; card++) {
        int fd = open_card(card);
        if (fd < 0) continue;
        drmModeRes *res = drmModeGetResources(fd);
        for (int i = 0; res && i < res->count_crtcs && n < max_out; i++) {
            drmModeCrtc *c = drmModeGetCrtc(fd, res->crtcs[i]);
            if (c && c->mode_valid && c->buffer_id) {
                char id[64];
                snprintf(id, sizeof(id), "kms-%d-%u", card, c->crtc_id);
                fill_display(&out[n], id, n, (int)c->x, (int)c->y, c->mode.hdisplay,
                             c->mode.vdisplay, (int)c->mode.vrefresh);
                n++;
            }
            if (c) drmModeFreeCrtc(c);
        }
        if (res) drmModeFreeResources(res);
        close(fd);
    }
    return n;
}

int tr_capture_list_displays_cached(tr_display_t *out, int max_out) {
    return tr_capture_list_displays(out, max_out);
}

void tr_capture_invalidate_displays(void) {}

bool tr_capture_supports_virtual_display(void) { return false; }

int tr_capture_ensure_headless(int width, int height, int fps, float scale,
                               char *out_name, size_t out_cap, bool *out_created) {
    (void)width; (void)height; (void)fps; (void)scale;
    (void)out_name; (void)out_cap; (void)out_created;
    return -1;
}

int tr_capture_remove_headless(const char *name) { (void)name; return -1; }

static bool is_primary_plane(int fd, uint32_t plane_id) {
    bool primary = false;
    drmModeObjectProperties *props =
        drmModeObjectGetProperties(fd, plane_id, DRM_MODE_OBJECT_PLANE);
    for (uint32_t i = 0; props && i < props->count_props; i++) {
        drmModePropertyRes *p = drmModeGetProperty(fd, props->props[i]);
        if (p && strcmp(p->name, "type") == 0)
            primary = props->prop_values[i] == DRM_PLANE_TYPE_PRIMARY;
        if (p) drmModeFreeProperty(p);
    }
    if (props) drmModeFreeObjectProperties(props);
    return primary;
}

static bool find_plane(tr_capture_t *cap) {
    drmModePlaneRes *res = drmModeGetPlaneResources(cap->drm_fd);
    bool found = false;
    for (uint32_t i = 0; res && i < res->count_planes && !found; i++) {
        drmModePlane *p = drmModeGetPlane(cap->drm_fd, res->planes[i]);
        if (p && p->crtc_id == cap->crtc_id && p->fb_id &&
            is_primary_plane(cap->drm_fd, p->plane_id)) {
            cap->plane_id = p->plane_id;
            found = true;
        }
        if (p) drmModeFreePlane(p);
    }
    if (res) drmModeFreePlaneResources(res);
    return found;
}

tr_capture_t *tr_capture_create(const char *display_id, int target_fps,
                                tr_frame_cb on_frame, void *userdata) {
    if (!on_frame) return NULL;
    tr_display_t displays[16];
    int n = tr_capture_list_displays(displays, 16);
    if (n <= 0) {
        fprintf(stderr, "[TailRemote:kms] no active display found\n");
        return NULL;
    }
    int pick = 0;
    for (int i = 0; display_id && i < n; i++)
        if (strcmp(displays[i].id, display_id) == 0) pick = i;

    tr_capture_t *cap = calloc(1, sizeof(*cap));
    if (!cap) return NULL;
    cap->cb = on_frame;
    cap->userdata = userdata;
    cap->rotate = tr_kms_rotation();
    cap->drm_fd = -1;
    atomic_init(&cap->fps, target_fps > 0 ? target_fps : 60);
    snprintf(cap->id, sizeof(cap->id), "%s", displays[pick].id);
    return cap;
}

/* Returns a prime fd for the plane's current framebuffer, or -1. */
static int export_fb(tr_capture_t *cap, uint32_t fb_id, tr_frame_t *f) {
    drmModeFB2 *fb = drmModeGetFB2(cap->drm_fd, fb_id);
    if (!fb) return -1;
    int out = -1;
    if (fb->handles[0] && drmPrimeHandleToFD(cap->drm_fd, fb->handles[0], DRM_CLOEXEC, &out) == 0) {
        f->width = fb->width;
        f->height = fb->height;
        f->stride = fb->pitches[0];
        f->drm_format = fb->pixel_format;
        f->drm_modifier = fb->flags & DRM_MODE_FB_MODIFIERS ? fb->modifier : DRM_FORMAT_MOD_LINEAR;
        f->dmabuf_num_planes = 0;
        for (int i = 0; i < TR_FRAME_MAX_PLANES; i++) {
            if (!fb->handles[i]) break;
            /* Compressed layouts keep their planes in one buffer object. */
            f->dmabuf_plane_fds[i] = out;
            f->dmabuf_plane_offsets[i] = fb->offsets[i];
            f->dmabuf_plane_strides[i] = fb->pitches[i];
            f->dmabuf_num_planes++;
        }
    }
    /* GetFB2 hands out a new GEM handle per unique buffer; release every one. */
    for (int i = 0; i < 4; i++) {
        bool seen = !fb->handles[i];
        for (int j = 0; j < i; j++) seen |= fb->handles[j] == fb->handles[i];
        if (!seen) drmCloseBufferHandle(cap->drm_fd, fb->handles[i]);
    }
    drmModeFreeFB2(fb);
    return out;
}

/* Copy 32bpp pixels into a tightly packed buffer, rotating clockwise by `deg`. */
void tr_kms_rotate32(const uint8_t *src, uint32_t w, uint32_t h, uint32_t src_stride,
                     uint32_t *dst, int deg) {
    uint32_t dw = deg == 90 || deg == 270 ? h : w;
    uint32_t dh = deg == 90 || deg == 270 ? w : h;
    for (uint32_t y = 0; y < dh; y++) {
        uint32_t *out = dst + (size_t)y * dw;
        if (deg == 0) {
            memcpy(out, src + (size_t)y * src_stride, (size_t)w * 4);
            continue;
        }
        for (uint32_t x = 0; x < dw; x++) {
            uint32_t sx = deg == 90 ? y : deg == 180 ? w - 1 - x : w - 1 - y;
            uint32_t sy = deg == 90 ? h - 1 - x : deg == 180 ? h - 1 - y : x;
            out[x] = *(const uint32_t *)(src + (size_t)sy * src_stride + (size_t)sx * 4);
        }
    }
}

static bool to_shm(tr_capture_t *cap, const uint8_t *src, tr_frame_t *f) {
    bool swap = cap->rotate == 90 || cap->rotate == 270;
    uint32_t w = swap ? f->height : f->width;
    uint32_t h = swap ? f->width : f->height;
    size_t need = (size_t)w * h * 4;
    if (need > cap->shm_cap) {
        uint8_t *p = realloc(cap->shm, need);
        if (!p) return false;
        cap->shm = p;
        cap->shm_cap = need;
    }
    tr_kms_rotate32(src, f->width, f->height, f->stride, (uint32_t *)(void *)cap->shm, cap->rotate);
    f->width = w;
    f->height = h;
    f->stride = w * 4;
    f->shm_data = cap->shm;
    f->shm_size = need;
    f->is_dmabuf = false;
    f->dmabuf_fd = -1;
    f->dmabuf_num_planes = 0;
    return true;
}

static void emit_fb(tr_capture_t *cap, uint32_t fb_id, bool settle) {
    tr_frame_t f = {.source_cap = cap, .dmabuf_fd = -1, .is_settle = settle};
    int fd = export_fb(cap, fb_id, &f);
    if (fd < 0) {
        if (!cap->error[0]) {
            snprintf(cap->error, sizeof(cap->error),
                     "cannot export the scanout buffer (the host must run as root)");
            fprintf(stderr, "[TailRemote:kms] %s\n", cap->error);
        }
        return;
    }
    struct stat st;
    f.dmabuf_id = fstat(fd, &st) == 0 ? (uint64_t)st.st_ino : fb_id;
    f.pts_us = now_us();

    bool dmabuf = !atomic_load(&cap->no_dmabuf);
#ifndef TAILREMOTE_HAS_MPP
    if (cap->rotate) dmabuf = false; /* only the MPP path rotates on the GPU */
#endif
    if (dmabuf) {
        f.is_dmabuf = true;
        f.dmabuf_fd = fd;
        if (cap->rotate == 90 || cap->rotate == 270) {
            /* width/height describe the stream; the buffer stays unrotated. */
            uint32_t t = f.width;
            f.width = f.height;
            f.height = t;
        }
        cap->cb(&f, cap->userdata);
    } else if (f.drm_modifier != DRM_FORMAT_MOD_LINEAR) {
        if (!cap->error[0]) {
            snprintf(cap->error, sizeof(cap->error),
                     "scanout buffer is tiled; a hardware encoder that imports DMA-BUF is required");
            fprintf(stderr, "[TailRemote:kms] %s\n", cap->error);
        }
    } else {
        size_t len = (size_t)f.stride * f.height;
        void *map = mmap(NULL, len, PROT_READ, MAP_SHARED, fd, 0);
        if (map != MAP_FAILED) {
            struct dma_buf_sync sync = {.flags = DMA_BUF_SYNC_START | DMA_BUF_SYNC_READ};
            ioctl(fd, DMA_BUF_IOCTL_SYNC, &sync);
            if (to_shm(cap, map, &f)) cap->cb(&f, cap->userdata);
            sync.flags = DMA_BUF_SYNC_END | DMA_BUF_SYNC_READ;
            ioctl(fd, DMA_BUF_IOCTL_SYNC, &sync);
            munmap(map, len);
        }
    }
    close(fd);
}

static void emit_test(tr_capture_t *cap, uint32_t tick, bool settle) {
    enum { W = 1280, H = 720 };
    static _Thread_local uint32_t pixels[W * H];
    for (uint32_t y = 0; y < H; y++)
        for (uint32_t x = 0; x < W; x++) {
            /* Colour bars, a moving white stripe and a white top-left marker. */
            uint32_t bar = x * 6 / W;
            static const uint32_t colors[6] = {0xff0000, 0xffff00, 0x00ff00,
                                               0x00ffff, 0x0000ff, 0xff00ff};
            bool white = (x + W - tick * 8 % W) % W < 16 || (x < 80 && y < 80);
            pixels[y * W + x] = 0xff000000u | (white ? 0xffffffu : y < H / 2 ? colors[bar] : (colors[bar] >> 1) & 0x7f7f7f);
        }
    tr_frame_t f = {.source_cap = cap, .width = W, .height = H, .stride = W * 4,
                    .drm_format = DRM_FORMAT_XRGB8888, .dmabuf_fd = -1,
                    .pts_us = now_us(), .is_settle = settle};
    if (to_shm(cap, (const uint8_t *)pixels, &f)) cap->cb(&f, cap->userdata);
}

static void *capture_thread(void *arg) {
    tr_capture_t *cap = arg;
    int64_t last_emit = 0, changed_at = now_us();
    uint32_t last_fb = 0, tick = 0;

    while (!atomic_load(&cap->stop)) {
        int64_t period = 1000000 / atomic_load(&cap->fps);
        if (cap->drm_fd >= 0) {
            drmVBlank vbl = {0};
            vbl.request.type = DRM_VBLANK_RELATIVE | DRM_VBLANK_NEXTONMISS |
                ((cap->crtc_index << DRM_VBLANK_HIGH_CRTC_SHIFT) & DRM_VBLANK_HIGH_CRTC_MASK);
            vbl.request.sequence = 1;
            if (drmWaitVBlank(cap->drm_fd, &vbl) != 0) usleep(16667);
        } else {
            usleep((useconds_t)period);
        }

        uint32_t fb_id = 1;
        if (cap->drm_fd >= 0) {
            drmModePlane *p = drmModeGetPlane(cap->drm_fd, cap->plane_id);
            fb_id = p ? p->fb_id : 0;
            if (p) drmModeFreePlane(p);
            if (!fb_id) { /* desktop switch or modeset: the scanout plane may move */
                find_plane(cap);
                continue;
            }
        }

        int64_t now = now_us();
        bool settle = atomic_exchange(&cap->settle, false);
        if (cap->drm_fd < 0 || fb_id != last_fb) changed_at = now;
        last_fb = fb_id;
        if (!settle) {
            /* 2 ms slack so a 60 fps cap does not skip every other vblank. */
            if (now - last_emit < period - 2000) continue;
            if (now - changed_at > IDLE_AFTER_US && now - last_emit < IDLE_PERIOD_US) continue;
        }
        last_emit = now;
        if (cap->drm_fd >= 0) emit_fb(cap, fb_id, settle);
        else emit_test(cap, tick++, settle);
    }
    atomic_store(&cap->active, false);
    return NULL;
}

int tr_capture_start(tr_capture_t *cap) {
    if (!cap || cap->started) return -1;
    if (!test_mode()) {
        int card = 0;
        if (sscanf(cap->id, "kms-%d-%u", &card, &cap->crtc_id) != 2 ||
            (cap->drm_fd = open_card(card)) < 0) {
            snprintf(cap->error, sizeof(cap->error), "cannot open DRM device: %s", strerror(errno));
            return -1;
        }
        drmModeRes *res = drmModeGetResources(cap->drm_fd);
        for (int i = 0; res && i < res->count_crtcs; i++)
            if (res->crtcs[i] == cap->crtc_id) cap->crtc_index = (uint32_t)i;
        if (res) drmModeFreeResources(res);
        if (!find_plane(cap)) {
            snprintf(cap->error, sizeof(cap->error), "no active primary plane on %s", cap->id);
            return -1;
        }
    }
    atomic_store(&cap->stop, false);
    atomic_store(&cap->active, true);
    if (pthread_create(&cap->thread, NULL, capture_thread, cap) != 0) {
        atomic_store(&cap->active, false);
        return -1;
    }
    cap->started = true;
    return 0;
}

int tr_capture_start_cancellable(tr_capture_t *cap, const atomic_bool *cancel) {
    if (cancel && atomic_load(cancel)) return -1;
    return tr_capture_start(cap);
}

void tr_capture_stop(tr_capture_t *cap) {
    if (!cap || !cap->started) return;
    atomic_store(&cap->stop, true);
    pthread_join(cap->thread, NULL);
    cap->started = false;
}

void tr_capture_destroy(tr_capture_t *cap) {
    if (!cap) return;
    tr_capture_stop(cap);
    if (cap->drm_fd >= 0) close(cap->drm_fd);
    free(cap->shm);
    free(cap);
}

const char *tr_capture_startup_error(const tr_capture_t *cap) {
    return cap && cap->error[0] ? cap->error : NULL;
}
bool tr_capture_is_active(const tr_capture_t *cap) {
    return cap && atomic_load(&((tr_capture_t *)cap)->active);
}
void tr_capture_set_show_cursor(tr_capture_t *cap, bool show) { (void)cap; (void)show; }
void tr_capture_set_hdr(tr_capture_t *cap, bool hdr) { (void)cap; (void)hdr; }
void tr_capture_set_fps(tr_capture_t *cap, int fps) {
    if (cap && fps > 0) atomic_store(&cap->fps, fps);
}
void tr_capture_disable_dmabuf(tr_capture_t *cap) {
    if (cap) atomic_store(&cap->no_dmabuf, true);
}
void tr_capture_request_settle(tr_capture_t *cap) {
    if (cap) atomic_store(&cap->settle, true);
}
int tr_capture_get_drm_render_idx(const tr_capture_t *cap) { (void)cap; return 0; }
struct tr_portal_session *tr_capture_get_portal_session(tr_capture_t *cap) { (void)cap; return NULL; }
const char *tr_capture_get_display_id(const tr_capture_t *cap) { return cap ? cap->id : ""; }
uint32_t tr_capture_get_portal_node(tr_capture_t *cap) { (void)cap; return 0; }
