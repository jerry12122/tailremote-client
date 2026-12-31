/*
 * uinput keyboard + absolute pointer (or touch screen): works under any
 * compositor and on the console. Replaces the upstream Wayland/portal input
 * behind tr_input.h. Needs write access to /dev/uinput.
 *
 * Env: TAILREMOTE_SCROLL_SCALE=1.0      scroll speed multiplier
 *      TAILREMOTE_INPUT=touch          left button becomes a finger on a touch screen
 *      TAILREMOTE_INPUT_ROTATE=cw90|ccw90|180   panel orientation vs. the stream
 *
 * ponytail: absolute coordinates span the whole desktop, so with several
 * monitors the pointer is not mapped per display.
 */
#include "tr_input.h"
#include "tr_wayland_dnd.h"

#include <fcntl.h>
#include <linux/input.h>
#include <linux/uinput.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <unistd.h>

#define ABS_RANGE 65535
/* Official-host feel: it scrolls 0.30 Wayland units per browser pixel, and
 * libinput turns 120 high-resolution wheel units into about 10 such units. */
#define HIRES_PER_PX 3.6
#define MOD_CAPSLOCK 16

/* What one viewer is holding; the devices are shared by all of them. */
struct tr_input {
    bool down[KEY_CNT];
    uint32_t synthetic; /* modifier bits pressed on the client's behalf */
    bool zooming;       /* Ctrl held for a pinch gesture */
    bool touching;
};

static struct {
    pthread_mutex_t mu;
    int keyboard, pointer, touch;
    bool down[KEY_CNT];          /* what the devices currently report */
    unsigned short holders[KEY_CNT]; /* viewers holding each key */
    double wheel_x, wheel_y;
    bool caps_led;
    int tracking_id;
    bool touching;
} g = {.mu = PTHREAD_MUTEX_INITIALIZER, .keyboard = -1, .pointer = -1, .touch = -1};

static uint32_t dom_code_to_evdev(const char *code) {
    if (!code || !code[0]) {
        return 0;
    }

    /* Fast path: KeyA..KeyZ */
    if (strncmp(code, "Key", 3) == 0 && code[3] >= 'A' && code[3] <= 'Z' && code[4] == '\0') {
        static const uint16_t k_letters[26] = {
            30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50,
            49, 24, 25, 16, 19, 31, 20, 22, 47, 17, 45, 21, 44,
        };
        return k_letters[code[3] - 'A'];
    }

    /* Fast path: Digit0..Digit9 */
    if (strncmp(code, "Digit", 5) == 0 && code[5] >= '0' && code[5] <= '9' && code[6] == '\0') {
        return code[5] == '0' ? 11u : (uint32_t)(2 + (code[5] - '1'));
    }

    /* Fast path: Numpad0..Numpad9 */
    if (strncmp(code, "Numpad", 6) == 0 && code[6] >= '0' && code[6] <= '9' && code[7] == '\0') {
        static const uint16_t k_numpad[10] = {
            82, 79, 80, 81, 75, 76, 77, 71, 72, 73,
        };
        return k_numpad[code[6] - '0'];
    }

    /* Fast path: F1..F24 */
    if (code[0] == 'F' && code[1] >= '1' && code[1] <= '9') {
        int n = 0;
        if (code[2] == '\0') {
            n = code[1] - '0';
        } else if (code[2] >= '0' && code[2] <= '9' && code[3] == '\0') {
            n = (code[1] - '0') * 10 + (code[2] - '0');
        }
        if (n >= 1 && n <= 24) {
            static const uint16_t k_fkeys[24] = {
                59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 87, 88,
                183, 184, 185, 186, 187, 188, 189, 190, 191, 192, 193, 194,
            };
            return k_fkeys[n - 1];
        }
    }

    static const struct {
        const char *name;
        uint16_t keycode;
    } k_table[] = {
        {"Escape",            1},
        {"Minus",             12},
        {"Equal",             13},
        {"Backspace",         14},
        {"Tab",               15},
        {"BracketLeft",       26},
        {"BracketRight",      27},
        {"Enter",             28},
        {"ControlLeft",       29},
        {"Semicolon",         39},
        {"Quote",             40},
        {"Backquote",         41},
        {"ShiftLeft",         42},
        {"Backslash",         43},
        {"IntlHash",          43},
        {"Comma",             51},
        {"Period",            52},
        {"Slash",             53},
        {"ShiftRight",        54},
        {"NumpadMultiply",    55},
        {"AltLeft",           56},
        {"Space",             57},
        {"CapsLock",          58},
        {"NumLock",           69},
        {"ScrollLock",        70},
        {"NumpadSubtract",    74},
        {"NumpadAdd",         78},
        {"NumpadDecimal",     83},
        {"IntlBackslash",     86},
        {"IntlRo",            89},
        {"Convert",           92},
        {"KanaMode",          93},
        {"NonConvert",        94},
        {"NumpadEnter",       96},
        {"ControlRight",      97},
        {"NumpadDivide",      98},
        {"PrintScreen",       99},
        {"AltRight",          100},
        {"Home",              102},
        {"ArrowUp",           103},
        {"PageUp",            104},
        {"ArrowLeft",         105},
        {"ArrowRight",        106},
        {"End",               107},
        {"ArrowDown",         108},
        {"PageDown",          109},
        {"Insert",            110},
        {"Delete",            111},
        {"AudioVolumeMute",   113},
        {"AudioVolumeDown",   114},
        {"AudioVolumeUp",     115},
        {"NumpadEqual",       117},
        {"Pause",             119},
        {"NumpadComma",       121},
        {"Lang1",             122},
        {"Lang2",             123},
        {"IntlYen",           124},
        {"MetaLeft",          125},
        {"MetaRight",         126},
        {"ContextMenu",       127},
        {"MediaTrackNext",    163},
        {"MediaPlayPause",    164},
        {"MediaTrackPrevious",165},
        {"MediaStop",         166},
    };

    for (size_t i = 0; i < sizeof(k_table) / sizeof(k_table[0]); ++i) {
        if (strcmp(code, k_table[i].name) == 0) {
            return k_table[i].keycode;
        }
    }
    return 0;
}

