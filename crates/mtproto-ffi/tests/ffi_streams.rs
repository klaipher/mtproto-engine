use std::ffi::c_void;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

use mtproto_engine::mtproto_core::auth_key::AuthKey;
use mtproto_engine::{StreamId, StreamTarget};
use mtproto_engine_ffi::*;
use mtproto_testserver::*;

#[path = "../../mtproto-engine/tests/support/stream_host.rs"]
mod stream_host;

use stream_host::{StreamSink, TestStreamHost};

#[derive(Default)]
struct Context {
    host: Arc<TestStreamHost>,
    completed: Mutex<Vec<u64>>,
    condvar: Condvar,
    /// Destroys this engine from the callback of the first answer.
    destroy_on_completion: Option<Arc<FfiSink>>,
    destroyed: AtomicBool,
    open_after_destroy: AtomicUsize,
    calls_after_destroy: AtomicUsize,
}

impl Context {
    fn note_host_call(&self) {
        if self.destroyed.load(Ordering::SeqCst) {
            self.calls_after_destroy.fetch_add(1, Ordering::SeqCst);
        }
    }
}

unsafe extern "C" fn on_event(context: *mut c_void, _session: u64, event: *const MTEvent) {
    // SAFETY: the context is the value given to mt_engine_create with this callback: it is leaked, so it outlives the engine
    let context = unsafe { &*(context as *const Context) };
    // SAFETY: the engine passes a valid event for the length of the callback
    let event = unsafe { &*event };
    if !event.payload.is_null() {
        // SAFETY: the payload came with this event and is freed once
        unsafe { mt_buffer_free(event.payload) };
    }
    if event.kind == 1 {
        if let Some(sink) = &context.destroy_on_completion {
            let engine = std::mem::replace(&mut *sink.0.write().unwrap(), 0);
            if engine != 0 {
                // SAFETY: a live engine or null, and pointers to live values of this test or null, which the interface accepts
                unsafe { mt_engine_destroy(engine as *mut MTEngine) };
                context.open_after_destroy.store(context.host.open_streams(), Ordering::SeqCst);
                context.destroyed.store(true, Ordering::SeqCst);
            }
        }
        context.completed.lock().unwrap().push(event.request_id);
        context.condvar.notify_all();
    }
}

fn text(value: MTString) -> String {
    if value.data.is_null() {
        return String::new();
    }
    // SAFETY: the engine's text or bytes: its pointer and length, valid for the length of the callback
    String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(value.data, value.length) }).into_owned()
}

unsafe extern "C" fn open(context: *mut c_void, stream: u64, target: *const MTStreamTarget) {
    // SAFETY: the context is the value given to mt_engine_create with this callback: it is leaked, so it outlives the engine
    let context = unsafe { &*(context as *const Context) };
    context.note_host_call();
    // SAFETY: the engine passes a valid value for the length of the callback
    let target = unsafe { &*target };
    let alpn = text(target.alpn);
    let target = StreamTarget {
        host: text(target.host),
        port: target.port,
        tls_server_name: (target.tls != 0).then(|| text(target.server_name)),
        alpn: alpn.split(',').filter(|protocol| !protocol.is_empty()).map(str::to_string).collect(),
        carrier: target.carrier != 0,
    };
    mtproto_engine::StreamHost::open(context.host.as_ref(), StreamId(stream), &target);
}

unsafe extern "C" fn write(context: *mut c_void, stream: u64, bytes: MTBytes) {
    // SAFETY: the context is the value given to mt_engine_create with this callback: it is leaked, so it outlives the engine
    let context = unsafe { &*(context as *const Context) };
    context.note_host_call();
    // SAFETY: the engine's text or bytes: its pointer and length, valid for the length of the callback
    let data = unsafe { std::slice::from_raw_parts(bytes.data, bytes.length) };
    mtproto_engine::StreamHost::write(context.host.as_ref(), StreamId(stream), data);
}

unsafe extern "C" fn close(context: *mut c_void, stream: u64) {
    // SAFETY: the context is the value given to mt_engine_create with this callback: it is leaked, so it outlives the engine
    let context = unsafe { &*(context as *const Context) };
    context.note_host_call();
    mtproto_engine::StreamHost::close(context.host.as_ref(), StreamId(stream));
}

unsafe extern "C" fn resume(context: *mut c_void, stream: u64) {
    // SAFETY: the context is the value given to mt_engine_create with this callback: it is leaked, so it outlives the engine
    let context = unsafe { &*(context as *const Context) };
    context.note_host_call();
    mtproto_engine::StreamHost::resume(context.host.as_ref(), StreamId(stream));
}

/// The engine the host's threads report to; 0 once it is destroyed.
struct FfiSink(RwLock<usize>);

