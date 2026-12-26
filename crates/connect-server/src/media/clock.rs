//! Timing and thread scheduling for the media path.
//!
//! - [`hires_process`]: Windows 1 ms timer resolution for the process.
//! - [`set_thread_role`]: per-thread scheduling. Linux: the media and `udp-rx` threads run
//!   `SCHED_FIFO`, which an unprivileged process may use up to its `RLIMIT_RTPRIO` (cloud nodes run
//!   the container with `--ulimit rtprio=60`; `CAP_SYS_NICE` also works), the media thread with
//!   a 1 µs timer slack; encode workers are set to `SCHED_OTHER` (not inherited). Windows: media and `udp-rx` at
//!   time-critical priority, encode workers one step below. macOS: the media and `udp-rx` threads
//!   run the Mach time-constraint policy (what Core Audio's I/O threads use; no privilege needed),
//!   encode workers the user-interactive QoS class; without it an ordinary macOS thread's sleeps are
//!   coalesced and a 10 ms sleep wakes 10 to 70 ms late. A media tick that runs past its 10 ms
//!   constraint can get the thread demoted to ordinary scheduling: watch `Stats.overruns`.
//!   When the OS refuses, the thread keeps
//!   its default scheduling and one warning is logged; [`rt_state`] reports which applies.
//! - [`Sleeper`]: sleeps to an absolute deadline and spins only the margin the OS has recently
//!   been late by (bounded), instead of a fixed 300 µs every tick.

use std::sync::Once;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

/// What a thread does, which decides its scheduling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// A show's media thread: ticks every 10 ms.
    Media,
    /// The shared socket reader: feeds every media thread.
    UdpRx,
    /// A worker of the shared encode pool.
    Encode,
}

/// Real-time scheduling for the media and `udp-rx` threads, as far as this process knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RtState {
    /// No media thread has asked yet.
    Unknown,
    /// Granted (Linux `SCHED_FIFO`, Windows time-critical, macOS time-constraint).
    Realtime,
    /// Refused by the OS: default scheduling (logged once).
    Default,
}

static RT: AtomicU8 = AtomicU8::new(0);

/// Whether the media threads got real-time scheduling (reports, `/internal/stats`).
pub fn rt_state() -> RtState {
    match RT.load(Ordering::Relaxed) {
        1 => RtState::Realtime,
        2 => RtState::Default,
        _ => RtState::Unknown,
    }
}

impl RtState {
    pub fn as_str(self) -> &'static str {
        match self {
            RtState::Unknown => "unknown",
            RtState::Realtime => "realtime",
            RtState::Default => "default",
        }
    }
}

fn record(ok: bool, role: Role, why: &dyn std::fmt::Display) {
    static GRANTED: Once = Once::new();
    static REFUSED: Once = Once::new();
    if ok {
        // A refusal seen first stays the reported state: some thread runs without real time.
        let _ = RT.compare_exchange(0, 1, Ordering::Relaxed, Ordering::Relaxed);
        GRANTED.call_once(|| tracing::info!(?role, "real-time scheduling granted: {why}"));
    } else {
        RT.store(2, Ordering::Relaxed);
        REFUSED.call_once(|| {
            tracing::warn!(
                ?role,
                "real-time scheduling refused ({why}); media threads run at default priority. \
                 Linux: raise RLIMIT_RTPRIO (docker --ulimit rtprio=60; infra/node/README.md)"
            )
        });
    }
}

#[cfg(windows)]
pub fn hires_process() {
    // SAFETY: plain Win32 call with a constant argument.
    unsafe {
        windows_sys::Win32::Media::timeBeginPeriod(1);
    }
}
#[cfg(not(windows))]
pub fn hires_process() {}

/// Linux `SCHED_FIFO` priorities: the socket reader just above the media threads, so a tick never
/// starts while a datagram that arrived before it is still in the kernel.
#[cfg(target_os = "linux")]
const FIFO_MEDIA: i32 = 50;
#[cfg(target_os = "linux")]
const FIFO_UDP_RX: i32 = 51;
/// Media thread timer slack, nanoseconds (default 50 µs).
#[cfg(target_os = "linux")]
const TIMER_SLACK_NS: libc::c_ulong = 1_000;

