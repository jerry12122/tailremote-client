/* Compositor-specific features of the upstream host that this build leaves out. */
#include "tr_input.h"
#include "tr_omarchy.h"
#include "tr_wayland_dnd.h"
#include "capture/drm/tr_capture_hdr_display.h"
#include "capture/tr_portal_session.h"
#include "panel/tr_panel.h"
#include "panel/tr_panel_state.h"
#include "util/tr_hypr.h"

#include <string.h>

bool tr_capture_display_hdr(const tr_display_t *display) { (void)display; return false; }
tr_portal_vdisp_caps_t tr_portal_detect_vdisp_caps(void) {
    tr_portal_vdisp_caps_t caps;
    memset(&caps, 0, sizeof(caps));
    return caps;
}
int tr_drop_target_probe(double norm_x, double norm_y, const char *display_id,
                         tr_drop_target_t *out) {
    (void)norm_x; (void)norm_y; (void)display_id; (void)out;
    return -1;
}
int tr_drop_target_resolve_tracked_window(const char *window_id, int rel_x, int rel_y,
                                          int orig_w, int orig_h, double *out_nx,
                                          double *out_ny, char *out_display,
                                          size_t out_display_cap) {
    (void)window_id; (void)rel_x; (void)rel_y; (void)orig_w; (void)orig_h;
    (void)out_nx; (void)out_ny; (void)out_display; (void)out_display_cap;
    return -1;
}
tr_wl_dnd_result_t tr_wayland_dnd_drop(double norm_x, double norm_y, const char *display_id,
                                       const char *uri_list, size_t uri_len) {
    (void)norm_x; (void)norm_y; (void)display_id; (void)uri_list; (void)uri_len;
    return TR_WL_DND_UNAVAILABLE;
}
int tr_omarchy_notify(const char *title, const char *body) { (void)title; (void)body; return -1; }
bool tr_omarchy_read_theme(tr_omarchy_theme_t *out) { (void)out; return false; }
void tr_sleep_inhibit_init(tr_sleep_inhibit_t *inh) { inh->pid = -1; inh->pipe_fd = -1; }
void tr_sleep_inhibit_set(tr_sleep_inhibit_t *inh, bool active) { (void)inh; (void)active; }
bool tr_hypr_detect(void) { return false; }
int tr_panel_run(const tr_panel_config_t *cfg) { (void)cfg; return 1; }
int tr_panel_render_preview(const tr_panel_config_t *cfg) { (void)cfg; return 1; }
bool tr_panel_autostart_is_enabled(void) { return false; }
tr_capture_backend_t tr_capture_detect_backend(void) { return TR_CAPTURE_BACKEND_NONE; }
