//! The C ABI of the engine (`include/mtproto_engine.h`).
//!
//! # Safety
//!
//! The exported functions are `unsafe` because of their pointers. The caller keeps the header's rules,
//! which every `SAFETY` comment below relies on:
//! - an engine pointer is NULL or one `mt_engine_create` returned and `mt_engine_destroy` has not been
//!   given; a buffer pointer is NULL or an event's payload not yet freed;
//! - a struct pointer is NULL or points to an initialized, aligned struct, and a pointer with a length or
//!   count is NULL or points to that many initialized elements; both stay valid and unchanged until the call
//!   returns, which has copied what it keeps;
//! - callbacks and their context may be used from any thread until `mt_engine_destroy` returns, and do not
//!   unwind.

// Unsafe code is this crate's job. Each block holds one unsafe operation and says why it is sound.
#![allow(unsafe_code)]
#![deny(clippy::missing_safety_doc)]
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks, clippy::multiple_unsafe_ops_per_block)]
// Nothing here may panic or wrap on what a caller or a server passes.
#![cfg_attr(
    not(test),
    deny(
        clippy::arithmetic_side_effects,
        clippy::indexing_slicing,
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic
    )
)]

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use zeroize::Zeroize;

use mtproto_engine::mtproto_core::auth_key::AuthKey;
use mtproto_engine::mtproto_core::crypto::RsaPublicKey;
use mtproto_engine::mtproto_core::rpc::{
    ApiEnvironment, ClientProxy, RequestFlags, RequestId, RpcEvent, RpcRequest, SessionRole, Verification,
    VerificationKind,
};
use mtproto_engine::mtproto_core::session::{DestroyAuthKeyOutcome, ServerSalt};
use mtproto_engine::mtproto_core::transport::Framing;
use mtproto_engine::{
    AuthKeyMaterial, BoundTemporaryKey, DcAddress, Engine, EngineCallbacks, EngineConfig, EngineEvent, KeyGeneration,
    LogLevel, PfsSetup, ProxyConfig, SessionHandle, SessionSetup, StreamHost, StreamId, StreamTarget,
    TransportPreference, WebEndpoint,
};

pub const ABI_VERSION: u32 = 6;

/// `MTEvent.flags` of `MTEventKindReleased`: the request may have reached the server.
pub const RELEASED_MAY_HAVE_RUN: u32 = 1 << 0;

/// `MTEvent.flags` of `MTEventKindCompleted`: the request went out under more than one msg_id.
pub const COMPLETED_SENT_AGAIN: u32 = 1 << 0;
/// `MTEvent.flags` of `MTEventKindCompleted`: the answered message carried `invokeAfterMsg`. Its
/// `integer1` is the answered send's msg_id and `integer2` the msg_id its `invokeAfterMsg` named (0 when
/// none).
pub const COMPLETED_CHAINED: u32 = 1 << 1;

/// `MTEvent.flags` of `MTEventKindUpdatesReset`: a session change; the payload lists, as little-endian `u64`
/// request ids, every request still held, each of which the new session will answer.
pub const UPDATES_RESET_PENDING: u32 = 1 << 0;