static void emit(int fd, int type, int code, int value) {
    struct input_event ev = {.type = (uint16_t)type, .code = (uint16_t)code, .value = value};
    if (fd >= 0 && write(fd, &ev, sizeof(ev)) != (ssize_t)sizeof(ev))
        perror("[TailRemote:uinput] write");
}

static void syn(int fd) { emit(fd, EV_SYN, SYN_REPORT, 0); }

static int open_device(const char *name, void (*setup)(int fd)) {
    int fd = open("/dev/uinput", O_RDWR | O_NONBLOCK | O_CLOEXEC);
    if (fd < 0) { perror("[TailRemote:uinput] /dev/uinput"); return -1; }
    setup(fd);
    struct uinput_setup us = {.id = {.bustype = BUS_VIRTUAL, .vendor = 0x1d6b, .product = 0x0104}};
    snprintf(us.name, sizeof(us.name), "%s", name);
    if (ioctl(fd, UI_DEV_SETUP, &us) < 0 || ioctl(fd, UI_DEV_CREATE) < 0) {
        perror("[TailRemote:uinput] create");
        close(fd);
        return -1;
    }
    return fd;
}

static void abs_axis(int fd, int code, int max) {
    struct uinput_abs_setup a = {.code = (uint16_t)code, .absinfo = {.maximum = max}};
    ioctl(fd, UI_ABS_SETUP, &a);
}

static void setup_keyboard(int fd) {
    ioctl(fd, UI_SET_EVBIT, EV_KEY);
    for (int code = 1; code < 256; code++) ioctl(fd, UI_SET_KEYBIT, code);
    ioctl(fd, UI_SET_EVBIT, EV_LED);
    ioctl(fd, UI_SET_LEDBIT, LED_CAPSL);
}

static void setup_pointer(int fd) {
    ioctl(fd, UI_SET_EVBIT, EV_KEY);
    ioctl(fd, UI_SET_KEYBIT, BTN_LEFT);
    ioctl(fd, UI_SET_KEYBIT, BTN_RIGHT);
    ioctl(fd, UI_SET_KEYBIT, BTN_MIDDLE);
    ioctl(fd, UI_SET_KEYBIT, BTN_SIDE);
    ioctl(fd, UI_SET_KEYBIT, BTN_EXTRA);
    ioctl(fd, UI_SET_EVBIT, EV_REL);
    ioctl(fd, UI_SET_RELBIT, REL_WHEEL);
    ioctl(fd, UI_SET_RELBIT, REL_HWHEEL);
    ioctl(fd, UI_SET_RELBIT, REL_WHEEL_HI_RES);
    ioctl(fd, UI_SET_RELBIT, REL_HWHEEL_HI_RES);
    ioctl(fd, UI_SET_EVBIT, EV_ABS);
    abs_axis(fd, ABS_X, ABS_RANGE);
    abs_axis(fd, ABS_Y, ABS_RANGE);
}

