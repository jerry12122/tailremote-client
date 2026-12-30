/* Built when PipeWire headers are absent: the session simply has no sound. */
#include "tr_audio.h"

tr_audio_t *tr_audio_create(tr_audio_pkt_cb on_opus_pkt, void *userdata) {
    (void)on_opus_pkt; (void)userdata;
    return 0;
}
int tr_audio_start(tr_audio_t *audio) { (void)audio; return -1; }
void tr_audio_stop(tr_audio_t *audio) { (void)audio; }
void tr_audio_destroy(tr_audio_t *audio) { (void)audio; }