/// `MTEvent.flags` of `MTEventKindAuthKeyCreated`: exactly one is set.
pub const AUTH_KEY_CREATED_TEMPORARY: u32 = 1 << 0;
pub const AUTH_KEY_CREATED_PERMANENT: u32 = 1 << 1;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MTBytes {
    pub data: *const u8,
    pub length: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MTString {
    pub data: *const u8,
    pub length: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MTSaltEntry {
    pub salt: i64,
    pub valid_since: f64,
    pub valid_until: f64,
}

/// A temporary key the server has bound to the session's permanent key; `expires_at` in server time.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MTTemporaryKey {
    pub key: MTBytes,
    pub expires_at: i32,
    pub bound_to: i64,
    pub salts: *const MTSaltEntry,
    pub salt_count: usize,
    pub has_init_hash: u8,
    pub init_hash: MTString,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MTAddress {
    pub host: MTString,
    pub port: u16,
    pub secret: MTBytes,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MTProxy {
    pub kind: u8,
    pub host: MTString,
    pub port: u16,
    pub username: MTString,
    pub password: MTString,
    pub secret: MTBytes,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MTEnvironment {
    pub layer: i32,
    pub api_id: i32,
    pub device_model: MTString,
    pub system_version: MTString,
    pub app_version: MTString,
    pub system_lang_code: MTString,
    pub lang_pack: MTString,
    pub lang_code: MTString,
    pub has_proxy: u8,
    pub proxy_address: MTString,
    pub proxy_port: i32,
    pub has_params: u8,
    pub params: MTBytes,
    pub init_hash: MTString,
    pub disable_updates: u8,
}

#[repr(C)]
pub struct MTSessionSetup {
    pub datacenter_id: i32,
    pub obfuscation_dc_id: i16,
    pub role: u8,
    pub framing: u8,
    pub addresses: *const MTAddress,
    pub address_count: usize,
    pub proxy: MTProxy,
    pub auth_key: MTBytes,
    pub salts: *const MTSaltEntry,
    pub salt_count: usize,
    pub has_init_hash: u8,
    pub init_hash: MTString,
    pub generate_key: u8,
    pub public_keys_pem: *const MTString,
    pub public_key_count: usize,
    pub temp_key_expires_in: i32,
    pub environment: *const MTEnvironment,
    pub time_difference: f64,
    pub online: u8,
    pub paused: u8,
    pub keep_connected: u8,
    pub idle_disconnect_after: f64,
    pub request_timeout: f64,
    pub pfs_lifetime: i32,
    pub pfs_make_permanent_key: u8,
    pub pfs_temporary_key: *const MTTemporaryKey,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MTRequest {
    pub id: u64,
    pub body: MTBytes,
    pub flags: u32,
    pub expected_response_size: u32,
    pub invoke_after: u64,
}

#[repr(C)]
pub struct MTEvent {
    pub kind: u32,
    pub request_id: u64,
    pub code: i32,
    pub flags: u32,
    pub text: MTString,
    pub text2: MTString,
    pub payload: *mut MTBuffer,
    pub value1: f64,
    pub value2: f64,
    pub integer1: i64,
    pub integer2: i64,
    pub salts: *const MTSaltEntry,
    pub salt_count: usize,
}

pub struct MTBuffer {
    data: Vec<u8>,
    secret: bool,
}

impl Drop for MTBuffer {
    fn drop(&mut self) {
        if self.secret {
            self.data.zeroize();
        }
    }
}

/// Where a host stream goes; the strings live for the duration of the call.
#[repr(C)]
pub struct MTStreamTarget {
    pub host: MTString,
    pub port: u16,
    /// 1: TLS with `server_name`, offering `alpn` (comma-separated), without checking the certificate.
    pub tls: u8,
    pub server_name: MTString,
    pub alpn: MTString,
    /// 1: the host's WEB proxy carrier rather than a network connection; host and port are the
    /// datacenter's, which the relay ignores.
    pub carrier: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MTStreamHost {
    pub open: Option<unsafe extern "C" fn(context: *mut c_void, stream: u64, target: *const MTStreamTarget)>,
    pub write: Option<unsafe extern "C" fn(context: *mut c_void, stream: u64, bytes: MTBytes)>,
    pub close: Option<unsafe extern "C" fn(context: *mut c_void, stream: u64)>,
    pub resume: Option<unsafe extern "C" fn(context: *mut c_void, stream: u64)>,
}

#[repr(C)]
pub struct MTWebEndpoint {
    pub host: MTString,
    pub port: u16,
    pub path: MTString,
    /// Where to connect instead of looking `host` up; empty for none.
    pub address: MTString,
    /// The WebSocket endpoint on the same front; empty for none.
    pub ws_path: MTString,
}

pub type MTEventCallback = Option<unsafe extern "C" fn(context: *mut c_void, session: u64, event: *const MTEvent)>;
pub type MTLogCallback = Option<unsafe extern "C" fn(context: *mut c_void, level: i32, message: MTString)>;
pub type MTLogFilterCallback = Option<unsafe extern "C" fn(context: *mut c_void, level: i32) -> u8>;

pub struct MTEngine {
    engine: Engine,
    bridge: Arc<Bridge>,
}

struct ContextPointer(*mut c_void);

// SAFETY: the engine never reads through the pointer; it only hands it back to the callbacks, which the
// header says run on the engine's threads.
unsafe impl Send for ContextPointer {}
// SAFETY: as for `Send`.
unsafe impl Sync for ContextPointer {}

// The C caller uses one engine pointer from any thread, which no compiler check sees through a raw pointer.
const _: () = {
    const fn shared_between_threads<T: Send + Sync>() {}
    shared_between_threads::<MTEngine>();
};

struct Bridge {
    context: ContextPointer,
    on_event: MTEventCallback,
    on_log: MTLogCallback,
    /// `mt_engine_set_log_filter`: which levels the host keeps. Set at most once.
    log_filter: std::sync::OnceLock<unsafe extern "C" fn(context: *mut c_void, level: i32) -> u8>,
    closed: AtomicBool,
}

fn log_level_code(level: LogLevel) -> i32 {
    match level {
        LogLevel::Error => 0,
        LogLevel::Warning => 1,
        LogLevel::Info => 2,
        LogLevel::Debug => 3,
    }
}

const EMPTY_STRING: MTString = MTString { data: std::ptr::null(), length: 0 };

fn string_ref(text: &str) -> MTString {
    MTString { data: text.as_ptr(), length: text.len() }
}

fn buffer(data: Vec<u8>, secret: bool) -> *mut MTBuffer {
    Box::into_raw(Box::new(MTBuffer { data, secret }))
}

impl Bridge {
    fn emit(&self, session: SessionHandle, event: MTEvent, payload: Option<Vec<u8>>) {
        self.deliver(session, event, payload, false);
    }

    fn emit_secret(&self, session: SessionHandle, event: MTEvent, mut payload: Vec<u8>) {
        if self.on_event.is_none() || self.closed.load(Ordering::Acquire) {
            payload.zeroize();
            return;
        }
        self.deliver(session, event, Some(payload), true);
    }

    fn deliver(&self, session: SessionHandle, mut event: MTEvent, mut payload: Option<Vec<u8>>, secret: bool) {
        let callback = match self.on_event {
            Some(callback) if !self.closed.load(Ordering::Acquire) => callback,
            _ => {
                if secret && let Some(data) = payload.as_mut() {
                    data.zeroize();
                }
                return;
            }
        };
        if let Some(data) = payload {
            event.payload = buffer(data, secret);
        }
        // SAFETY: the host's function, given its own context; `event` and what it points to outlive the call.
        unsafe { callback(self.context.0, session.0, &event) };
    }
}

fn blank(kind: u32) -> MTEvent {
    MTEvent {
        kind,
        request_id: 0,
        code: 0,
        flags: 0,
        text: EMPTY_STRING,
        text2: EMPTY_STRING,
        payload: std::ptr::null_mut(),
        value1: 0.0,
        value2: 0.0,
        integer1: 0,
        integer2: 0,
        salts: std::ptr::null(),
        salt_count: 0,
    }
}

impl EngineCallbacks for Bridge {
    fn on_event(&self, session: SessionHandle, event: EngineEvent) {
        match event {
            EngineEvent::Rpc(event) => self.on_rpc_event(session, event),
            EngineEvent::Progress { id, progress, packet_length } => {
                let mut event = blank(4);
                event.request_id = id.0;
                event.value1 = progress as f64;
                event.value2 = packet_length as f64;
                self.emit(session, event, None);
            }
            EngineEvent::ConnectionState { state, proxy_address } => {
                let mut event = blank(18);
                let mut flags = 0u32;
                if state.network_available {
                    flags |= 1;
                }
                if state.connected {
                    flags |= 2;
                }
                if state.updating_connection_context {
                    flags |= 4;
                }
                if state.performing_service_tasks {
                    flags |= 8;
                }
                if state.proxy_has_connection_issues {
                    flags |= 16;
                }
                if state.awaiting_key_binding {
                    flags |= 32;
                }
                event.flags = flags;
                let address = proxy_address.unwrap_or_default();
                event.text = string_ref(&address);
                self.emit(session, event, None);
            }
            EngineEvent::AuthKeyRequired => self.emit(session, blank(19), None),
            EngineEvent::AuthKeyInvalid { code } => {
                let mut event = blank(20);
                event.code = code;
                self.emit(session, event, None);
            }
            EngineEvent::AuthKeyCreated { key, salt, time_difference, expires_at, dc_id } => {
                let mut event = blank(21);
                event.integer1 = salt;
                event.integer2 = expires_at.map(i64::from).unwrap_or(0);
                event.value1 = time_difference;
                event.code = dc_id;
                event.flags =
                    if expires_at.is_some() { AUTH_KEY_CREATED_TEMPORARY } else { AUTH_KEY_CREATED_PERMANENT };
                self.emit_secret(session, event, key.into_vec());
            }
            EngineEvent::AuthKeyCreationFailed { reason } => {
                let mut event = blank(22);
                event.text = string_ref(&reason);
                self.emit(session, event, None);
            }
            EngineEvent::TransportFlood => self.emit(session, blank(23), None),
            EngineEvent::PermanentKeyInvalid => self.emit(session, blank(32), None),
            EngineEvent::TemporaryKeyInUse { key_id, expires_at, adopted, dc_id, permanent_key_id } => {
                let mut event = blank(33);
                event.code = dc_id;
                event.request_id = permanent_key_id as u64;
                event.integer1 = key_id;
                event.integer2 = i64::from(expires_at);
                event.flags = u32::from(adopted);
                self.emit(session, event, None);
            }
            EngineEvent::TemporaryKeyDropped { key_id } => {
                let mut event = blank(34);
                event.integer1 = key_id;
                self.emit(session, event, None);
            }
            EngineEvent::NetworkUsage { incoming, outgoing, cellular } => {
                let mut event = blank(24);
                event.flags = u32::from(cellular);
                event.integer1 = incoming as i64;
                event.integer2 = outgoing as i64;
                self.emit(session, event, None);
            }
            EngineEvent::AddressResult { index, success } => {
                let mut event = blank(25);
                event.integer1 = index as i64;
                event.code = i32::from(success);
                self.emit(session, event, None);
            }
            EngineEvent::ConnectionDropped { reason, answered, age } => {
                let mut event = blank(29);
                event.text = string_ref(reason.name());
                event.flags = u32::from(answered);
                event.value1 = age;
                self.emit(session, event, None);
            }
            EngineEvent::Closed => self.emit(session, blank(26), None),
            EngineEvent::RouteMemory { memory } => self.emit(session, blank(35), Some(memory)),
        }
    }

    fn on_log(&self, level: LogLevel, message: &str) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        if let Some(callback) = self.on_log {
            // SAFETY: the host's function, given its own context; `message` outlives the call.
            unsafe { callback(self.context.0, log_level_code(level), string_ref(message)) };
        }
    }

    fn log_enabled(&self, level: LogLevel) -> bool {
        if self.on_log.is_none() || self.closed.load(Ordering::Acquire) {
            return false;
        }
        match self.log_filter.get() {
            // SAFETY: the host's function, given its own context.
            Some(filter) => (unsafe { filter(self.context.0, log_level_code(level)) }) != 0,
            None => true,
        }
    }
}

impl Bridge {
    fn on_rpc_event(&self, session: SessionHandle, event: RpcEvent) {
        match event {
            RpcEvent::Completed {
                id,
                body,
                response_time,
                duration,
                transmissions,
                answered_msg_id,
                chained_to_msg_id,
            } => {
                let mut event = blank(1);
                event.request_id = id.0;
                event.flags = (if transmissions > 1 { COMPLETED_SENT_AGAIN } else { 0 })
                    | (if chained_to_msg_id != 0 { COMPLETED_CHAINED } else { 0 });
                event.integer1 = answered_msg_id;
                event.integer2 = chained_to_msg_id;
                event.value1 = response_time;
                event.value2 = duration;
                self.emit(session, event, Some(body));
            }
            RpcEvent::Failed { id, code, message, response_time, duration } => {
                let mut event = blank(2);
                event.request_id = id.0;
                event.code = code;
                event.text = string_ref(&message);
                event.value1 = response_time;
                event.value2 = duration;
                self.emit(session, event, None);
            }
            RpcEvent::Acknowledged { id } => {
                let mut event = blank(3);
                event.request_id = id.0;
                self.emit(session, event, None);
            }
            RpcEvent::FloodWaitReported { id, message } => {
                let mut event = blank(5);
                event.request_id = id.0;
                event.text = string_ref(&message);
                self.emit(session, event, None);
            }
            RpcEvent::AuthorizationRequired { message } => {
                let mut event = blank(6);
                event.text = string_ref(&message);
                self.emit(session, event, None);
            }
            RpcEvent::SoftAuthReset { message } => {
                let mut event = blank(7);
                event.text = string_ref(&message);
                self.emit(session, event, None);
            }
            RpcEvent::AuthTokenRequired => self.emit(session, blank(8), None),
            RpcEvent::TemporaryKeyRejected => self.emit(session, blank(9), None),
            RpcEvent::InitHashStored { hash } => {
                let mut event = blank(10);
                event.text = string_ref(&hash);
                self.emit(session, event, None);
            }
            RpcEvent::InitHashCleared => self.emit(session, blank(11), None),
            RpcEvent::VerificationRequired { id, kind } => {
                let mut event = blank(12);
                event.request_id = id.0;
                match kind {
                    VerificationKind::Apns { nonce } => {
                        event.code = 1;
                        event.text = string_ref(&nonce);
                        self.emit(session, event, None);
                    }
                    VerificationKind::Recaptcha { method, site_key } => {
                        event.code = 2;
                        event.text = string_ref(&method);
                        event.text2 = string_ref(&site_key);
                        self.emit(session, event, None);
                    }
                }
            }
            RpcEvent::UpdatesReset { pending } => {
                let mut event = blank(13);
                match pending {
                    Some(ids) => {
                        event.flags = UPDATES_RESET_PENDING;
                        let mut payload = Vec::with_capacity(ids.len().saturating_mul(8));
                        for id in ids {
                            payload.extend_from_slice(&id.0.to_le_bytes());
                        }
                        self.emit(session, event, Some(payload));
                    }
                    None => self.emit(session, event, None),
                }
            }
            RpcEvent::Update { body } => self.emit(session, blank(14), Some(body)),
            RpcEvent::TimeDifferenceUpdated { difference } => {
                let mut event = blank(15);
                event.value1 = difference;
                self.emit(session, event, None);
            }
            RpcEvent::SaltsUpdated { salts } => {
                let entries: Vec<MTSaltEntry> = salts
                    .iter()
                    .map(|salt| MTSaltEntry {
                        salt: salt.salt,
                        valid_since: salt.valid_since,
                        valid_until: salt.valid_until,
                    })
                    .collect();
                let mut event = blank(16);
                event.salts = entries.as_ptr();
                event.salt_count = entries.len();
                self.emit(session, event, None);
            }
            RpcEvent::Pong { rtt } => {
                let mut event = blank(17);
                event.value1 = rtt;
                self.emit(session, event, None);
            }
            RpcEvent::ConnectionShouldReset => {}
            RpcEvent::TemporaryKeyBound => self.emit(session, blank(30), None),
            RpcEvent::TemporaryKeyBindFailed { code, message } => {
                let mut event = blank(31);
                event.code = code;
                event.text = string_ref(&message);
                self.emit(session, event, None);
            }
            RpcEvent::AuthKeyDestroyed { outcome } => {
                let mut event = blank(28);
                event.code = match outcome {
                    DestroyAuthKeyOutcome::Ok => 0,
                    DestroyAuthKeyOutcome::None => 1,
                    DestroyAuthKeyOutcome::Fail => 2,
                };
                self.emit(session, event, None);
            }
            RpcEvent::RetryDecisionRequired {
                id,
                code,
                message,
                flood_wait_seconds,
                flood_wait_text,
                server_errors,
            } => {
                let mut event = blank(27);
                event.request_id = id.0;
                event.code = code;
                event.text = string_ref(&message);
                let flood_text = flood_wait_text.unwrap_or_default();
                event.text2 = string_ref(&flood_text);
                event.integer1 = flood_wait_seconds;
                event.integer2 = i64::from(server_errors);
                self.emit(session, event, None);
            }
            RpcEvent::Released { id, may_have_run, retry_after } => {
                let mut event = blank(36);
                event.request_id = id.0;
                event.flags = if may_have_run { RELEASED_MAY_HAVE_RUN } else { 0 };
                event.value1 = retry_after;
                self.emit(session, event, None);
            }
        }
    }
}

/// The elements of a pointer and count pair. Empty for NULL, and for what no allocation can be: a
/// misaligned pointer, or more than `isize::MAX` bytes (a negative length made unsigned).
///
/// # Safety
/// Otherwise `pointer` leads to `count` initialized elements that stay unchanged for `'a`.
unsafe fn slice<'a, T>(pointer: *const T, count: usize) -> &'a [T] {
    let fits = count.checked_mul(size_of::<T>()).is_some_and(|size| size <= isize::MAX as usize);
    if pointer.is_null() || count == 0 || !pointer.is_aligned() || !fits {
        return &[];
    }
    // SAFETY: non-null, aligned and at most `isize::MAX` bytes (just checked); the caller's contract for the rest.
    unsafe { std::slice::from_raw_parts(pointer, count) }
}

/// # Safety
/// As the header says of `MTBytes`: see `slice`.
unsafe fn bytes(value: MTBytes) -> Vec<u8> {
    // SAFETY: this function's contract.
    unsafe { slice(value.data, value.length) }.to_vec()
}

/// # Safety
/// As the header says of `MTString`: see `slice`.
unsafe fn text(value: MTString) -> String {
    // SAFETY: this function's contract.
    String::from_utf8_lossy(unsafe { slice(value.data, value.length) }).into_owned()
}

/// # Safety
/// `pointer` and `count`: see `slice`.
unsafe fn salts(pointer: *const MTSaltEntry, count: usize) -> Vec<ServerSalt> {
    // SAFETY: this function's contract.
    unsafe { slice(pointer, count) }
        .iter()
        .map(|entry| ServerSalt { salt: entry.salt, valid_since: entry.valid_since, valid_until: entry.valid_until })
        .collect()
}

/// # Safety
/// `pointer` and `count`: see `slice`; so for every address's host and secret.
unsafe fn addresses(pointer: *const MTAddress, count: usize) -> Vec<DcAddress> {
    // SAFETY: this function's contract.
    unsafe { slice(pointer, count) }
        .iter()
        .map(|address| {
            // SAFETY: this function's contract covers the address's fields.
            let secret = unsafe { bytes(address.secret) };
            DcAddress {
                // SAFETY: as above.
                host: unsafe { text(address.host) },
                port: address.port,
                secret: (!secret.is_empty()).then_some(secret),
            }
        })
        .collect()
}

/// # Safety
/// The strings and `secret` are as the header says: see `slice`.
unsafe fn proxy(value: &MTProxy) -> Option<ProxyConfig> {
    // SAFETY: this function's contract.
    let host = || unsafe { text(value.host) };
    // SAFETY: this function's contract.
    let secret = || unsafe { bytes(value.secret) };
    let credentials = || {
        // SAFETY: this function's contract.
        let username = unsafe { text(value.username) };
        // SAFETY: this function's contract.
        let password = unsafe { text(value.password) };
        let password = (!password.is_empty() || value.username.length > 0).then_some(password);
        ((!username.is_empty()).then_some(username), password)
    };
    match value.kind {
        1 => {
            let (username, password) = credentials();
            Some(ProxyConfig::Socks5 { host: host(), port: value.port, username, password })
        }
        2 => Some(ProxyConfig::MtProxy { host: host(), port: value.port, secret: secret() }),
        3 => {
            let (username, password) = credentials();
            Some(ProxyConfig::Http { host: host(), port: value.port, username, password })
        }
        4 => Some(ProxyConfig::Web { host: host(), secret: secret() }),
        _ => None,
    }
}

/// # Safety
/// The strings and `params` are as the header says: see `slice`.
unsafe fn environment(value: &MTEnvironment) -> ApiEnvironment {
    // SAFETY: this function's contract.
    let string = |field: MTString| unsafe { text(field) };
    ApiEnvironment {
        layer: value.layer,
        api_id: value.api_id,
        device_model: string(value.device_model),
        system_version: string(value.system_version),
        app_version: string(value.app_version),
        system_lang_code: string(value.system_lang_code),
        lang_pack: string(value.lang_pack),
        lang_code: string(value.lang_code),
        proxy: (value.has_proxy != 0)
            .then(|| ClientProxy { address: string(value.proxy_address), port: value.proxy_port }),
        // SAFETY: this function's contract.
        params: (value.has_params != 0).then(|| unsafe { bytes(value.params) }),
        init_hash: string(value.init_hash),
        disable_updates: value.disable_updates != 0,
    }
}

/// # Safety
/// `body` is as the header says: see `slice`.
unsafe fn request(value: &MTRequest) -> RpcRequest {
    let flags = value.flags;
    RpcRequest {
        id: RequestId(value.id),
        // SAFETY: this function's contract.
        body: unsafe { bytes(value.body) },
        flags: RequestFlags {
            automatic_flood_wait: flags & 1 != 0,
            report_flood_wait: flags & 2 != 0,
            retry_server_errors: flags & 4 != 0,
            quick_ack: flags & 8 != 0,
            progress: flags & 16 != 0,
            timeout_timer: flags & 32 != 0,
            without_updates: flags & 64 != 0,
            delegate_retry_decisions: flags & 128 != 0,
            lead: flags & 256 != 0,
            expected_response_size: value.expected_response_size,
        },
        invoke_after: (value.invoke_after != 0).then_some(RequestId(value.invoke_after)),
    }
}

/// # Safety
/// `pointer` is NULL or a live engine that stays alive for `'a`.
unsafe fn engine<'a>(pointer: *mut MTEngine) -> Option<&'a Engine> {
    // SAFETY: this function's contract.
    unsafe { pointer.as_ref() }.map(|wrapper| &wrapper.engine)
}

/// The keys of an array of PEM strings; those that do not parse are left out.
///
/// # Safety
/// `pointer` and `count`, and every string: see `slice`.
unsafe fn public_keys(pointer: *const MTString, count: usize) -> Vec<RsaPublicKey> {
    // SAFETY: this function's contract.
    unsafe { slice(pointer, count) }
        .iter()
        // SAFETY: this function's contract covers each string.
        .filter_map(|pem| RsaPublicKey::from_pem(&unsafe { text(*pem) }).ok())
        .collect()
}

/// initConnection flags added to every initConnection of every engine in the process (device facts, such as Telegram
/// Android's 1024 on an emulator); bits 0 and 1 stay the engine's. Takes effect for initConnections written after it.
#[unsafe(no_mangle)]
pub extern "C" fn mt_set_init_connection_flags(flags: i32) {
    mtproto_engine::mtproto_core::rpc::set_init_connection_extra_flags(flags);
}

#[unsafe(no_mangle)]
pub extern "C" fn mt_engine_abi_version() -> u32 {
    ABI_VERSION
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_engine_create(
    worker_threads: u32,
    context: *mut c_void,
    on_event: MTEventCallback,
    on_log: MTLogCallback,
) -> *mut MTEngine {
    let mut config = EngineConfig::default();
    if worker_threads > 0 {
        config.worker_threads = worker_threads as usize;
    }
    let bridge = Arc::new(Bridge {
        context: ContextPointer(context),
        on_event,
        on_log,
        log_filter: std::sync::OnceLock::new(),
        closed: AtomicBool::new(false),
    });
    match Engine::new(config, bridge.clone()) {
        Ok(engine) => Box::into_raw(Box::new(MTEngine { engine, bridge })),
        Err(_) => std::ptr::null_mut(),
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_engine_destroy(pointer: *mut MTEngine) {
    if pointer.is_null() {
        return;
    }
    {
        // Shared while the workers stop: a callback still running on one may be calling into the engine.
        // SAFETY: non-null, and the header's rules: created by `mt_engine_create`, destroyed once.
        let wrapper = unsafe { &*pointer };
        wrapper.bridge.closed.store(true, Ordering::Release);
        wrapper.engine.shutdown();
    }
    // SAFETY: the pointer came from `Box::into_raw`; the workers are stopped (but for one whose own callback
    // is destroying the engine: it keeps its own references and calls the host no more), and the caller makes
    // no further call with it.
    drop(unsafe { Box::from_raw(pointer) });
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_engine_next_request_id(pointer: *mut MTEngine) -> u64 {
    // SAFETY: the header's rules for the engine pointer.
    unsafe { engine(pointer) }.map(|engine| engine.next_request_id().0).unwrap_or(0)
}

/// Which log levels the host keeps (`filter(context, level)` returns non-zero; levels as in `on_log`), so the engine does not
/// format lines the host would drop: its per-call query trace is skipped when `filter` says no to `Info`.
/// Called from worker threads, before each such batch of lines. Takes effect once; later calls and a null
/// `filter` are ignored. Without it every line is formatted and passed to `on_log`.
///
/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_engine_set_log_filter(pointer: *mut MTEngine, filter: MTLogFilterCallback) {
    // SAFETY: the header's rules for the engine pointer.
    if let (Some(wrapper), Some(filter)) = (unsafe { pointer.as_ref() }, filter) {
        let _ = wrapper.bridge.log_filter.set(filter);
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_engine_set_network_available(pointer: *mut MTEngine, available: u8) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        engine.set_network_available(available != 0);
    }
}

/// The device's path to the network changed, in any way: connections bound to an address the device no
/// longer has reconnect now. `cellular`: the path is cellular data; traffic of a VPN's tunnel and of host
/// streams counts as the path does.
///
/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_engine_path_changed(pointer: *mut MTEngine, cellular: u8) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        engine.path_changed(cellular != 0);
    }
}

/// The network the device is on now: an opaque key (a salted hash of what identifies the network),
/// empty when unknown. What sessions learn about TCP and HTTP is remembered per key.
///
/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_engine_set_network(pointer: *mut MTEngine, key: MTBytes) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        // SAFETY: the header's rules for `MTBytes`.
        engine.set_network(&unsafe { bytes(key) });
    }
}

/// The route memory an earlier run reported with `MTEventKindRouteMemoryChanged`.
///
/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_engine_set_route_memory(pointer: *mut MTEngine, memory: MTBytes) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        // SAFETY: the header's rules for `MTBytes`.
        engine.set_route_memory(&unsafe { bytes(memory) });
    }
}

/// The host's side of streams the engine cannot open itself; its callbacks get the engine's context.
struct FfiStreamHost {
    bridge: Arc<Bridge>,
    callbacks: MTStreamHost,
}

impl FfiStreamHost {
    fn live(&self) -> bool {
        !self.bridge.closed.load(Ordering::Acquire)
    }
}

impl StreamHost for FfiStreamHost {
    fn open(&self, stream: StreamId, target: &StreamTarget) {
        let Some(open) = self.callbacks.open.filter(|_| self.live()) else {
            return;
        };
        let server_name = target.tls_server_name.clone().unwrap_or_default();
        let alpn = target.alpn.join(",");
        let target = MTStreamTarget {
            host: string_ref(&target.host),
            port: target.port,
            tls: u8::from(target.tls_server_name.is_some()),
            server_name: string_ref(&server_name),
            alpn: string_ref(&alpn),
            carrier: u8::from(target.carrier),
        };
        // SAFETY: the host's function, given its own context; `target` and its strings outlive the call.
        unsafe { open(self.bridge.context.0, stream.0, &target) };
    }

    fn write(&self, stream: StreamId, bytes: &[u8]) {
        if let Some(write) = self.callbacks.write.filter(|_| self.live()) {
            let bytes = MTBytes { data: bytes.as_ptr(), length: bytes.len() };
            // SAFETY: the host's function, given its own context; the bytes outlive the call.
            unsafe { write(self.bridge.context.0, stream.0, bytes) };
        }
    }

    /// Delivered during `mt_engine_destroy` too: the host still has to let go of the stream. Never after it:
    /// `Engine::shutdown` closes what is left.
    fn close(&self, stream: StreamId) {
        if let Some(close) = self.callbacks.close {
            // SAFETY: the host's function, given its own context.
            unsafe { close(self.bridge.context.0, stream.0) };
        }
    }

    fn resume(&self, stream: StreamId) {
        if let Some(resume) = self.callbacks.resume.filter(|_| self.live()) {
            // SAFETY: the host's function, given its own context.
            unsafe { resume(self.bridge.context.0, stream.0) };
        }
    }
}

/// The host that opens streams for the engine (Telegram Web's HTTPS endpoint over the platform's TLS);
/// NULL removes it. The callbacks get the context given to mt_engine_create and may call back into
/// the engine.
///
/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_engine_set_stream_host(pointer: *mut MTEngine, host: *const MTStreamHost) {
    // SAFETY: the header's rules for the engine pointer.
    let Some(wrapper) = (unsafe { pointer.as_ref() }) else {
        return;
    };
    // SAFETY: the header's rules for struct pointers.
    let host = unsafe { host.as_ref() }.map(|callbacks| {
        Arc::new(FfiStreamHost { bridge: wrapper.bridge.clone(), callbacks: *callbacks }) as Arc<dyn StreamHost>
    });
    wrapper.engine.set_stream_host(host);
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_stream_opened(pointer: *mut MTEngine, stream: u64) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        engine.stream_opened(StreamId(stream));
    }
}

/// 1 while the host may go on receiving; 0 when it should wait for the resume callback.
///
/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_stream_received(pointer: *mut MTEngine, stream: u64, bytes: MTBytes) -> u8 {
    // SAFETY: the header's rules for the engine pointer.
    let Some(engine) = (unsafe { engine(pointer) }) else {
        return 0;
    };
    // SAFETY: the header's rules for `MTBytes`; the engine copies what it takes.
    let data = unsafe { slice(bytes.data, bytes.length) };
    u8::from(engine.stream_received(StreamId(stream), data))
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_stream_sent(pointer: *mut MTEngine, stream: u64, count: usize) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        engine.stream_sent(StreamId(stream), count);
    }
}

/// The stream ended: `error` empty for a clean end.
///
/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_stream_closed(pointer: *mut MTEngine, stream: u64, error: MTString) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        // SAFETY: the header's rules for `MTString`.
        let error = unsafe { text(error) };
        engine.stream_closed(StreamId(stream), (!error.is_empty()).then_some(error));
    }
}

