/*
 * Rockchip H.264 backend: RGA converts/scales/rotates into an NV12 buffer and
 * MPP encodes it. Takes DMA-BUF (unrotated, from KMS) or packed XRGB from SHM.
 *
 * ponytail: RGA and MPP run back to back on the capture thread. If 4K scanout
 * cannot hold 60 fps, split them into a pipeline (see the old rk_vsync_enc).
 */
#include "tr_encoder.h"
#ifndef TAILREMOTE_PORTAL_MPP
#include "kms.h"
#endif

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include <drm_fourcc.h>
#include <rga/im2d.h>
#include <rga/rga.h>
#include <rockchip/mpp_buffer.h>
#include <rockchip/mpp_frame.h>
#include <rockchip/mpp_packet.h>
#include <rockchip/rk_mpi.h>

#define NSRC 8

#ifdef TAILREMOTE_PORTAL_MPP
/* The compositor already hands out frames in their final orientation. */
static int tr_kms_rotation(void) { return 0; }
#endif

typedef struct {
    tr_encoder_cfg_t cfg;
    tr_packet_cb cb;
    void *userdata;

    MppCtx ctx;
    MppApi *mpi;
    MppEncCfg enc;
    MppBufferGroup group;
    MppBuffer nv12, upload;
    size_t upload_size;
    rga_buffer_handle_t nv12_h;
    int hor_stride, ver_stride;

    /* Imported scanout buffers; dmabuf_id (inode) stays unique while imported. */
    struct { uint64_t id; rga_buffer_handle_t h; } src[NSRC];
    int src_next;
} mpp_t;

bool tr_mpp_probe(void) {
    return access("/dev/mpp_service", R_OK | W_OK) == 0;
}

bool tr_mpp_supports_hevc(void) { return false; }

const char *tr_mpp_backend_name(const void *ctx) {
    (void)ctx;
    return "rkmpp_h264";
}

static int set_rate(mpp_t *m, uint32_t bps) {
    mpp_enc_cfg_set_s32(m->enc, "rc:bps_target", (int)bps);
    mpp_enc_cfg_set_s32(m->enc, "rc:bps_max", (int)(bps + bps / 2));
    mpp_enc_cfg_set_s32(m->enc, "rc:bps_min", (int)(bps / 6));
    return m->mpi->control(m->ctx, MPP_ENC_SET_CFG, m->enc) == MPP_OK ? 0 : -1;
}

void tr_mpp_destroy(void *ctx) {
    mpp_t *m = ctx;
    if (!m) return;
    for (int i = 0; i < NSRC; i++)
        if (m->src[i].h) releasebuffer_handle(m->src[i].h);
    if (m->nv12_h) releasebuffer_handle(m->nv12_h);
    if (m->nv12) mpp_buffer_put(m->nv12);
    if (m->upload) mpp_buffer_put(m->upload);
    if (m->group) mpp_buffer_group_put(m->group);
    if (m->enc) mpp_enc_cfg_deinit(m->enc);
    if (m->ctx) mpp_destroy(m->ctx);
    free(m);
}

