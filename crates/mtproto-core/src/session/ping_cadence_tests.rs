//! Ping cadence (protocol coverage L01, L02, L05): round-trip-grade liveness whenever an answer is awaited, a
//! relaxed cadence while the online main session idles, and the offline cadence for an idle session of any other
//! kind, online or not. Played against a server on a fake clock, waking whenever the session or a reply asks.
use super::*;

#[derive(Clone, Copy, Debug)]
enum Link {
    /// Pongs come back this many seconds after their ping went out; answers that plus `Sim::query_time`.
    Live(f64),
    /// Nothing comes back: a NAT that forgot the connection, a blackhole.
    Dead,
}

#[derive(Debug)]
struct PingSent {
    at: f64,
    /// The disconnect delay it gave the server.
    given: f64,
    with_query: bool,
}

struct Sim {
    h: Harness,
    link: Link,
    /// How long the server takes to answer a query, on top of the round trip.
    query_time: f64,
    /// The host samples the kernel send queue (`SO_NWRITE`), so the probe (L08) runs.
    backlog: bool,
    replies: Vec<(f64, Outgoing)>,
    pings: Vec<PingSent>,
}

impl Sim {
    /// A session that has measured a round trip of `rtt` on its connection, then is told whether the app is online.
    fn new(main: bool, online: bool, rtt: f64) -> Self {
        let mut h = Harness::new();
        h.session.config.is_main = main;
        let first = h.flush().expect("the connection's first ping");
        h.advance(rtt);
        h.answer_pings(&first);
        h.session.set_online(online, h.now);
        Self { h, link: Link::Live(rtt), query_time: 0.0, backlog: true, replies: Vec::new(), pings: Vec::new() }
    }

    fn kill_link(&mut self) {
        self.link = Link::Dead;
        self.replies.clear();
    }

    fn send(&mut self, tag: u32) {
        self.h.session.send(QueryId(u64::from(tag)), query_body(tag), QueryOptions::default(), self.h.now);
    }

    fn sample_backlog(&mut self) {
        if self.backlog && self.h.session.wants_outbound_backlog() {
            self.h.session.note_outbound_backlog(Some(0), self.h.now);
        }
    }

    /// What the runtime does on a wake-up: deliver what arrived, sample the send queue, run the timers, send,
    /// and sample the send queue again.
    fn wake(&mut self) -> Result<(), SessionError> {
        let now = self.h.now.mono;
        while let Some(position) = self.replies.iter().position(|(at, _)| *at <= now) {
            let (_, reply) = self.replies.remove(position);
            self.h.deliver(vec![reply]).expect("the session takes the reply");
            self.h.events();
        }
        self.sample_backlog();
        self.h.session.handle_timeout(self.h.now)?;
        while let Some(transmit) = self.h.session.poll_transmit(self.h.now, &mut self.h.rng) {
            let packet = self.h.server.decode(&transmit.data);
            let with_query = packet.messages.iter().any(|message| query_tag(&message.body).is_some());
            for message in &packet.messages {
                if message.constructor() == ids::PING_DELAY_DISCONNECT {
                    let ping_id = i64::from_le_bytes(message.body[4..12].try_into().unwrap());
                    let given = f64::from(i32::from_le_bytes(message.body[12..16].try_into().unwrap()));
                    self.pings.push(PingSent { at: now, given, with_query });
                    if let Link::Live(rtt) = self.link {
                        self.replies.push((now + rtt, Outgoing::Service(pong(message.msg_id, ping_id))));
                    }
                } else if query_tag(&message.body).is_some()
                    && let Link::Live(rtt) = self.link
                {
                    let answer = rpc_result(message.msg_id, &[1, 2, 3, 4]);
                    self.replies.push((now + rtt + self.query_time, Outgoing::Content(answer)));
                }
            }
        }
        self.sample_backlog();
        Ok(())
    }

    /// Runs the clock `seconds` on. The cut, if the session cut the connection: how long into the run, and why.
    fn run(&mut self, seconds: f64) -> Option<(f64, SessionError)> {
        let started = self.h.now.mono;
        let until = started + seconds;
        loop {
            if let Err(error) = self.wake() {
                return Some((self.h.now.mono - started, error));
            }
            if self.h.now.mono >= until {
                return None;
            }
            let timer = self.h.session.poll_timeout(self.h.now).unwrap_or(f64::INFINITY);
            let reply = self.replies.iter().map(|(at, _)| *at).fold(f64::INFINITY, f64::min);
            let next = timer.min(reply).min(until).max(self.h.now.mono + 0.001);
            self.h.advance(next - self.h.now.mono);
        }
    }

