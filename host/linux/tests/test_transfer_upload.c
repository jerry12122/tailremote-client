/* Uploads into a throwaway HOME: nothing already there is overwritten or merged into, and the
 * returned paths name the file that was actually written (the clipboard is built from them).
 * From host/linux (the repo's CTest setup does not configure, so it is built by hand):
 *   gcc -D_GNU_SOURCE -Iinclude -Isrc -I../shared -ffunction-sections -Wl,--gc-sections -pthread \
 *     tests/test_transfer_upload.c src/transfer/tr_transfer.c src/transfer/tr_transfer_clipboard.c \
 *     src/tailhttp/tailhttp_request.c -o /tmp/t && /tmp/t */
#include "transfer/tr_transfer_internal.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

static int failed;
#define OK(cond) do { if (!(cond)) { printf("FAIL line %d: %s\n", __LINE__, #cond); failed = 1; } } while (0)

static char home[PATH_MAX];

static const char *at(const char *rel) {
    static char path[2 * PATH_MAX];
    snprintf(path, sizeof(path), "%s/%s", home, rel);
    return path;
}

static void write_text(const char *path, const char *text) {
    FILE *f = fopen(path, "w");
    OK(f != NULL);
    if (!f) return;
    fputs(text, f);
    fclose(f);
}

static int holds(const char *rel, const char *text) {
    char buf[64] = {0};
    FILE *f = fopen(at(rel), "r");
    if (!f) return 0;
    size_t n = fread(buf, 1, sizeof(buf) - 1, f);
    fclose(f);
    return n == strlen(text) && strcmp(buf, text) == 0;
}

/* Returns the response path, or "" when refused. `rel` is percent-encoded, as the web sends it. */
static const char *upload(tr_transfer_t *t, const char *dest, const char *tid, const char *name,
                          const char *rel, const char *body) {
    static char out[1536];
    tr_upload_handle_t h;
    int status = 0;
    char err[256] = {0};
    out[0] = '\0';
    if (tr_transfer_begin_upload(t, name, dest, rel, tid, NULL, body == NULL, &h, &status, err, sizeof(err))) return out;
    if (body) OK(write(h.fd, body, strlen(body)) == (ssize_t)strlen(body));
    OK(tr_transfer_finish_upload(t, &h) == 0);
    snprintf(out, sizeof(out), "%s", h.rel_path);
    return out;
}

int main(void) {
    char base[] = "/tmp/tr-upload-test-XXXXXX";
    OK(mkdtemp(base) != NULL);
    snprintf(home, sizeof(home), "%s", base);
    setenv("HOME", home, 1);
    setenv("XDG_RUNTIME_DIR", home, 1);
    tr_transfer_t *t = tr_transfer_create();

    write_text(at(".bashrc"), "mine");
    OK(mkdir(at("proj"), 0755) == 0);
    write_text(at("proj/a.txt"), "mine");

    OK(strcmp(upload(t, "home", "t1", ".bashrc", NULL, "theirs"), ".bashrc (2)") == 0);
    OK(holds(".bashrc", "mine") && holds(".bashrc (2)", "theirs"));

    /* One transfer keeps landing in the same new folder; the old one is left alone. */
    OK(strcmp(upload(t, "home", "t2", "a.txt", "proj%2Fa.txt", "new"), "proj (2)/a.txt") == 0);
    OK(strcmp(upload(t, "home", "t2", "b.txt", "proj%2Fsub%2Fb.txt", "new"), "proj (2)/sub/b.txt") == 0);
    OK(strcmp(upload(t, "home", "t2", "empty", "proj%2Fempty", NULL), "proj (2)/empty") == 0);
    OK(holds("proj/a.txt", "mine") && access(at("proj/sub"), F_OK) != 0);
    OK(strcmp(upload(t, "home", "t3", "a.txt", "proj%2Fa.txt", "new"), "proj (3)/a.txt") == 0);
    /* A file in the way of a folder is not an error either. */
    OK(strcmp(upload(t, "home", "t4", "x", ".bashrc%2Fx", "new"), ".bashrc (3)/x") == 0);

    /* Folder paste: the paths in the response are what the clipboard request sends back. */
    const char *dir = "%E8%B3%87%E6%96%99%E5%A4%BE";
    char rel[256], path[1536];
    snprintf(rel, sizeof(rel), "%s%%2Fsub%%2F%%E7%%94%%B2.txt", dir);
    snprintf(path, sizeof(path), "%s", upload(t, "clipboard", "c1", "x", rel, "body"));
    OK(strcmp(path, "c1/資料夾/sub/甲.txt") == 0);
    snprintf(rel, sizeof(rel), "%s%%2Fempty", dir);
    OK(strcmp(upload(t, "clipboard", "c1", "empty", rel, NULL), "c1/資料夾/empty") == 0);
    const char *roots[] = {"c1/資料夾"};
    char *uris = NULL, err[256] = {0};
    size_t len = 0;
    OK(tr_transfer_build_uri_list(t, roots, 1, &uris, &len, err, sizeof(err)) == 0);
    free(uris);

    /* The fallback when a drag ends on nothing moves the folder home, beside any same-named one. */
    OK(mkdir(at("資料夾"), 0755) == 0);
    OK(tr_transfer_move_staged_to_home(t, roots, 1) == 1);
    OK(holds("資料夾 (2)/sub/甲.txt", "body"));

    tr_transfer_destroy(t);
    char cmd[PATH_MAX + 16];
    snprintf(cmd, sizeof(cmd), "rm -rf '%s'", home);
    if (system(cmd)) puts("cleanup failed");
    if (!failed) puts("all passed");
    return failed;
}
