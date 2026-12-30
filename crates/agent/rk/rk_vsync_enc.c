/*
 * rk_vsync_enc.c - Zero-copy VSync-locked DRM/KMS -> RGA3 -> RKMPP H.264 encoder
 *
 * Uses a 2-stage ping-pong pipeline so RGA3 (4K->portrait NV12) and RKMPP (H.264)
 * execute in parallel within each 16.67 ms hardware VSync interval (locked 60 fps).
 *
 * Build on RK3588:
 *   g++ -std=gnu++20 -O2 -Wall -pthread -o /opt/rk-remote/rk_vsync_enc rk_vsync_enc.c \
 *       -I/usr/include/drm -I/usr/include/rga -I/usr/include/rockchip \
 *       -ldrm -lrga -lrockchip_mpp
 */
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

#include <xf86drm.h>
#include <xf86drmMode.h>
#include <drm_fourcc.h>

#include <rga/im2d.h>
#include <rga/im2d_mpi.h>
#include <rga/rga.h>

#include <rockchip/rk_mpi.h>
#include <rockchip/mpp_buffer.h>
#include <rockchip/mpp_frame.h>
#include <rockchip/mpp_packet.h>

static volatile sig_atomic_t g_stop = 0;

static void on_sig(int sig) {
    (void)sig;
    g_stop = 1;
}

static int find_active_plane(int drm_fd, uint32_t *out_plane_id, uint32_t *out_crtc_id, uint32_t *out_crtc_idx) {
    drmModeRes *res = drmModeGetResources(drm_fd);
    if (!res) return -1;
    drmModePlaneRes *pres = drmModeGetPlaneResources(drm_fd);
    if (!pres) {
        drmModeFreeResources(res);
        return -1;
    }
    int found = -1;
    for (uint32_t i = 0; i < pres->count_planes; i++) {
        drmModePlane *p = drmModeGetPlane(drm_fd, pres->planes[i]);
        if (!p) continue;
        if (p->crtc_id != 0 && p->fb_id != 0) {
            uint32_t cidx = 0;
            for (int c = 0; c < res->count_crtcs; c++) {
                if (res->crtcs[c] == p->crtc_id) { cidx = (uint32_t)c; break; }
            }
            *out_plane_id = p->plane_id;
            *out_crtc_id = p->crtc_id;
            *out_crtc_idx = cidx;
            found = 0;
            drmModeFreePlane(p);
            break;
        }
        drmModeFreePlane(p);
    }
    drmModeFreePlaneResources(pres);
    drmModeFreeResources(res);
    return found;
}

static int drm_fmt_to_rga(uint32_t fourcc) {
    switch (fourcc) {
        case DRM_FORMAT_XRGB8888: return RK_FORMAT_BGRA_8888; /* RGA3 requires BGRA, not BGRX */
        case DRM_FORMAT_ARGB8888: return RK_FORMAT_BGRA_8888;
        case DRM_FORMAT_XBGR8888: return RK_FORMAT_RGBA_8888;
        case DRM_FORMAT_ABGR8888: return RK_FORMAT_RGBA_8888;
        case DRM_FORMAT_NV12:     return RK_FORMAT_YCbCr_420_SP;
        default:                  return RK_FORMAT_BGRA_8888;
    }
}

static int write_all(int fd, const void *buf, size_t len) {
    const uint8_t *p = (const uint8_t *)buf;
    while (len > 0) {
        ssize_t n = write(fd, p, len);
        if (n < 0) {
            if (errno == EINTR) continue;
            return -1;
        }
        p += n;
        len -= (size_t)n;
    }
    return 0;
}

#define NBUFS 3