static void setup_touch(int fd) {
    ioctl(fd, UI_SET_EVBIT, EV_KEY);
    ioctl(fd, UI_SET_KEYBIT, BTN_TOUCH);
    ioctl(fd, UI_SET_EVBIT, EV_ABS);
    ioctl(fd, UI_SET_PROPBIT, INPUT_PROP_DIRECT);
    abs_axis(fd, ABS_X, ABS_RANGE);
    abs_axis(fd, ABS_Y, ABS_RANGE);
    abs_axis(fd, ABS_MT_SLOT, 0);
    abs_axis(fd, ABS_MT_TRACKING_ID, 65535);
    abs_axis(fd, ABS_MT_POSITION_X, ABS_RANGE);
    abs_axis(fd, ABS_MT_POSITION_Y, ABS_RANGE);
}

/* Devices live as long as the process: compositors need a moment to adopt a new
 * one, so creating them per session would drop the first events. */
static void open_devices(void) {
    g.keyboard = open_device("TailRemote keyboard", setup_keyboard);
    g.pointer = open_device("TailRemote pointer", setup_pointer);
    const char *mode = getenv("TAILREMOTE_INPUT");
    if (mode && strcmp(mode, "touch") == 0)
        g.touch = open_device("TailRemote touch", setup_touch);
}

tr_input_t *tr_input_create(void) {
    static pthread_once_t once = PTHREAD_ONCE_INIT;
    pthread_once(&once, open_devices);
    return calloc(1, sizeof(tr_input_t));
}

tr_input_t *tr_input_create_for_display(const char *display_id) {
    (void)display_id;
    return tr_input_create();
}

/* A key stays down until the last viewer holding it lets go. */
static void set_key(tr_input_t *in, int fd, int code, bool down) {
    if (code <= 0 || code >= KEY_CNT || in->down[code] == down) return;
    in->down[code] = down;
    g.holders[code] += down ? 1 : -1;
    down = g.holders[code] > 0;
    if (g.down[code] == down) return;
    g.down[code] = down;
    emit(fd, EV_KEY, code, down);
    syn(fd);
}

void tr_kms_map_point(const char *rotate, double *x, double *y) {
    double u = *x < 0 ? 0 : *x > 1 ? 1 : *x;
    double v = *y < 0 ? 0 : *y > 1 ? 1 : *y;
    *x = u;
    *y = v;
    if (!rotate) return;
    if (strcmp(rotate, "cw90") == 0) { *x = v; *y = 1 - u; }
    else if (strcmp(rotate, "ccw90") == 0) { *x = 1 - v; *y = u; }
    else if (strcmp(rotate, "180") == 0) { *x = 1 - u; *y = 1 - v; }
}

static void move_locked(double nx, double ny) {
    tr_kms_map_point(getenv("TAILREMOTE_INPUT_ROTATE"), &nx, &ny);
    int x = (int)(nx * ABS_RANGE + 0.5), y = (int)(ny * ABS_RANGE + 0.5);
    if (g.touching) {
        emit(g.touch, EV_ABS, ABS_MT_POSITION_X, x);
        emit(g.touch, EV_ABS, ABS_MT_POSITION_Y, y);
    }
    if (g.touch >= 0) {
        emit(g.touch, EV_ABS, ABS_X, x);
        emit(g.touch, EV_ABS, ABS_Y, y);
        if (g.touching) syn(g.touch);
    }
    emit(g.pointer, EV_ABS, ABS_X, x);
    emit(g.pointer, EV_ABS, ABS_Y, y);
    syn(g.pointer);
}

static void touch_locked(bool down) {
    if (down == g.touching) return;
    g.touching = down;
    emit(g.touch, EV_ABS, ABS_MT_SLOT, 0);
    emit(g.touch, EV_ABS, ABS_MT_TRACKING_ID, down ? ++g.tracking_id : -1);
    emit(g.touch, EV_KEY, BTN_TOUCH, down);
    syn(g.touch);
}

void tr_input_mouse_move(tr_input_t *in, double norm_x, double norm_y) {
    if (!in) return;
    pthread_mutex_lock(&g.mu);
    move_locked(norm_x, norm_y);
    pthread_mutex_unlock(&g.mu);
}

/* button_index follows the browser: 0 left, 1 middle, 2 right, 3 back, 4 forward. */
void tr_input_mouse_button(tr_input_t *in, uint32_t button_index, bool down) {
    static const int codes[5] = {BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, BTN_SIDE, BTN_EXTRA};
    if (!in || button_index >= 5) return;
    pthread_mutex_lock(&g.mu);
    if (button_index == 0 && g.touch >= 0) {
        in->touching = down;
        touch_locked(down);
    } else set_key(in, g.pointer, codes[button_index], down);
    pthread_mutex_unlock(&g.mu);
}

