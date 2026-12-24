use std::collections::{HashMap, VecDeque};
use std::ffi::{c_char, c_void, CStr, CString};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rimless_proto::{OsKind, PROTOCOL_VERSION};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot, Mutex as AsyncMutex};

use crate::error::{NetError, Result};

/// Bonjour service type advertised and browsed over macOS `Network.framework` P2P (AWDL).
///
/// Kept distinct from LAN mDNS (`_rimless._tcp`) so macOS AWDL listeners (which perform
/// authenticated UDP punch-and-ACK) never collide with standard IP / Windows peers.
pub const AWDL_SERVICE_TYPE: &str = "_rimless-awdl._tcp";

const AF_INET: u8 = 2;
const AF_INET6: u8 = 30;
const SOCKADDR_STORAGE_LEN: usize = 128;

const NW_CONN_STATE_WAITING: i32 = 1;
const NW_CONN_STATE_PREPARING: i32 = 2;
const NW_CONN_STATE_READY: i32 = 3;
const NW_CONN_STATE_FAILED: i32 = 4;
const NW_CONN_STATE_CANCELLED: i32 = 5;

const NW_LISTENER_STATE_READY: i32 = 2;
const NW_LISTENER_STATE_FAILED: i32 = 3;
const NW_LISTENER_STATE_CANCELLED: i32 = 4;

const NW_BROWSER_STATE_READY: i32 = 1;
const NW_BROWSER_STATE_FAILED: i32 = 2;
const NW_BROWSER_STATE_CANCELLED: i32 = 3;

const RECV_EVENT_DATA: i32 = 0;
const RECV_EVENT_EOF: i32 = 1;
const RECV_EVENT_ERROR: i32 = 2;

#[repr(C)]
struct RimlessNwConn {
    _private: [u8; 0],
}

#[repr(C)]
struct RimlessNwListener {
    _private: [u8; 0],
}

#[repr(C)]
struct RimlessNwBrowser {
    _private: [u8; 0],
}

type DropCb = extern "C" fn(ctx: *mut c_void);
type ConnStateCb = extern "C" fn(ctx: *mut c_void, state: i32, err_code: i32);
type ConnRecvCb =
    extern "C" fn(ctx: *mut c_void, event_kind: i32, data: *const u8, len: usize, err_code: i32);
type ConnSendCb = extern "C" fn(send_ctx: *mut c_void, err_code: i32);
type ListenerStateCb = extern "C" fn(ctx: *mut c_void, state: i32, port: u16, err_code: i32);
type ListenerNewConnCb = extern "C" fn(ctx: *mut c_void, raw_nw_conn: *mut c_void);
type BrowserStateCb = extern "C" fn(ctx: *mut c_void, state: i32, err_code: i32);
type BrowserResultCb = extern "C" fn(
    ctx: *mut c_void,
    is_removed: bool,
    service_name: *const c_char,
    service_type: *const c_char,
    domain: *const c_char,
    interfaces_csv: *const c_char,
    raw_txt: *const u8,
    raw_txt_len: usize,
);

extern "C" {
    fn rimless_nw_conn_connect_bonjour(
        service_name: *const c_char,
        service_type: *const c_char,
        domain: *const c_char,
        is_udp: bool,
        include_p2p: bool,
        ctx: *mut c_void,
        state_cb: ConnStateCb,
        recv_cb: ConnRecvCb,
        drop_cb: DropCb,
    ) -> *mut RimlessNwConn;

    fn rimless_nw_conn_connect_address(
        addr: *const u8,
        is_udp: bool,
        include_p2p: bool,
        ctx: *mut c_void,
        state_cb: ConnStateCb,
        recv_cb: ConnRecvCb,
        drop_cb: DropCb,
    ) -> *mut RimlessNwConn;

    fn rimless_nw_conn_adopt(
        raw_nw_conn: *mut c_void,
        is_udp: bool,
        ctx: *mut c_void,
        state_cb: ConnStateCb,
        recv_cb: ConnRecvCb,
        drop_cb: DropCb,
    ) -> *mut RimlessNwConn;

    fn rimless_nw_raw_conn_cancel_and_release(raw_nw_conn: *mut c_void);

    fn rimless_nw_conn_send(
        conn: *mut RimlessNwConn,
        data: *const u8,
        len: usize,
        send_ctx: *mut c_void,
        send_cb: ConnSendCb,
    );

    fn rimless_nw_conn_send_udp_fast(conn: *mut RimlessNwConn, data: *const u8, len: usize) -> i32;

    fn rimless_nw_conn_copy_path_info(
        conn: *mut RimlessNwConn,
        remote_sa: *mut u8,
        remote_sa_len: *mut u32,
        local_sa: *mut u8,
        local_sa_len: *mut u32,
        iface_name_buf: *mut c_char,
        iface_name_buf_len: usize,
    ) -> bool;

    fn rimless_nw_conn_close(conn: *mut RimlessNwConn);

    fn rimless_nw_listener_create(
        is_udp: bool,
        include_p2p: bool,
        port: u16,
        bonjour_name: *const c_char,
        bonjour_type: *const c_char,
        bonjour_domain: *const c_char,
        txt_keys: *const *const c_char,
        txt_vals: *const *const c_char,
        txt_count: usize,
        ctx: *mut c_void,
        state_cb: ListenerStateCb,
        new_conn_cb: ListenerNewConnCb,
        drop_cb: DropCb,
    ) -> *mut RimlessNwListener;

    fn rimless_nw_listener_close(listener: *mut RimlessNwListener);

    fn rimless_nw_browser_create(
        bonjour_type: *const c_char,
        bonjour_domain: *const c_char,
        include_p2p: bool,
        ctx: *mut c_void,
        state_cb: BrowserStateCb,
        result_cb: BrowserResultCb,
        drop_cb: DropCb,
    ) -> *mut RimlessNwBrowser;

    fn rimless_nw_browser_close(browser: *mut RimlessNwBrowser);
}

/// Raw Darwin `sockaddr_storage` bytes preserving IPv6 `sin6_scope_id` (required for `awdl0`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawSockAddr {
    bytes: [u8; SOCKADDR_STORAGE_LEN],
    len: usize,
}