void *tr_mpp_create(const tr_encoder_cfg_t *cfg, tr_packet_cb on_pkt, void *userdata) {
    if (cfg->codec != TR_CODEC_H264 || cfg->hdr || !tr_mpp_probe()) return NULL;
    mpp_t *m = calloc(1, sizeof(*m));
    if (!m) return NULL;
    m->cfg = *cfg;
    m->cb = on_pkt;
    m->userdata = userdata;
    m->hor_stride = (int)(cfg->width + 15) & ~15;
    m->ver_stride = (int)(cfg->height + 15) & ~15;

    if (mpp_create(&m->ctx, &m->mpi) != MPP_OK ||
        mpp_init(m->ctx, MPP_CTX_ENC, MPP_VIDEO_CodingAVC) != MPP_OK ||
        mpp_enc_cfg_init(&m->enc) != MPP_OK ||
        m->mpi->control(m->ctx, MPP_ENC_GET_CFG, m->enc) != MPP_OK)
        goto fail;

    int fps = cfg->fps ? (int)cfg->fps : 60;
    int profile = cfg->h264_profile_idc ? cfg->h264_profile_idc : 100;
    const struct { const char *key; int value; } opts[] = {
        {"prep:width", (int)cfg->width}, {"prep:height", (int)cfg->height},
        {"prep:hor_stride", m->hor_stride}, {"prep:ver_stride", m->ver_stride},
        {"prep:format", MPP_FMT_YUV420SP},
        {"rc:mode", MPP_ENC_RC_MODE_VBR}, {"rc:gop", fps},
        {"rc:fps_in_flex", 0}, {"rc:fps_in_num", fps}, {"rc:fps_in_denorm", 1},
        {"rc:fps_out_flex", 0}, {"rc:fps_out_num", fps}, {"rc:fps_out_denorm", 1},
        {"rc:qp_init", 24}, {"rc:qp_min", 14}, {"rc:qp_max", 40},
        {"rc:qp_min_i", 14}, {"rc:qp_max_i", 36},
        {"codec:type", MPP_VIDEO_CodingAVC},
        {"h264:profile", profile}, {"h264:level", 51},
        {"h264:cabac_en", profile != 66}, {"h264:cabac_idc", 0},
        {"h264:trans8x8", profile >= 100},
    };
    for (size_t i = 0; i < sizeof(opts) / sizeof(opts[0]); i++)
        mpp_enc_cfg_set_s32(m->enc, opts[i].key, opts[i].value);
    if (set_rate(m, cfg->bitrate_bps ? cfg->bitrate_bps : 14000000)) goto fail;

    MppEncHeaderMode header = MPP_ENC_HEADER_MODE_EACH_IDR;
    m->mpi->control(m->ctx, MPP_ENC_SET_HEADER_MODE, &header);

    size_t size = (size_t)m->hor_stride * (size_t)m->ver_stride * 3 / 2;
    if (mpp_buffer_group_get_internal(&m->group, MPP_BUFFER_TYPE_DRM) != MPP_OK ||
        mpp_buffer_get(m->group, &m->nv12, size) != MPP_OK)
        goto fail;
    im_handle_param_t param = {.width = (uint32_t)m->hor_stride,
                               .height = (uint32_t)m->ver_stride,
                               .format = RK_FORMAT_YCbCr_420_SP};
    m->nv12_h = importbuffer_fd(mpp_buffer_get_fd(m->nv12), &param);
    if (!m->nv12_h) goto fail;
    return m;
fail:
    tr_mpp_destroy(m);
    return NULL;
}

int tr_mpp_set_bitrate(void *ctx, uint32_t bitrate_bps) {
    return set_rate(ctx, bitrate_bps);
}

static int rga_format(uint32_t fourcc) {
    switch (fourcc) {
    case DRM_FORMAT_XBGR8888:
    case DRM_FORMAT_ABGR8888: return RK_FORMAT_RGBA_8888;
    case DRM_FORMAT_NV12: return RK_FORMAT_YCbCr_420_SP;
    default: return RK_FORMAT_BGRA_8888; /* RGA3 wants BGRA even for XRGB */
    }
}

static rga_buffer_handle_t import_source(mpp_t *m, const tr_frame_t *f,
                                         int stride_px, int height, int format) {
    for (int i = 0; i < NSRC; i++)
        if (m->src[i].h && m->src[i].id == f->dmabuf_id) return m->src[i].h;
    im_handle_param_t param = {.width = (uint32_t)stride_px, .height = (uint32_t)height,
                               .format = (uint32_t)format};
    rga_buffer_handle_t h = importbuffer_fd(f->dmabuf_fd, &param);
    if (!h) return 0;
    if (m->src[m->src_next].h) releasebuffer_handle(m->src[m->src_next].h);
    m->src[m->src_next].h = h;
    m->src[m->src_next].id = f->dmabuf_id;
    m->src_next = (m->src_next + 1) % NSRC;
    return h;
}

