#include <Network/Network.h>
#include <arpa/inet.h>
#include <dispatch/dispatch.h>
#include <netinet/in.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>

/*
 * Minimal C shim over Apple's Network.framework (macOS 11+) for Rimless AWDL P2P.
 *
 * Lifetime / memory-safety invariant:
 *   Each wrapper object (RimlessNwConn, RimlessNwListener, RimlessNwBrowser) carries an
 *   atomic refcount initialized to 2:
 *     - 1 reference owned by the Rust handle (released in `*_close`),
 *     - 1 reference owned by the Network.framework state handler (released strictly when
 *       the terminal `state_cancelled` callback fires on the serial dispatch queue).
 *   `drop_cb(ctx)` is invoked only when the refcount hits 0, guaranteeing zero use-after-free
 *   even under concurrent cancellation or timeouts.
 */

typedef void (*rimless_drop_cb)(void *ctx);

/* ---------- Connection ---------- */

/* state values match nw_connection_state_t (0..=5). */
typedef void (*rimless_conn_state_cb)(void *ctx, int32_t state, int32_t err_code);
/*
 * event_kind:
 *   0 = payload data (`data != NULL`, `len > 0`)
 *   1 = clean EOF (`data == NULL`, `len == 0`)
 *   2 = receive error (`err_code` holds errno / nw_error code)
 */
typedef void (*rimless_conn_recv_cb)(
    void *ctx,
    int32_t event_kind,
    const uint8_t *data,
    size_t len,
    int32_t err_code
);
typedef void (*rimless_conn_send_cb)(void *send_ctx, int32_t err_code);

typedef struct RimlessNwConn {
    nw_connection_t nw;
    dispatch_queue_t queue;
    bool is_udp;
    atomic_bool closed;
    atomic_bool failed;
    atomic_bool recv_started;
    atomic_int refcount;
    void *ctx;
    rimless_conn_state_cb state_cb;
    rimless_conn_recv_cb recv_cb;
    rimless_drop_cb drop_cb;
} RimlessNwConn;

static int32_t extract_nw_error_code(nw_error_t err) {
    if (err == NULL) {
        return 0;
    }
    int32_t code = (int32_t)nw_error_get_error_code(err);
    return code != 0 ? code : -1;
}

static void conn_retain(RimlessNwConn *c) {
    atomic_fetch_add_explicit(&c->refcount, 1, memory_order_relaxed);
}

static void conn_release(RimlessNwConn *c) {
    if (atomic_fetch_sub_explicit(&c->refcount, 1, memory_order_acq_rel) == 1) {
        if (c->drop_cb && c->ctx) {
            c->drop_cb(c->ctx);
        }
        if (c->nw) {
            nw_release(c->nw);
        }
        if (c->queue) {
            dispatch_release(c->queue);
        }
        free(c);
    }
}

static void conn_schedule_recv(RimlessNwConn *c);

static void conn_handle_recv_completion(
    RimlessNwConn *c,
    dispatch_data_t content,
    nw_content_context_t context,
    bool is_complete,
    nw_error_t error
) {
    if (atomic_load_explicit(&c->closed, memory_order_acquire)) {
        conn_release(c);
        return;
    }

    if (content != NULL) {
        const void *buf = NULL;
        size_t len = 0;
        dispatch_data_t mapped = dispatch_data_create_map(content, &buf, &len);
        if (mapped != NULL) {
            if (len > 0 && c->recv_cb) {
                c->recv_cb(c->ctx, 0, (const uint8_t *)buf, len, 0);
            }
            dispatch_release(mapped);
        }
    }

    if (error != NULL) {
        if (!atomic_load_explicit(&c->closed, memory_order_acquire) && c->recv_cb) {
            c->recv_cb(c->ctx, 2, NULL, 0, extract_nw_error_code(error));
        }
        conn_release(c);
        return;
    }

    if (is_complete) {
        if (c->is_udp) {
            /* For UDP, a 0-byte datagram delivers content == NULL with !is_final; only treat
             * content == NULL as EOF when Network.framework marks the context as final. */
            if (content == NULL && context != NULL && nw_content_context_get_is_final(context)) {
                if (c->recv_cb) {
                    c->recv_cb(c->ctx, 1, NULL, 0, 0);
                }
                conn_release(c);
                return;
            }
            /* Schedule next datagram receive. */
            conn_schedule_recv(c);
            conn_release(c);
            return;
        } else {
            /* For TCP stream, is_complete == true signals clean remote FIN (EOF). */
            if (c->recv_cb) {
                c->recv_cb(c->ctx, 1, NULL, 0, 0);
            }
            conn_release(c);
            return;
        }
    }

    conn_schedule_recv(c);
    conn_release(c);
}

