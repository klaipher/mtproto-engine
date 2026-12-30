//! Per-reactor-thread counters for `mtproto-bench` (feature `bench-stats`, off in every app build):
//! how often each thread's `poll()` returned and why, and how many packets its sessions handed to
//! their TCP connections. An idle thread's wake-ups are the energy proxy the bench reports; the
//! counters are relaxed atomics touched once per poll return and once per packet.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// One reactor thread's counters since the engine started (`Engine::worker_stats`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WorkerStats {
    /// `poll()` returns, whatever woke the thread.
    pub polls: u64,
    /// Returns that carried no event after a non-zero wait: a session deadline (or the 60 s cap) woke it.
    pub timer_wakes: u64,
    /// Returns that carried the engine's waker: a command from the host (or a resolver, or a host stream).
    pub waker_wakes: u64,
    /// Polls made with a zero timeout: a session still had buffered input to read, or a deadline was already due.
    pub immediate_polls: u64,
    /// Socket readiness events delivered.
    pub io_events: u64,
    /// MTProto packets (plain or encrypted) the thread's sessions handed to their TCP connections.
    pub packets_sent: u64,
}

impl WorkerStats {
    /// What happened between `earlier` and `self`.
    pub fn since(&self, earlier: &WorkerStats) -> WorkerStats {
        WorkerStats {
            polls: self.polls.saturating_sub(earlier.polls),
            timer_wakes: self.timer_wakes.saturating_sub(earlier.timer_wakes),
            waker_wakes: self.waker_wakes.saturating_sub(earlier.waker_wakes),
            immediate_polls: self.immediate_polls.saturating_sub(earlier.immediate_polls),
            io_events: self.io_events.saturating_sub(earlier.io_events),
            packets_sent: self.packets_sent.saturating_sub(earlier.packets_sent),
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Counters {
    polls: AtomicU64,
    timer_wakes: AtomicU64,
    waker_wakes: AtomicU64,
    immediate_polls: AtomicU64,
    io_events: AtomicU64,
    packets_sent: AtomicU64,
}

impl Counters {
    pub(crate) fn snapshot(&self) -> WorkerStats {
        WorkerStats {
            polls: self.polls.load(Ordering::Relaxed),
            timer_wakes: self.timer_wakes.load(Ordering::Relaxed),
            waker_wakes: self.waker_wakes.load(Ordering::Relaxed),
            immediate_polls: self.immediate_polls.load(Ordering::Relaxed),
            io_events: self.io_events.load(Ordering::Relaxed),
            packets_sent: self.packets_sent.load(Ordering::Relaxed),
        }
    }

    /// One `poll()` return: `waited` whether it was allowed to sleep, `io` the socket events it
    /// delivered, `waker` whether the engine's waker was among them.
    pub(crate) fn record_poll(&self, waited: bool, io: usize, waker: bool) {
        self.polls.fetch_add(1, Ordering::Relaxed);
        if !waited {
            self.immediate_polls.fetch_add(1, Ordering::Relaxed);
        } else if io == 0 && !waker {
            self.timer_wakes.fetch_add(1, Ordering::Relaxed);
        }
        if waker {
            self.waker_wakes.fetch_add(1, Ordering::Relaxed);
        }
        self.io_events.fetch_add(io as u64, Ordering::Relaxed);
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Arc<Counters>>> = const { RefCell::new(None) };
}

/// Makes `counters` the calling reactor thread's.
pub(crate) fn enter(counters: Arc<Counters>) {
    CURRENT.with(|current| *current.borrow_mut() = Some(counters));
}

/// A session on the calling thread handed one packet to its connection.
pub(crate) fn packet_sent() {
    CURRENT.with(|current| {
        if let Some(counters) = current.borrow().as_ref() {
            counters.packets_sent.fetch_add(1, Ordering::Relaxed);
        }
    });
}
