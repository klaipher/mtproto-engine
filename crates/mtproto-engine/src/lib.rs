#![deny(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks, clippy::multiple_unsafe_ops_per_block)]
// No `unwrap` or `panic!` outside tests; `expect` is left for lengths the lines before have checked.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::panic))]

#[cfg(feature = "bench-stats")]
mod bench_stats;
mod clock;
mod connection;
mod host_stream;
mod http_link;
mod interface;
mod network_reports;
mod pipe;
mod resolver;
mod route_hints;
mod session_runtime;
mod types;
mod uploads;
mod worker;

use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use mio::{Poll, Waker};
pub use mtproto_core;
use mtproto_core::rpc::{ApiEnvironment, RequestId, RpcRequest, SessionRole, Verification};

#[cfg(feature = "bench-stats")]
pub use bench_stats::WorkerStats;
pub use clock::{monotonic_seconds, now, unix_seconds};
pub use host_stream::{HOST_READ_WINDOW, HOST_WRITE_WINDOW, StreamHost, StreamId, StreamTarget};
#[cfg(feature = "fuzzing")]
pub use route_hints::{NETWORKS_REMEMBERED, RouteHints};
pub use types::{
    AuthKeyMaterial, BoundTemporaryKey, ConnectionState, DcAddress, DropReason, EngineCallbacks, EngineConfig,
    EngineEvent, KeyGeneration, LogLevel, PfsSetup, ProxyConfig, SecretBytes, SessionHandle, SessionSetup,
    TransportPreference, WebEndpoint,
};
use uploads::Uploads;
use worker::{Command, WAKER_TOKEN, Worker};

#[cfg(target_vendor = "apple")]
#[allow(unsafe_code)]
fn set_utility_qos() -> io::Result<()> {
    // SAFETY: utility and relative priority zero are valid, and the call affects only this thread.
    let status = unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0) };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status));
    }
    Ok(())
}

#[cfg(not(target_vendor = "apple"))]
fn set_utility_qos() -> io::Result<()> {
    Ok(())
}

struct WorkerHandle {
    sender: Mutex<Sender<Command>>,
    waker: Arc<Waker>,
    wake_pending: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
    #[cfg(feature = "bench-stats")]
    counters: Arc<bench_stats::Counters>,
}

impl WorkerHandle {
    fn notify(&self) {
        wake_unless_pending(&self.wake_pending, || self.waker.wake());
    }
}

/// Wakes a worker unless a wake-up is already on its way (`wake_pending`, cleared by the worker before it
/// takes its commands). A wake-up that failed is not on its way, so the flag is cleared again and the next
/// command tries anew: a thread without a connection may otherwise sleep up to `MAX_IDLE_WAIT` (or, with
/// nothing due, until a wake-up that never comes) before it sees its commands. Before W02 every thread looked
/// at least once a minute, which hid a lost wake-up.
fn wake_unless_pending(wake_pending: &AtomicBool, wake: impl FnOnce() -> io::Result<()>) {
    if !wake_pending.swap(true, Ordering::SeqCst) && wake().is_err() {
        wake_pending.store(false, Ordering::SeqCst);
    }
}

struct EngineInner {
    workers: Vec<WorkerHandle>,
    next_session: AtomicU64,
    next_request: AtomicU64,
    round_robin: AtomicUsize,
    hints: Arc<route_hints::RouteHints>,
    streams: Arc<host_stream::HostStreams>,
    reports: Arc<network_reports::NetworkReports>,
}

#[derive(Clone)]
pub struct Engine {
    inner: Arc<EngineInner>,
}

const WORKER_BITS: u64 = 8;