static void conn_schedule_recv(RimlessNwConn *c) {
    if (atomic_load_explicit(&c->closed, memory_order_acquire)) {
        return;
    }
    conn_retain(c);
    if (c->is_udp) {
        nw_connection_receive_message(
            c->nw,
            ^(dispatch_data_t content, nw_content_context_t context, bool is_complete, nw_error_t error) {
                conn_handle_recv_completion(c, content, context, is_complete, error);
            }
        );
    } else {
        nw_connection_receive(
            c->nw,
            1,
            65536,
            ^(dispatch_data_t content, nw_content_context_t context, bool is_complete, nw_error_t error) {
                conn_handle_recv_completion(c, content, context, is_complete, error);
            }
        );
    }
}

static nw_parameters_t build_parameters(bool is_udp, bool include_p2p) {
    nw_parameters_t params = NULL;
    if (is_udp) {
        params = nw_parameters_create_secure_udp(
            NW_PARAMETERS_DISABLE_PROTOCOL,
            NW_PARAMETERS_DEFAULT_CONFIGURATION
        );
        if (params) {
            nw_parameters_set_service_class(params, nw_service_class_interactive_voice);
        }
    } else {
        params = nw_parameters_create_secure_tcp(
            NW_PARAMETERS_DISABLE_PROTOCOL,
            ^(nw_protocol_options_t tcp_options) {
                nw_tcp_options_set_no_delay(tcp_options, true);
            }
        );
        if (params) {
            /* Request AC_VO / low-latency AWDL availability windows even when input rides
             * over encrypted TCP_NODELAY fallback (prevents aggressive awdl0 radio sleeping). */
            nw_parameters_set_service_class(params, nw_service_class_interactive_voice);
        }
    }
    if (params) {
        nw_parameters_set_include_peer_to_peer(params, include_p2p);
    }
    return params;
}

static RimlessNwConn *conn_start_internal(
    nw_connection_t nw_owned,
    bool is_udp,
    void *ctx,
    rimless_conn_state_cb state_cb,
    rimless_conn_recv_cb recv_cb,
    rimless_drop_cb drop_cb
) {
    if (!nw_owned) {
        return NULL;
    }

    RimlessNwConn *c = (RimlessNwConn *)calloc(1, sizeof(RimlessNwConn));
    if (!c) {
        nw_release(nw_owned);
        return NULL;
    }

    c->nw = nw_owned;
    c->queue = dispatch_queue_create("io.github.kasaahx.rimless.nw.conn", DISPATCH_QUEUE_SERIAL);
    c->is_udp = is_udp;
    atomic_init(&c->closed, false);
    atomic_init(&c->failed, false);
    atomic_init(&c->recv_started, false);
    /* 1 for Rust handle + 1 for state_cancelled release. */
    atomic_init(&c->refcount, 2);
    c->ctx = ctx;
    c->state_cb = state_cb;
    c->recv_cb = recv_cb;
    c->drop_cb = drop_cb;

    nw_connection_set_queue(c->nw, c->queue);
    nw_connection_set_state_changed_handler(c->nw, ^(nw_connection_state_t state, nw_error_t error) {
        int32_t err_code = extract_nw_error_code(error);

        if (state == nw_connection_state_ready) {
            bool expected = false;
            if (atomic_compare_exchange_strong(&c->recv_started, &expected, true)) {
                conn_schedule_recv(c);
            }
        }

        if (state == nw_connection_state_failed || state == nw_connection_state_cancelled) {
            atomic_store_explicit(&c->failed, true, memory_order_release);
        }

        if (!atomic_load_explicit(&c->closed, memory_order_acquire) && c->state_cb) {
            c->state_cb(c->ctx, (int32_t)state, err_code);
        }

        if (state == nw_connection_state_cancelled) {
            conn_release(c);
        }
    });

    nw_connection_start(c->nw);
    return c;
}

