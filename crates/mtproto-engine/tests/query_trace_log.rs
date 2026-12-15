//! The per-call query trace (`msg #…` when a call goes out, `#… -> result` when it is answered):
//! formatted exactly as before for a host that keeps `Info` lines, and not formatted at all for one
//! that drops them (`EngineCallbacks::log_enabled`), while the other lines still arrive.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use mtproto_engine::mtproto_core::auth_key::AuthKey;
use mtproto_engine::mtproto_core::rpc::{RequestFlags, RequestId, RpcEvent, RpcRequest, SessionRole};
use mtproto_engine::mtproto_core::session::ServerSalt;
use mtproto_engine::{
    AuthKeyMaterial, DcAddress, Engine, EngineCallbacks, EngineConfig, EngineEvent, LogLevel, SessionHandle,
    SessionSetup, unix_seconds,
};
use mtproto_testserver::*;

struct Collector {
    keeps_info: bool,
    keeps_debug: bool,
    completed: Mutex<usize>,
    lines: Mutex<Vec<(LogLevel, String)>>,
    asked: Mutex<Vec<LogLevel>>,
    condvar: Condvar,
}

impl Collector {
    fn new(keeps_info: bool) -> Arc<Self> {
        Self::with_levels(keeps_info, keeps_info)
    }

    fn with_levels(keeps_info: bool, keeps_debug: bool) -> Arc<Self> {
        Arc::new(Self {
            keeps_info,
            keeps_debug,
            completed: Mutex::new(0),
            lines: Mutex::new(Vec::new()),
            asked: Mutex::new(Vec::new()),
            condvar: Condvar::new(),
        })
    }

    fn wait_completed(&self, count: usize) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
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

    fn trace_lines(&self) -> Vec<String> {
        self.lines
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, line)| line.contains("] msg #") || line.contains(" -> result (answer 0x"))
            .map(|(_, line)| line.clone())
            .collect()
    }
}

impl EngineCallbacks for Collector {
    fn on_event(&self, _session: SessionHandle, event: EngineEvent) {
        if matches!(event, EngineEvent::Rpc(RpcEvent::Completed { .. })) {
            *self.completed.lock().unwrap() += 1;
            self.condvar.notify_all();
        }
    }

    fn on_log(&self, level: LogLevel, message: &str) {
        self.lines.lock().unwrap().push((level, message.to_string()));
    }

    fn log_enabled(&self, level: LogLevel) -> bool {
        self.asked.lock().unwrap().push(level);
        level <= LogLevel::Warning || (self.keeps_info && (level != LogLevel::Debug || self.keeps_debug))
    }
}

/// `calls` small calls on a main session; with `drop_once` the first one makes the server drop the
/// connection, which the engine logs (`connection closed: …`).
fn run(collector: &Arc<Collector>, calls: u64, drop_once: bool) -> SessionHandle {
    let key: AuthKey = random_key(41);
    let server = TestServer::start(vec![key.clone()], ServerOptions::default());
    let engine = Engine::new(EngineConfig { worker_threads: 1, ..EngineConfig::default() }, collector.clone()).unwrap();
    let mut setup = SessionSetup::new(
        2,
        SessionRole::Main,
        vec![DcAddress { host: server.address.ip().to_string(), port: server.address.port(), secret: None }],
    );
    let now = unix_seconds();
    setup.auth_key = Some(AuthKeyMaterial {
        key: key.clone(),
        salts: vec![ServerSalt { salt: SERVER_SALT, valid_since: now - 60.0, valid_until: now + 3600.0 }],
        init_hash: None,
    });
    let session = engine.create_session(setup);
    for id in 1..=calls {
        engine.send(
            session,
            RpcRequest {
                id: RequestId(id),
                body: call(if drop_once && id == 1 { TAG_DROP_CONNECTION_ONCE } else { 7 }, &id.to_le_bytes()),
                flags: RequestFlags::default(),
                invoke_after: None,
            },
        );
    }
    assert!(collector.wait_completed(calls as usize), "calls completed");
    engine.shutdown();
    session
}

#[test]
fn a_host_that_keeps_info_lines_gets_the_query_trace_in_its_format() {
    let collector = Collector::new(true);
    let session = run(&collector, 5, false);
    let lines = collector.trace_lines();
    let prefix = format!("[MTProtoEngine#{} dc2] ", session.0);
    for id in 1..=5u64 {
        let sent = lines
            .iter()
            .find(|line| line.starts_with(&format!("{prefix}msg #{id} msg_id=0x")))
            .unwrap_or_else(|| panic!("no sent line for #{id}: {lines:#?}"));
        let rest = &sent[prefix.len()..];
        let fields: Vec<&str> = rest.split(' ').collect();
        assert_eq!(fields[0], "msg");
        assert_eq!(fields[1], format!("#{id}"));
        let msg_id = fields[2].strip_prefix("msg_id=0x").expect("msg_id field");
        assert!(i64::from_str_radix(msg_id, 16).is_ok_and(|value| value > 0 && value % 4 == 0), "{sent}");
        assert!(fields[3].strip_prefix("seq=").is_some_and(|seq| seq.parse::<i32>().is_ok()), "{sent}");
        assert!(fields.len() == 4 || fields[4] == "in", "{sent}");
        let answered = format!("{prefix}#{id} msg_id=0x{msg_id} -> result (answer 0x");
        assert!(lines.iter().any(|line| line.starts_with(&answered) && line.ends_with(')')), "{answered}: {lines:#?}");
    }
}

#[test]
fn a_host_that_drops_info_lines_gets_no_query_trace_and_still_its_other_lines() {
    let collector = Collector::new(false);
    run(&collector, 5, true);
    assert!(collector.trace_lines().is_empty(), "{:#?}", collector.trace_lines());
    assert!(collector.asked.lock().unwrap().contains(&LogLevel::Info), "the engine asked before formatting");
    assert!(
        collector.lines.lock().unwrap().iter().any(|(_, line)| line.contains("] connection closed: ")),
        "lines outside the query trace still reach on_log: {:#?}",
        collector.lines.lock().unwrap()
    );
}

/// A host that keeps `Info` but not `Debug` gets no line for a first send or a successful answer (the routine per-call
/// lines are `Debug`), and the engine does not format them; its other `Info` lines still arrive.
#[test]
fn the_routine_per_call_lines_are_debug_and_not_formatted_for_a_host_that_drops_debug() {
    let collector = Collector::with_levels(true, false);
    run(&collector, 5, true);
    assert!(collector.asked.lock().unwrap().contains(&LogLevel::Debug), "the engine asked for Debug");
    let routine: Vec<String> = collector
        .trace_lines()
        .into_iter()
        .filter(|line| !line.contains(" again") && !line.contains("(was 0x"))
        .collect();
    assert!(routine.is_empty(), "{routine:#?}");
    assert!(
        collector.lines.lock().unwrap().iter().any(|(_, line)| line.contains("] connection closed: ")),
        "other Info lines still arrive"
    );
}
