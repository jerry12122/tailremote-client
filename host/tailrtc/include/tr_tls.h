/* TLS 1.2 server for the Direct (LAN / VPN) listener, on the bundled Mbed TLS. */
#ifndef TR_TLS_H
#define TR_TLS_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define TR_TLS_KEY_LEN 32
#define TR_TLS_CERT_MAX 640

typedef struct tr_tls_identity tr_tls_identity_t;
typedef struct tr_tls_conn tr_tls_conn_t;

/* New self-signed P-256 identity. Returns 0 on success. */
int tr_tls_generate(uint8_t key[TR_TLS_KEY_LEN], uint8_t cert[TR_TLS_CERT_MAX], size_t *cert_len);
tr_tls_identity_t *tr_tls_identity_new(const uint8_t key[TR_TLS_KEY_LEN], const uint8_t *cert, size_t cert_len);
void tr_tls_identity_free(tr_tls_identity_t *identity);

/* Handshake on a connected blocking socket; socket timeouts bound it. NULL on failure. */
tr_tls_conn_t *tr_tls_accept(tr_tls_identity_t *identity, uintptr_t socket);
/* Bytes transferred, or <= 0 when the connection is finished. */
int tr_tls_read(tr_tls_conn_t *conn, void *buf, int len);
int tr_tls_write(tr_tls_conn_t *conn, const void *buf, int len);
void tr_tls_close(tr_tls_conn_t *conn);

#ifdef __cplusplus
}
#endif
#endif