impl RawSockAddr {
    pub fn from_socket_addr(addr: SocketAddr) -> Self {
        let mut bytes = [0u8; SOCKADDR_STORAGE_LEN];
        match addr {
            SocketAddr::V4(v4) => {
                bytes[0] = 16; // sin_len
                bytes[1] = AF_INET;
                bytes[2..4].copy_from_slice(&v4.port().to_be_bytes());
                bytes[4..8].copy_from_slice(&v4.ip().octets());
                Self { bytes, len: 16 }
            }
            SocketAddr::V6(v6) => {
                bytes[0] = 28; // sin6_len
                bytes[1] = AF_INET6;
                bytes[2..4].copy_from_slice(&v6.port().to_be_bytes());
                bytes[4..8].copy_from_slice(&v6.flowinfo().to_ne_bytes());
                bytes[8..24].copy_from_slice(&v6.ip().octets());
                bytes[24..28].copy_from_slice(&v6.scope_id().to_ne_bytes());
                Self { bytes, len: 28 }
            }
        }
    }

    pub fn from_raw(bytes: [u8; SOCKADDR_STORAGE_LEN], len: usize) -> Option<Self> {
        if !(16..=SOCKADDR_STORAGE_LEN).contains(&len) {
            return None;
        }
        let family = bytes[1];
        if (family == AF_INET && len >= 16) || (family == AF_INET6 && len >= 28) {
            Some(Self { bytes, len })
        } else {
            None
        }
    }

    /// Returns a copy with the TCP/UDP port replaced while keeping IP and `sin6_scope_id`.
    pub fn with_port(&self, port: u16) -> Self {
        let mut cloned = self.clone();
        cloned.bytes[2..4].copy_from_slice(&port.to_be_bytes());
        cloned
    }

    pub fn to_socket_addr(&self) -> Option<SocketAddr> {
        let family = self.bytes[1];
        let port = u16::from_be_bytes([self.bytes[2], self.bytes[3]]);
        match family {
            AF_INET if self.len >= 16 => {
                let ip = Ipv4Addr::new(self.bytes[4], self.bytes[5], self.bytes[6], self.bytes[7]);
                Some(SocketAddr::V4(SocketAddrV4::new(ip, port)))
            }
            AF_INET6 if self.len >= 28 => {
                let mut octets = [0u8; 16];
                octets.copy_from_slice(&self.bytes[8..24]);
                let flowinfo = u32::from_ne_bytes([
                    self.bytes[4],
                    self.bytes[5],
                    self.bytes[6],
                    self.bytes[7],
                ]);
                let scope_id = u32::from_ne_bytes([
                    self.bytes[24],
                    self.bytes[25],
                    self.bytes[26],
                    self.bytes[27],
                ]);
                Some(SocketAddr::V6(SocketAddrV6::new(
                    Ipv6Addr::from(octets),
                    port,
                    flowinfo,
                    scope_id,
                )))
            }
            _ => None,
        }
    }

    fn as_ptr(&self) -> *const u8 {
        self.bytes.as_ptr()
    }
}

/// Active path metadata queried from an established macOS `nw_connection`.
#[derive(Debug, Clone)]
pub struct AwdlPathInfo {
    pub remote_sockaddr: Option<RawSockAddr>,
    pub remote_addr: Option<SocketAddr>,
    pub local_addr: Option<SocketAddr>,
    pub interface_name: Option<String>,
}

/// A Rimless peer discovered via macOS `Network.framework` Bonjour P2P (BLE + AWDL / LAN).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AwdlPeer {
    pub service_name: String,
    pub service_type: String,
    pub domain: String,
    pub interfaces: Vec<String>,
    pub host_id: Option<String>,
    pub host_name: Option<String>,
    pub os: Option<OsKind>,
    pub protocol_version: Option<u16>,
}

/// Incremental AWDL peer discovery event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AwdlDiscoveryEvent {
    Found(AwdlPeer),
    Removed { service_name: String },
}

enum RecvEvent {
    Data(Vec<u8>),
    Eof,
    Error(i32),
}

struct ConnCallbackCtx {
    ready_tx: Mutex<Option<oneshot::Sender<std::result::Result<(), NetError>>>>,
    recv_tx: mpsc::UnboundedSender<RecvEvent>,
}

extern "C" fn conn_state_trampoline(ctx: *mut c_void, state: i32, err_code: i32) {
    if ctx.is_null() {
        return;
    }
    let ctx = unsafe { &*(ctx as *const ConnCallbackCtx) };
    match state {
        NW_CONN_STATE_READY => {
            tracing::debug!("awdl nw_connection ready");
            if let Ok(mut guard) = ctx.ready_tx.lock() {
                if let Some(tx) = guard.take() {
                    let _ = tx.send(Ok(()));
                }
            }
        }
        NW_CONN_STATE_FAILED => {
            let err = nw_err_to_net_error("nw_connection failed", err_code);
            if let Ok(mut guard) = ctx.ready_tx.lock() {
                if let Some(tx) = guard.take() {
                    let _ = tx.send(Err(err));
                }
            }
            let _ = ctx.recv_tx.send(RecvEvent::Error(err_code));
        }
        NW_CONN_STATE_CANCELLED => {
            if let Ok(mut guard) = ctx.ready_tx.lock() {
                if let Some(tx) = guard.take() {
                    let _ = tx.send(Err(NetError::Awdl("connection cancelled".into())));
                }
            }
            let _ = ctx.recv_tx.send(RecvEvent::Eof);
        }
        NW_CONN_STATE_WAITING => {
            tracing::debug!(err_code, "awdl nw_connection waiting for path");
        }
        NW_CONN_STATE_PREPARING => {
            tracing::debug!(err_code, "awdl nw_connection preparing");
        }
        other => {
            tracing::debug!(state = other, err_code, "awdl nw_connection state update");
        }
    }
}