/* Fill the NV12 buffer from the frame. */
static int convert(mpp_t *m, const tr_frame_t *f) {
    int format = rga_format(f->drm_format);
    int rot = f->is_dmabuf ? tr_kms_rotation() : 0; /* SHM arrives already rotated */
    bool swap = rot == 90 || rot == 270;
    int w = (int)(swap ? f->height : f->width);
    int h = (int)(swap ? f->width : f->height);
    rga_buffer_t src;

#ifdef TAILREMOTE_PORTAL_MPP
    /* PipeWire/wlroots buffers may be tiled (AFBC), offset or flipped, which RGA
     * would read as garbage. Failing makes the host switch to shared memory. */
    if (f->is_dmabuf && (f->drm_modifier != DRM_FORMAT_MOD_LINEAR || f->y_invert ||
                         f->dmabuf_num_planes != 1 || f->dmabuf_plane_offsets[0] != 0))
        return -1;
#endif

    if (f->is_dmabuf) {
        int stride_px = (int)f->dmabuf_plane_strides[0] / 4;
        rga_buffer_handle_t handle = import_source(m, f, stride_px, h, format);
        if (!handle) return -1;
        src = wrapbuffer_handle_t(handle, w, h, stride_px, h, format);
    } else {
        size_t need = (size_t)f->stride * f->height;
        if (!f->shm_data || format == RK_FORMAT_YCbCr_420_SP) return -1;
        if (need > m->upload_size) {
            if (m->upload) mpp_buffer_put(m->upload);
            m->upload = NULL;
            m->upload_size = 0;
            if (mpp_buffer_get(m->group, &m->upload, need) != MPP_OK) return -1;
            m->upload_size = need;
        }
        memcpy(mpp_buffer_get_ptr(m->upload), f->shm_data, need);
        src = wrapbuffer_fd_t(mpp_buffer_get_fd(m->upload), w, h, (int)f->stride / 4, h, format);
    }

    int usage = IM_SYNC;
    if (rot == 90) usage |= IM_HAL_TRANSFORM_ROT_90;
    if (rot == 180) usage |= IM_HAL_TRANSFORM_ROT_180;
    if (rot == 270) usage |= IM_HAL_TRANSFORM_ROT_270;
    rga_buffer_t dst = wrapbuffer_handle_t(m->nv12_h, (int)m->cfg.width, (int)m->cfg.height,
                                           m->hor_stride, m->ver_stride,
                                           RK_FORMAT_YCbCr_420_SP);
    rga_buffer_t none;
    memset(&none, 0, sizeof(none));
    im_rect srect = {0, 0, w, h};
    im_rect drect = {0, 0, (int)m->cfg.width, (int)m->cfg.height};
    im_rect empty = {0, 0, 0, 0};
    IM_STATUS st = improcess(src, dst, none, srect, drect, empty, usage);
    if (st != IM_STATUS_SUCCESS) {
        fprintf(stderr, "[TailRemote:mpp] RGA failed: %s\n", imStrError(st));
        return -1;
    }
    return 0;
}

static bool has_idr(const uint8_t *p, size_t n) {
    for (size_t i = 0; i + 3 < n; i++)
        if (!p[i] && !p[i + 1] && p[i + 2] == 1 && (p[i + 3] & 0x1f) == 5) return true;
    return false;
}

int tr_mpp_encode(void *ctx, const tr_frame_t *frame, bool force_idr) {
    mpp_t *m = ctx;
    if (convert(m, frame)) return -1;
    if (force_idr && m->mpi->control(m->ctx, MPP_ENC_SET_IDR_FRAME, NULL) != MPP_OK) return -1;

    MppFrame in = NULL;
    if (mpp_frame_init(&in) != MPP_OK) return -1;
    mpp_frame_set_width(in, m->cfg.width);
    mpp_frame_set_height(in, m->cfg.height);
    mpp_frame_set_hor_stride(in, (RK_U32)m->hor_stride);
    mpp_frame_set_ver_stride(in, (RK_U32)m->ver_stride);
    mpp_frame_set_fmt(in, MPP_FMT_YUV420SP);
    mpp_frame_set_buffer(in, m->nv12);
    mpp_frame_set_pts(in, frame->pts_us);
    int rc = m->mpi->encode_put_frame(m->ctx, in) == MPP_OK ? 0 : -1;
    mpp_frame_deinit(&in);
    if (rc) return rc;

    MppPacket packet = NULL;
    if (m->mpi->encode_get_packet(m->ctx, &packet) != MPP_OK || !packet) return -1;
    tr_encoded_pkt_t out = {.data = mpp_packet_get_pos(packet),
                            .size = mpp_packet_get_length(packet),
                            .pts_us = frame->pts_us};
    out.is_keyframe = has_idr(out.data, out.size);
    if (out.size) m->cb(&out, m->userdata);
    mpp_packet_deinit(&packet);
    return 0;
}