RimlessNwConn *rimless_nw_conn_connect_bonjour(
    const char *service_name,
    const char *service_type,
    const char *domain,
    bool is_udp,
    bool include_p2p,
    void *ctx,
    rimless_conn_state_cb state_cb,
    rimless_conn_recv_cb recv_cb,
    rimless_drop_cb drop_cb
) {
    if (!service_name || !service_type) {
        return NULL;
    }
    const char *dom = (domain && domain[0] != '\0') ? domain : "local.";
    nw_endpoint_t ep = nw_endpoint_create_bonjour_service(service_name, service_type, dom);
    if (!ep) {
        return NULL;
    }
    nw_parameters_t params = build_parameters(is_udp, include_p2p);
    if (!params) {
        nw_release(ep);
        return NULL;
    }
    nw_connection_t nw = nw_connection_create(ep, params);
    nw_release(ep);
    nw_release(params);
    return conn_start_internal(nw, is_udp, ctx, state_cb, recv_cb, drop_cb);
}

RimlessNwConn *rimless_nw_conn_connect_address(
    const struct sockaddr *addr,
    bool is_udp,
    bool include_p2p,
    void *ctx,
    rimless_conn_state_cb state_cb,
    rimless_conn_recv_cb recv_cb,
    rimless_drop_cb drop_cb
) {
    if (!addr) {
        return NULL;
    }
    nw_endpoint_t ep = nw_endpoint_create_address(addr);
    if (!ep) {
        return NULL;
    }
    nw_parameters_t params = build_parameters(is_udp, include_p2p);
    if (!params) {
        nw_release(ep);
        return NULL;
    }
    nw_connection_t nw = nw_connection_create(ep, params);
    nw_release(ep);
    nw_release(params);
    return conn_start_internal(nw, is_udp, ctx, state_cb, recv_cb, drop_cb);
}

RimlessNwConn *rimless_nw_conn_adopt(
    void *raw_nw_conn,
    bool is_udp,
    void *ctx,
    rimless_conn_state_cb state_cb,
    rimless_conn_recv_cb recv_cb,
    rimless_drop_cb drop_cb
) {
    if (!raw_nw_conn) {
        return NULL;
    }
    /* Takes ownership of the retain performed in listener's new_connection_handler. */
    nw_connection_t nw = (nw_connection_t)raw_nw_conn;
    return conn_start_internal(nw, is_udp, ctx, state_cb, recv_cb, drop_cb);
}

void rimless_nw_raw_conn_cancel_and_release(void *raw_nw_conn) {
    if (!raw_nw_conn) {
        return;
    }
    nw_connection_t nw = (nw_connection_t)raw_nw_conn;
    nw_connection_force_cancel(nw);
    nw_release(nw);
}

void rimless_nw_conn_send(
    RimlessNwConn *c,
    const uint8_t *data,
    size_t len,
    void *send_ctx,
    rimless_conn_send_cb send_cb
) {
    if (!c || atomic_load_explicit(&c->closed, memory_order_acquire)) {
        if (send_cb) {
            send_cb(send_ctx, ECANCELED);
        }
        return;
    }

    dispatch_data_t content = NULL;
    if (len > 0 && data != NULL) {
        content = dispatch_data_create(data, len, c->queue, DISPATCH_DATA_DESTRUCTOR_DEFAULT);
    }

    nw_connection_send(
        c->nw,
        content,
        NW_CONNECTION_DEFAULT_MESSAGE_CONTEXT,
        true,
        ^(nw_error_t error) {
            if (send_cb) {
                send_cb(send_ctx, extract_nw_error_code(error));
            }
        }
    );

    if (content != NULL) {
        dispatch_release(content);
    }
}

/*
 * Fire-and-forget non-blocking UDP datagram send using Apple's recommended
 * NW_CONNECTION_SEND_IDEMPOTENT_CONTENT fast path (zero oneshot allocation, zero GCD
 * completion stall on the 1ms input coalescer hot path).
 */