extern "C" fn conn_recv_trampoline(
    ctx: *mut c_void,
    event_kind: i32,
    data: *const u8,
    len: usize,
    err_code: i32,
) {
    if ctx.is_null() {
        return;
    }
    let ctx = unsafe { &*(ctx as *const ConnCallbackCtx) };
    match event_kind {
        RECV_EVENT_DATA if !data.is_null() && len > 0 => {
            let slice = unsafe { std::slice::from_raw_parts(data, len) };
            let _ = ctx.recv_tx.send(RecvEvent::Data(slice.to_vec()));
        }
        RECV_EVENT_EOF => {
            let _ = ctx.recv_tx.send(RecvEvent::Eof);
        }
        RECV_EVENT_ERROR => {
            let _ = ctx.recv_tx.send(RecvEvent::Error(err_code));
        }
        _ => {}
    }
}

extern "C" fn conn_drop_trampoline(ctx: *mut c_void) {
    if !ctx.is_null() {
        unsafe {
            drop(Box::from_raw(ctx as *mut ConnCallbackCtx));
        }
    }
}

extern "C" fn conn_send_trampoline(send_ctx: *mut c_void, err_code: i32) {
    if send_ctx.is_null() {
        return;
    }
    let tx = unsafe { Box::from_raw(send_ctx as *mut oneshot::Sender<i32>) };
    let _ = tx.send(err_code);
}

struct NwConnHandle {
    raw: *mut RimlessNwConn,
}

unsafe impl Send for NwConnHandle {}
unsafe impl Sync for NwConnHandle {}

impl NwConnHandle {
    async fn send_bytes(&self, data: &[u8]) -> Result<()> {
        let rx = {
            let (tx, rx) = oneshot::channel::<i32>();
            let send_ctx = Box::into_raw(Box::new(tx)) as *mut c_void;
            unsafe {
                rimless_nw_conn_send(
                    self.raw,
                    data.as_ptr(),
                    data.len(),
                    send_ctx,
                    conn_send_trampoline,
                );
            }
            rx
        };
        let code = rx
            .await
            .map_err(|_| NetError::Awdl("nw_connection send callback dropped".into()))?;
        if code == 0 {
            Ok(())
        } else {
            Err(nw_err_to_net_error("nw_connection send failed", code))
        }
    }

    fn path_info(&self) -> AwdlPathInfo {
        let mut remote_bytes = [0u8; SOCKADDR_STORAGE_LEN];
        let mut remote_len = 0u32;
        let mut local_bytes = [0u8; SOCKADDR_STORAGE_LEN];
        let mut local_len = 0u32;
        let mut iface_buf = [0 as c_char; 64];

        let ok = unsafe {
            rimless_nw_conn_copy_path_info(
                self.raw,
                remote_bytes.as_mut_ptr(),
                &mut remote_len,
                local_bytes.as_mut_ptr(),
                &mut local_len,
                iface_buf.as_mut_ptr(),
                iface_buf.len(),
            )
        };
        if !ok {
            return AwdlPathInfo {
                remote_sockaddr: None,
                remote_addr: None,
                local_addr: None,
                interface_name: None,
            };
        }

        let remote_sockaddr = RawSockAddr::from_raw(remote_bytes, remote_len as usize);
        let remote_addr = remote_sockaddr
            .as_ref()
            .and_then(RawSockAddr::to_socket_addr);
        let local_addr =
            RawSockAddr::from_raw(local_bytes, local_len as usize).and_then(|r| r.to_socket_addr());
        let iface_str = unsafe { CStr::from_ptr(iface_buf.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        let interface_name = if iface_str.is_empty() {
            None
        } else {
            Some(iface_str)
        };

        AwdlPathInfo {
            remote_sockaddr,
            remote_addr,
            local_addr,
            interface_name,
        }
    }
}

impl Drop for NwConnHandle {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe {
                rimless_nw_conn_close(self.raw);
            }
            self.raw = std::ptr::null_mut();
        }
    }
}

fn nw_err_to_net_error(context: &str, code: i32) -> NetError {
    if code > 0 {
        let os_err = std::io::Error::from_raw_os_error(code);
        NetError::Awdl(format!("{context} (code {code}: {os_err})"))
    } else {
        NetError::Awdl(format!("{context} (code {code})"))
    }
}

/// Async byte-stream TCP connection backed by macOS `Network.framework` (`includePeerToPeer`).
pub struct AwdlTcpConnection {
    handle: Arc<NwConnHandle>,
    recv_rx: mpsc::UnboundedReceiver<RecvEvent>,
}

impl AwdlTcpConnection {
    /// Connects to a Bonjour `_rimless._tcp` service over LAN or AWDL (`awdl0`).
    pub async fn connect_bonjour(service_name: &str, timeout: Duration) -> Result<Self> {
        let (handle, ready_rx, recv_rx) = {
            let c_name = CString::new(service_name)
                .map_err(|_| NetError::Awdl("invalid Bonjour service name".into()))?;
            let c_type = CString::new(AWDL_SERVICE_TYPE).expect("valid static service type");
            let c_domain = CString::new("local.").expect("valid static domain");

            let (ready_tx, ready_rx) = oneshot::channel();
            let (recv_tx, recv_rx) = mpsc::unbounded_channel();
            let ctx = Box::into_raw(Box::new(ConnCallbackCtx {
                ready_tx: Mutex::new(Some(ready_tx)),
                recv_tx,
            })) as *mut c_void;

            let raw = unsafe {
                rimless_nw_conn_connect_bonjour(
                    c_name.as_ptr(),
                    c_type.as_ptr(),
                    c_domain.as_ptr(),
                    false,
                    true,
                    ctx,
                    conn_state_trampoline,
                    conn_recv_trampoline,
                    conn_drop_trampoline,
                )
            };
            if raw.is_null() {
                unsafe {
                    drop(Box::from_raw(ctx as *mut ConnCallbackCtx));
                }
                return Err(NetError::Awdl(
                    "failed to create Bonjour TCP nw_connection".into(),
                ));
            }
            (Arc::new(NwConnHandle { raw }), ready_rx, recv_rx)
        };

        tokio::time::timeout(timeout, ready_rx)
            .await
            .map_err(|_| NetError::HandshakeTimeout)?
            .map_err(|_| NetError::Awdl("TCP nw_connection state channel closed".into()))??;

        Ok(Self { handle, recv_rx })
    }