/// Sets the calling thread's scheduling for `role`. Never fails: see the module docs.
#[cfg(target_os = "linux")]
pub fn set_thread_role(role: Role) {
    let prio = match role {
        Role::Media => FIFO_MEDIA,
        Role::UdpRx => FIFO_UDP_RX,
        Role::Encode => {
            // A thread inherits its creator's policy, and the pool starts lazily on a media
            // thread's first tick: set SCHED_OTHER explicitly, so encodes never hold a core away
            // from the tokio control threads.
            let param = libc::sched_param { sched_priority: 0 };
            // SAFETY: pid 0 is the calling thread; `param` outlives the call.
            let r = unsafe { libc::sched_setscheduler(0, libc::SCHED_OTHER, &param) };
            if r != 0 {
                tracing::warn!(
                    "encode worker SCHED_OTHER: {}",
                    std::io::Error::last_os_error()
                );
            }
            return;
        }
    };
    if role == Role::Media {
        // SAFETY: prctl with an integer argument; affects only the calling thread.
        let r = unsafe { libc::prctl(libc::PR_SET_TIMERSLACK, TIMER_SLACK_NS, 0, 0, 0) };
        if r != 0 {
            tracing::debug!("PR_SET_TIMERSLACK: {}", std::io::Error::last_os_error());
        }
    }
    let param = libc::sched_param {
        sched_priority: prio,
    };
    // SAFETY: pid 0 is the calling thread; `param` outlives the call.
    let r = unsafe { libc::sched_setscheduler(0, libc::SCHED_FIFO, &param) };
    if r == 0 {
        record(true, role, &format_args!("SCHED_FIFO {prio}"));
    } else {
        record(
            false,
            role,
            &format_args!("SCHED_FIFO: {}", std::io::Error::last_os_error()),
        );
    }
}

#[cfg(windows)]
pub fn set_thread_role(role: Role) {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST, THREAD_PRIORITY_TIME_CRITICAL,
    };
    let prio = match role {
        Role::Media | Role::UdpRx => THREAD_PRIORITY_TIME_CRITICAL,
        // One step below the media threads: encodes never preempt a tick or the socket reader.
        Role::Encode => THREAD_PRIORITY_HIGHEST,
    };
    // SAFETY: the pseudo-handle of the calling thread is always valid.
    let ok = unsafe { SetThreadPriority(GetCurrentThread(), prio) } != 0;
    if role != Role::Encode {
        record(ok, role, &"THREAD_PRIORITY_TIME_CRITICAL");
    }
}

/// macOS time-constraint policy: a 10 ms period (the tick), at most 3 ms of CPU per period,
/// finished within the period. `udp-rx` gets the same policy; it is not periodic (it wakes per
/// datagram), so its 10 ms period is nominal.
#[cfg(target_os = "macos")]
const TC_PERIOD_NS: u64 = 10_000_000;
#[cfg(target_os = "macos")]
const TC_COMPUTATION_NS: u64 = 3_000_000;