    fn pings_since(&self, at: f64) -> Vec<&PingSent> {
        self.pings.iter().filter(|ping| ping.at >= at).collect()
    }
}

/// Every ping comes within half the delay the one before it gave the server.
fn assert_server_hears_in_time(pings: &[&PingSent]) {
    for pair in pings.windows(2) {
        let gap = pair[1].at - pair[0].at;
        assert!(gap <= pair[0].given / 2.0, "a ping {gap:.2} s after one that gave the server {} s", pair[0].given);
    }
}

#[test]
fn an_idle_online_main_session_pings_on_the_idle_cadence_and_is_never_cut() {
    for rtt in [0.05, 0.6, 3.0] {
        for backlog in [false, true] {
            let mut sim = Sim::new(true, true, rtt);
            sim.backlog = backlog;
            let started = sim.h.now.mono;
            assert_eq!(sim.run(300.0), None, "rtt {rtt}, backlog {backlog}: a quiet but live connection was cut");
            let pings = sim.pings_since(started);
            assert!(pings[0].at - started < 0.01, "going online pings at once");
            for pair in pings.windows(2) {
                let gap = pair[1].at - pair[0].at;
                assert!(gap >= ONLINE_IDLE_PING_INTERVAL - 0.01, "rtt {rtt}: a ping {gap:.2} s after the one before");
            }
            assert!(pings.len() <= (300.0 / ONLINE_IDLE_PING_INTERVAL) as usize + 2, "{} pings in 300 s", pings.len());
            assert!(
                pings.iter().all(|ping| ping.given == ONLINE_IDLE_PING_DISCONNECT_DELAY + 2.0),
                "the server is given 35 s: {:?}",
                pings.iter().map(|ping| ping.given).collect::<Vec<_>>()
            );
            assert_server_hears_in_time(&pings);
        }
    }
}

#[test]
fn an_idle_worker_session_pings_on_the_offline_cadence_even_while_the_app_is_online() {
    for online in [false, true] {
        let mut sim = Sim::new(false, online, 0.1);
        let started = sim.h.now.mono;
        assert_eq!(sim.run(400.0), None, "online {online}");
        let pings = sim.pings_since(started);
        assert!(pings[0].at - started < 0.01, "telling the session pings at once");
        for pair in pings.windows(2) {
            let gap = pair[1].at - pair[0].at;
            assert!(gap >= 60.0 - 0.01, "online {online}: a ping {gap:.2} s after the one before");
        }
        assert!(pings.len() <= 400 / 60 + 2, "online {online}: {} pings in 400 s", pings.len());
        assert!(pings.iter().all(|ping| ping.given >= 137.0), "online {online}");
        assert_server_hears_in_time(&pings);
    }
}

#[test]
fn the_first_query_after_idling_takes_a_ping_along_and_a_dead_link_is_noticed_at_the_round_trip() {
    for backlog in [false, true] {
        let mut sim = Sim::new(true, true, 0.1);
        sim.backlog = backlog;
        assert_eq!(sim.run(33.0), None);
        // Later than a busy session's ping-may delay, sooner than an idle one's.
        let since = sim.h.now.mono - sim.pings.last().expect("idle pings").at;
        assert!((1.5..ONLINE_IDLE_PING_INTERVAL / 2.0).contains(&since), "the last idle ping went {since:.1} s ago");
        sim.kill_link();
        let sent_at = sim.h.now.mono;
        sim.send(1);
        let (after, error) = sim.run(60.0).expect("the dead link is noticed");
        let first = sim.pings_since(sent_at)[0];
        assert!(first.with_query && first.at - sent_at < 0.01, "backlog {backlog}: no ping rode along: {first:?}");
        assert!(after <= 2.5 * 2.0 + 0.1, "backlog {backlog}: noticed {after:.2} s after the query ({error:?})");
    }
}

#[test]
fn a_query_on_a_link_that_died_while_idle_is_noticed_at_the_round_trip() {
    let mut sim = Sim::new(true, true, 0.1);
    sim.backlog = false;
    assert_eq!(sim.run(20.0), None);
    sim.kill_link();
    assert_eq!(sim.run(10.0), None, "an idle session gives a silent link more than the round trip");
    let sent_at = sim.h.now.mono;
    sim.send(1);
    let (after, error) = sim.run(60.0).expect("the dead link is noticed");
    assert!(after <= 2.5 * 2.0 + 0.1, "noticed {after:.2} s after the query went out ({error:?})");
    assert!(sim.h.now.mono - sent_at <= 7.1);
}