impl FfiSink {
    fn new(engine: *mut MTEngine) -> Arc<Self> {
        Arc::new(Self(RwLock::new(engine as usize)))
    }

    /// NULL (the call does nothing) once the engine is destroyed, which waits for `report`.
    fn with<R>(&self, report: impl FnOnce(*mut MTEngine) -> R) -> R {
        let engine = self.0.read().unwrap();
        report(*engine as *mut MTEngine)
    }
}

impl StreamSink for FfiSink {
    fn opened(&self, stream: StreamId) {
        // SAFETY: a live engine or null, and pointers to live values of this test or null, which the interface accepts
        self.with(|engine| unsafe { mt_stream_opened(engine, stream.0) });
    }

    fn received(&self, stream: StreamId, bytes: &[u8]) -> bool {
        let bytes = MTBytes { data: bytes.as_ptr(), length: bytes.len() };
        // SAFETY: a live engine or null, and pointers to live values of this test or null, which the interface accepts
        self.with(|engine| unsafe { mt_stream_received(engine, stream.0, bytes) }) != 0
    }

    fn sent(&self, stream: StreamId, count: usize) {
        // SAFETY: a live engine or null, and pointers to live values of this test or null, which the interface accepts
        self.with(|engine| unsafe { mt_stream_sent(engine, stream.0, count) });
    }

    fn closed(&self, stream: StreamId, error: Option<String>) {
        let error = error.unwrap_or_default();
        // SAFETY: a live engine or null, and pointers to live values of this test or null, which the interface accepts
        self.with(|engine| unsafe { mt_stream_closed(engine, stream.0, string(&error)) });
    }
}

fn bytes(data: &[u8]) -> MTBytes {
    MTBytes { data: data.as_ptr(), length: data.len() }
}

fn string(text: &str) -> MTString {
    MTString { data: text.as_ptr(), length: text.len() }
}

fn blackhole() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let mut held: Vec<TcpStream> = Vec::new();
        for stream in listener.incoming().flatten() {
            held.push(stream);
        }
    });
    address
}

/// A session whose own address is dead and whose web endpoint is `front`: it answers over a host stream.
fn start_session(engine: *mut MTEngine, key: &AuthKey, dead: SocketAddr, front: &WebFront) -> u64 {
    let host = dead.ip().to_string();
    let address = MTAddress { host: string(&host), port: dead.port(), secret: bytes(&[]) };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64();
    let salt = MTSaltEntry { salt: SERVER_SALT, valid_since: now - 60.0, valid_until: now + 3600.0 };
    let setup = MTSessionSetup {
        datacenter_id: 2,
        obfuscation_dc_id: 2,
        role: 0,
        framing: 0,
        addresses: &address,
        address_count: 1,
        proxy: MTProxy {
            kind: 0,
            host: string(""),
            port: 0,
            username: string(""),
            password: string(""),
            secret: bytes(&[]),
        },
        auth_key: bytes(key.bytes()),
        salts: &salt,
        salt_count: 1,
        has_init_hash: 0,
        init_hash: string(""),
        generate_key: 0,
        public_keys_pem: std::ptr::null(),
        public_key_count: 0,
        temp_key_expires_in: 0,
        environment: std::ptr::null(),
        time_difference: 0.0,
        online: 1,
        paused: 0,
        keep_connected: 1,
        idle_disconnect_after: 0.0,
        request_timeout: 5.0,
        pfs_lifetime: 0,
        pfs_make_permanent_key: 0,
        pfs_temporary_key: std::ptr::null(),
    };
    // SAFETY: a live engine or null, and pointers to live values of this test or null, which the interface accepts
    let session = unsafe { mt_session_create(engine, &setup) };
    // SAFETY: a live engine or null, and pointers to live values of this test or null, which the interface accepts
    unsafe { mt_session_set_transport(engine, session, 2, 0) };
    let endpoint = MTWebEndpoint {
        host: string(WEB_FRONT_NAME),
        port: front.address.port(),
        path: string("/apiw1"),
        address: string("127.0.0.1"),
        ws_path: string("/apiws"),
    };
    // SAFETY: a live engine or null, and pointers to live values of this test or null, which the interface accepts
    unsafe { mt_session_set_web_endpoint(engine, session, &endpoint) };
    session
}

fn send_calls(engine: *mut MTEngine, session: u64) -> Vec<u64> {
    let mut ids = Vec::new();
    for tag in 1..=4u32 {
        // SAFETY: a live engine or null, and pointers to live values of this test or null, which the interface accepts
        let id = unsafe { mt_engine_next_request_id(engine) };
        let body = call(tag, &[tag as u8; 3]);
        let request = MTRequest { id, body: bytes(&body), flags: 0, expected_response_size: 0, invoke_after: 0 };
        // SAFETY: a live engine or null, and pointers to live values of this test or null, which the interface accepts
        unsafe { mt_session_send(engine, session, &request) };
        ids.push(id);
    }
    ids
}