int32_t rimless_nw_conn_send_udp_fast(
    RimlessNwConn *c,
    const uint8_t *data,
    size_t len
) {
    if (!c || atomic_load_explicit(&c->closed, memory_order_acquire)) {
        return ECANCELED;
    }
    if (atomic_load_explicit(&c->failed, memory_order_acquire)) {
        return ENOTCONN;
    }

    dispatch_data_t content = NULL;
    if (len > 0 && data != NULL) {
        content = dispatch_data_create(data, len, c->queue, DISPATCH_DATA_DESTRUCTOR_DEFAULT);
    }

    nw_connection_send(
        c->nw,
        content,
        NW_CONNECTION_DEFAULT_MESSAGE_CONTEXT,
        true,
        NW_CONNECTION_SEND_IDEMPOTENT_CONTENT
    );

    if (content != NULL) {
        dispatch_release(content);
    }
    return 0;
}

bool rimless_nw_conn_copy_path_info(
    RimlessNwConn *c,
    struct sockaddr_storage *remote_sa,
    uint32_t *remote_sa_len,
    struct sockaddr_storage *local_sa,
    uint32_t *local_sa_len,
    char *iface_name_buf,
    size_t iface_name_buf_len
) {
    if (!c || !c->nw) {
        return false;
    }
    if (remote_sa_len) *remote_sa_len = 0;
    if (local_sa_len) *local_sa_len = 0;
    if (iface_name_buf && iface_name_buf_len > 0) iface_name_buf[0] = '\0';

    nw_path_t path = nw_connection_copy_current_path(c->nw);
    if (!path) {
        return false;
    }

    __block uint32_t active_iface_idx = 0;
    char picked_name[64];
    picked_name[0] = '\0';
    char *picked_ptr = picked_name;
    size_t picked_cap = sizeof(picked_name);

    nw_path_enumerate_interfaces(path, ^bool(nw_interface_t iface) {
        const char *name = nw_interface_get_name(iface);
        uint32_t idx = nw_interface_get_index(iface);
        if (picked_ptr[0] == '\0' && name) {
            strncpy(picked_ptr, name, picked_cap - 1);
            picked_ptr[picked_cap - 1] = '\0';
            active_iface_idx = idx;
        }
        /* Prefer reporting awdl0 explicitly when present on the path. */
        if (name && strncmp(name, "awdl", 4) == 0) {
            strncpy(picked_ptr, name, picked_cap - 1);
            picked_ptr[picked_cap - 1] = '\0';
            active_iface_idx = idx;
            return false;
        }
        return true;
    });

    if (iface_name_buf && iface_name_buf_len > 0 && picked_name[0] != '\0') {
        strncpy(iface_name_buf, picked_name, iface_name_buf_len - 1);
        iface_name_buf[iface_name_buf_len - 1] = '\0';
    }

    nw_endpoint_t remote_ep = nw_path_copy_effective_remote_endpoint(path);
    if (!remote_ep) {
        remote_ep = nw_connection_copy_endpoint(c->nw);
    }
    if (remote_ep) {
        if (nw_endpoint_get_type(remote_ep) == nw_endpoint_type_address && remote_sa && remote_sa_len) {
            const struct sockaddr *sa = nw_endpoint_get_address(remote_ep);
            if (sa && sa->sa_len > 0 && sa->sa_len <= sizeof(struct sockaddr_storage)) {
                memset(remote_sa, 0, sizeof(struct sockaddr_storage));
                memcpy(remote_sa, sa, sa->sa_len);
                if (sa->sa_family == AF_INET6) {
                    struct sockaddr_in6 *v6 = (struct sockaddr_in6 *)remote_sa;
                    if (IN6_IS_ADDR_LINKLOCAL(&v6->sin6_addr) && v6->sin6_scope_id == 0 && active_iface_idx != 0) {
                        v6->sin6_scope_id = active_iface_idx;
                    }
                }
                *remote_sa_len = (uint32_t)sa->sa_len;
            }
        }
        nw_release(remote_ep);
    }

    nw_endpoint_t local_ep = nw_path_copy_effective_local_endpoint(path);
    if (local_ep) {
        if (nw_endpoint_get_type(local_ep) == nw_endpoint_type_address && local_sa && local_sa_len) {
            const struct sockaddr *sa = nw_endpoint_get_address(local_ep);
            if (sa && sa->sa_len > 0 && sa->sa_len <= sizeof(struct sockaddr_storage)) {
                memset(local_sa, 0, sizeof(struct sockaddr_storage));
                memcpy(local_sa, sa, sa->sa_len);
                *local_sa_len = (uint32_t)sa->sa_len;
            }
        }
        nw_release(local_ep);
    }

    nw_release(path);
    return true;
}

