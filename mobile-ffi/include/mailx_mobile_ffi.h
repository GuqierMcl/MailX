#ifndef MAILX_MOBILE_FFI_H
#define MAILX_MOBILE_FFI_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/**
 * Callback invoked by Rust whenever a CoreEvent is emitted.
 * The JSON payload pointer is only valid for the duration of the callback;
 * copy it synchronously if needed across threads.
 */
typedef void (*MailxEventCallback)(const char *event_json);

/**
 * Platform SecretStore callbacks (iOS Keychain / Android Keystore).
 *
 * Status codes returned by get/set/delete:
 *   0 = Ok
 *   1 = Locked (device locked / biometric required)
 *   2 = Unavailable (keystore unavailable)
 *   3 = Failed (other non-specific storage failure; never return raw OS strings)
 *
 * For get:
 *   On status 0, set *out_value to NULL when key is absent, or to a
 *   heap-allocated NUL-terminated UTF-8 string released via free_str_cb.
 */
typedef int32_t (*MailxSecretGetCallback)(const char *key, char **out_value);
typedef int32_t (*MailxSecretSetCallback)(const char *key, const char *value);
typedef int32_t (*MailxSecretDeleteCallback)(const char *key);
typedef void (*MailxHostStringFreeCallback)(char *ptr);

/**
 * Binary response returned by mailx_body_fetch for isolated WebView rendering.
 * Release with mailx_body_response_free.
 */
typedef struct MailxBodyResponse {
    uint16_t status;
    char *mime_type;
    char *csp;
    uint8_t *body_ptr;
    size_t body_len;
} MailxBodyResponse;

/** Register or clear (NULL) the asynchronous CoreEvent listener. */
void mailx_set_event_listener(MailxEventCallback callback);

/**
 * Register or clear the host platform SecretStore callbacks.
 * Passing NULL for any callback clears the store and forces mailx_init to fail
 * closed with secretStoreUnavailable.
 */
void mailx_set_secret_store(
    MailxSecretGetCallback get_cb,
    MailxSecretSetCallback set_cb,
    MailxSecretDeleteCallback delete_cb,
    MailxHostStringFreeCallback free_str_cb
);

/**
 * Install DER-encoded X.509 root CA certificates from the host OS trust store
 * (for example Android X509TrustManager) into mailx-core's platform TLS
 * fallback connector. Returns the number of certificates accepted.
 */
size_t mailx_install_tls_root_certs(
    const uint8_t *const *certs_ptr,
    const size_t *certs_len,
    size_t count
);

/**
 * Initialize (or idempotently reuse for the same canonical data_dir) the
 * mobile MailxCore host. Returns a newly allocated JSON ApiResult<MobileHostStatus>.
 * Free the returned pointer with mailx_string_free.
 */
char *mailx_init(const char *data_dir);

/**
 * Explicitly shut down the active MailxCore host, releasing the directory lock,
 * background workers, and open body document tokens.
 * Returns a newly allocated JSON ApiResult<bool>. Free with mailx_string_free.
 */
char *mailx_shutdown(void);

/**
 * Invoke a MailX command with an optional JSON object payload (NULL defaults to "{}").
 * Returns a newly allocated JSON ApiResult<T>. Free with mailx_string_free.
 */
char *mailx_invoke(const char *command, const char *payload_json);

/** Free a string returned by mailx_init, mailx_shutdown, or mailx_invoke. */
void mailx_string_free(char *ptr);

/**
 * Fetch an isolated email body document or inline/remote image resource by its
 * bound mailx-body://localhost/... or configured HTTP(S) virtual origin URL.
 * Free the returned struct buffers with mailx_body_response_free.
 */
MailxBodyResponse mailx_body_fetch(const char *url);

/** Release all heap allocations owned by a MailxBodyResponse. */
void mailx_body_response_free(MailxBodyResponse response);

#ifdef __cplusplus
}
#endif

#endif /* MAILX_MOBILE_FFI_H */
