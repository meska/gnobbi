//! Regression: "failed printing to stderr: Broken pipe" must never end the app. Each case re-runs this test binary as a child
//! whose stderr pipe has no reader, and checks the exit code (a panic exits 101).
use std::io::Write as _;
use std::process::{Command, Stdio};

const CASE: &str = "CLOSED_STDERR_CASE";

/// Writer that always fails like a closed pipe.
struct BrokenWriter;
impl std::io::Write for BrokenWriter {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> { Err(std::io::ErrorKind::BrokenPipe.into()) }
    fn flush(&mut self) -> std::io::Result<()> { Err(std::io::ErrorKind::BrokenPipe.into()) }
}

fn tracing_to_broken_writer(internal_errors: bool) {
    let builder = if internal_errors { tracing_subscriber::fmt() } else { matrix_desktop::quiet_fmt() };
    let sub = builder.with_writer(|| BrokenWriter).finish();
    tracing::subscriber::with_default(sub, || tracing::info!("x"));
}

/// Child side: runs only when CASE is set; waits for the parent to close the read end of stderr.
#[test]
fn child() {
    let Ok(case) = std::env::var(CASE) else { return };
    std::io::stdin().read_line(&mut String::new()).unwrap();
    match case.as_str() {
        "qeprintln" => matrix_domain::qeprintln!("log line"),
        "tracing_quiet" => tracing_to_broken_writer(false),
        "tracing_default" => tracing_to_broken_writer(true), // control: the default does eprintln!
        "eprintln" => eprintln!("log line"), // control: the pre-fix behavior
        _ => unreachable!(),
    }
}

/// Parallel spawns leak each other's stderr read end (fork→exec window), so the EPIPE never comes: one child at a time.
static SPAWN: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn run(case: &str) -> Option<i32> {
    let _one_at_a_time = SPAWN.lock().unwrap_or_else(|e| e.into_inner());
    let mut c = Command::new(std::env::current_exe().unwrap())
        .args(["child", "--exact", "--nocapture", "--test-threads=1"])
        .env(CASE, case)
        .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped())
        .spawn().unwrap();
    drop(c.stderr.take()); // no reader left: the next stderr write gets EPIPE
    c.stdin.take().unwrap().write_all(b"go\n").unwrap();
    c.wait().unwrap().code()
}

#[test]
fn qeprintln_survives_closed_stderr() { assert_eq!(run("qeprintln"), Some(0)); }

#[test]
fn tracing_writer_failure_is_silent_with_log_internal_errors_off() { assert_eq!(run("tracing_quiet"), Some(0)); }

#[test]
fn controls_panic_so_the_harness_is_proven() {
    assert_eq!(run("eprintln"), Some(101));
    assert_eq!(run("tracing_default"), Some(101));
}
