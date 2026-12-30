#pragma once

#include <stdint.h>

/* Clockwise stream rotation from TAILREMOTE_ROTATE: 0, 90, 180 or 270. */
int tr_kms_rotation(void);

void tr_kms_rotate32(const uint8_t *src, uint32_t w, uint32_t h, uint32_t src_stride,
                     uint32_t *dst, int deg);