void rimless_nw_conn_close(RimlessNwConn *c) {
    if (!c) {
        return;
    }
    atomic_store_explicit(&c->closed, true, memory_order_release);
    nw_connection_cancel(c->nw);
    conn_release(c);
}

/* ---------- Listener ---------- */

typedef void (*rimless_listener_state_cb)(void *ctx, int32_t state, uint16_t port, int32_t err_code);
typedef void (*rimless_listener_new_conn_cb)(void *ctx, void *raw_nw_conn);

typedef struct RimlessNwListener {
    nw_listener_t nw;
    dispatch_queue_t queue;
    atomic_bool closed;
    atomic_int refcount;
    void *ctx;
    rimless_listener_state_cb state_cb;
    rimless_listener_new_conn_cb new_conn_cb;
    rimless_drop_cb drop_cb;
} RimlessNwListener;

static void listener_release(RimlessNwListener *l) {
    if (atomic_fetch_sub_explicit(&l->refcount, 1, memory_order_acq_rel) == 1) {
        if (l->drop_cb && l->ctx) {
            l->drop_cb(l->ctx);
        }
        if (l->nw) {
            nw_release(l->nw);
        }
        if (l->queue) {
            dispatch_release(l->queue);
        }
        free(l);
    }
}

RimlessNwListener *rimless_nw_listener_create(
    bool is_udp,
    bool include_p2p,
    uint16_t port,
    const char *bonjour_name,
    const char *bonjour_type,
    const char *bonjour_domain,
    const char *const *txt_keys,
    const char *const *txt_vals,
    size_t txt_count,
    void *ctx,
    rimless_listener_state_cb state_cb,
    rimless_listener_new_conn_cb new_conn_cb,
    rimless_drop_cb drop_cb
) {
    nw_parameters_t params = build_parameters(is_udp, include_p2p);
    if (!params) {
        return NULL;
    }

    nw_listener_t nw = NULL;
    if (port > 0) {
        char port_buf[16];
        snprintf(port_buf, sizeof(port_buf), "%u", (unsigned)port);
        nw = nw_listener_create_with_port(port_buf, params);
    } else {
        nw = nw_listener_create(params);
    }
    nw_release(params);
    if (!nw) {
        return NULL;
    }

    if (bonjour_type && bonjour_type[0] != '\0') {
        const char *dom = (bonjour_domain && bonjour_domain[0] != '\0') ? bonjour_domain : NULL;
        const char *name = (bonjour_name && bonjour_name[0] != '\0') ? bonjour_name : NULL;
        nw_advertise_descriptor_t adv =
            nw_advertise_descriptor_create_bonjour_service(name, bonjour_type, dom);
        if (adv) {
            if (txt_count > 0 && txt_keys && txt_vals) {
                nw_txt_record_t txt = nw_txt_record_create_dictionary();
                if (txt) {
                    for (size_t i = 0; i < txt_count; i++) {
                        if (txt_keys[i] && txt_vals[i]) {
                            nw_txt_record_set_key(
                                txt,
                                txt_keys[i],
                                (const uint8_t *)txt_vals[i],
                                strlen(txt_vals[i])
                            );
                        }
                    }
                    nw_advertise_descriptor_set_txt_record_object(adv, txt);
                    nw_release(txt);
                }
            }
            nw_listener_set_advertise_descriptor(nw, adv);
            nw_release(adv);
        }
    }

    RimlessNwListener *l = (RimlessNwListener *)calloc(1, sizeof(RimlessNwListener));
    if (!l) {
        nw_release(nw);
        return NULL;
    }

    l->nw = nw;
    l->queue = dispatch_queue_create("io.github.kasaahx.rimless.nw.listener", DISPATCH_QUEUE_SERIAL);
    atomic_init(&l->closed, false);
    atomic_init(&l->refcount, 2);
    l->ctx = ctx;
    l->state_cb = state_cb;
    l->new_conn_cb = new_conn_cb;
    l->drop_cb = drop_cb;

    nw_listener_set_queue(l->nw, l->queue);
    nw_listener_set_state_changed_handler(l->nw, ^(nw_listener_state_t state, nw_error_t error) {
        uint16_t bound_port = 0;
        if (state == nw_listener_state_ready) {
            bound_port = nw_listener_get_port(l->nw);
        }
        if (!atomic_load_explicit(&l->closed, memory_order_acquire) && l->state_cb) {
            l->state_cb(l->ctx, (int32_t)state, bound_port, extract_nw_error_code(error));
        }
        if (state == nw_listener_state_cancelled) {
            listener_release(l);
        }
    });

    nw_listener_set_new_connection_handler(l->nw, ^(nw_connection_t new_conn) {
        if (atomic_load_explicit(&l->closed, memory_order_acquire) || !l->new_conn_cb) {
            nw_connection_force_cancel(new_conn);
            return;
        }
        /* Retain before handing ownership to Rust. */
        nw_retain(new_conn);
        l->new_conn_cb(l->ctx, (void *)new_conn);
    });

    nw_listener_start(l->nw);
    return l;
}