fn wait_for(context: &Context, ids: &[u64], enough: usize) {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut completed = context.completed.lock().unwrap();
    while completed.len() < enough && Instant::now() < deadline {
        completed = context.condvar.wait_timeout(completed, Duration::from_millis(100)).unwrap().0;
    }
    assert!(ids.iter().filter(|id| completed.contains(id)).count() >= enough, "{completed:?}");
}

#[test]
fn the_c_abi_carries_the_stream_over_a_host_stream_to_telegram_webs_websocket() {
    let key = random_key(9201);
    let server = TestServer::start(vec![key.clone()], ServerOptions::default());
    let front = WebFront::start(server.address);
    let dead = blackhole();
    let context: &'static Context = Box::leak(Box::default());
    // SAFETY: the context outlives the engine and the callbacks have the interface's types
    let engine = unsafe { mt_engine_create(1, context as *const Context as *mut c_void, Some(on_event), None) };
    assert!(!engine.is_null());
    context.host.attach_sink(FfiSink::new(engine));
    let callbacks = MTStreamHost { open: Some(open), write: Some(write), close: Some(close), resume: Some(resume) };
    // SAFETY: a live engine or null, and pointers to live values of this test or null, which the interface accepts
    unsafe { mt_engine_set_stream_host(engine, &callbacks) };

    let session = start_session(engine, &key, dead, &front);
    let ids = send_calls(engine, session);
    wait_for(context, &ids, ids.len());
    let stats = front.stats();
    assert!(stats.websockets >= 1 && stats.violations == 0, "{stats:?}");
    assert!(
        stats
            .requests
            .iter()
            .all(|line| line == &format!("GET /apiws HTTP/1.1 @ {WEB_FRONT_NAME}:{}", front.address.port())),
        "{stats:?}"
    );
    let targets = context.host.targets.lock().unwrap().clone();
    assert!(!targets.is_empty());
    assert!(targets.iter().all(|target| target.tls_server_name.as_deref() == Some(WEB_FRONT_NAME)
        && target.alpn == ["http/1.1"]
        && target.host == "127.0.0.1"));

    // SAFETY: a live engine or null, and pointers to live values of this test or null, which the interface accepts
    unsafe { mt_session_use_telegram_web(engine, session, 0) };
    // SAFETY: a live engine or null, and pointers to live values of this test or null, which the interface accepts
    unsafe { mt_session_destroy(engine, session) };
    // SAFETY: a live engine or null, and pointers to live values of this test or null, which the interface accepts
    unsafe { mt_engine_destroy(engine) };
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(context.host.open_streams(), 0, "streams are let go after the engine is destroyed too");
    assert!(context.host.closed_by_engine.load(Ordering::Relaxed) > 0);
}

/// The thread running the callback goes on after the destroy returned, when the context may be gone: it must
/// not call the host any more, not even to let go of a stream.
#[test]
fn a_destroy_from_a_callback_lets_go_of_the_host_streams_before_it_returns() {
    let key = random_key(9202);
    let server = TestServer::start(vec![key.clone()], ServerOptions::default());
    let front = WebFront::start(server.address);
    let dead = blackhole();
    let sink = FfiSink::new(std::ptr::null_mut());
    let context: &'static Context =
        Box::leak(Box::new(Context { destroy_on_completion: Some(sink.clone()), ..Context::default() }));
    // SAFETY: the context outlives the engine and the callbacks have the interface's types
    let engine = unsafe { mt_engine_create(1, context as *const Context as *mut c_void, Some(on_event), None) };
    assert!(!engine.is_null());
    context.host.attach_sink(sink.clone());
    let callbacks = MTStreamHost { open: Some(open), write: Some(write), close: Some(close), resume: Some(resume) };
    // SAFETY: a live engine or null, and pointers to live values of this test or null, which the interface accepts
    unsafe { mt_engine_set_stream_host(engine, &callbacks) };
    let session = start_session(engine, &key, dead, &front);
    // The callback destroys the engine only after every call here was made.
    let mut held = sink.0.write().unwrap();
    let ids = send_calls(engine, session);
    *held = engine as usize;
    drop(held);
    wait_for(context, &ids, 1);
    std::thread::sleep(Duration::from_millis(300));
    assert!(context.destroyed.load(Ordering::SeqCst));
    assert!(context.host.closed_by_engine.load(Ordering::Relaxed) > 0);
    assert_eq!(context.open_after_destroy.load(Ordering::SeqCst), 0, "every stream was let go");
    assert_eq!(context.calls_after_destroy.load(Ordering::SeqCst), 0, "the context was used after the destroy");
}