impl Engine {
    pub fn new(config: EngineConfig, callbacks: Arc<dyn EngineCallbacks>) -> io::Result<Self> {
        let count = config.worker_threads.clamp(1, 16);
        let hints = Arc::new(route_hints::RouteHints::default());
        let streams = Arc::new(host_stream::HostStreams::default());
        let reports = Arc::new(network_reports::NetworkReports::default());
        let mut inner = EngineInner {
            workers: Vec::with_capacity(count),
            next_session: AtomicU64::new(1),
            next_request: AtomicU64::new(1),
            round_robin: AtomicUsize::new(0),
            hints: hints.clone(),
            streams: streams.clone(),
            reports: reports.clone(),
        };
        let uploads = Arc::new(Uploads::default());
        for index in 0..count {
            let poll = Poll::new()?;
            let waker = Arc::new(Waker::new(poll.registry(), WAKER_TOKEN)?);
            reports.add_waker(waker.clone());
            let wake_pending = Arc::new(AtomicBool::new(false));
            let (sender, receiver) = channel();
            #[cfg(feature = "bench-stats")]
            let counters = Arc::new(bench_stats::Counters::default());
            let worker = Worker::new(
                poll,
                receiver,
                sender.clone(),
                waker.clone(),
                wake_pending.clone(),
                callbacks.clone(),
                config.clone(),
            )
            .sharing_uploads(uploads.clone())
            .sharing_route_hints(hints.clone())
            .sharing_network_reports(reports.clone())
            .sharing_host_streams(streams.clone(), Arc::new(host_stream::WorkerSignal::new(waker.clone())));
            #[cfg(feature = "bench-stats")]
            let worker = worker.counting(counters.clone());
            let thread = std::thread::Builder::new()
                .name(if index == 0 { "mtproto-main".into() } else { format!("mtproto-worker-{index}") })
                .stack_size(512 * 1024)
                .spawn(move || worker.run(index != 0))?;
            inner.workers.push(WorkerHandle {
                sender: Mutex::new(sender),
                waker,
                wake_pending,
                thread: Mutex::new(Some(thread)),
                #[cfg(feature = "bench-stats")]
                counters,
            });
        }
        Ok(Self { inner: Arc::new(inner) })
    }

    pub fn worker_count(&self) -> usize {
        self.inner.workers.len()
    }

    /// Each reactor thread's wake-up and packet counters since the engine started, thread 0 (the
    /// main sessions') first.
    #[cfg(feature = "bench-stats")]
    pub fn worker_stats(&self) -> Vec<WorkerStats> {
        self.inner.workers.iter().map(|worker| worker.counters.snapshot()).collect()
    }

    pub fn next_request_id(&self) -> RequestId {
        RequestId(self.inner.next_request.fetch_add(1, Ordering::Relaxed))
    }

    fn worker_for(&self, handle: SessionHandle) -> &WorkerHandle {
        let index = (handle.0 & ((1 << WORKER_BITS) - 1)) as usize;
        &self.inner.workers[index.min(self.inner.workers.len() - 1)]
    }

    fn post(&self, handle: SessionHandle, command: Command) {
        let worker = self.worker_for(handle);
        let sent = worker.sender.lock().is_ok_and(|sender| sender.send(command).is_ok());
        if sent {
            worker.notify();
        }
    }

    fn broadcast(&self, make: impl Fn() -> Command) {
        for worker in &self.inner.workers {
            let sent = worker.sender.lock().is_ok_and(|sender| sender.send(make()).is_ok());
            if sent {
                worker.notify();
            }
        }
    }

    pub fn create_session(&self, mut setup: SessionSetup) -> SessionHandle {
        if !setup.time_difference.is_finite() {
            setup.time_difference = 0.0;
        }
        let count = self.inner.workers.len();
        let worker = if count == 1 || setup.role == SessionRole::Main {
            0
        } else {
            1 + self.inner.round_robin.fetch_add(1, Ordering::Relaxed) % (count - 1)
        };
        let serial = self.inner.next_session.fetch_add(1, Ordering::Relaxed);
        let handle = SessionHandle((serial << WORKER_BITS) | worker as u64);
        self.post(handle, Command::Create { handle, setup: Box::new(setup) });
        handle
    }