    /// Connects directly to a resolved address (`sockaddr_storage`) using `Network.framework` P2P.
    pub async fn connect_raw_addr(addr: &RawSockAddr, timeout: Duration) -> Result<Self> {
        let (handle, ready_rx, recv_rx) = {
            let (ready_tx, ready_rx) = oneshot::channel();
            let (recv_tx, recv_rx) = mpsc::unbounded_channel();
            let ctx = Box::into_raw(Box::new(ConnCallbackCtx {
                ready_tx: Mutex::new(Some(ready_tx)),
                recv_tx,
            })) as *mut c_void;

            let raw = unsafe {
                rimless_nw_conn_connect_address(
                    addr.as_ptr(),
                    false,
                    true,
                    ctx,
                    conn_state_trampoline,
                    conn_recv_trampoline,
                    conn_drop_trampoline,
                )
            };
            if raw.is_null() {
                unsafe {
                    drop(Box::from_raw(ctx as *mut ConnCallbackCtx));
                }
                return Err(NetError::Awdl(
                    "failed to create address TCP nw_connection".into(),
                ));
            }
            (Arc::new(NwConnHandle { raw }), ready_rx, recv_rx)
        };

        tokio::time::timeout(timeout, ready_rx)
            .await
            .map_err(|_| NetError::HandshakeTimeout)?
            .map_err(|_| NetError::Awdl("TCP nw_connection state channel closed".into()))??;

        Ok(Self { handle, recv_rx })
    }

    async fn adopt(incoming: RawIncomingConn, timeout: Duration) -> Result<Self> {
        let (handle, ready_rx, recv_rx) = {
            let raw_nw_conn = incoming.take();
            let (ready_tx, ready_rx) = oneshot::channel();
            let (recv_tx, recv_rx) = mpsc::unbounded_channel();
            let ctx = Box::into_raw(Box::new(ConnCallbackCtx {
                ready_tx: Mutex::new(Some(ready_tx)),
                recv_tx,
            })) as *mut c_void;

            let raw = unsafe {
                rimless_nw_conn_adopt(
                    raw_nw_conn,
                    false,
                    ctx,
                    conn_state_trampoline,
                    conn_recv_trampoline,
                    conn_drop_trampoline,
                )
            };
            if raw.is_null() {
                unsafe {
                    drop(Box::from_raw(ctx as *mut ConnCallbackCtx));
                    rimless_nw_raw_conn_cancel_and_release(raw_nw_conn);
                }
                return Err(NetError::Awdl(
                    "failed to adopt incoming TCP nw_connection".into(),
                ));
            }
            (Arc::new(NwConnHandle { raw }), ready_rx, recv_rx)
        };

        tokio::time::timeout(timeout, ready_rx)
            .await
            .map_err(|_| NetError::HandshakeTimeout)?
            .map_err(|_| {
                NetError::Awdl("incoming TCP nw_connection state channel closed".into())
            })??;

        Ok(Self { handle, recv_rx })
    }

    pub fn path_info(&self) -> AwdlPathInfo {
        self.handle.path_info()
    }

    pub fn split(self) -> (AwdlStreamReader, AwdlStreamWriter) {
        let reader = AwdlStreamReader {
            _handle: Arc::clone(&self.handle),
            recv_rx: self.recv_rx,
            buffered: VecDeque::new(),
            eof: false,
        };
        let writer = AwdlStreamWriter {
            handle: self.handle,
        };
        (reader, writer)
    }
}

/// Async read half of an [`AwdlTcpConnection`].
pub struct AwdlStreamReader {
    _handle: Arc<NwConnHandle>,
    recv_rx: mpsc::UnboundedReceiver<RecvEvent>,
    buffered: VecDeque<u8>,
    eof: bool,
}

impl AwdlStreamReader {
    pub async fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if !self.buffered.is_empty() {
            return Ok(self.drain_buffered(buf));
        }
        if self.eof {
            return Ok(0);
        }

        match self.recv_rx.recv().await {
            Some(RecvEvent::Data(bytes)) => {
                self.buffered.extend(bytes);
                Ok(self.drain_buffered(buf))
            }
            Some(RecvEvent::Eof) | None => {
                self.eof = true;
                Ok(0)
            }
            Some(RecvEvent::Error(code)) => {
                self.eof = true;
                if code > 0 {
                    Err(std::io::Error::from_raw_os_error(code))
                } else {
                    Err(std::io::Error::other(format!(
                        "awdl tcp receive error ({code})"
                    )))
                }
            }
        }
    }

    pub async fn read_exact(&mut self, mut buf: &mut [u8]) -> std::io::Result<()> {
        while !buf.is_empty() {
            let n = self.read(buf).await?;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "early eof on awdl stream",
                ));
            }
            buf = &mut buf[n..];
        }
        Ok(())
    }

    fn drain_buffered(&mut self, dst: &mut [u8]) -> usize {
        let count = dst.len().min(self.buffered.len());
        for slot in dst.iter_mut().take(count) {
            *slot = self.buffered.pop_front().expect("checked length");
        }
        count
    }
}

/// Async write half of an [`AwdlTcpConnection`].
pub struct AwdlStreamWriter {
    handle: Arc<NwConnHandle>,
}

impl AwdlStreamWriter {
    pub async fn write_all(&mut self, buf: &[u8]) -> std::io::Result<()> {
        self.handle
            .send_bytes(buf)
            .await
            .map_err(|e| std::io::Error::other(e.to_string()))
    }