/// Telegram Web's endpoints for the session (NULL: none): WebSocket and HTTPS on one front. They are
/// used only while a stream host is set and no proxy is.
///
/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_set_web_endpoint(
    pointer: *mut MTEngine,
    session: u64,
    endpoint: *const MTWebEndpoint,
) {
    // SAFETY: the header's rules for the engine pointer.
    let Some(engine) = (unsafe { engine(pointer) }) else {
        return;
    };
    // SAFETY: the header's rules for struct pointers.
    let endpoint = unsafe { endpoint.as_ref() }.map(|endpoint| {
        // SAFETY: the header's rules for the endpoint's strings.
        let string = |field: MTString| unsafe { text(field) };
        let address = string(endpoint.address);
        WebEndpoint {
            host: string(endpoint.host),
            port: endpoint.port,
            path: string(endpoint.path),
            ws_path: string(endpoint.ws_path),
            address: (!address.is_empty()).then_some(address),
        }
    });
    engine.set_web_endpoint(SessionHandle(session), endpoint);
}

/// Telegram Web's own endpoints for the session's datacenter (`*.web.telegram.org`, `/apiws` and
/// `/apiw1`, or `/apiws_test` and `/apiw_test1` for the test servers).
///
/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_use_telegram_web(pointer: *mut MTEngine, session: u64, test: u8) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        engine.use_telegram_web(SessionHandle(session), test != 0);
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_engine_reset_connections(pointer: *mut MTEngine) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        engine.reset_connections();
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_create(pointer: *mut MTEngine, setup: *const MTSessionSetup) -> u64 {
    // SAFETY: the header's rules for the engine pointer.
    let engine = unsafe { engine(pointer) };
    // SAFETY: the header's rules for struct pointers.
    let (Some(engine), Some(setup)) = (engine, unsafe { setup.as_ref() }) else {
        return 0;
    };
    let role = match setup.role {
        0 => SessionRole::Main,
        2 => SessionRole::Worker { requires_auth_token: true },
        3 => SessionRole::Cdn,
        _ => SessionRole::Worker { requires_auth_token: false },
    };
    // SAFETY: the header's rules for what the setup points to.
    let addresses = unsafe { addresses(setup.addresses, setup.address_count) };
    let mut config = SessionSetup::new(setup.datacenter_id, role, addresses);
    config.obfuscation_dc_id = setup.obfuscation_dc_id;
    config.framing = match setup.framing {
        1 => Framing::Intermediate,
        2 => Framing::PaddedIntermediate,
        _ => Framing::Abridged,
    };
    // SAFETY: the header's rules for what the setup points to.
    config.proxy = unsafe { proxy(&setup.proxy) };
    // SAFETY: the header's rules for what the setup points to.
    let mut key = unsafe { bytes(setup.auth_key) };
    let parsed = AuthKey::from_slice(&key);
    key.zeroize();
    if let Some(key) = parsed {
        config.auth_key = Some(AuthKeyMaterial {
            key,
            // SAFETY: the header's rules for what the setup points to.
            salts: unsafe { salts(setup.salts, setup.salt_count) },
            // SAFETY: as above.
            init_hash: (setup.has_init_hash != 0).then(|| unsafe { text(setup.init_hash) }),
        });
    }
    // SAFETY: the header's rules for what the setup points to.
    let public_keys = || unsafe { public_keys(setup.public_keys_pem, setup.public_key_count) };
    if setup.generate_key != 0 {
        config.key_generation = Some(KeyGeneration {
            public_keys: public_keys(),
            temporary_expires_in: (setup.temp_key_expires_in > 0).then_some(setup.temp_key_expires_in),
        });
    }
    if setup.pfs_lifetime > 0 {
        config.pfs = Some(PfsSetup {
            lifetime: setup.pfs_lifetime,
            public_keys: public_keys(),
            permanent_key_from_host: setup.pfs_make_permanent_key == 0,
            // SAFETY: the header's rules for struct pointers and what they point to.
            temporary_key: unsafe { optional_temporary_key(setup.pfs_temporary_key) },
        });
    }
    // SAFETY: the header's rules for struct pointers.
    if let Some(value) = unsafe { setup.environment.as_ref() } {
        // SAFETY: the header's rules for what the environment points to.
        config.environment = Some(unsafe { environment(value) });
    }
    config.time_difference = setup.time_difference;
    config.online = setup.online != 0;
    config.paused = setup.paused != 0;
    config.keep_connected = setup.keep_connected != 0;
    config.idle_disconnect_after = (setup.idle_disconnect_after > 0.0).then_some(setup.idle_disconnect_after);
    if setup.request_timeout > 0.0 {
        config.request_timeout = setup.request_timeout;
    }
    engine.create_session(config).0
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_destroy(pointer: *mut MTEngine, session: u64) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        engine.destroy_session(SessionHandle(session));
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_send(pointer: *mut MTEngine, session: u64, value: *const MTRequest) {
    // SAFETY: the header's rules for the engine pointer.
    let engine = unsafe { engine(pointer) };
    // SAFETY: the header's rules for struct pointers.
    if let (Some(engine), Some(value)) = (engine, unsafe { value.as_ref() }) {
        // SAFETY: the header's rules for the request's body.
        engine.send(SessionHandle(session), unsafe { request(value) });
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_cancel(pointer: *mut MTEngine, session: u64, id: u64) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        engine.cancel(SessionHandle(session), RequestId(id));
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_set_paused(pointer: *mut MTEngine, session: u64, paused: u8) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        engine.set_paused(SessionHandle(session), paused != 0);
    }
}

/// The launch gate (launch sync time, Part 3): the session awaits a lead (a request flagged `MTRequestFlagLead`).
///
/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_await_lead(pointer: *mut MTEngine, session: u64) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        engine.await_lead(SessionHandle(session));
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_set_online(pointer: *mut MTEngine, session: u64, online: u8) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        engine.set_online(SessionHandle(session), online != 0);
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_set_auth_key(
    pointer: *mut MTEngine,
    session: u64,
    key: MTBytes,
    salt_entries: *const MTSaltEntry,
    salt_count: usize,
    has_init_hash: u8,
    init_hash: MTString,
) {
    // SAFETY: the header's rules for the engine pointer.
    let Some(engine) = (unsafe { engine(pointer) }) else {
        return;
    };
    // SAFETY: the header's rules for `MTBytes`.
    let mut key = unsafe { bytes(key) };
    let parsed = AuthKey::from_slice(&key);
    key.zeroize();
    let material = parsed.map(|key| AuthKeyMaterial {
        key,
        // SAFETY: the header's rules for a pointer with a count.
        salts: unsafe { salts(salt_entries, salt_count) },
        // SAFETY: the header's rules for `MTString`.
        init_hash: (has_init_hash != 0).then(|| unsafe { text(init_hash) }),
    });
    engine.set_auth_key(SessionHandle(session), material);
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_set_addresses(
    pointer: *mut MTEngine,
    session: u64,
    values: *const MTAddress,
    count: usize,
) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        // SAFETY: the header's rules for a pointer with a count.
        engine.set_addresses(SessionHandle(session), unsafe { addresses(values, count) });
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_set_obfuscation_dc_id(pointer: *mut MTEngine, session: u64, dc_id: i16) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        engine.set_obfuscation_dc_id(SessionHandle(session), dc_id);
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_set_proxy(pointer: *mut MTEngine, session: u64, value: *const MTProxy) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        // SAFETY: the header's rules for struct pointers.
        let value = unsafe { value.as_ref() };
        // SAFETY: the header's rules for the proxy's strings and secret.
        let proxy = value.and_then(|value| unsafe { proxy(value) });
        engine.set_proxy(SessionHandle(session), proxy);
    }
}

