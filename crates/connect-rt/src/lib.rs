//! Real-time scheduling for Connect's client threads (the test client's talker, network and
//! socket-reader threads; connect-core's socket-reader, network, uplink and playout threads), as
//! the node's media thread gets it (`connect-server` `media::clock`):
//!
//! - Windows: time-critical thread priority, and 1 ms timer resolution for the process
//!   ([`hires_process`]).
//! - Apple (macOS and iOS, `target_vendor = "apple"`): the Mach time-constraint policy. An ordinary
//!   macOS thread's 10 ms sleep wakes tens of ms late, so a talker would send its frames in bursts.
//! - Elsewhere (Linux CI hosts): the default scheduler.
//!
//! [`sleep_until`] waits for an absolute deadline, spinning the last few hundred microseconds, so a
//! loop on `d0 + k * period` never drifts.
//!
//! Moved unchanged from `connect-testclient` (merged PRs #19 and #30); [`realtime_thread`] now
//! reports whether the policy was applied.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Reports a refused policy on stderr once per process (every client thread asks for it).
#[cfg_attr(not(any(windows, target_vendor = "apple")), allow(dead_code))]
fn warn_once(msg: std::fmt::Arguments<'_>) {
    static WARNED: AtomicBool = AtomicBool::new(false);
    if !WARNED.swap(true, Ordering::Relaxed) {
        eprintln!("{msg}");
    }
}

/// Windows: 1 ms timer resolution for the process (once is enough; repeated calls are harmless).
/// Elsewhere a no-op.
#[cfg(windows)]
pub fn hires_process() {
    // SAFETY: plain Win32 call with a constant argument.
    unsafe {
        windows_sys::Win32::Media::timeBeginPeriod(1);
    }
}

/// Windows: 1 ms timer resolution for the process. Elsewhere a no-op.
#[cfg(not(windows))]
pub fn hires_process() {}

/// Real-time scheduling for the calling thread. Returns true when the policy was applied; false
/// on a platform without one (Linux) or when the OS refused it (the thread keeps going at default
/// scheduling, and the first refusal in the process says so on stderr).
#[cfg(windows)]
pub fn realtime_thread() -> bool {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
    };
    // SAFETY: the pseudo-handle of the calling thread is always valid.
    let ok = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
    if ok == 0 {
        warn_once(format_args!(
            "real-time thread: SetThreadPriority refused; default scheduling"
        ));
        return false;
    }
    true
}

/// Real-time scheduling for the calling thread: the Mach time-constraint policy (10 ms period, at
/// most 3 ms of CPU in it). Returns true when applied.
#[cfg(target_vendor = "apple")]
pub fn realtime_thread() -> bool {
    use mach2::thread_policy::{
        THREAD_TIME_CONSTRAINT_POLICY, THREAD_TIME_CONSTRAINT_POLICY_COUNT,
        thread_time_constraint_policy,
    };
    let mut tb = mach2::mach_time::mach_timebase_info { numer: 0, denom: 0 };
    // SAFETY: writes the timebase into `tb`, which outlives the call.
    let r = unsafe { mach2::mach_time::mach_timebase_info(&mut tb) };
    if r != 0 || tb.numer == 0 {
        warn_once(format_args!(
            "real-time thread: mach_timebase_info failed ({r}); default scheduling"
        ));
        return false;
    }
    // Nanoseconds to Mach absolute time units: 10 ms period, at most 3 ms of CPU in it.
    let abs = |ns: u64| (ns * u64::from(tb.denom) / u64::from(tb.numer)) as u32;
    let mut policy = thread_time_constraint_policy {
        period: abs(10_000_000),
        computation: abs(3_000_000),
        constraint: abs(10_000_000),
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
    if r != 0 {
        // As on Windows and in the node: keep going at default scheduling, say so.
        warn_once(format_args!(
            "real-time thread: time-constraint policy refused (kern_return {r}); default scheduling"
        ));
        return false;
    }
    true
}

/// No real-time policy on this platform (Linux CI hosts): default scheduling, returns false.
#[cfg(not(any(windows, target_vendor = "apple")))]
pub fn realtime_thread() -> bool {
    false
}

/// Apple: the Mach host clock now in nanoseconds, the clock of an IO cycle's
/// `AudioTimeStamp.mHostTime` (ConnectKit's `cc_host_ns` scales it by the timebase). Read as
/// `clock_gettime(CLOCK_UPTIME_RAW)`, which Apple defines as `mach_absolute_time()` after the
/// timebase conversion, and which Rust's `Instant` already uses there: `mach_absolute_time` itself
/// is a required-reason API (system boot time) the app's privacy manifest does not declare. None
/// when the clock cannot be read.
#[cfg(target_vendor = "apple")]
pub fn mach_host_ns() -> Option<u64> {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: writes the time into `ts`, which outlives the call.
    let r = unsafe { libc::clock_gettime(libc::CLOCK_UPTIME_RAW, &mut ts) };
    if r != 0 || ts.tv_sec < 0 || ts.tv_nsec < 0 {
        return None;
    }
    Some(ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64)
}

/// No Mach host clock off Apple platforms.
#[cfg(not(target_vendor = "apple"))]
pub fn mach_host_ns() -> Option<u64> {
    None
}

/// Sleeps until an absolute deadline, spinning the last `spin_us` microseconds. Returns at once
/// when the deadline has passed.
pub fn sleep_until(deadline: Instant, spin_us: u64) {
    let now = Instant::now();
    if deadline <= now {
        return;
    }
    let left = deadline - now;
    let spin = Duration::from_micros(spin_us);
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

    #[test]
    fn sleep_until_never_returns_early() {
        hires_process();
        for ms in [0u64, 1, 3, 7] {
            let deadline = Instant::now() + Duration::from_millis(ms);
            sleep_until(deadline, 500);
            let now = Instant::now();
            assert!(now >= deadline);
            assert!(now - deadline < Duration::from_secs(1), "overslept");
        }
        // A deadline in the past returns at once.
        let past = Instant::now();
        std::thread::sleep(Duration::from_millis(2));
        let t = Instant::now();
        sleep_until(past, 500);
        assert!(t.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn realtime_thread_reports_the_platform() {
        let applied = std::thread::spawn(realtime_thread).join().unwrap();
        // Windows grants time-critical priority to any thread; Linux has no policy here. Apple's
        // time-constraint policy may be refused on a loaded CI host, so it is not asserted.
        if cfg!(windows) {
            assert!(applied);
        }
        if cfg!(not(any(windows, target_vendor = "apple"))) {
            assert!(!applied);
        }
    }
}
