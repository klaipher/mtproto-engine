//! The kernel's own accounting of this process (`proc_pid_rusage`, `RUSAGE_INFO_V6`): wake-ups,
//! retired instructions and cycles (all cores and P-cores only), and the energy estimate. Unlike CPU
//! seconds, instructions barely move when the host is loaded or a thread lands on an E-core, so A/B
//! runs on a busy machine compare them first.
#![allow(unsafe_code)]

use crate::json::Value;

/// `struct rusage_info_v6` from the macOS SDK's `<sys/resource.h>`, with room to spare at the end in
/// case a newer kernel writes more.
#[repr(C)]
struct RusageInfoV6 {
    uuid: [u8; 16],
    user_time: u64,
    system_time: u64,
    pkg_idle_wkups: u64,
    interrupt_wkups: u64,
    pageins: u64,
    wired_size: u64,
    resident_size: u64,
    phys_footprint: u64,
    proc_start_abstime: u64,
    proc_exit_abstime: u64,
    child_user_time: u64,
    child_system_time: u64,
    child_pkg_idle_wkups: u64,
    child_interrupt_wkups: u64,
    child_pageins: u64,
    child_elapsed_abstime: u64,
    diskio_bytesread: u64,
    diskio_byteswritten: u64,
    cpu_time_qos: [u64; 7],
    billed_system_time: u64,
    serviced_system_time: u64,
    logical_writes: u64,
    lifetime_max_phys_footprint: u64,
    instructions: u64,
    cycles: u64,
    billed_energy: u64,
    serviced_energy: u64,
    interval_max_phys_footprint: u64,
    runnable_time: u64,
    flags: u64,
    user_ptime: u64,
    system_ptime: u64,
    pinstructions: u64,
    pcycles: u64,
    energy_nj: u64,
    penergy_nj: u64,
    rest: [u64; 64],
}

const RUSAGE_INFO_V6: libc::c_int = 6;

/// The process's counters at one moment.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Usage {
    /// CPU seconds, user and system.
    pub cpu: f64,
    /// CPU seconds spent on performance cores.
    pub p_cpu: f64,
    /// Wake-ups from interrupts (timers, I/O) and from package idle: what Activity Monitor calls
    /// "Idle Wake Ups" is their sum.
    pub interrupt_wakeups: u64,
    pub idle_wakeups: u64,
    pub instructions: u64,
    pub p_instructions: u64,
    pub cycles: u64,
    pub p_cycles: u64,
    /// The kernel's energy estimate for the process, nanojoules.
    pub energy_nj: u64,
    pub lifetime_max_footprint: u64,
}

#[repr(C)]
struct Timebase {
    numer: u32,
    denom: u32,
}

unsafe extern "C" {
    fn mach_timebase_info(info: *mut Timebase) -> libc::c_int;
}

/// Nanoseconds per Mach absolute-time tick (the unit of the kernel's CPU times).
fn timebase() -> f64 {
    let mut info = Timebase { numer: 0, denom: 0 };
    // SAFETY: mach_timebase_info writes the struct it is given.
    unsafe { mach_timebase_info(&mut info) };
    if info.denom == 0 { 1.0 } else { info.numer as f64 / info.denom as f64 }
}

impl Usage {
    /// This process's counters now; `None` where the kernel does not have them.
    pub fn current() -> Option<Self> {
        // SAFETY: an all-zero RusageInfoV6 is valid; the kernel writes at most sizeof(rusage_info_v6)
        // bytes, which the struct (with `rest`) exceeds.
        let mut info: RusageInfoV6 = unsafe { std::mem::zeroed() };
        // SAFETY: takes nothing and cannot fail.
        let process = unsafe { libc::getpid() };
        let buffer = (&mut info as *mut RusageInfoV6).cast::<libc::rusage_info_t>();
        // SAFETY: the kernel writes a rusage_info_v6 into `info`, which is at least that large.
        let status = unsafe { libc::proc_pid_rusage(process, RUSAGE_INFO_V6, buffer) };
        if status != 0 {
            return None;
        }
        let ticks = timebase() * 1e-9;
        Some(Self {
            cpu: (info.user_time + info.system_time) as f64 * ticks,
            p_cpu: (info.user_ptime + info.system_ptime) as f64 * ticks,
            interrupt_wakeups: info.interrupt_wkups,
            idle_wakeups: info.pkg_idle_wkups,
            instructions: info.instructions,
            p_instructions: info.pinstructions,
            cycles: info.cycles,
            p_cycles: info.pcycles,
            energy_nj: info.energy_nj,
            lifetime_max_footprint: info.lifetime_max_phys_footprint,
        })
    }