/* Browser deltas are pixels, positive meaning down/right; REL_WHEEL is positive up. */
static void scroll_axis(double *acc, double delta, int sign, int hires_code, int code) {
    const char *env = getenv("TAILREMOTE_SCROLL_SCALE");
    double scale = env && atof(env) > 0 ? atof(env) : 1.0;
    int hires = (int)(sign * delta * HIRES_PER_PX * scale);
    if (!hires) return;
    emit(g.pointer, EV_REL, hires_code, hires);
    *acc += hires;
    int notches = (int)(*acc / 120);
    if (notches) {
        *acc -= notches * 120;
        emit(g.pointer, EV_REL, code, notches);
    }
    syn(g.pointer);
}

void tr_input_mouse_wheel(tr_input_t *in, double dx, double dy) {
    if (!in) return;
    pthread_mutex_lock(&g.mu);
    scroll_axis(&g.wheel_y, dy, -1, REL_WHEEL_HI_RES, REL_WHEEL);
    scroll_axis(&g.wheel_x, dx, 1, REL_HWHEEL_HI_RES, REL_HWHEEL);
    pthread_mutex_unlock(&g.mu);
}

static const struct { uint32_t bit; int left, right; } k_mods[] = {
    {TR_MOD_SHIFT, KEY_LEFTSHIFT, KEY_RIGHTSHIFT},
    {TR_MOD_CTRL, KEY_LEFTCTRL, KEY_RIGHTCTRL},
    {TR_MOD_ALT, KEY_LEFTALT, KEY_RIGHTALT},
    {TR_MOD_META, KEY_LEFTMETA, KEY_RIGHTMETA},
};

/* Pinch is Ctrl + scroll, as the official host does it. */
void tr_input_magnify(tr_input_t *in, tr_magnify_phase_t phase,
                      bool has_pos, double norm_x, double norm_y, double amount) {
    if (!in) return;
    pthread_mutex_lock(&g.mu);
    if (phase == TR_MAGNIFY_END) {
        if (in->zooming) set_key(in, g.keyboard, KEY_LEFTCTRL, false);
        in->zooming = false;
    } else {
        if (has_pos) move_locked(norm_x, norm_y);
        if (!in->zooming && !in->down[KEY_LEFTCTRL]) {
            set_key(in, g.keyboard, KEY_LEFTCTRL, true);
            in->zooming = true;
        }
        double a = amount > 4 ? 4 : amount < -4 ? -4 : amount;
        /* -a*100 Wayland units, expressed in browser pixels. */
        scroll_axis(&g.wheel_y, -a * 100 / 0.30, -1, REL_WHEEL_HI_RES, REL_WHEEL);
    }
    pthread_mutex_unlock(&g.mu);
}

/* The compositor reports its CapsLock state through the keyboard LED. */
static void sync_capslock_locked(tr_input_t *in, bool want) {
    struct input_event ev;
    while (g.keyboard >= 0 && read(g.keyboard, &ev, sizeof(ev)) == (ssize_t)sizeof(ev))
        if (ev.type == EV_LED && ev.code == LED_CAPSL) g.caps_led = ev.value != 0;
    if (g.caps_led == want) return;
    set_key(in, g.keyboard, KEY_CAPSLOCK, true);
    set_key(in, g.keyboard, KEY_CAPSLOCK, false);
    g.caps_led = want; /* in case nothing writes LEDs back */
}

void tr_input_key(tr_input_t *in, const char *dom_code, bool down, uint8_t mods) {
    int code = (int)dom_code_to_evdev(dom_code);
    if (!in || !code) return;
    pthread_mutex_lock(&g.mu);
    bool is_mod = false;
    for (int i = 0; i < 4; i++) is_mod |= code == k_mods[i].left || code == k_mods[i].right;
    /* On-screen keyboards send modifier flags without the modifier key itself. */
    if (down && !is_mod && code != KEY_CAPSLOCK)
        sync_capslock_locked(in, (mods & MOD_CAPSLOCK) != 0);
    if (down && !is_mod) {
        for (int i = 0; i < 4; i++)
            if ((mods & k_mods[i].bit) && !in->down[k_mods[i].left] && !in->down[k_mods[i].right]) {
                set_key(in, g.keyboard, k_mods[i].left, true);
                in->synthetic |= k_mods[i].bit;
            }
    }
    set_key(in, g.keyboard, code, down);
    if (!down && !is_mod) {
        for (int i = 0; i < 4; i++)
            if (in->synthetic & k_mods[i].bit) set_key(in, g.keyboard, k_mods[i].left, false);
        in->synthetic = 0;
    }
    pthread_mutex_unlock(&g.mu);
}