    pub fn destroy_session(&self, handle: SessionHandle) {
        self.post(handle, Command::Destroy(handle));
    }

    pub fn send(&self, handle: SessionHandle, request: RpcRequest) {
        self.post(handle, Command::Send(handle, request));
    }

    pub fn cancel(&self, handle: SessionHandle, id: RequestId) {
        self.post(handle, Command::Cancel(handle, id));
    }

    pub fn set_paused(&self, handle: SessionHandle, paused: bool) {
        self.post(handle, Command::SetPaused(handle, paused));
    }

    /// The launch gate (launch sync time, Part 3): only the bind and requests flagged `lead` go until the leads'
    /// rounds end, `LEAD_TIMEOUT` after one first went out, or `LEAD_WAIT` from now with none flagged.
    pub fn await_lead(&self, handle: SessionHandle) {
        self.post(handle, Command::AwaitLead(handle));
    }

    pub fn set_online(&self, handle: SessionHandle, online: bool) {
        self.post(handle, Command::SetOnline(handle, online));
    }

    pub fn set_auth_key(&self, handle: SessionHandle, material: Option<AuthKeyMaterial>) {
        self.post(handle, Command::SetAuthKey(handle, material));
    }

    pub fn set_addresses(&self, handle: SessionHandle, addresses: Vec<DcAddress>) {
        self.post(handle, Command::SetAddresses(handle, addresses));
    }

    pub fn set_proxy(&self, handle: SessionHandle, proxy: Option<ProxyConfig>) {
        self.post(handle, Command::SetProxy(handle, proxy));
    }

    /// Which transports the session may use, and the port HTTP goes to (None: each address's own).
    pub fn set_transport(&self, handle: SessionHandle, transport: TransportPreference, http_port: Option<u16>) {
        self.post(handle, Command::SetTransport(handle, transport, http_port));
    }

    /// The engine makes and binds temporary keys itself from now on; the session's key is the
    /// permanent key.
    /// False, and PFS stays off, without a public key to make temporary keys with.
    pub fn enable_pfs(&self, handle: SessionHandle, setup: PfsSetup) -> bool {
        if setup.public_keys.is_empty() {
            return false;
        }
        self.post(handle, Command::EnablePfs(handle, Box::new(setup)));
        true
    }

    /// With PFS on: a bound temporary key with less than `min_remaining` seconds left is replaced now.
    pub fn renew_temporary_key(&self, handle: SessionHandle, min_remaining: f64) {
        self.post(handle, Command::RenewTemporaryKey(handle, min_remaining));
    }

    /// A temporary key already bound to the session's permanent key, made by another session or kept
    /// from an earlier run: the session takes it instead of making one whenever it needs a new key.
    pub fn offer_temporary_key(&self, handle: SessionHandle, key: BoundTemporaryKey) {
        self.post(handle, Command::OfferTemporaryKey(handle, Box::new(key)));
    }

    /// With PFS and the permanent key from the host: whether this session may make the permanent key
    /// itself while it has none.
    pub fn allow_permanent_key(&self, handle: SessionHandle, allowed: bool) {
        self.post(handle, Command::AllowPermanentKey(handle, allowed));
    }

    pub fn update_environment(&self, handle: SessionHandle, environment: ApiEnvironment, noop: Option<RpcRequest>) {
        self.post(handle, Command::UpdateEnvironment(handle, Box::new(environment), noop));
    }

    pub fn set_auth_token_ready(&self, handle: SessionHandle, ready: bool) {
        self.post(handle, Command::SetAuthTokenReady(handle, ready));
    }

    pub fn resolve_verification(&self, handle: SessionHandle, id: RequestId, verification: Verification) {
        self.post(handle, Command::ResolveVerification(handle, id, verification));
    }

