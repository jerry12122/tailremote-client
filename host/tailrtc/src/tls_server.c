#include "tr_tls.h"

#include <stdlib.h>

#include <mbedtls/ecp.h>
#include <mbedtls/pk.h>
#include <mbedtls/ssl.h>
#include <mbedtls/x509_crt.h>

#ifdef _WIN32
#include <winsock2.h>
#include <bcrypt.h>
#else
#include <sys/socket.h>
#include <unistd.h>
#ifdef __APPLE__
#include <stdlib.h>
#else
#include <sys/random.h>
#endif
#endif

struct tr_tls_identity {
    mbedtls_pk_context key;
    mbedtls_x509_crt cert;
    mbedtls_ssl_config conf;
};

struct tr_tls_conn {
    mbedtls_ssl_context ssl;
    uintptr_t socket;
};

static int tls_random(void *ctx, unsigned char *out, size_t len)
{
    (void)ctx;
#ifdef _WIN32
    return BCryptGenRandom(NULL, out, (ULONG)len, BCRYPT_USE_SYSTEM_PREFERRED_RNG) == 0 ? 0 : -1;
#elif defined(__APPLE__)
    arc4random_buf(out, len);
    return 0;
#else
    return getrandom(out, len, 0) == (ssize_t)len ? 0 : -1;
#endif
}

tr_tls_identity_t *tr_tls_identity_new(const uint8_t key[TR_TLS_KEY_LEN], const uint8_t *cert, size_t cert_len)
{
    tr_tls_identity_t *id = (tr_tls_identity_t *)calloc(1, sizeof(*id));
    if (!id) {
        return NULL;
    }
    mbedtls_pk_init(&id->key);
    mbedtls_x509_crt_init(&id->cert);
    mbedtls_ssl_config_init(&id->conf);

    if (mbedtls_pk_setup(&id->key, mbedtls_pk_info_from_type(MBEDTLS_PK_ECKEY)) != 0 ||
        mbedtls_x509_crt_parse_der(&id->cert, cert, cert_len) != 0) {
        goto fail;
    }
    mbedtls_ecp_keypair *ec = mbedtls_pk_ec(id->key);
    mbedtls_ecp_keypair *pub = mbedtls_pk_ec(id->cert.pk);
    if (mbedtls_ecp_group_load(&ec->MBEDTLS_PRIVATE(grp), MBEDTLS_ECP_DP_SECP256R1) != 0 ||
        mbedtls_mpi_read_binary(&ec->MBEDTLS_PRIVATE(d), key, TR_TLS_KEY_LEN) != 0 ||
        mbedtls_ecp_copy(&ec->MBEDTLS_PRIVATE(Q), &pub->MBEDTLS_PRIVATE(Q)) != 0 ||
        mbedtls_ssl_config_defaults(&id->conf, MBEDTLS_SSL_IS_SERVER, MBEDTLS_SSL_TRANSPORT_STREAM,
                                    MBEDTLS_SSL_PRESET_DEFAULT) != 0) {
        goto fail;
    }
    mbedtls_ssl_conf_rng(&id->conf, tls_random, NULL);
    if (mbedtls_ssl_conf_own_cert(&id->conf, &id->cert, &id->key) != 0) {
        goto fail;
    }
    return id;
fail:
    tr_tls_identity_free(id);
    return NULL;
}

void tr_tls_identity_free(tr_tls_identity_t *id)
{
    if (!id) {
        return;
    }
    mbedtls_ssl_config_free(&id->conf);
    mbedtls_x509_crt_free(&id->cert);
    mbedtls_pk_free(&id->key);
    free(id);
}

static int bio_send(void *ctx, const unsigned char *buf, size_t len)
{
    tr_tls_conn_t *c = (tr_tls_conn_t *)ctx;
    int n = (int)send(c->socket, (const char *)buf, (int)(len > 65536 ? 65536 : len), 0);
    return n > 0 ? n : -1;
}

static int bio_recv(void *ctx, unsigned char *buf, size_t len)
{
    tr_tls_conn_t *c = (tr_tls_conn_t *)ctx;
    int n = (int)recv(c->socket, (char *)buf, (int)(len > 65536 ? 65536 : len), 0);
    return n >= 0 ? n : -1;
}

tr_tls_conn_t *tr_tls_accept(tr_tls_identity_t *id, uintptr_t socket)
{
    tr_tls_conn_t *c = (tr_tls_conn_t *)calloc(1, sizeof(*c));
    if (!c) {
        return NULL;
    }
    c->socket = socket;
    mbedtls_ssl_init(&c->ssl);
    if (mbedtls_ssl_setup(&c->ssl, &id->conf) != 0) {
        goto fail;
    }
    mbedtls_ssl_set_bio(&c->ssl, c, bio_send, bio_recv, NULL);
    if (mbedtls_ssl_handshake(&c->ssl) != 0) {
        goto fail;
    }
    return c;
fail:
    mbedtls_ssl_free(&c->ssl);
    free(c);
    return NULL;
}

int tr_tls_read(tr_tls_conn_t *c, void *buf, int len)
{
    return mbedtls_ssl_read(&c->ssl, (unsigned char *)buf, (size_t)len);
}

int tr_tls_write(tr_tls_conn_t *c, const void *buf, int len)
{
    return mbedtls_ssl_write(&c->ssl, (const unsigned char *)buf, (size_t)len);
}

void tr_tls_close(tr_tls_conn_t *c)
{
    if (!c) {
        return;
    }
    mbedtls_ssl_close_notify(&c->ssl);
    mbedtls_ssl_free(&c->ssl);
    free(c);
}