/// The engine makes temporary keys that live `lifetime` seconds and binds them to the session's key,
/// which becomes the permanent key, before anything else goes out. Without `make_permanent_key` a
/// session with no key asks the host for the permanent key instead of making one. `temporary_key`, when
/// not null, is a key already bound to the permanent key that the session starts under.
///
/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_enable_pfs(
    pointer: *mut MTEngine,
    session: u64,
    lifetime: i32,
    public_keys_pem: *const MTString,
    public_key_count: usize,
    make_permanent_key: u8,
    temporary_key: *const MTTemporaryKey,
) -> u8 {
    // SAFETY: the header's rules for the engine pointer.
    let Some(engine) = (unsafe { engine(pointer) }) else {
        return 0;
    };
    // SAFETY: the header's rules for the array and its strings.
    let public_keys = unsafe { public_keys(public_keys_pem, public_key_count) };
    // SAFETY: the header's rules for struct pointers and what they point to.
    let temporary_key = unsafe { optional_temporary_key(temporary_key) };
    u8::from(engine.enable_pfs(
        SessionHandle(session),
        PfsSetup { lifetime, public_keys, permanent_key_from_host: make_permanent_key == 0, temporary_key },
    ))
}

/// With PFS on: a bound temporary key with less than `min_remaining_seconds` left is replaced now (ABI 6).
/// Requests the server may have fail as TEMP_KEY_ROTATED. Nothing while binding, destroying or switching to PFS.
///
/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_renew_temporary_key(
    pointer: *mut MTEngine,
    session: u64,
    min_remaining_seconds: i32,
) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        engine.renew_temporary_key(SessionHandle(session), f64::from(min_remaining_seconds));
    }
}