#[test]
fn an_idle_online_main_session_notices_a_dead_link_within_the_idle_disconnect_delay() {
    let mut sim = Sim::new(true, true, 0.1);
    sim.backlog = false;
    assert_eq!(sim.run(20.0), None);
    let last_heard = sim.pings.last().expect("idle pings").at + 0.1;
    sim.kill_link();
    let (_, error) = sim.run(120.0).expect("the dead link is noticed");
    let silent = sim.h.now.mono - last_heard;
    assert_eq!(error, SessionError::PingTimeout);
    assert!(
        (ONLINE_IDLE_PING_DISCONNECT_DELAY - 0.1..=ONLINE_IDLE_PING_DISCONNECT_DELAY + 0.1).contains(&silent),
        "cut {silent:.2} s after the last pong"
    );
}

#[test]
fn with_the_send_queue_sampled_an_idle_online_main_session_notices_a_dead_link_at_its_next_ping() {
    let mut sim = Sim::new(true, true, 0.1);
    assert_eq!(sim.run(15.5), None);
    let last_heard = sim.pings.last().expect("idle pings").at + 0.1;
    sim.kill_link();
    let (_, error) = sim.run(120.0).expect("the dead link is noticed");
    let silent = sim.h.now.mono - last_heard;
    assert_eq!(error, SessionError::ProbeTimeout);
    assert!(silent <= ONLINE_IDLE_PING_INTERVAL + PROBE_TIMEOUT_MIN + 0.1, "cut {silent:.2} s after the last pong");
}

#[test]
fn a_worker_waiting_for_an_answer_notices_a_dead_link_at_the_round_trip_online_or_not() {
    for online in [false, true] {
        let mut sim = Sim::new(false, online, 0.1);
        sim.backlog = false;
        assert_eq!(sim.run(100.0), None);
        sim.kill_link();
        sim.send(1);
        let (after, error) = sim.run(200.0).expect("the dead link is noticed");
        assert_eq!(error, SessionError::ReadTimeout, "online {online}");
        assert!(after <= 3.5 * 2.0 + 0.1, "online {online}: noticed after {after:.2} s");
    }
}

#[test]
fn after_its_answers_are_in_the_main_session_waits_the_idle_interval_for_its_next_ping() {
    let mut sim = Sim::new(true, true, 0.1);
    assert_eq!(sim.run(20.0), None);
    sim.query_time = 4.0;
    let sent_at = sim.h.now.mono;
    sim.send(1);
    assert_eq!(sim.run(4.0 + 0.2 + 0.01), None);
    assert!(!sim.h.session.is_awaiting_responses(), "answered");
    let busy = sim.pings_since(sent_at);
    assert!(busy.len() >= 2, "a ping every round trip while the answer is awaited: {busy:?}");
    let last_busy_ping = busy.last().expect("busy pings").at;
    let answered_at = sim.h.now.mono;
    assert_eq!(sim.run(60.0), None);
    let next = sim.pings_since(answered_at)[0].at;
    assert!(
        next - last_busy_ping >= ONLINE_IDLE_PING_INTERVAL - 0.01,
        "a ping {:.2} s after the answer, {:.2} s after the last ping",
        next - answered_at,
        next - last_busy_ping
    );
    let all = sim.pings_since(0.0);
    assert!(all.iter().all(|ping| ping.given == ONLINE_IDLE_PING_DISCONNECT_DELAY + 2.0), "{all:?}");
    assert_server_hears_in_time(&all);
}

#[test]
fn going_online_pings_at_once_and_wants_an_answer_within_a_round_trip() {
    for main in [true, false] {
        let mut sim = Sim::new(main, false, 0.1);
        sim.backlog = false;
        assert_eq!(sim.run(100.0), None);
        sim.kill_link();
        let at = sim.h.now.mono;
        sim.h.session.set_online(true, sim.h.now);
        let (after, _) = sim.run(60.0).expect("the dead link is noticed");
        let first = sim.pings_since(at).first().map(|ping| ping.at - at);
        assert!(first.is_some_and(|after| after < 0.01), "main {main}: a ping goes at once, not {first:?}");
        assert!(after <= 2.0 + 0.1, "main {main}: noticed {after:.2} s after going online");

        let mut sim = Sim::new(main, false, 0.1);
        assert_eq!(sim.run(100.0), None);
        sim.h.session.set_online(true, sim.h.now);
        assert_eq!(sim.run(100.0), None, "main {main}: a live link answers the ping and is kept");
    }
}