/* uinput only knows keycodes, so anything beyond ASCII goes through the
 * clipboard. ponytail: assumes Ctrl+V pastes (terminals want Ctrl+Shift+V) and
 * leaves the text in the remote clipboard. */
static bool paste_non_ascii(tr_input_t *in, const char *text) {
    const char *c = text;
    while (*c && !(*c & 0x80)) c++;
    if (!*c) return false;
    if (tr_clipboard_write("text/plain;charset=utf-8", (const uint8_t *)text, strlen(text)) != 0) {
        fprintf(stderr, "[TailRemote:uinput] non-ASCII text needs wl-clipboard\n");
        return true;
    }
    usleep(50000); /* let wl-copy claim the selection */
    pthread_mutex_lock(&g.mu);
    bool ctrl = in->down[KEY_LEFTCTRL];
    set_key(in, g.keyboard, KEY_LEFTCTRL, true);
    set_key(in, g.keyboard, KEY_V, true);
    set_key(in, g.keyboard, KEY_V, false);
    if (!ctrl) set_key(in, g.keyboard, KEY_LEFTCTRL, false);
    pthread_mutex_unlock(&g.mu);
    return true;
}

/* ponytail: ASCII assumes a US layout on the host. */
void tr_input_text(tr_input_t *in, const char *utf8_text) {
    static const char plain[] = "`1234567890-=[]\\;',./ \t\n";
    static const char shifted[] = "~!@#$%^&*()_+{}|:\"<>?";
    static const int codes[] = {KEY_GRAVE, KEY_1, KEY_2, KEY_3, KEY_4, KEY_5, KEY_6, KEY_7,
        KEY_8, KEY_9, KEY_0, KEY_MINUS, KEY_EQUAL, KEY_LEFTBRACE, KEY_RIGHTBRACE, KEY_BACKSLASH,
        KEY_SEMICOLON, KEY_APOSTROPHE, KEY_COMMA, KEY_DOT, KEY_SLASH, KEY_SPACE, KEY_TAB,
        KEY_ENTER};
    if (!in || !utf8_text || paste_non_ascii(in, utf8_text)) return;
    pthread_mutex_lock(&g.mu);
    for (const char *c = utf8_text; *c; c++) {
        int code = 0;
        bool shift = false;
        const char *hit;
        if ((*c >= 'a' && *c <= 'z') || (*c >= 'A' && *c <= 'Z')) {
            char name[] = {'K', 'e', 'y', (char)(*c & ~0x20), 0};
            code = (int)dom_code_to_evdev(name);
            shift = !(*c & 0x20);
        } else if ((hit = strchr(shifted, *c))) {
            code = codes[hit - shifted];
            shift = true;
        } else if ((hit = strchr(plain, *c))) {
            code = codes[hit - plain];
        }
        if (!code) continue;
        bool held = in->down[KEY_LEFTSHIFT];
        if (shift) set_key(in, g.keyboard, KEY_LEFTSHIFT, true);
        set_key(in, g.keyboard, code, true);
        set_key(in, g.keyboard, code, false);
        if (shift && !held) set_key(in, g.keyboard, KEY_LEFTSHIFT, false);
    }
    pthread_mutex_unlock(&g.mu);
}

void tr_input_release_all(tr_input_t *in) {
    if (!in) return;
    pthread_mutex_lock(&g.mu);
    for (int code = 1; code < KEY_CNT; code++)
        if (in->down[code]) set_key(in, code >= BTN_MISC && code < BTN_JOYSTICK ? g.pointer : g.keyboard,
                                    code, false);
    if (in->touching) touch_locked(false);
    in->touching = false;
    in->synthetic = 0;
    in->zooming = false;
    pthread_mutex_unlock(&g.mu);
}

void tr_input_destroy(tr_input_t *in) {
    tr_input_release_all(in);
    free(in);
}

void tr_input_set_output(tr_input_t *in, const char *display_id) { (void)in; (void)display_id; }
void tr_input_set_portal_stream(tr_input_t *in, struct tr_portal_session *portal, uint32_t node) {
    (void)in; (void)portal; (void)node;
}
void tr_input_set_portal_session(tr_input_t *in, struct tr_portal_session *portal) {
    (void)in; (void)portal;
}
void tr_input_set_idle_inhibit(tr_input_t *in, bool active) { (void)in; (void)active; }