/// A temporary key bound to the session's permanent key elsewhere: taken instead of making one when
/// the session needs a new key.
///
/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_offer_temporary_key(
    pointer: *mut MTEngine,
    session: u64,
    key: *const MTTemporaryKey,
) {
    // SAFETY: the header's rules for the engine pointer.
    let engine = unsafe { engine(pointer) };
    if let Some(engine) = engine
        // SAFETY: the header's rules for struct pointers and what they point to.
        && let Some(key) = unsafe { optional_temporary_key(key) }
    {
        engine.offer_temporary_key(SessionHandle(session), key);
    }
}

/// Whether a PFS session without a permanent key may make one itself (1) or waits for the host's (0).
///
/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_allow_permanent_key(pointer: *mut MTEngine, session: u64, allowed: u8) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        engine.allow_permanent_key(SessionHandle(session), allowed != 0);
    }
}

/// `None` for NULL and for a key of the wrong length.
///
/// # Safety
/// `pointer` is NULL or a struct as the header says, with what it points to.
unsafe fn optional_temporary_key(pointer: *const MTTemporaryKey) -> Option<BoundTemporaryKey> {
    // SAFETY: this function's contract.
    let value = unsafe { pointer.as_ref() }?;
    // SAFETY: this function's contract.
    let mut key = unsafe { bytes(value.key) };
    let parsed = AuthKey::from_slice(&key);
    key.zeroize();
    Some(BoundTemporaryKey {
        material: AuthKeyMaterial {
            key: parsed?,
            // SAFETY: this function's contract.
            salts: unsafe { salts(value.salts, value.salt_count) },
            // SAFETY: this function's contract.
            init_hash: (value.has_init_hash != 0).then(|| unsafe { text(value.init_hash) }),
        },
        expires_at: value.expires_at,
        bound_to: (value.bound_to != 0).then_some(value.bound_to as u64),
    })
}