void rimless_nw_listener_close(RimlessNwListener *l) {
    if (!l) {
        return;
    }
    atomic_store_explicit(&l->closed, true, memory_order_release);
    nw_listener_cancel(l->nw);
    listener_release(l);
}

/* ---------- Browser ---------- */

typedef void (*rimless_browser_state_cb)(void *ctx, int32_t state, int32_t err_code);
typedef void (*rimless_browser_result_cb)(
    void *ctx,
    bool is_removed,
    const char *service_name,
    const char *service_type,
    const char *domain,
    const char *interfaces_csv,
    const uint8_t *raw_txt,
    size_t raw_txt_len
);

typedef struct RimlessNwBrowser {
    nw_browser_t nw;
    dispatch_queue_t queue;
    atomic_bool closed;
    atomic_int refcount;
    void *ctx;
    rimless_browser_state_cb state_cb;
    rimless_browser_result_cb result_cb;
    rimless_drop_cb drop_cb;
} RimlessNwBrowser;

static void browser_release(RimlessNwBrowser *b) {
    if (atomic_fetch_sub_explicit(&b->refcount, 1, memory_order_acq_rel) == 1) {
        if (b->drop_cb && b->ctx) {
            b->drop_cb(b->ctx);
        }
        if (b->nw) {
            nw_release(b->nw);
        }
        if (b->queue) {
            dispatch_release(b->queue);
        }
        free(b);
    }
}

static void format_result_interfaces(nw_browse_result_t res, char *out, size_t out_len) {
    if (!out || out_len == 0) {
        return;
    }
    out[0] = '\0';
    if (!res) {
        return;
    }
    __block size_t pos = 0;
    nw_browse_result_enumerate_interfaces(res, ^bool(nw_interface_t iface) {
        const char *name = nw_interface_get_name(iface);
        if (!name || name[0] == '\0') {
            return true;
        }
        size_t nlen = strlen(name);
        size_t needed = nlen + (pos > 0 ? 1 : 0);
        if (pos + needed + 1 >= out_len) {
            return false;
        }
        if (pos > 0) {
            out[pos++] = ',';
        }
        memcpy(out + pos, name, nlen);
        pos += nlen;
        out[pos] = '\0';
        return true;
    });
}

