use mtproto_engine::WorkerStats;

use crate::json::Value;
use crate::usage::Usage;

#[derive(Debug, Clone, Default)]
pub struct Latency {
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
}

impl Latency {
    pub fn from_samples(mut samples: Vec<f64>) -> Self {
        if samples.is_empty() {
            return Self::default();
        }
        samples.sort_by(f64::total_cmp);
        let at = |q: f64| samples[((samples.len() as f64 - 1.0) * q).round() as usize];
        Self { p50: at(0.50), p95: at(0.95), p99: at(0.99), max: *samples.last().expect("non-empty") }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ClientReport {
    pub engine: String,
    pub workload: String,
    pub completed: usize,
    pub failed: usize,
    pub elapsed: f64,
    pub latency: Latency,
    pub bytes: u64,
    pub throughput_mbps: f64,
    pub requests: Vec<(f64, Option<f64>)>,
    /// Requests issued, when `requests` does not list them all (`--request-log 0`).
    pub issued: Option<usize>,
    /// Files downloaded or uploaded in full, when the client counts them apart from its calls.
    pub transfers_done: Option<usize>,
    /// When the last of those files was done. Calls still in flight after it say nothing about how
    /// fast the files went.
    pub transfers_elapsed: Option<f64>,
    /// The client process's kernel counters at the end of the run (Rust client only).
    pub usage: Option<Usage>,
    /// Each engine reactor thread's wake-ups and packets over the run, thread 0 (main sessions) first.
    pub threads: Vec<WorkerStats>,
    /// The `idle` workload's quiet stretch after its warm-up calls.
    pub idle: Option<IdleWindow>,
}

/// What the process and each reactor thread did while no call was outstanding.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IdleWindow {
    pub seconds: f64,
    pub usage: Option<Usage>,
    pub threads: Vec<WorkerStats>,
}

fn thread_value(stats: &WorkerStats) -> Value {
    let number = |value: u64| Value::Number(value as f64);
    Value::Object(vec![
        ("polls".into(), number(stats.polls)),
        ("timer_wakes".into(), number(stats.timer_wakes)),
        ("waker_wakes".into(), number(stats.waker_wakes)),
        ("immediate_polls".into(), number(stats.immediate_polls)),
        ("io_events".into(), number(stats.io_events)),
        ("packets_sent".into(), number(stats.packets_sent)),
    ])
}

fn thread_from(value: &Value) -> Option<WorkerStats> {
    let count = |key: &str| value.get(key).and_then(Value::as_f64).map(|v| v as u64);
    Some(WorkerStats {
        polls: count("polls")?,
        timer_wakes: count("timer_wakes").unwrap_or(0),
        waker_wakes: count("waker_wakes").unwrap_or(0),
        immediate_polls: count("immediate_polls").unwrap_or(0),
        io_events: count("io_events").unwrap_or(0),
        packets_sent: count("packets_sent").unwrap_or(0),
    })
}

fn threads_from(value: Option<&Value>) -> Vec<WorkerStats> {
    value.and_then(Value::as_array).map(|items| items.iter().filter_map(thread_from).collect()).unwrap_or_default()
}

fn threads_value(threads: &[WorkerStats]) -> Value {
    Value::Array(threads.iter().map(thread_value).collect())
}

fn number(value: f64) -> String {
    if value.is_finite() { format!("{value:.6}") } else { "null".into() }
}

impl ClientReport {
    /// Bytes a second the files went at: up to the last one done when the client says when that
    /// was and nothing failed or hung, over the whole run otherwise.
    pub fn transfer_rate(&self) -> f64 {
        let span = self.transfers_elapsed.filter(|at| *at > 0.0 && self.failed == 0).unwrap_or(self.elapsed);
        if span > 0.0 { self.bytes as f64 / span } else { 0.0 }
    }

    pub fn to_json(&self) -> String {
        let requests: Vec<String> = self
            .requests
            .iter()
            .map(|(sent, done)| format!("[{},{}]", number(*sent), done.map(number).unwrap_or_else(|| "null".into())))
            .collect();
        let mut extras = String::new();
        if let Some(issued) = self.issued {
            extras.push_str(&format!(",\"issued\":{issued}"));
        }
        if let Some(usage) = &self.usage {
            extras.push_str(&format!(",\"usage\":{}", usage.to_value().to_json()));
        }
        if !self.threads.is_empty() {
            extras.push_str(&format!(",\"threads\":{}", threads_value(&self.threads).to_json()));
        }
        if let Some(idle) = &self.idle {
            let mut entries = vec![
                ("seconds".to_string(), Value::Number(idle.seconds)),
                ("threads".to_string(), threads_value(&idle.threads)),
            ];
            if let Some(usage) = &idle.usage {
                entries.push(("usage".to_string(), usage.to_value()));
            }
            extras.push_str(&format!(",\"idle\":{}", Value::Object(entries).to_json()));
        }
        format!(
            "{{\"engine\":\"{}\",\"workload\":\"{}\",\"completed\":{},\"failed\":{},\"elapsed\":{},\"latency_ms\":{{\"p50\":{},\"p95\":{},\"p99\":{},\"max\":{}}},\"bytes\":{},\"throughput_mbps\":{}{},\"requests\":[{}]}}",
            self.engine,
            self.workload,
            self.completed,
            self.failed,
            number(self.elapsed),
            number(self.latency.p50),
            number(self.latency.p95),
            number(self.latency.p99),
            number(self.latency.max),
            self.bytes,
            number(self.throughput_mbps),
            extras,
            requests.join(",")
        )
    }

