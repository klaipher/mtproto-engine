//! The reactor threads' wake-up and packet counters (feature `bench-stats`), which the benchmark's
//! idle-energy scenarios read: `mtproto-bench` turns the feature on, app builds never do.
#![cfg(feature = "bench-stats")]

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use mtproto_engine::mtproto_core::rpc::{RequestFlags, RequestId, RpcEvent, RpcRequest, SessionRole};
use mtproto_engine::mtproto_core::session::ServerSalt;
use mtproto_engine::{
    AuthKeyMaterial, DcAddress, Engine, EngineCallbacks, EngineConfig, EngineEvent, SessionHandle, SessionSetup,
    WorkerStats, unix_seconds,
};
use mtproto_testserver::*;

#[derive(Default)]
struct Counts {
    completed: usize,
    usage_reports: usize,
}

#[derive(Default)]
struct Collector {
    counts: Mutex<Counts>,
    condvar: Condvar,
}

impl EngineCallbacks for Collector {
    fn on_event(&self, _session: SessionHandle, event: EngineEvent) {
        let mut counts = self.counts.lock().unwrap();
        match event {
            EngineEvent::Rpc(RpcEvent::Completed { .. }) => counts.completed += 1,
            EngineEvent::NetworkUsage { .. } => counts.usage_reports += 1,
            _ => return,
        }
        self.condvar.notify_all();
    }
}

impl Collector {
    fn wait_until(&self, timeout: Duration, done: impl Fn(&Counts) -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        let mut counts = self.counts.lock().unwrap();
        while !done(&counts) {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            counts = self.condvar.wait_timeout(counts, deadline - now).unwrap().0;
        }
        true
    }

    fn wait_for(&self, count: usize, timeout: Duration) -> bool {
        self.wait_until(timeout, |counts| counts.completed >= count)
    }

    fn usage_reports(&self) -> usize {
        self.counts.lock().unwrap().usage_reports
    }
}

fn setup(
    server: &TestServer,
    key: &mtproto_engine::mtproto_core::auth_key::AuthKey,
    role: SessionRole,
) -> SessionSetup {
    let now = unix_seconds();
    let mut setup = SessionSetup::new(
        2,
        role,
        vec![DcAddress { host: server.address.ip().to_string(), port: server.address.port(), secret: None }],
    );
    setup.auth_key = Some(AuthKeyMaterial {
        key: key.clone(),
        salts: vec![ServerSalt { salt: SERVER_SALT, valid_since: now - 60.0, valid_until: now + 3600.0 }],
        init_hash: None,
    });
    setup
}

fn request(id: u64) -> RpcRequest {
    RpcRequest {
        id: RequestId(id),
        body: call(id as u32, &id.to_le_bytes()),
        flags: RequestFlags::default(),
        invoke_after: None,
    }
}

#[test]
fn an_engine_without_sessions_never_wakes_its_threads() {
    let engine =
        Engine::new(EngineConfig { worker_threads: 3, ..EngineConfig::default() }, Arc::new(Collector::default()))
            .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(engine.worker_stats(), vec![WorkerStats::default(); 3]);
    engine.shutdown();
}

#[test]
fn each_thread_counts_its_own_wake_ups_and_the_packets_its_sessions_send() {
    let key = random_key(7);
    let server = TestServer::start(vec![key.clone()], ServerOptions::default());
    let collector = Arc::new(Collector::default());
    let engine = Engine::new(EngineConfig { worker_threads: 3, ..EngineConfig::default() }, collector.clone()).unwrap();
    // The main session lives on thread 0, the first worker session on thread 1; thread 2 has none.
    let main = engine.create_session(setup(&server, &key, SessionRole::Main));
    let worker = engine.create_session(setup(&server, &key, SessionRole::Worker { requires_auth_token: false }));
    for id in 1..=5 {
        engine.send(main, request(id));
    }
    engine.send(worker, request(6));
    assert!(collector.wait_for(6, Duration::from_secs(10)));
    let stats = engine.worker_stats();
    assert_eq!(stats.len(), 3);
    for thread in &stats[..2] {
        assert!(thread.polls > 0, "{stats:?}");
        assert!(thread.waker_wakes > 0, "commands wake the thread through its waker: {stats:?}");
        assert!(thread.io_events > 0, "{stats:?}");
        assert!(thread.packets_sent > 0, "{stats:?}");
    }
    assert_eq!(stats[2].packets_sent, 0, "{stats:?}");
    assert_eq!(stats[2].io_events, 0, "{stats:?}");
    let sent: u64 = stats.iter().map(|thread| thread.packets_sent).sum();
    assert!(sent <= server.with_stats(|stats| stats.client_packets) as u64, "{stats:?}");
    engine.shutdown();
}

/// A call answered on a quiet connection costs no wake-up just to report its few bytes: they go out with
/// the next turn the thread is awake for (here the next call's), where each answer used to take a timer
/// wake-up of its own `usage_report_interval` later. The same held for every pong of an idle session.
#[test]
fn an_answered_call_costs_no_wake_up_to_report_its_usage() {
    let key = random_key(8);
    let server = TestServer::start(vec![key.clone()], ServerOptions::default());
    let collector = Arc::new(Collector::default());
    let config = EngineConfig { worker_threads: 2, ..EngineConfig::default() };
    let interval = config.usage_report_interval;
    let engine = Engine::new(config, collector.clone()).unwrap();
    let main = engine.create_session(setup(&server, &key, SessionRole::Main));
    engine.send(main, request(1));
    assert!(collector.wait_for(1, Duration::from_secs(10)));
    // The session's first report tells the host which interface it is on, within the interval.
    assert!(collector.wait_until(Duration::from_secs(10), |counts| counts.usage_reports >= 1));
    engine.send(main, request(2));
    assert!(collector.wait_for(2, Duration::from_secs(10)));
    std::thread::sleep(Duration::from_millis(100));
    let before = engine.worker_stats()[0];
    std::thread::sleep(Duration::from_secs_f64(interval + 1.5));
    let quiet = engine.worker_stats()[0].since(&before);
    assert_eq!(quiet.polls, 0, "the answer's usage woke the thread: {quiet:?}");
    let reports = collector.usage_reports();
    engine.send(main, request(3));
    assert!(collector.wait_for(3, Duration::from_secs(10)));
    assert!(
        collector.wait_until(Duration::from_secs(1), |counts| counts.usage_reports > reports),
        "the next call's turn reports the bytes that waited"
    );
    engine.shutdown();
}