RimlessNwBrowser *rimless_nw_browser_create(
    const char *bonjour_type,
    const char *bonjour_domain,
    bool include_p2p,
    void *ctx,
    rimless_browser_state_cb state_cb,
    rimless_browser_result_cb result_cb,
    rimless_drop_cb drop_cb
) {
    if (!bonjour_type || bonjour_type[0] == '\0') {
        return NULL;
    }
    const char *dom = (bonjour_domain && bonjour_domain[0] != '\0') ? bonjour_domain : NULL;
    nw_browse_descriptor_t desc = nw_browse_descriptor_create_bonjour_service(bonjour_type, dom);
    if (!desc) {
        return NULL;
    }
    nw_browse_descriptor_set_include_txt_record(desc, true);

    nw_parameters_t params = nw_parameters_create();
    if (!params) {
        nw_release(desc);
        return NULL;
    }
    nw_parameters_set_include_peer_to_peer(params, include_p2p);

    nw_browser_t nw = nw_browser_create(desc, params);
    nw_release(desc);
    nw_release(params);
    if (!nw) {
        return NULL;
    }

    RimlessNwBrowser *b = (RimlessNwBrowser *)calloc(1, sizeof(RimlessNwBrowser));
    if (!b) {
        nw_release(nw);
        return NULL;
    }

    b->nw = nw;
    b->queue = dispatch_queue_create("io.github.kasaahx.rimless.nw.browser", DISPATCH_QUEUE_SERIAL);
    atomic_init(&b->closed, false);
    atomic_init(&b->refcount, 2);
    b->ctx = ctx;
    b->state_cb = state_cb;
    b->result_cb = result_cb;
    b->drop_cb = drop_cb;

    nw_browser_set_queue(b->nw, b->queue);
    nw_browser_set_state_changed_handler(b->nw, ^(nw_browser_state_t state, nw_error_t error) {
        if (!atomic_load_explicit(&b->closed, memory_order_acquire) && b->state_cb) {
            b->state_cb(b->ctx, (int32_t)state, extract_nw_error_code(error));
        }
        if (state == nw_browser_state_cancelled) {
            browser_release(b);
        }
    });

    nw_browser_set_browse_results_changed_handler(
        b->nw,
        ^(nw_browse_result_t old_result, nw_browse_result_t new_result, bool batch_complete) {
            (void)batch_complete;
            if (atomic_load_explicit(&b->closed, memory_order_acquire) || !b->result_cb) {
                return;
            }
            nw_browse_result_change_t changes = nw_browse_result_get_changes(old_result, new_result);
            if (changes & nw_browse_result_change_result_removed) {
                if (old_result) {
                    nw_endpoint_t ep = nw_browse_result_copy_endpoint(old_result);
                    if (ep && nw_endpoint_get_type(ep) == nw_endpoint_type_bonjour_service) {
                        const char *name = nw_endpoint_get_bonjour_service_name(ep);
                        const char *type = nw_endpoint_get_bonjour_service_type(ep);
                        const char *domain = nw_endpoint_get_bonjour_service_domain(ep);
                        b->result_cb(
                            b->ctx,
                            true,
                            name ? name : "",
                            type ? type : "",
                            domain ? domain : "",
                            "",
                            NULL,
                            0
                        );
                    }
                    if (ep) {
                        nw_release(ep);
                    }
                }
                return;
            }

            if (new_result &&
                (changes & (nw_browse_result_change_result_added |
                            nw_browse_result_change_interface_added |
                            nw_browse_result_change_interface_removed |
                            nw_browse_result_change_txt_record_changed))) {
                nw_endpoint_t ep = nw_browse_result_copy_endpoint(new_result);
                if (ep && nw_endpoint_get_type(ep) == nw_endpoint_type_bonjour_service) {
                    const char *name = nw_endpoint_get_bonjour_service_name(ep);
                    const char *type = nw_endpoint_get_bonjour_service_type(ep);
                    const char *domain = nw_endpoint_get_bonjour_service_domain(ep);
                    char ifaces[256];
                    format_result_interfaces(new_result, ifaces, sizeof(ifaces));
                    const char *ifaces_ptr = ifaces;

                    nw_txt_record_t txt = nw_browse_result_copy_txt_record_object(new_result);
                    if (txt) {
                        __block bool invoked = false;
                        nw_txt_record_access_bytes(txt, ^bool(const uint8_t *raw, size_t len) {
                            invoked = true;
                            b->result_cb(
                                b->ctx,
                                false,
                                name ? name : "",
                                type ? type : "",
                                domain ? domain : "",
                                ifaces_ptr,
                                raw,
                                len
                            );
                            return true;
                        });
                        if (!invoked) {
                            b->result_cb(
                                b->ctx,
                                false,
                                name ? name : "",
                                type ? type : "",
                                domain ? domain : "",
                                ifaces_ptr,
                                NULL,
                                0
                            );
                        }
                        nw_release(txt);
                    } else {
                        b->result_cb(
                            b->ctx,
                            false,
                            name ? name : "",
                            type ? type : "",
                            domain ? domain : "",
                            ifaces_ptr,
                            NULL,
                            0
                        );
                    }
                }
                if (ep) {
                    nw_release(ep);
                }
            }
        }
    );

    nw_browser_start(b->nw);
    return b;
}

void rimless_nw_browser_close(RimlessNwBrowser *b) {
    if (!b) {
        return;
    }
    atomic_store_explicit(&b->closed, true, memory_order_release);
    nw_browser_cancel(b->nw);
    browser_release(b);
}