    pub fn from_json(text: &str) -> Option<Self> {
        let value = crate::json::parse(text)?;
        let latency = value.get("latency_ms");
        let requests = value
            .get("requests")
            .and_then(|r| r.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        let pair = item.as_array()?;
                        Some((pair.first()?.as_f64()?, pair.get(1).and_then(|v| v.as_f64())))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Self {
            engine: value.get("engine")?.as_str()?.to_string(),
            workload: value.get("workload")?.as_str()?.to_string(),
            completed: value.get("completed")?.as_f64()? as usize,
            failed: value.get("failed")?.as_f64()? as usize,
            elapsed: value.get("elapsed")?.as_f64()?,
            latency: Latency {
                p50: latency.and_then(|l| l.get("p50")).and_then(|v| v.as_f64()).unwrap_or(0.0),
                p95: latency.and_then(|l| l.get("p95")).and_then(|v| v.as_f64()).unwrap_or(0.0),
                p99: latency.and_then(|l| l.get("p99")).and_then(|v| v.as_f64()).unwrap_or(0.0),
                max: latency.and_then(|l| l.get("max")).and_then(|v| v.as_f64()).unwrap_or(0.0),
            },
            bytes: value.get("bytes").and_then(|v| v.as_f64()).unwrap_or(0.0) as u64,
            throughput_mbps: value.get("throughput_mbps").and_then(|v| v.as_f64()).unwrap_or(0.0),
            requests,
            transfers_done: value.get("transfers_done").and_then(|v| v.as_f64()).map(|v| v as usize),
            transfers_elapsed: value.get("transfers_elapsed").and_then(|v| v.as_f64()),
            issued: value.get("issued").and_then(|v| v.as_f64()).map(|v| v as usize),
            usage: value.get("usage").and_then(Usage::from_value),
            threads: threads_from(value.get("threads")),
            idle: value.get("idle").and_then(|idle| {
                Some(IdleWindow {
                    seconds: idle.get("seconds")?.as_f64()?,
                    usage: idle.get("usage").and_then(Usage::from_value),
                    threads: threads_from(idle.get("threads")),
                })
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(failed: usize) -> ClientReport {
        let text = format!(
            "{{\"engine\":\"tc-rust\",\"workload\":\"tc-mixed\",\"completed\":40,\"failed\":{failed},\"elapsed\":12.0,\"bytes\":48000,\"transfers_done\":4,\"transfers_elapsed\":9.6,\"requests\":[]}}"
        );
        ClientReport::from_json(&text).expect("report")
    }

    #[test]
    fn calls_answered_after_the_last_file_do_not_lower_its_rate() {
        assert_eq!(report(0).transfer_rate(), 5000.0);
    }

    #[test]
    fn a_run_where_something_failed_is_rated_over_its_whole_length() {
        assert_eq!(report(1).transfer_rate(), 4000.0);
    }

    #[test]
    fn usage_threads_and_the_idle_window_survive_the_round_trip() {
        let usage =
            Usage { cpu: 0.5, instructions: 1_000_000, energy_nj: 42, interrupt_wakeups: 7, ..Usage::default() };
        let thread = WorkerStats { polls: 10, timer_wakes: 3, packets_sent: 2, ..WorkerStats::default() };
        let original = ClientReport {
            engine: "rust".into(),
            workload: "idle".into(),
            completed: 5,
            usage: Some(usage),
            threads: vec![thread, WorkerStats::default()],
            idle: Some(IdleWindow { seconds: 300.0, usage: Some(usage), threads: vec![thread] }),
            requests: vec![(0.0, Some(0.001))],
            ..ClientReport::default()
        };
        let parsed = ClientReport::from_json(&original.to_json()).expect("report");
        assert_eq!(parsed.usage, original.usage);
        assert_eq!(parsed.threads, original.threads);
        assert_eq!(parsed.idle, original.idle);
        assert_eq!(parsed.requests, original.requests);
    }
}