#[cfg(target_os = "macos")]
pub fn set_thread_role(role: Role) {
    use mach2::thread_policy::{
        THREAD_TIME_CONSTRAINT_POLICY, THREAD_TIME_CONSTRAINT_POLICY_COUNT,
        thread_time_constraint_policy,
    };
    if role == Role::Encode {
        // Below the media threads (they keep the tick), above ordinary work.
        // SAFETY: affects only the calling thread; a constant QoS class.
        let r = unsafe {
            libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0)
        };
        if r != 0 {
            tracing::debug!("encode worker QoS: error {r}");
        }
        return;
    }
    let mut tb = mach2::mach_time::mach_timebase_info { numer: 0, denom: 0 };
    // SAFETY: writes the timebase into `tb`, which outlives the call.
    let r = unsafe { mach2::mach_time::mach_timebase_info(&mut tb) };
    if r != 0 || tb.numer == 0 {
        record(false, role, &format_args!("mach_timebase_info: {r}"));
        return;
    }
    // Nanoseconds to Mach absolute time units.
    let abs = |ns: u64| (ns * u64::from(tb.denom) / u64::from(tb.numer)) as u32;
    let mut policy = thread_time_constraint_policy {
        period: abs(TC_PERIOD_NS),
        computation: abs(TC_COMPUTATION_NS),
        constraint: abs(TC_PERIOD_NS),
        preemptible: 1,
    };
    // SAFETY: the calling thread's own port (`pthread_mach_thread_np` adds no reference) and a
    // policy struct of the size the flavor's count names, alive for the call.
    let r = unsafe {
        mach2::thread_policy::thread_policy_set(
            libc::pthread_mach_thread_np(libc::pthread_self()),
            THREAD_TIME_CONSTRAINT_POLICY,
            (&raw mut policy).cast(),
            THREAD_TIME_CONSTRAINT_POLICY_COUNT,
        )
    };
    if r == 0 {
        record(true, role, &"Mach time-constraint policy");
    } else {
        record(
            false,
            role,
            &format_args!("Mach time-constraint policy: kern_return {r}"),
        );
    }
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
pub fn set_thread_role(_role: Role) {}

/// Encode workers: one per core. A media thread hands its encodes to the pool and blocks until
/// they are done (`ThreadPool::install`), so it needs no core of its own while they run; with one
/// worker fewer than cores, a 2-vCPU node encoded on one core and left the other idle.
pub fn encode_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Least spin margin.
pub const SPIN_MIN: Duration = Duration::from_micros(20);
/// Most spin margin (the fixed margin before the adaptive one).
pub const SPIN_MAX: Duration = Duration::from_micros(300);
/// Added to the worst recent wake lateness.
pub const SPIN_PAD: Duration = Duration::from_micros(20);
/// A margin above what is needed shrinks by 1/DECAY of the difference per sleep (about 1.3 s
/// to forget a spike at one sleep per 10 ms tick); a larger need is adopted at once.
const DECAY: u32 = 128;

/// Sleeps until absolute deadlines: the OS sleep wakes `margin` early and the rest is spun.
/// `margin` follows the wake lateness the OS has shown recently: a decaying maximum plus
/// [`SPIN_PAD`], within [`SPIN_MIN`]..=[`SPIN_MAX`].
#[derive(Debug)]
pub struct Sleeper {
    margin: Duration,
}

impl Default for Sleeper {
    fn default() -> Self {
        Sleeper { margin: SPIN_MAX }
    }
}

impl Sleeper {
    /// The current spin margin.
    pub fn margin(&self) -> Duration {
        self.margin
    }

    /// Returns at or after `deadline` (never before).
    pub fn sleep_until(&mut self, deadline: Instant) {
        let now = Instant::now();
        if deadline <= now {
            return;
        }
        if deadline - now > self.margin {
            let wake = deadline - self.margin;
            std::thread::sleep(wake - now);
            self.learn(Instant::now().saturating_duration_since(wake));
        }
        while Instant::now() < deadline {
            std::hint::spin_loop();
        }
    }

    /// Takes one observed wake lateness into the margin.
    pub fn learn(&mut self, late: Duration) {
        let need = (late + SPIN_PAD).clamp(SPIN_MIN, SPIN_MAX);
        if need >= self.margin {
            self.margin = need;
        } else {
            self.margin -= (self.margin - need) / DECAY;
        }
    }
}