    pub async fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Bidirectional P2P UDP datagram connection backed by macOS `Network.framework`.
pub struct AwdlUdpConnection {
    handle: Arc<NwConnHandle>,
    recv_rx: AsyncMutex<mpsc::UnboundedReceiver<RecvEvent>>,
    remote_addr: SocketAddr,
    local_addr: SocketAddr,
}

impl AwdlUdpConnection {
    /// Connects a P2P UDP `nw_connection` to a resolved `RawSockAddr` (keeping `sin6_scope_id`).
    pub async fn connect_raw_addr(addr: &RawSockAddr, timeout: Duration) -> Result<Self> {
        let (handle, ready_rx, recv_rx) = {
            let (ready_tx, ready_rx) = oneshot::channel();
            let (recv_tx, recv_rx) = mpsc::unbounded_channel();
            let ctx = Box::into_raw(Box::new(ConnCallbackCtx {
                ready_tx: Mutex::new(Some(ready_tx)),
                recv_tx,
            })) as *mut c_void;

            let raw = unsafe {
                rimless_nw_conn_connect_address(
                    addr.as_ptr(),
                    true,
                    true,
                    ctx,
                    conn_state_trampoline,
                    conn_recv_trampoline,
                    conn_drop_trampoline,
                )
            };
            if raw.is_null() {
                unsafe {
                    drop(Box::from_raw(ctx as *mut ConnCallbackCtx));
                }
                return Err(NetError::Awdl("failed to create UDP nw_connection".into()));
            }
            (Arc::new(NwConnHandle { raw }), ready_rx, recv_rx)
        };

        tokio::time::timeout(timeout, ready_rx)
            .await
            .map_err(|_| NetError::HandshakeTimeout)?
            .map_err(|_| NetError::Awdl("UDP nw_connection state channel closed".into()))??;

        let path = handle.path_info();
        let fallback = SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0);
        let remote_addr = path
            .remote_addr
            .or_else(|| addr.to_socket_addr())
            .unwrap_or(fallback);
        let local_addr = path.local_addr.unwrap_or(fallback);

        Ok(Self {
            handle,
            recv_rx: AsyncMutex::new(recv_rx),
            remote_addr,
            local_addr,
        })
    }

    async fn adopt(incoming: RawIncomingConn, timeout: Duration) -> Result<Self> {
        let (handle, ready_rx, recv_rx) = {
            let raw_nw_conn = incoming.take();
            let (ready_tx, ready_rx) = oneshot::channel();
            let (recv_tx, recv_rx) = mpsc::unbounded_channel();
            let ctx = Box::into_raw(Box::new(ConnCallbackCtx {
                ready_tx: Mutex::new(Some(ready_tx)),
                recv_tx,
            })) as *mut c_void;

            let raw = unsafe {
                rimless_nw_conn_adopt(
                    raw_nw_conn,
                    true,
                    ctx,
                    conn_state_trampoline,
                    conn_recv_trampoline,
                    conn_drop_trampoline,
                )
            };
            if raw.is_null() {
                unsafe {
                    drop(Box::from_raw(ctx as *mut ConnCallbackCtx));
                    rimless_nw_raw_conn_cancel_and_release(raw_nw_conn);
                }
                return Err(NetError::Awdl(
                    "failed to adopt incoming UDP nw_connection".into(),
                ));
            }
            (Arc::new(NwConnHandle { raw }), ready_rx, recv_rx)
        };

        tokio::time::timeout(timeout, ready_rx)
            .await
            .map_err(|_| NetError::HandshakeTimeout)?
            .map_err(|_| {
                NetError::Awdl("incoming UDP nw_connection state channel closed".into())
            })??;

        let path = handle.path_info();
        let fallback = SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0);
        let remote_addr = path.remote_addr.unwrap_or(fallback);
        let local_addr = path.local_addr.unwrap_or(fallback);

        Ok(Self {
            handle,
            recv_rx: AsyncMutex::new(recv_rx),
            remote_addr,
            local_addr,
        })
    }

    pub fn remote_addr(&self) -> SocketAddr {
        self.remote_addr
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn path_info(&self) -> AwdlPathInfo {
        self.handle.path_info()
    }

    pub async fn send_datagram(&self, data: &[u8]) -> Result<usize> {
        let code =
            unsafe { rimless_nw_conn_send_udp_fast(self.handle.raw, data.as_ptr(), data.len()) };
        if code == 0 {
            Ok(data.len())
        } else {
            Err(nw_err_to_net_error("awdl udp send failed", code))
        }
    }

    pub async fn recv_datagram(&self) -> Result<(Vec<u8>, SocketAddr)> {
        let mut rx = self.recv_rx.lock().await;
        match rx.recv().await {
            Some(RecvEvent::Data(bytes)) => Ok((bytes, self.remote_addr)),
            Some(RecvEvent::Eof) | None => Err(NetError::UnexpectedEof("awdl udp datagram")),
            Some(RecvEvent::Error(code)) => {
                Err(nw_err_to_net_error("awdl udp receive failed", code))
            }
        }
    }
}

/* ---------- Listener wrapper ---------- */

struct RawIncomingConn(*mut c_void);

unsafe impl Send for RawIncomingConn {}

impl Drop for RawIncomingConn {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                rimless_nw_raw_conn_cancel_and_release(self.0);
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

impl RawIncomingConn {
    fn take(mut self) -> *mut c_void {
        let ptr = self.0;
        self.0 = std::ptr::null_mut();
        ptr
    }
}

struct ListenerCallbackCtx {
    ready_tx: Mutex<Option<oneshot::Sender<std::result::Result<u16, NetError>>>>,
    incoming_tx: mpsc::UnboundedSender<RawIncomingConn>,
}

extern "C" fn listener_state_trampoline(ctx: *mut c_void, state: i32, port: u16, err_code: i32) {
    if ctx.is_null() {
        return;
    }
    let ctx = unsafe { &*(ctx as *const ListenerCallbackCtx) };
    match state {
        NW_LISTENER_STATE_READY => {
            if let Ok(mut guard) = ctx.ready_tx.lock() {
                if let Some(tx) = guard.take() {
                    let _ = tx.send(Ok(port));
                }
            }
        }
        NW_LISTENER_STATE_FAILED => {
            if let Ok(mut guard) = ctx.ready_tx.lock() {
                if let Some(tx) = guard.take() {
                    let _ = tx.send(Err(nw_err_to_net_error("nw_listener failed", err_code)));
                }
            }
        }
        NW_LISTENER_STATE_CANCELLED => {
            if let Ok(mut guard) = ctx.ready_tx.lock() {
                if let Some(tx) = guard.take() {
                    let _ = tx.send(Err(NetError::Awdl("listener cancelled".into())));
                }
            }
        }
        _ => {}
    }
}

extern "C" fn listener_new_conn_trampoline(ctx: *mut c_void, raw_nw_conn: *mut c_void) {
    tracing::debug!(
        has_conn = !raw_nw_conn.is_null(),
        "awdl nw_listener new_connection_handler fired"
    );
    if ctx.is_null() || raw_nw_conn.is_null() {
        if !raw_nw_conn.is_null() {
            unsafe {
                rimless_nw_raw_conn_cancel_and_release(raw_nw_conn);
            }
        }
        return;
    }
    let ctx = unsafe { &*(ctx as *const ListenerCallbackCtx) };
    // If channel is closed, RawIncomingConn::drop cleanly cancels & releases raw_nw_conn.
    let _ = ctx.incoming_tx.send(RawIncomingConn(raw_nw_conn));
}

extern "C" fn listener_drop_trampoline(ctx: *mut c_void) {
    if !ctx.is_null() {
        unsafe {
            drop(Box::from_raw(ctx as *mut ListenerCallbackCtx));
        }
    }
}

struct NwListenerHandle {
    raw: *mut RimlessNwListener,
}

unsafe impl Send for NwListenerHandle {}
unsafe impl Sync for NwListenerHandle {}

impl Drop for NwListenerHandle {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe {
                rimless_nw_listener_close(self.raw);
            }
            self.raw = std::ptr::null_mut();
        }
    }
}