    pub fn fail_request(&self, handle: SessionHandle, id: RequestId, code: i32, message: String) {
        self.post(handle, Command::FailRequest(handle, id, code, message));
    }

    pub fn decide_retry(&self, handle: SessionHandle, id: RequestId, retry: bool) {
        self.post(handle, Command::DecideRetry(handle, id, retry));
    }

    pub fn set_obfuscation_dc_id(&self, handle: SessionHandle, dc_id: i16) {
        self.post(handle, Command::SetObfuscationDcId(handle, dc_id));
    }

    pub fn invalidate_initialization(&self, handle: SessionHandle) {
        self.post(handle, Command::InvalidateInitialization(handle));
    }

    /// A difference that is not a finite number is ignored: the session would compute no salt valid
    /// and send nothing until a salt request came back, a minute later.
    pub fn set_time_difference(&self, handle: SessionHandle, difference: f64) {
        if difference.is_finite() {
            self.post(handle, Command::SetTimeDifference(handle, difference));
        }
    }

    pub fn destroy_auth_key(&self, handle: SessionHandle) {
        self.post(handle, Command::DestroyAuthKey(handle));
    }

    /// Hands the session's requests back for another session without running any twice
    /// (`session_drain.rs`): `RpcEvent::Released` for each, then `EngineEvent::Closed`, within
    /// `deadline` seconds (extended while answers arrive, 30 s at most).
    pub fn drain(&self, handle: SessionHandle, deadline: f64) {
        self.post(handle, Command::Drain(handle, deadline));
    }

    pub fn set_network_available(&self, available: bool) {
        let report = self.inner.reports.issue();
        self.broadcast(|| Command::SetNetworkAvailable { available, report });
    }

    pub fn reset_connections(&self) {
        self.broadcast(|| Command::ResetConnections);
    }

    /// The device's path to the network changed. Connections bound to an address the device no longer has
    /// (another Wi-Fi network, a VPN that ended) reconnect now: they get neither an answer nor an error.
    /// `cellular`: the path is cellular data, which is how the traffic of VPN tunnels and host streams counts.
    pub fn path_changed(&self, cellular: bool) {
        self.inner.hints.set_cellular_path(cellular);
        self.broadcast(|| Command::PathChanged);
    }

    /// The network the device is on now, as an opaque key the host derives (a salted hash of what
    /// identifies the network); empty when unknown. What sessions learn about TCP and HTTP is kept per
    /// key, so a network known to block TCP gets HTTP early from the first connection.
    pub fn set_network(&self, key: &[u8]) {
        if self.inner.hints.set_network(key, clock::unix_seconds()) {
            for worker in &self.inner.workers {
                worker.notify();
            }
        }
    }

    /// What `EngineEvent::RouteMemory` reported in an earlier run.
    pub fn set_route_memory(&self, memory: &[u8]) {
        self.inner.hints.load(memory, clock::unix_seconds());
    }

    /// The memory of named networks now, as `EngineEvent::RouteMemory` reports it.
    pub fn route_memory(&self) -> Vec<u8> {
        self.inner.hints.export(clock::unix_seconds())
    }

    /// The host that opens streams the engine cannot open itself (TLS to Telegram Web's fronts with
    /// the platform's TLS). Without one, routes that need it are not tried.
    pub fn set_stream_host(&self, host: Option<Arc<dyn StreamHost>>) {
        self.inner.streams.set_host(host);
    }

    /// The host's stream is open (its TLS handshake done): bytes may go both ways.
    pub fn stream_opened(&self, stream: StreamId) {
        self.inner.streams.opened(stream);
    }

    /// Bytes the host's stream received. False when the engine holds `HOST_READ_WINDOW` bytes
    /// already: the host stops receiving on the stream until `StreamHost::resume`.
    pub fn stream_received(&self, stream: StreamId, bytes: &[u8]) -> bool {
        self.inner.streams.received(stream, bytes)
    }