    /// What happened between `earlier` and `self`.
    pub fn since(&self, earlier: &Usage) -> Usage {
        Usage {
            cpu: (self.cpu - earlier.cpu).max(0.0),
            p_cpu: (self.p_cpu - earlier.p_cpu).max(0.0),
            interrupt_wakeups: self.interrupt_wakeups.saturating_sub(earlier.interrupt_wakeups),
            idle_wakeups: self.idle_wakeups.saturating_sub(earlier.idle_wakeups),
            instructions: self.instructions.saturating_sub(earlier.instructions),
            p_instructions: self.p_instructions.saturating_sub(earlier.p_instructions),
            cycles: self.cycles.saturating_sub(earlier.cycles),
            p_cycles: self.p_cycles.saturating_sub(earlier.p_cycles),
            energy_nj: self.energy_nj.saturating_sub(earlier.energy_nj),
            lifetime_max_footprint: self.lifetime_max_footprint,
        }
    }

    pub fn wakeups(&self) -> u64 {
        self.interrupt_wakeups + self.idle_wakeups
    }

    pub fn to_value(self) -> Value {
        Value::Object(vec![
            ("cpu".into(), Value::Number(self.cpu)),
            ("p_cpu".into(), Value::Number(self.p_cpu)),
            ("interrupt_wakeups".into(), Value::Number(self.interrupt_wakeups as f64)),
            ("idle_wakeups".into(), Value::Number(self.idle_wakeups as f64)),
            ("instructions".into(), Value::Number(self.instructions as f64)),
            ("p_instructions".into(), Value::Number(self.p_instructions as f64)),
            ("cycles".into(), Value::Number(self.cycles as f64)),
            ("p_cycles".into(), Value::Number(self.p_cycles as f64)),
            ("energy_nj".into(), Value::Number(self.energy_nj as f64)),
            ("lifetime_max_footprint".into(), Value::Number(self.lifetime_max_footprint as f64)),
        ])
    }

    pub fn from_value(value: &Value) -> Option<Self> {
        let number = |key: &str| value.get(key).and_then(Value::as_f64);
        let count = |key: &str| number(key).map(|v| v as u64).unwrap_or(0);
        Some(Self {
            cpu: number("cpu")?,
            p_cpu: number("p_cpu").unwrap_or(0.0),
            interrupt_wakeups: count("interrupt_wakeups"),
            idle_wakeups: count("idle_wakeups"),
            instructions: count("instructions"),
            p_instructions: count("p_instructions"),
            cycles: count("cycles"),
            p_cycles: count("p_cycles"),
            energy_nj: count("energy_nj"),
            lifetime_max_footprint: count("lifetime_max_footprint"),
        })
    }
}

/// CPU seconds the calling thread has used (`CLOCK_THREAD_CPUTIME_ID`).
pub fn thread_cpu_seconds() -> f64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime writes the timespec it is given.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    time.tv_sec as f64 + time.tv_nsec as f64 * 1e-9
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kernel_counts_this_process() {
        let before = Usage::current().expect("proc_pid_rusage");
        let mut x = 0u64;
        for i in 0..20_000_000u64 {
            x = std::hint::black_box(x.wrapping_mul(31).wrapping_add(i));
        }
        let after = Usage::current().expect("proc_pid_rusage");
        let spent = after.since(&before);
        assert!(spent.instructions > 20_000_000, "{spent:?}");
        assert!(spent.cycles > 0 && spent.cpu > 0.0, "{spent:?}");
        // The CPU time the kernel reports here agrees with getrusage's.
        // SAFETY: a C struct of integers: all zeroes is a value of it
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        // SAFETY: `usage` is a live rusage to fill
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
        let seconds = |time: libc::timeval| time.tv_sec as f64 + time.tv_usec as f64 / 1e6;
        let getrusage = seconds(usage.ru_utime) + seconds(usage.ru_stime);
        assert!((after.cpu - getrusage).abs() < 0.05 + getrusage * 0.05, "{} vs {getrusage}", after.cpu);
        assert_eq!(Usage::from_value(&after.to_value()), Some(after));
    }
}