async fn bind_nw_listener(
    is_udp: bool,
    port: u16,
    bonjour_name: Option<&str>,
    bonjour_type: Option<&str>,
    txt: &HashMap<String, String>,
) -> Result<(
    NwListenerHandle,
    u16,
    mpsc::UnboundedReceiver<RawIncomingConn>,
)> {
    let (handle, ready_rx, incoming_rx) = {
        let c_name = bonjour_name
            .map(|s| CString::new(s).map_err(|_| NetError::Awdl("invalid bonjour name".into())))
            .transpose()?;
        let c_type = bonjour_type
            .map(|s| CString::new(s).map_err(|_| NetError::Awdl("invalid bonjour type".into())))
            .transpose()?;

        let mut c_keys = Vec::with_capacity(txt.len());
        let mut c_vals = Vec::with_capacity(txt.len());
        for (k, v) in txt {
            if let (Ok(ck), Ok(cv)) = (CString::new(k.as_str()), CString::new(v.as_str())) {
                c_keys.push(ck);
                c_vals.push(cv);
            }
        }
        let key_ptrs: Vec<*const c_char> = c_keys.iter().map(|s| s.as_ptr()).collect();
        let val_ptrs: Vec<*const c_char> = c_vals.iter().map(|s| s.as_ptr()).collect();

        let (ready_tx, ready_rx) = oneshot::channel();
        let (incoming_tx, incoming_rx) = mpsc::unbounded_channel();
        let ctx = Box::into_raw(Box::new(ListenerCallbackCtx {
            ready_tx: Mutex::new(Some(ready_tx)),
            incoming_tx,
        })) as *mut c_void;

        let raw = unsafe {
            rimless_nw_listener_create(
                is_udp,
                true,
                port,
                c_name.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                c_type.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                std::ptr::null(),
                if key_ptrs.is_empty() {
                    std::ptr::null()
                } else {
                    key_ptrs.as_ptr()
                },
                if val_ptrs.is_empty() {
                    std::ptr::null()
                } else {
                    val_ptrs.as_ptr()
                },
                key_ptrs.len(),
                ctx,
                listener_state_trampoline,
                listener_new_conn_trampoline,
                listener_drop_trampoline,
            )
        };
        if raw.is_null() {
            unsafe {
                drop(Box::from_raw(ctx as *mut ListenerCallbackCtx));
            }
            return Err(NetError::Awdl("failed to create nw_listener".into()));
        }

        (NwListenerHandle { raw }, ready_rx, incoming_rx)
    };

    let bound_port = tokio::time::timeout(Duration::from_secs(5), ready_rx)
        .await
        .map_err(|_| NetError::Awdl("timed out waiting for nw_listener ready".into()))?
        .map_err(|_| NetError::Awdl("nw_listener state channel closed".into()))??;

    Ok((handle, bound_port, incoming_rx))
}

/// P2P TCP listener advertising `_rimless._tcp` over Bonjour (BLE + AWDL / LAN).
pub struct AwdlTcpListener {
    _handle: NwListenerHandle,
    local_port: u16,
    service_name: Option<String>,
    incoming_rx: AsyncMutex<mpsc::UnboundedReceiver<RawIncomingConn>>,
}

impl AwdlTcpListener {
    pub async fn bind(
        port: u16,
        bonjour_name: Option<&str>,
        txt: &HashMap<String, String>,
    ) -> Result<Self> {
        let advertise_type = bonjour_name.map(|_| AWDL_SERVICE_TYPE);
        let (handle, local_port, incoming_rx) =
            bind_nw_listener(false, port, bonjour_name, advertise_type, txt).await?;
        Ok(Self {
            _handle: handle,
            local_port,
            service_name: bonjour_name.map(str::to_owned),
            incoming_rx: AsyncMutex::new(incoming_rx),
        })
    }

    pub fn local_port(&self) -> u16 {
        self.local_port
    }

    pub fn service_name(&self) -> Option<&str> {
        self.service_name.as_deref()
    }

    pub async fn accept(&self, timeout: Duration) -> Result<AwdlTcpConnection> {
        let raw = {
            let mut rx = self.incoming_rx.lock().await;
            rx.recv()
                .await
                .ok_or(NetError::UnexpectedEof("awdl tcp listener accept"))?
        };
        AwdlTcpConnection::adopt(raw, timeout).await
    }
}

/// Per-session P2P UDP listener accepting incoming datagram flows over `awdl0` / LAN.
pub struct AwdlUdpListener {
    _handle: NwListenerHandle,
    local_port: u16,
    incoming_rx: AsyncMutex<mpsc::UnboundedReceiver<RawIncomingConn>>,
}

impl AwdlUdpListener {
    pub async fn bind(port: u16) -> Result<Self> {
        let empty = HashMap::new();
        let (handle, local_port, incoming_rx) =
            bind_nw_listener(true, port, None, None, &empty).await?;
        Ok(Self {
            _handle: handle,
            local_port,
            incoming_rx: AsyncMutex::new(incoming_rx),
        })
    }

    pub fn local_port(&self) -> u16 {
        self.local_port
    }

