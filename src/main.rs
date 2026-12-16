use std::process::ExitCode;

#[cfg(unix)]
#[allow(
    unsafe_code,
    reason = "restore default SIGPIPE so piped output exits quietly"
)]
fn reset_sigpipe() {
    const SIGPIPE: std::ffi::c_int = 13;
    const SIG_DFL: usize = 0;
    unsafe extern "C" {
        fn signal(sig: std::ffi::c_int, handler: usize) -> usize;
    }
    // SAFETY: Resetting SIGPIPE to SIG_DFL before any threads spawn restores standard Unix pipe exit.
    let _ = unsafe { signal(SIGPIPE, SIG_DFL) };
}

#[cfg(not(unix))]
fn reset_sigpipe() {}

fn main() -> ExitCode {
    reset_sigpipe();
    xpd::run()
}
