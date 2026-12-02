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
struct Collector {
    completed: Mutex<usize>,
    condvar: Condvar,
}

impl EngineCallbacks for Collector {
    fn on_event(&self, _session: SessionHandle, event: EngineEvent) {
        if matches!(event, EngineEvent::Rpc(RpcEvent::Completed { .. })) {
            *self.completed.lock().unwrap() += 1;
            self.condvar.notify_all();
        }
    }
}

impl Collector {
    fn wait_for(&self, count: usize, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut completed = self.completed.lock().unwrap();
        while *completed < count {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            completed = self.condvar.wait_timeout(completed, deadline - now).unwrap().0;
        }
        true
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