    /// The platform took `count` more bytes of what the engine wrote on the stream.
    pub fn stream_sent(&self, stream: StreamId, count: usize) {
        self.inner.streams.sent(stream, count);
    }

    /// The host's stream ended: cleanly (None) or with an error. Before `stream_opened`, it could not
    /// be opened.
    pub fn stream_closed(&self, stream: StreamId, error: Option<String>) {
        self.inner.streams.closed(stream, error);
    }

    /// Telegram Web's HTTPS endpoint the session may use as one more HTTP route (None: none).
    pub fn set_web_endpoint(&self, handle: SessionHandle, endpoint: Option<WebEndpoint>) {
        self.post(handle, Command::SetWebEndpoint(handle, endpoint.map(Box::new)));
    }

    /// Telegram Web's own endpoint for the session's datacenter and role (`WebEndpoint::telegram`).
    pub fn use_telegram_web(&self, handle: SessionHandle, test: bool) {
        self.post(handle, Command::UseTelegramWeb(handle, test));
    }

    pub fn shutdown(&self) {
        self.broadcast(|| Command::Shutdown);
        for worker in &self.inner.workers {
            if let Ok(mut thread) = worker.thread.lock()
                && let Some(thread) = thread.take()
                && thread.thread().id() != std::thread::current().id()
            {
                let _ = thread.join();
            }
        }
        // Called from a worker's own callback, that worker goes on after this returns; the host may be gone then.
        self.inner.streams.shut_down();
    }
}

impl Drop for EngineInner {
    fn drop(&mut self) {
        for worker in &self.workers {
            if let Ok(sender) = worker.sender.lock() {
                let _ = sender.send(Command::Shutdown);
                let _ = worker.waker.wake();
            }
        }
        for worker in &self.workers {
            if let Ok(mut thread) = worker.thread.lock()
                && let Some(thread) = thread.take()
                && thread.thread().id() != std::thread::current().id()
            {
                let _ = thread.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wake-up that failed is not on its way: the next command must try again. Kept pending, it would stop
    /// every later wake-up, and the worker would see its commands only at its next deadline, which for a
    /// thread without a connection may be an hour away, or never (RUST-WK-R4).
    #[test]
    fn a_failed_wake_up_does_not_stop_the_next_one() {
        let pending = AtomicBool::new(false);
        let mut wakes = 0;
        wake_unless_pending(&pending, || {
            wakes += 1;
            Err(io::Error::other("kevent failed"))
        });
        wake_unless_pending(&pending, || {
            wakes += 1;
            Ok(())
        });
        assert_eq!(wakes, 2, "the command after a failed wake-up wakes the worker again");
        wake_unless_pending(&pending, || {
            wakes += 1;
            Ok(())
        });
        assert_eq!(wakes, 2, "one that succeeded is pending until the worker clears it");
        pending.store(false, Ordering::SeqCst);
        wake_unless_pending(&pending, || {
            wakes += 1;
            Ok(())
        });
        assert_eq!(wakes, 3);
    }
}

#[cfg(all(test, target_vendor = "apple"))]
#[test]
#[allow(unsafe_code)]
fn transfer_qos_applies_to_the_current_thread() {
    std::thread::spawn(|| {
        set_utility_qos().unwrap();
        let mut class = libc::qos_class_t::QOS_CLASS_UNSPECIFIED;
        let mut priority = 0;
        // SAFETY: pthread_self has no preconditions.
        let thread = unsafe { libc::pthread_self() };
        // SAFETY: both outputs are writable and thread is the calling thread.
        let status = unsafe { libc::pthread_get_qos_class_np(thread, &mut class, &mut priority) };
        assert_eq!(status, 0);
        assert!(matches!(class, libc::qos_class_t::QOS_CLASS_UTILITY));
        assert_eq!(priority, 0);
    })
    .join()
    .unwrap();
}