static int open_control(const char *path) {
    struct sockaddr_un addr = { .sun_family = AF_UNIX };
    if (strlen(path) >= sizeof(addr.sun_path)) { errno = ENAMETOOLONG; return -1; }
    strcpy(addr.sun_path, path);
    int fd = socket(AF_UNIX, SOCK_DGRAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
    if (fd < 0) return -1;
    struct stat st;
    if (!lstat(path, &st) && S_ISSOCK(st.st_mode) && st.st_uid == geteuid())
        unlink(path);
    mode_t old = umask(0007); /* group = the agent, see install.sh */
    int rc = bind(fd, (struct sockaddr *)&addr, sizeof(addr));
    umask(old);
    if (rc < 0) { close(fd); return -1; }
    return fd;
}

typedef struct {
    MppCtx ctx;
    MppApi *mpi;
    MppEncCfg cfg;
    int target, ceiling, rate, idr;
    int out_w, out_h, hor_stride, ver_stride;
    int out_fd;
    MppBuffer bufs[NBUFS];
    int64_t pts[NBUFS];
    int fence_fd[NBUFS];
    int ready[NBUFS]; /* 0 = free for RGA, 1 = ready for MPP */
    int enc_idx;
    uint64_t frame_cnt;
    pthread_mutex_t mu;
    pthread_cond_t cv_enc;
    pthread_cond_t cv_cap;
} enc_pipe_t;

static void *enc_thread(void *arg) {
    enc_pipe_t *p = (enc_pipe_t *)arg;
    int applied = 100;
    while (1) {
        pthread_mutex_lock(&p->mu);
        while (!p->ready[p->enc_idx] && !g_stop) {
            pthread_cond_wait(&p->cv_enc, &p->mu);
        }
        if (g_stop && !p->ready[p->enc_idx]) {
            pthread_mutex_unlock(&p->mu);
            break;
        }
        int idx = p->enc_idx;
        int rate = p->rate, idr = p->idr;
        p->idr = 0;
        int64_t fpts = p->pts[idx];
        int ffd = p->fence_fd[idx];
        p->fence_fd[idx] = -1;
        pthread_mutex_unlock(&p->mu);

        if (ffd >= 0) {
            imsync(ffd);
        }

        if (rate != applied) {
            int target = (int64_t)p->target * rate / 100;
            int ceiling = (int64_t)p->ceiling * rate / 100;
            if (mpp_enc_cfg_set_s32(p->cfg, "rc:bps_target", target) ||
                mpp_enc_cfg_set_s32(p->cfg, "rc:bps_max", ceiling) ||
                mpp_enc_cfg_set_s32(p->cfg, "rc:bps_min", target / 6) ||
                p->mpi->control(p->ctx, MPP_ENC_SET_CFG, p->cfg) != MPP_OK) {
                fprintf(stderr, "rk_vsync_enc: bitrate update failed\n");
            } else {
                applied = rate;
                fprintf(stderr, "rk_vsync_enc: target=%d max=%d\n", target, ceiling);
            }
        }
        if (idr && p->mpi->control(p->ctx, MPP_ENC_SET_IDR_FRAME, NULL) != MPP_OK)
            fprintf(stderr, "rk_vsync_enc: IDR request failed\n");

        MppFrame frame = NULL;
        mpp_frame_init(&frame);
        mpp_frame_set_width(frame, p->out_w);
        mpp_frame_set_height(frame, p->out_h);
        mpp_frame_set_hor_stride(frame, p->hor_stride);
        mpp_frame_set_ver_stride(frame, p->ver_stride);
        mpp_frame_set_fmt(frame, MPP_FMT_YUV420SP);
        mpp_frame_set_buffer(frame, p->bufs[idx]);
        mpp_frame_set_pts(frame, fpts);

        int ok = (p->mpi->encode_put_frame(p->ctx, frame) == MPP_OK);
        mpp_frame_deinit(&frame);

        if (ok) {
            MppPacket packet = NULL;
            if (p->mpi->encode_get_packet(p->ctx, &packet) == MPP_OK && packet) {
                void *ptr = mpp_packet_get_pos(packet);
                size_t len = mpp_packet_get_length(packet);
                int werr = write_all(p->out_fd, ptr, len);
                mpp_packet_deinit(&packet);
                if (werr < 0) {
                    g_stop = 1;
                } else {
                    p->frame_cnt++;
                }
            }
        }

        pthread_mutex_lock(&p->mu);
        p->ready[idx] = 0;
        p->enc_idx = (idx + 1) % NBUFS;
        pthread_cond_signal(&p->cv_cap);
        pthread_mutex_unlock(&p->mu);
    }
    return NULL;
}

int main(int argc, char **argv) {
    int out_w      = (argc > 1) ? atoi(argv[1]) : 1440;
    int out_h      = (argc > 2) ? atoi(argv[2]) : 2560;
    int bps_target = (argc > 3) ? atoi(argv[3]) : 14000000;
    int bps_max    = (argc > 4) ? atoi(argv[4]) : 24000000;
    int gop        = (argc > 5) ? atoi(argv[5]) : 60;
    int rot_deg    = (argc > 6) ? atoi(argv[6]) : 270; /* 270 = 90 CCW */

    int rga_rot = 0;
    if (rot_deg == 90)  rga_rot = IM_HAL_TRANSFORM_ROT_90;
    if (rot_deg == 180) rga_rot = IM_HAL_TRANSFORM_ROT_180;
    if (rot_deg == 270) rga_rot = IM_HAL_TRANSFORM_ROT_270;

    /* Keep H.264 bitstream clean on out_fd; redirect any library stdout logs to stderr */
    int out_fd = dup(STDOUT_FILENO);
    if (out_fd < 0) { perror("dup stdout"); return 1; }
    dup2(STDERR_FILENO, STDOUT_FILENO);

    signal(SIGINT, on_sig);
    signal(SIGTERM, on_sig);
    signal(SIGPIPE, SIG_IGN);

    int drm_fd = open("/dev/dri/card0", O_RDWR | O_CLOEXEC);
    if (drm_fd < 0) { perror("open /dev/dri/card0"); return 1; }
    drmSetClientCap(drm_fd, DRM_CLIENT_CAP_UNIVERSAL_PLANES, 1);
    drmSetClientCap(drm_fd, DRM_CLIENT_CAP_ATOMIC, 1);

    uint32_t plane_id = 0, crtc_id = 0, crtc_idx = 0;
    if (find_active_plane(drm_fd, &plane_id, &crtc_id, &crtc_idx) < 0) {
        fprintf(stderr, "rk_vsync_enc: no active DRM plane found\n");
        close(drm_fd);
        return 1;
    }
    fprintf(stderr, "rk_vsync_enc: plane=%u crtc=%u (idx=%u) out=%dx%d rot=%d bps=%d/%d gop=%d\n",
            plane_id, crtc_id, crtc_idx, out_w, out_h, rot_deg, bps_target, bps_max, gop);

    MppCtx ctx = NULL;
    MppApi *mpi = NULL;
    if (mpp_create(&ctx, &mpi) != MPP_OK ||
        mpp_init(ctx, MPP_CTX_ENC, MPP_VIDEO_CodingAVC) != MPP_OK) {
        fprintf(stderr, "rk_vsync_enc: mpp_create/init failed\n");
        close(drm_fd);
        return 1;
    }

    MppEncCfg cfg = NULL;
    mpp_enc_cfg_init(&cfg);
    mpi->control(ctx, MPP_ENC_GET_CFG, cfg);

    int hor_stride = (out_w + 15) & ~15;
    int ver_stride = (out_h + 15) & ~15;

    mpp_enc_cfg_set_s32(cfg, "prep:width", out_w);
    mpp_enc_cfg_set_s32(cfg, "prep:height", out_h);
    mpp_enc_cfg_set_s32(cfg, "prep:hor_stride", hor_stride);
    mpp_enc_cfg_set_s32(cfg, "prep:ver_stride", ver_stride);
    mpp_enc_cfg_set_s32(cfg, "prep:format", MPP_FMT_YUV420SP);

    mpp_enc_cfg_set_s32(cfg, "rc:mode", MPP_ENC_RC_MODE_VBR);
    mpp_enc_cfg_set_s32(cfg, "rc:bps_target", bps_target);
    mpp_enc_cfg_set_s32(cfg, "rc:bps_max", bps_max);
    mpp_enc_cfg_set_s32(cfg, "rc:bps_min", bps_target / 6);
    mpp_enc_cfg_set_s32(cfg, "rc:gop", gop);
    mpp_enc_cfg_set_s32(cfg, "rc:fps_in_flex", 0);
    mpp_enc_cfg_set_s32(cfg, "rc:fps_in_num", 60);
    mpp_enc_cfg_set_s32(cfg, "rc:fps_in_denorm", 1);
    mpp_enc_cfg_set_s32(cfg, "rc:fps_out_flex", 0);
    mpp_enc_cfg_set_s32(cfg, "rc:fps_out_num", 60);
    mpp_enc_cfg_set_s32(cfg, "rc:fps_out_denorm", 1);
    mpp_enc_cfg_set_s32(cfg, "rc:qp_init", 24);
    mpp_enc_cfg_set_s32(cfg, "rc:qp_min", 14);
    mpp_enc_cfg_set_s32(cfg, "rc:qp_max", 40);
    mpp_enc_cfg_set_s32(cfg, "rc:qp_min_i", 14);
    mpp_enc_cfg_set_s32(cfg, "rc:qp_max_i", 36);

    mpp_enc_cfg_set_s32(cfg, "codec:type", MPP_VIDEO_CodingAVC);
    mpp_enc_cfg_set_s32(cfg, "h264:profile", 100);
    mpp_enc_cfg_set_s32(cfg, "h264:level", 51);
    mpp_enc_cfg_set_s32(cfg, "h264:cabac_en", 1);
    mpp_enc_cfg_set_s32(cfg, "h264:cabac_idc", 0);
    mpp_enc_cfg_set_s32(cfg, "h264:trans8x8", 1);

    if (mpi->control(ctx, MPP_ENC_SET_CFG, cfg) != MPP_OK) {
        fprintf(stderr, "rk_vsync_enc: MPP_ENC_SET_CFG failed\n");
        return 1;
    }
    MppEncHeaderMode hdr_mode = MPP_ENC_HEADER_MODE_EACH_IDR;
    mpi->control(ctx, MPP_ENC_SET_HEADER_MODE, &hdr_mode);

    MppBufferGroup buf_grp = NULL;
    if (mpp_buffer_group_get_internal(&buf_grp, MPP_BUFFER_TYPE_DRM) != MPP_OK) {
        fprintf(stderr, "rk_vsync_enc: mpp_buffer_group_get_internal failed\n");
        return 1;
    }

    enc_pipe_t pipe;
    memset(&pipe, 0, sizeof(pipe));
    pipe.ctx = ctx;
    pipe.mpi = mpi;
    pipe.cfg = cfg;
    pipe.target = bps_target;
    pipe.ceiling = bps_max;
    pipe.rate = 100;
    pipe.out_w = out_w;
    pipe.out_h = out_h;
    pipe.hor_stride = hor_stride;
    pipe.ver_stride = ver_stride;
    pipe.out_fd = out_fd;
    pthread_mutex_init(&pipe.mu, NULL);
    pthread_cond_init(&pipe.cv_enc, NULL);
    pthread_cond_init(&pipe.cv_cap, NULL);

    size_t dst_size = (size_t)hor_stride * (size_t)ver_stride * 3 / 2;
    rga_buffer_handle_t dst_rga_h[NBUFS];
    rga_buffer_t dst_img[NBUFS];
    im_handle_param_t dst_param = {
        .width  = (uint32_t)hor_stride,
        .height = (uint32_t)ver_stride,
        .format = RK_FORMAT_YCbCr_420_SP,
    };
    for (int i = 0; i < NBUFS; i++) {
        pipe.fence_fd[i] = -1;
        if (mpp_buffer_get(buf_grp, &pipe.bufs[i], dst_size) != MPP_OK) {
            fprintf(stderr, "rk_vsync_enc: mpp_buffer_get[%d] failed\n", i);
            return 1;
        }
        int dfd = mpp_buffer_get_fd(pipe.bufs[i]);
        dst_rga_h[i] = importbuffer_fd(dfd, &dst_param);
        if (!dst_rga_h[i]) {
            fprintf(stderr, "rk_vsync_enc: importbuffer_fd(dst[%d]) failed\n", i);
            return 1;
        }
        dst_img[i] = wrapbuffer_handle_t(dst_rga_h[i], out_w, out_h, hor_stride, ver_stride, RK_FORMAT_YCbCr_420_SP);
    }

    pthread_t th;
    pthread_create(&th, NULL, enc_thread, &pipe);

    rga_buffer_t pat_img;
    memset(&pat_img, 0, sizeof(pat_img));
    im_rect empty_rect = {0, 0, 0, 0};
    uint32_t vbl_high = (crtc_idx << DRM_VBLANK_HIGH_CRTC_SHIFT) & DRM_VBLANK_HIGH_CRTC_MASK;
    int cap_idx = 0;

    /* Cache fb_id -> imported RGA handle (avoids 32MB IOMMU map/unmap every frame) */
    #define FB_CACHE_SIZE 8
    struct {
        uint32_t fb_id;
        int fd;
        rga_buffer_handle_t h;
        rga_buffer_t img;
        uint32_t sw, sh;
    } fb_cache[FB_CACHE_SIZE];
    memset(fb_cache, 0, sizeof(fb_cache));
    int fb_cache_next = 0;
    int ctl = argc > 7 ? open_control(argv[7]) : -1;
    if (argc > 7 && ctl < 0) perror("encoder control");
    uint32_t last_fb = 0;
    unsigned unchanged = 0;
    int rate = 100, force = 0;

    while (!g_stop) {
        drmVBlank vbl;
        memset(&vbl, 0, sizeof(vbl));
        vbl.request.type = (drmVBlankSeqType)(DRM_VBLANK_RELATIVE | DRM_VBLANK_NEXTONMISS | vbl_high);
        vbl.request.sequence = 1;
        if (drmWaitVBlank(drm_fd, &vbl) != 0) {
            if (errno == EINTR) continue;
            usleep(16667);
        }

        drmModePlane *p = drmModeGetPlane(drm_fd, plane_id);
        if (!p || p->fb_id == 0) { if (p) drmModeFreePlane(p); continue; }
        uint32_t fb_id = p->fb_id;
        drmModeFreePlane(p);

        unsigned char cmd;
        for (int n = 0; ctl >= 0 && n < 16 && recv(ctl, &cmd, 1, MSG_TRUNC) == 1; n++) {
            if (!cmd) force = 1;
            else if (cmd >= 15 && cmd <= 100) rate = cmd;
        }
        // ponytail: same FB can change in place. Refresh at 10 Hz after
        // one second, resume full speed on flip. Use damage events if available.
        if (fb_id != last_fb || force) unchanged = 0;
        last_fb = fb_id;
        if (++unchanged > 60 && unchanged % 6 != 0) continue;

        int ci = -1;
        for (int i = 0; i < FB_CACHE_SIZE; i++) {
            if (fb_cache[i].fb_id == fb_id && fb_cache[i].h) { ci = i; break; }
        }
        if (ci < 0) {
            drmModeFB2 *fb2 = drmModeGetFB2(drm_fd, fb_id);
            if (!fb2 || fb2->handles[0] == 0) { if (fb2) drmModeFreeFB2(fb2); continue; }
            int src_fd = -1;
            int ret = drmPrimeHandleToFD(drm_fd, fb2->handles[0], DRM_CLOEXEC, &src_fd);
            uint32_t sw = fb2->width;
            uint32_t sh = fb2->height;
            uint32_t stride_px = fb2->pitches[0] / 4;
            int rga_fmt = drm_fmt_to_rga(fb2->pixel_format);
            struct drm_gem_close gem_close = { .handle = fb2->handles[0] };
            drmModeFreeFB2(fb2);
            ioctl(drm_fd, DRM_IOCTL_GEM_CLOSE, &gem_close);
            if (ret != 0 || src_fd < 0) continue;

            im_handle_param_t src_param = { .width = stride_px, .height = sh, .format = (uint32_t)rga_fmt };
            rga_buffer_handle_t src_rga_h = importbuffer_fd(src_fd, &src_param);
            if (!src_rga_h) { close(src_fd); continue; }

            ci = fb_cache_next;
            fb_cache_next = (fb_cache_next + 1) % FB_CACHE_SIZE;
            if (fb_cache[ci].h) {
                releasebuffer_handle(fb_cache[ci].h);
                close(fb_cache[ci].fd);
            }
            fb_cache[ci].fb_id = fb_id;
            fb_cache[ci].fd = src_fd;
            fb_cache[ci].h = src_rga_h;
            fb_cache[ci].sw = sw;
            fb_cache[ci].sh = sh;
            fb_cache[ci].img = wrapbuffer_handle_t(src_rga_h, (int)sw, (int)sh, (int)stride_px, (int)sh, rga_fmt);
        }

        /* Wait until target ping-pong slot is free */
        pthread_mutex_lock(&pipe.mu);
        while (pipe.ready[cap_idx] && !g_stop) {
            pthread_cond_wait(&pipe.cv_cap, &pipe.mu);
        }
        pthread_mutex_unlock(&pipe.mu);
        if (g_stop) break;

        im_rect srect = {0, 0, (int)fb_cache[ci].sw, (int)fb_cache[ci].sh};
        im_rect drect = {0, 0, out_w, out_h};

        im_opt_t opt = {};
        opt.version = RGA_CURRENT_API_HEADER_VERSION;
        opt.core = (cap_idx & 1) ? IM_SCHEDULER_RGA3_CORE1 : IM_SCHEDULER_RGA3_CORE0;
        int rel_fence = -1;

        IM_STATUS st = improcess(fb_cache[ci].img, dst_img[cap_idx], pat_img,
                                 srect, drect, empty_rect,
                                 -1, &rel_fence, &opt, rga_rot | IM_ASYNC);
        if (st != IM_STATUS_SUCCESS) {
            fprintf(stderr, "rk_vsync_enc: improcess_ctx failed (%d: %s)\n", st, imStrError(st));
            /* Evict stale fb entry in case Weston reallocated */
            releasebuffer_handle(fb_cache[ci].h);
            close(fb_cache[ci].fd);
            fb_cache[ci].h = 0;
            fb_cache[ci].fb_id = 0;
            continue;
        }

        pthread_mutex_lock(&pipe.mu);
        pipe.rate = rate;
        pipe.idr |= force;
        force = 0;
        pipe.pts[cap_idx] = (int64_t)vbl.reply.tval_sec * 1000000LL + (int64_t)vbl.reply.tval_usec;
        pipe.fence_fd[cap_idx] = rel_fence;
        pipe.ready[cap_idx] = 1;
        cap_idx = (cap_idx + 1) % NBUFS;
        pthread_cond_signal(&pipe.cv_enc);
        pthread_mutex_unlock(&pipe.mu);
    }

    if (ctl >= 0) { close(ctl); unlink(argv[7]); }
    for (int i = 0; i < FB_CACHE_SIZE; i++) {
        if (fb_cache[i].h) {
            releasebuffer_handle(fb_cache[i].h);
            close(fb_cache[i].fd);
        }
    }

    pthread_mutex_lock(&pipe.mu);
    g_stop = 1;
    pthread_cond_broadcast(&pipe.cv_enc);
    pthread_cond_broadcast(&pipe.cv_cap);
    pthread_mutex_unlock(&pipe.mu);
    pthread_join(th, NULL);

    fprintf(stderr, "rk_vsync_enc: exiting after %llu frames\n", (unsigned long long)pipe.frame_cnt);
    for (int i = 0; i < NBUFS; i++) {
        releasebuffer_handle(dst_rga_h[i]);
        mpp_buffer_put(pipe.bufs[i]);
    }
    mpp_buffer_group_put(buf_grp);
    mpp_enc_cfg_deinit(cfg);
    mpp_destroy(ctx);
    close(drm_fd);
    return 0;
}