/// `transport`: 0 TCP, 1 HTTP, 2 TCP falling back to HTTP. `http_port` 0 keeps each address's port.
///
/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_set_transport(pointer: *mut MTEngine, session: u64, transport: u8, http_port: u16) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        let preference = match transport {
            1 => TransportPreference::Http,
            2 => TransportPreference::Auto,
            _ => TransportPreference::Tcp,
        };
        engine.set_transport(SessionHandle(session), preference, (http_port != 0).then_some(http_port));
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_update_environment(
    pointer: *mut MTEngine,
    session: u64,
    value: *const MTEnvironment,
    noop: *const MTRequest,
) {
    // SAFETY: the header's rules for the engine pointer.
    let engine = unsafe { engine(pointer) };
    // SAFETY: the header's rules for struct pointers.
    if let (Some(engine), Some(value)) = (engine, unsafe { value.as_ref() }) {
        // SAFETY: the header's rules for struct pointers.
        let noop = unsafe { noop.as_ref() };
        // SAFETY: the header's rules for the request's body.
        let noop = noop.map(|noop| unsafe { request(noop) });
        // SAFETY: the header's rules for the environment's strings and bytes.
        engine.update_environment(SessionHandle(session), unsafe { environment(value) }, noop);
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_set_auth_token_ready(pointer: *mut MTEngine, session: u64, ready: u8) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        engine.set_auth_token_ready(SessionHandle(session), ready != 0);
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_resolve_apns(
    pointer: *mut MTEngine,
    session: u64,
    id: u64,
    nonce: MTString,
    secret: MTString,
) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        // SAFETY: the header's rules for `MTString`.
        let string = |field: MTString| unsafe { text(field) };
        let verification = Verification::Apns { nonce: string(nonce), secret: string(secret) };
        engine.resolve_verification(SessionHandle(session), RequestId(id), verification);
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_resolve_recaptcha(pointer: *mut MTEngine, session: u64, id: u64, token: MTString) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        // SAFETY: the header's rules for `MTString`.
        let verification = Verification::Recaptcha { token: unsafe { text(token) } };
        engine.resolve_verification(SessionHandle(session), RequestId(id), verification);
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_fail_request(
    pointer: *mut MTEngine,
    session: u64,
    id: u64,
    code: i32,
    message: MTString,
) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        // SAFETY: the header's rules for `MTString`.
        engine.fail_request(SessionHandle(session), RequestId(id), code, unsafe { text(message) });
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_decide_retry(pointer: *mut MTEngine, session: u64, id: u64, retry: u8) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        engine.decide_retry(SessionHandle(session), RequestId(id), retry != 0);
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_invalidate_initialization(pointer: *mut MTEngine, session: u64) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        engine.invalidate_initialization(SessionHandle(session));
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_set_time_difference(pointer: *mut MTEngine, session: u64, difference: f64) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        engine.set_time_difference(SessionHandle(session), difference);
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_destroy_auth_key(pointer: *mut MTEngine, session: u64) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        engine.destroy_auth_key(SessionHandle(session));
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_session_drain(pointer: *mut MTEngine, session: u64, deadline: f64) {
    // SAFETY: the header's rules for the engine pointer.
    if let Some(engine) = unsafe { engine(pointer) } {
        engine.drain(SessionHandle(session), deadline);
    }
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_buffer_data(buffer: *const MTBuffer) -> *const u8 {
    // SAFETY: the header's rules for a buffer pointer.
    unsafe { buffer.as_ref() }.map_or(std::ptr::null(), |buffer| buffer.data.as_ptr())
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_buffer_length(buffer: *const MTBuffer) -> usize {
    // SAFETY: the header's rules for a buffer pointer.
    unsafe { buffer.as_ref() }.map_or(0, |buffer| buffer.data.len())
}

/// # Safety
/// The pointer rules of this module's `# Safety`, for every pointer argument.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mt_buffer_free(buffer: *mut MTBuffer) {
    if !buffer.is_null() {
        // SAFETY: the pointer came from `Box::into_raw` (`buffer`) and the host frees it once.
        drop(unsafe { Box::from_raw(buffer) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What cannot be an allocation is refused instead of becoming a slice: a negative length made unsigned
    /// (`MTString(data:, length:)` from a Swift `Int`), a count whose size overflows, a misaligned array.
    #[test]
    fn a_pointer_and_length_no_allocation_can_have_reads_as_empty() {
        let byte = 7u8;
        // SAFETY: refused before anything is read.
        assert!(unsafe { slice(&byte, usize::MAX) }.is_empty());
        let salts = [MTSaltEntry { salt: 1, valid_since: 0.0, valid_until: 1.0 }; 2];
        // SAFETY: as above.
        assert!(unsafe { slice(salts.as_ptr(), usize::MAX / 8) }.is_empty());
        // SAFETY: as above.
        assert!(unsafe { slice(salts.as_ptr().wrapping_byte_add(1), 1) }.is_empty());
        // SAFETY: one element of the array.
        assert_eq!(unsafe { slice(salts.as_ptr(), 1) }.len(), 1);
    }

    fn string(text: &str) -> MTString {
        string_ref(text)
    }

    fn bytes_ref(data: &[u8]) -> MTBytes {
        MTBytes { data: data.as_ptr(), length: data.len() }
    }

    /// Every converter of a caller's struct, with filled, empty and NULL fields; also the Miri target of
    /// this crate (`cargo miri test -p mtproto-ffi --lib`).
    #[test]
    fn a_callers_structs_are_copied_field_by_field() {
        let secret = [0xddu8; 17];
        let address = [MTAddress { host: string("1.2.3.4"), port: 443, secret: bytes_ref(&secret) }];
        // SAFETY: the array and its strings are alive.
        let read = unsafe { addresses(address.as_ptr(), 1) };
        assert_eq!((read[0].host.as_str(), read[0].secret.as_deref()), ("1.2.3.4", Some(&secret[..])));
        // SAFETY: NULL with a count.
        assert!(unsafe { addresses(std::ptr::null(), 3) }.is_empty());

        let mut value = MTProxy {
            kind: 0,
            host: string("host"),
            port: 1,
            username: string("user"),
            password: EMPTY_STRING,
            secret: bytes_ref(&secret),
        };
        for kind in 0..6 {
            value.kind = kind;
            // SAFETY: the strings and the secret are alive.
            assert_eq!(unsafe { proxy(&value) }.is_some(), (1..=4).contains(&kind), "{kind}");
        }

        let environment_value = MTEnvironment {
            layer: 1,
            api_id: 2,
            device_model: string("m"),
            system_version: EMPTY_STRING,
            app_version: string("a"),
            system_lang_code: string("en"),
            lang_pack: string("ios"),
            lang_code: string("en"),
            has_proxy: 1,
            proxy_address: string("p"),
            proxy_port: 3,
            has_params: 1,
            params: bytes_ref(&secret),
            init_hash: EMPTY_STRING,
            disable_updates: 0,
        };
        // SAFETY: the strings and bytes are alive.
        let read = unsafe { environment(&environment_value) };
        assert_eq!((read.device_model.as_str(), read.params.as_deref()), ("m", Some(&secret[..])));

        let body = [1u8, 2, 3, 4];
        let request_value =
            MTRequest { id: 7, body: bytes_ref(&body), flags: 256, expected_response_size: 0, invoke_after: 0 };
        // SAFETY: the body is alive.
        let read = unsafe { request(&request_value) };
        assert!(read.flags.lead && read.invoke_after.is_none() && read.body == body);

        let key = [9u8; 256];
        let salts = [MTSaltEntry { salt: 1, valid_since: 0.0, valid_until: 1.0 }];
        let temporary = MTTemporaryKey {
            key: bytes_ref(&key),
            expires_at: 5,
            bound_to: 0,
            salts: salts.as_ptr(),
            salt_count: 1,
            has_init_hash: 1,
            init_hash: string("h"),
        };
        // SAFETY: the struct and what it points to are alive.
        assert_eq!(unsafe { optional_temporary_key(&temporary) }.map(|key| key.expires_at), Some(5));
        // SAFETY: NULL.
        assert!(unsafe { optional_temporary_key(std::ptr::null()) }.is_none());
        let pem = [string("not a key")];
        // SAFETY: the array and its string are alive.
        assert!(unsafe { public_keys(pem.as_ptr(), 1) }.is_empty());
    }

    #[test]
    fn a_buffer_is_read_and_freed_once() {
        let buffer = buffer(vec![1, 2, 3], true);
        // SAFETY: the live buffer just made.
        let data = unsafe { mt_buffer_data(buffer) };
        // SAFETY: as above.
        let length = unsafe { mt_buffer_length(buffer) };
        // SAFETY: the buffer's own bytes, read before it is freed.
        assert_eq!(unsafe { slice(data, length) }, [1, 2, 3]);
        // SAFETY: freed once.
        unsafe { mt_buffer_free(buffer) };
    }
}