    pub async fn accept(&self, timeout: Duration) -> Result<AwdlUdpConnection> {
        let raw = {
            let mut rx = self.incoming_rx.lock().await;
            tokio::time::timeout(timeout, rx.recv())
                .await
                .map_err(|_| NetError::HandshakeTimeout)?
                .ok_or(NetError::UnexpectedEof("awdl udp listener accept"))?
        };
        AwdlUdpConnection::adopt(raw, timeout).await
    }
}

/* ---------- Browser wrapper ---------- */

struct BrowserCallbackCtx {
    ready_tx: Mutex<Option<oneshot::Sender<std::result::Result<(), NetError>>>>,
    events_tx: mpsc::UnboundedSender<AwdlDiscoveryEvent>,
}

extern "C" fn browser_state_trampoline(ctx: *mut c_void, state: i32, err_code: i32) {
    if ctx.is_null() {
        return;
    }
    let ctx = unsafe { &*(ctx as *const BrowserCallbackCtx) };
    match state {
        NW_BROWSER_STATE_READY => {
            if let Ok(mut guard) = ctx.ready_tx.lock() {
                if let Some(tx) = guard.take() {
                    let _ = tx.send(Ok(()));
                }
            }
        }
        NW_BROWSER_STATE_FAILED => {
            if let Ok(mut guard) = ctx.ready_tx.lock() {
                if let Some(tx) = guard.take() {
                    let _ = tx.send(Err(nw_err_to_net_error("nw_browser failed", err_code)));
                }
            }
        }
        NW_BROWSER_STATE_CANCELLED => {
            if let Ok(mut guard) = ctx.ready_tx.lock() {
                if let Some(tx) = guard.take() {
                    let _ = tx.send(Err(NetError::Awdl("browser cancelled".into())));
                }
            }
        }
        _ => {}
    }
}

extern "C" fn browser_result_trampoline(
    ctx: *mut c_void,
    is_removed: bool,
    service_name: *const c_char,
    service_type: *const c_char,
    domain: *const c_char,
    interfaces_csv: *const c_char,
    raw_txt: *const u8,
    raw_txt_len: usize,
) {
    if ctx.is_null() {
        return;
    }
    let ctx = unsafe { &*(ctx as *const BrowserCallbackCtx) };
    let name = cstr_to_string(service_name);
    if name.is_empty() {
        return;
    }

    if is_removed {
        let _ = ctx
            .events_tx
            .send(AwdlDiscoveryEvent::Removed { service_name: name });
        return;
    }

    let stype = cstr_to_string(service_type);
    let dom = cstr_to_string(domain);
    let ifaces_raw = cstr_to_string(interfaces_csv);
    let interfaces: Vec<String> = ifaces_raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();

    let txt_map = if !raw_txt.is_null() && raw_txt_len > 0 {
        let bytes = unsafe { std::slice::from_raw_parts(raw_txt, raw_txt_len) };
        parse_dns_txt_bytes(bytes)
    } else {
        HashMap::new()
    };

    let host_id = txt_map.get("id").filter(|v| !v.is_empty()).cloned();
    let host_name = txt_map.get("name").filter(|v| !v.is_empty()).cloned();
    let os = txt_map
        .get("os")
        .and_then(|v| match v.to_ascii_lowercase().as_str() {
            "macos" | "darwin" => Some(OsKind::MacOS),
            "windows" | "win32" => Some(OsKind::Windows),
            _ => None,
        });
    let protocol_version = txt_map
        .get("ver")
        .and_then(|v| v.parse::<u16>().ok())
        .or(Some(PROTOCOL_VERSION));

    let _ = ctx.events_tx.send(AwdlDiscoveryEvent::Found(AwdlPeer {
        service_name: name,
        service_type: stype,
        domain: dom,
        interfaces,
        host_id,
        host_name,
        os,
        protocol_version,
    }));
}

extern "C" fn browser_drop_trampoline(ctx: *mut c_void) {
    if !ctx.is_null() {
        unsafe {
            drop(Box::from_raw(ctx as *mut BrowserCallbackCtx));
        }
    }
}

fn cstr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }
}

/// Parses RFC 1035 / DNS-SD length-prefixed TXT record bytes into a key-value map.
pub fn parse_dns_txt_bytes(mut bytes: &[u8]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    while !bytes.is_empty() {
        let len = bytes[0] as usize;
        bytes = &bytes[1..];
        if len == 0 || len > bytes.len() {
            break;
        }
        let entry = &bytes[..len];
        bytes = &bytes[len..];
        if let Ok(text) = std::str::from_utf8(entry) {
            if let Some((k, v)) = text.split_once('=') {
                if !k.is_empty() {
                    map.insert(k.to_owned(), v.to_owned());
                }
            }
        }
    }
    map
}

struct NwBrowserHandle {
    raw: *mut RimlessNwBrowser,
}

unsafe impl Send for NwBrowserHandle {}
unsafe impl Sync for NwBrowserHandle {}

impl Drop for NwBrowserHandle {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe {
                rimless_nw_browser_close(self.raw);
            }
            self.raw = std::ptr::null_mut();
        }
    }
}

/// Continuous Bonjour P2P browser (`includePeerToPeer = true`) discovering nearby Macs over BLE + AWDL / LAN.
pub struct AwdlBrowser {
    _handle: NwBrowserHandle,
    events_rx: AsyncMutex<mpsc::UnboundedReceiver<AwdlDiscoveryEvent>>,
    self_host_id: Option<String>,
}

impl AwdlBrowser {
    pub async fn start(self_host_id: Option<String>) -> Result<Self> {
        let (handle, ready_rx, events_rx) = {
            let c_type = CString::new(AWDL_SERVICE_TYPE).expect("valid static service type");
            let (ready_tx, ready_rx) = oneshot::channel();
            let (events_tx, events_rx) = mpsc::unbounded_channel();
            let ctx = Box::into_raw(Box::new(BrowserCallbackCtx {
                ready_tx: Mutex::new(Some(ready_tx)),
                events_tx,
            })) as *mut c_void;

            let raw = unsafe {
                rimless_nw_browser_create(
                    c_type.as_ptr(),
                    std::ptr::null(),
                    true,
                    ctx,
                    browser_state_trampoline,
                    browser_result_trampoline,
                    browser_drop_trampoline,
                )
            };
            if raw.is_null() {
                unsafe {
                    drop(Box::from_raw(ctx as *mut BrowserCallbackCtx));
                }
                return Err(NetError::Awdl("failed to create nw_browser".into()));
            }
            (NwBrowserHandle { raw }, ready_rx, events_rx)
        };

        tokio::time::timeout(Duration::from_secs(5), ready_rx)
            .await
            .map_err(|_| NetError::Awdl("timed out waiting for nw_browser ready".into()))?
            .map_err(|_| NetError::Awdl("nw_browser state channel closed".into()))??;

        Ok(Self {
            _handle: handle,
            events_rx: AsyncMutex::new(events_rx),
            self_host_id,
        })
    }