/// Sleeps until `deadline`, spinning a fixed `spin` (the test client and the before/after
/// measurement).
pub fn sleep_until_fixed(deadline: Instant, spin: Duration) {
    let now = Instant::now();
    if deadline <= now {
        return;
    }
    let left = deadline - now;
    if left > spin {
        std::thread::sleep(left - spin);
    }
    while Instant::now() < deadline {
        std::hint::spin_loop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Median wake lateness a media tick must stay under: 1 ms, on real hardware.
    const TICK_P50_BOUND_US: u64 = 1_000;
    /// The same on a macOS virtual machine (GitHub's macos-latest runners): 5 ms.
    ///
    /// Ruling (2026-12-26): macOS real-time performance is measured on real Apple Silicon, not on
    /// CI VMs (owner rule). On a macOS VM a time-constraint thread's sleep wakes 1 to 3 ms late at
    /// the median (macos-latest, December 2026, 8 failed runs: p50 1007 to 3033 us, p90 up to
    /// 4.2 ms, max up to 5.9 ms), with the policy granted; the Linux and Windows runner VMs stay
    /// under 1 ms with the same code. Spinning that margin away would burn about 30% of a core
    /// per show, so the product's [`Sleeper`] (spin at most [`SPIN_MAX`]) stays as it is and the
    /// guest's timer is treated as the noise. On a VM the "real-time scheduling granted" assert is
    /// what catches a lost time-constraint policy (refused by the OS, or never asked for); the 5 ms
    /// bound only catches a policy that is granted but does nothing, as without it a 10 ms sleep
    /// wakes 10 to 70 ms late (module docs). Real Apple Silicon keeps the 1 ms bound.
    const TICK_P50_BOUND_US_MACOS_VM: u64 = 5_000;

    /// Whether this Mac is a virtual machine (`sysctl kern.hv_vmm_present`, 1 in a guest; the key
    /// is missing on older macOS, which counts as real hardware).
    #[cfg(target_os = "macos")]
    fn macos_vm() -> bool {
        let mut present: libc::c_int = 0;
        let mut len = std::mem::size_of::<libc::c_int>();
        // SAFETY: a NUL-terminated name, an int-sized output buffer with its length, no new value.
        let r = unsafe {
            libc::sysctlbyname(
                c"kern.hv_vmm_present".as_ptr(),
                (&raw mut present).cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        r == 0 && present == 1
    }
    #[cfg(not(target_os = "macos"))]
    fn macos_vm() -> bool {
        false
    }

    /// A media thread holds its 10 ms tick. macOS refuses nothing here (the time-constraint policy
    /// needs no privilege), so real time must be granted there and on Windows; without it a macOS
    /// thread's 10 ms sleep wakes 10 to 70 ms late, which starved every listener in the e2e gates.
    /// Linux CI has no `RLIMIT_RTPRIO`; its default scheduler keeps the tick on its own. The median
    /// is checked, not the tail: shared CI hosts stall even a real-time thread now and then. A
    /// macOS VM gets the looser [`TICK_P50_BOUND_US_MACOS_VM`] (ruling there); the measurement is
    /// printed either way.
    #[test]
    fn media_role_holds_the_tick() {
        hires_process();
        let late_us = std::thread::spawn(|| {
            set_thread_role(Role::Media);
            if cfg!(any(windows, target_os = "macos")) {
                assert_eq!(
                    rt_state(),
                    RtState::Realtime,
                    "real-time scheduling granted"
                );
            }
            let tick = Duration::from_millis(10);
            let mut sleeper = Sleeper::default();
            let mut next = Instant::now() + tick;
            let mut late_us: Vec<u64> = (0..200)
                .map(|_| {
                    sleeper.sleep_until(next);
                    let late = Instant::now().saturating_duration_since(next);
                    next += tick;
                    late.as_micros() as u64
                })
                .collect();
            late_us.sort_unstable();
            late_us
        })
        .join()
        .unwrap();
        let p50 = late_us[late_us.len() / 2];
        let vm = macos_vm();
        let bound = if vm {
            TICK_P50_BOUND_US_MACOS_VM
        } else {
            TICK_P50_BOUND_US
        };
        let report = format!(
            "tick wakes {p50} us late at the median (p90 {} us, max {} us); bound {bound} us{}",
            late_us[late_us.len() * 9 / 10],
            late_us[late_us.len() - 1],
            if vm { " (macOS VM)" } else { "" }
        );
        println!("{report}");
        assert!(p50 < bound, "{report}");
    }

    #[test]
    fn sleeper_is_never_early() {
        let mut s = Sleeper::default();
        for _ in 0..20 {
            let d = Instant::now() + Duration::from_millis(2);
            s.sleep_until(d);
            assert!(Instant::now() >= d);
        }
        assert!((SPIN_MIN..=SPIN_MAX).contains(&s.margin()));
    }

    #[test]
    fn margin_jumps_up_and_decays_down() {
        let mut s = Sleeper::default();
        assert_eq!(s.margin(), SPIN_MAX);
        // Steady 30 µs lateness: the margin settles at 30 + pad.
        for _ in 0..5_000 {
            s.learn(Duration::from_micros(30));
        }
        let settled = s.margin();
        assert!(
            settled >= Duration::from_micros(50) && settled <= Duration::from_micros(52),
            "{settled:?}"
        );
        // One 200 µs wake: adopted at once.
        s.learn(Duration::from_micros(200));
        assert_eq!(s.margin(), Duration::from_micros(220));
        // Never above the cap, never below the floor.
        s.learn(Duration::from_millis(5));
        assert_eq!(s.margin(), SPIN_MAX);
        for _ in 0..10_000 {
            s.learn(Duration::ZERO);
        }
        assert!(s.margin() >= SPIN_MIN && s.margin() <= SPIN_MIN + Duration::from_micros(2));
    }

    /// Before/after spin cost, as the media loop sleeps: wait until 2 ms before each 10 ms
    /// deadline, then the precise sleep. Prints the spin CPU share of one core and the wake error.
    /// `cargo test -p connect-server --release --lib spin_cost -- --ignored --nocapture`
    /// (`CONNECT_SPIN_RT=1` first asks for the media thread's real-time scheduling).
    #[test]
    #[ignore]
    fn spin_cost_report() {
        if std::env::var("CONNECT_SPIN_RT").is_ok_and(|v| v == "1") {
            set_thread_role(Role::Media);
            println!("rt: {}", rt_state().as_str());
        }
        hires_process();
        let ticks: u32 = std::env::var("CONNECT_SPIN_TICKS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1_000);
        let tick = Duration::from_millis(10);
        let guard = Duration::from_millis(2);
        for adaptive in [false, true] {
            let mut sleeper = Sleeper::default();
            let mut errs = Vec::with_capacity(ticks as usize);
            let mut margins = Duration::ZERO;
            let cpu0 = cpu_time::ThreadTime::now();
            let t0 = Instant::now();
            let mut next = t0 + tick;
            for _ in 0..ticks {
                std::thread::sleep(next.saturating_duration_since(Instant::now() + guard));
                if adaptive {
                    sleeper.sleep_until(next);
                    margins += sleeper.margin();
                } else {
                    sleep_until_fixed(next, SPIN_MAX);
                }
                errs.push(Instant::now().saturating_duration_since(next));
                next += tick;
            }
            let wall = t0.elapsed();
            let cpu = cpu0.elapsed();
            errs.sort();
            let pct = |p: f64| errs[((errs.len() - 1) as f64 * p) as usize];
            let late = errs
                .iter()
                .filter(|e| **e > Duration::from_micros(100))
                .count();
            println!(
                "{:>8}: cpu {:.2}% of a core, wake error p50 {:?} p99 {:?} max {:?}, >100us late {}/{}{}",
                if adaptive { "adaptive" } else { "fixed" },
                cpu.as_secs_f64() / wall.as_secs_f64() * 100.0,
                pct(0.5),
                pct(0.99),
                errs[errs.len() - 1],
                late,
                ticks,
                if adaptive {
                    format!(
                        ", mean margin {:?}, final {:?}",
                        margins / ticks,
                        sleeper.margin()
                    )
                } else {
                    String::new()
                }
            );
        }
    }
}