    pub async fn next_event(&self) -> Option<AwdlDiscoveryEvent> {
        let mut rx = self.events_rx.lock().await;
        loop {
            let ev = rx.recv().await?;
            if let AwdlDiscoveryEvent::Found(ref peer) = ev {
                if let (Some(self_id), Some(found_id)) =
                    (self.self_host_id.as_deref(), peer.host_id.as_deref())
                {
                    if self_id == found_id {
                        continue;
                    }
                }
            }
            return Some(ev);
        }
    }
}

/// Performs a bounded scan for nearby Rimless peers over macOS `Network.framework` P2P (AWDL + LAN).
pub async fn discover_awdl_peers(
    timeout: Duration,
    self_host_id: Option<&str>,
) -> Result<Vec<AwdlPeer>> {
    let browser = AwdlBrowser::start(self_host_id.map(str::to_owned)).await?;
    let mut peers: HashMap<String, AwdlPeer> = HashMap::new();
    let deadline = Instant::now() + timeout;

    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, browser.next_event()).await {
            Ok(Some(AwdlDiscoveryEvent::Found(peer))) => {
                peers.insert(peer.service_name.clone(), peer);
            }
            Ok(Some(AwdlDiscoveryEvent::Removed { service_name })) => {
                peers.remove(&service_name);
            }
            Ok(None) | Err(_) => break,
        }
    }

    let mut list: Vec<AwdlPeer> = peers.into_values().collect();
    list.sort_by(|a, b| a.service_name.cmp(&b.service_name));
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_sockaddr_roundtrips_ipv4_and_scoped_ipv6() {
        let v4: SocketAddr = "127.0.0.1:24800".parse().unwrap();
        let raw_v4 = RawSockAddr::from_socket_addr(v4);
        assert_eq!(raw_v4.to_socket_addr(), Some(v4));
        assert_eq!(
            raw_v4.with_port(24801).to_socket_addr(),
            Some("127.0.0.1:24801".parse().unwrap())
        );

        let v6 = SocketAddr::V6(SocketAddrV6::new(
            "fe80::1234:5678".parse().unwrap(),
            24800,
            0,
            14, // e.g. awdl0 scope_id
        ));
        let raw_v6 = RawSockAddr::from_socket_addr(v6);
        let replaced = raw_v6.with_port(24899).to_socket_addr().unwrap();
        assert_eq!(
            replaced,
            SocketAddr::V6(SocketAddrV6::new(
                "fe80::1234:5678".parse().unwrap(),
                24899,
                0,
                14
            ))
        );
    }

    #[test]
    fn parses_rfc1035_dns_txt_bytes() {
        let mut raw = Vec::new();
        for entry in ["ver=1", "id=mac-1", "name=Work Mac", "os=macos"] {
            raw.push(entry.len() as u8);
            raw.extend_from_slice(entry.as_bytes());
        }
        let parsed = parse_dns_txt_bytes(&raw);
        assert_eq!(parsed.get("ver").map(String::as_str), Some("1"));
        assert_eq!(parsed.get("id").map(String::as_str), Some("mac-1"));
        assert_eq!(parsed.get("name").map(String::as_str), Some("Work Mac"));
        assert_eq!(parsed.get("os").map(String::as_str), Some("macos"));
    }

    #[tokio::test]
    async fn awdl_tcp_and_udp_loopback_via_network_framework() {
        // TCP test over Network.framework
        let tcp_listener = AwdlTcpListener::bind(0, None, &HashMap::new())
            .await
            .unwrap();
        let tcp_port = tcp_listener.local_port();
        assert!(tcp_port > 0);

        let srv_tcp = tokio::spawn(async move {
            let conn = tcp_listener.accept(Duration::from_secs(5)).await.unwrap();
            let (mut r, mut w) = conn.split();
            let mut buf = [0u8; 5];
            r.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"hello");
            w.write_all(b"world").await.unwrap();
        });

        let target_tcp = RawSockAddr::from_socket_addr(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            tcp_port,
        ));
        let cli_tcp = AwdlTcpConnection::connect_raw_addr(&target_tcp, Duration::from_secs(5))
            .await
            .unwrap();
        let path = cli_tcp.path_info();
        assert!(path.remote_addr.is_some());

        let (mut cr, mut cw) = cli_tcp.split();
        cw.write_all(b"hello").await.unwrap();
        let mut reply = [0u8; 5];
        cr.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"world");
        srv_tcp.await.unwrap();

        // UDP test over Network.framework
        let udp_listener = AwdlUdpListener::bind(0).await.unwrap();
        let udp_port = udp_listener.local_port();
        assert!(udp_port > 0);

        let (done_tx, done_rx) = oneshot::channel::<()>();
        let srv_udp = tokio::spawn(async move {
            let conn = udp_listener.accept(Duration::from_secs(5)).await.unwrap();
            let (pkt, _) = conn.recv_datagram().await.unwrap();
            assert_eq!(&pkt, b"ping-udp");
            conn.send_datagram(b"pong-udp").await.unwrap();
            let _ = done_rx.await;
        });

        let target_udp = RawSockAddr::from_socket_addr(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            udp_port,
        ));
        let cli_udp = AwdlUdpConnection::connect_raw_addr(&target_udp, Duration::from_secs(5))
            .await
            .unwrap();
        cli_udp.send_datagram(b"ping-udp").await.unwrap();
        let (udp_reply, _) = tokio::time::timeout(Duration::from_secs(5), cli_udp.recv_datagram())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&udp_reply, b"pong-udp");
        let _ = done_tx.send(());
        srv_udp.await.unwrap();
    }
}
