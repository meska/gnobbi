//! A received SVG is drawn in a child process of this same executable (desktop): a parser that loops or eats memory is killed,
//! never the app. The file goes down the child's stdin; stdout answers with width, height (u32 LE) and the straight RGBA pixels.
//! iOS and Android have no such child and show no SVG preview (`media_sdk::decode_svg`).
// shortcut: the child reads no file and no network because `svg_raster` never does, not because the system forbids it;
// add seccomp / sandbox_init / AppContainer if that is not enough.

use crate::media::MediaError;
use crate::svg_raster::{BUBBLE_SIDE, MAX_INPUT_BYTES, SvgError, VIEWER_SIDE, render_svg};
use std::{
    io::{self, Read, Write},
    path::PathBuf,
    process::{Command, ExitStatus, Stdio},
    sync::{OnceLock, mpsc},
    time::{Duration, Instant},
};

const ARG: &str = "--svg-raster";
const EXIT_INVALID: i32 = 2;
const EXIT_TOO_LARGE: i32 = 3;
/// The parent kills the child after this; an unoptimised build draws 10-30x slower.
pub const KILL_AFTER: Duration = Duration::from_secs(if cfg!(debug_assertions) { 90 } else { 5 });
/// Memory of the child: private writable mappings on Linux (the 192 MiB render stack included), committed memory on Windows.
#[cfg(any(target_os = "linux", windows))]
pub const MEMORY_LIMIT: usize = 768 << 20;
/// Peak resident memory of the child on macOS, which enforces no rlimit on `mmap`.
#[cfg(target_os = "macos")]
const PEAK_LIMIT: i64 = 512 << 20;

static PROGRAM: OnceLock<PathBuf> = OnceLock::new();

/// The executable that answers `--svg-raster`, when it is not the running one (tests).
pub fn set_program(path: PathBuf) {
    let _ = PROGRAM.set(path);
}

/// Call first in `main`: with `--svg-raster` this process draws one SVG for its parent and never returns.
pub fn run_if_requested() {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|a| a != ARG) {
        return;
    }
    let side = args.next().and_then(|a| a.into_string().ok()).unwrap_or_default();
    // Limits first, before a single byte of the file is read. No limit, no drawing.
    if !limit_self() {
        std::process::exit(EXIT_INVALID);
    }
    #[cfg(debug_assertions)]
    if side == "hog" {
        hog();
    }
    let side = side.parse().ok().filter(|s| [BUBBLE_SIDE, VIEWER_SIDE].contains(s));
    let code = match side {
        Some(side) => serve(io::stdin().lock(), side, io::stdout().lock()),
        None => EXIT_INVALID,
    };
    std::process::exit(code);
}

/// Test builds only: asks for 2 GiB, so a child that ends well has no memory limit.
#[cfg(debug_assertions)]
fn hog() -> ! {
    let mut held = Vec::new();
    for _ in 0..128 {
        held.push(vec![1u8; 16 << 20]);
        std::thread::sleep(Duration::from_millis(5));
    }
    std::process::exit(0);
}

fn serve(input: impl Read, side: u32, mut out: impl Write) -> i32 {
    let mut bytes = Vec::new();
    if input.take(MAX_INPUT_BYTES as u64 + 1).read_to_end(&mut bytes).is_err() {
        return EXIT_INVALID;
    }
    let image = match render_svg(&bytes, side) {
        Ok(image) => image,
        Err(SvgError::InputTooLarge) => return EXIT_TOO_LARGE,
        Err(_) => return EXIT_INVALID,
    };
    let written = out
        .write_all(&image.width().to_le_bytes())
        .and_then(|()| out.write_all(&image.height().to_le_bytes()))
        .and_then(|()| out.write_all(image.as_raw()))
        .and_then(|()| out.flush());
    if written.is_ok() { 0 } else { EXIT_INVALID }
}

/// The child's own limits: a life a little longer than the parent's patience (an orphan must not spin for ever) and a memory cap.
fn limit_self() -> bool {
    let end = Instant::now() + KILL_AFTER + Duration::from_secs(2);
    let watch = std::thread::Builder::new().spawn(move || {
        while Instant::now() < end {
            #[cfg(target_os = "macos")]
            {
                let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
                if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0 || usage.ru_maxrss > PEAK_LIMIT {
                    // `_exit`, not `abort`: no «quit unexpectedly» report for a hostile file
                    unsafe { libc::_exit(EXIT_INVALID) };
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        std::process::exit(EXIT_INVALID);
    });
    watch.is_ok() && limit_memory()
}

#[cfg(target_os = "linux")]
fn limit_memory() -> bool {
    let set = |what, max: usize| {
        let limit = libc::rlimit { rlim_cur: max as libc::rlim_t, rlim_max: max as libc::rlim_t };
        unsafe { libc::setrlimit(what, &limit) == 0 }
    };
    // no core dump of a child that died of the cap
    set(libc::RLIMIT_CORE, 0) && set(libc::RLIMIT_DATA, MEMORY_LIMIT)
}

#[cfg(windows)]
fn limit_memory() -> bool {
    use windows::Win32::System::{JobObjects, Threading::GetCurrentProcess};
    let mut info = JobObjects::JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JobObjects::JOB_OBJECT_LIMIT_PROCESS_MEMORY;
    info.ProcessMemoryLimit = MEMORY_LIMIT;
    // SAFETY: `info` is the structure that information class takes, with its own size; the job lives as long as the process.
    unsafe {
        let Ok(job) = JobObjects::CreateJobObjectW(None, windows::core::PCWSTR::null()) else { return false };
        JobObjects::SetInformationJobObject(job, JobObjects::JobObjectExtendedLimitInformation, std::ptr::from_ref(&info).cast(), size_of_val(&info) as u32).is_ok()
            && JobObjects::AssignProcessToJobObject(job, GetCurrentProcess()).is_ok()
    }
}

/// macOS is capped by the watching thread of `limit_self`; iOS and Android never start this child.
#[cfg(not(any(target_os = "linux", windows)))]
fn limit_memory() -> bool {
    true
}

/// Draws `bytes` in a child of this executable. Blocks for at most `KILL_AFTER`: call it from a blocking thread.
#[cfg(not(test))]
pub(crate) fn render(bytes: Vec<u8>, side: u32) -> Result<image::RgbaImage, MediaError> {
    let program = match PROGRAM.get() {
        Some(program) => program.clone(),
        None => std::env::current_exe().map_err(|_| MediaError::InvalidImage)?,
    };
    let mut command = Command::new(program);
    command.arg(ARG).arg(side.to_string()).env_clear();
    // what the loader needs to start the executable again: the AppImage's bundled libraries, Windows' own
    for keep in ["LD_LIBRARY_PATH", "SystemRoot"] {
        if let Some(value) = std::env::var_os(keep) {
            command.env(keep, value);
        }
    }
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // CREATE_NO_WINDOW
    render_in_child(command, side, bytes, KILL_AFTER)
}

/// The engine's own test binary does not answer `--svg-raster`: its tests run the child's code in place.
/// The real process is tested against the app binary (matrix-desktop/tests/svg_sandbox.rs).
#[cfg(test)]
pub(crate) fn render(bytes: Vec<u8>, side: u32) -> Result<image::RgbaImage, MediaError> {
    let mut out = Vec::new();
    match serve(bytes.as_slice(), side, &mut out) {
        0 => parse(&out, side).ok_or(MediaError::InvalidImage),
        EXIT_TOO_LARGE => Err(MediaError::TooLarge),
        _ => Err(MediaError::InvalidImage),
    }
}

/// Runs `command` as the drawing child: feeds it `bytes`, takes at most one `side`-sized picture back, kills it at `deadline`.
pub fn render_in_child(mut command: Command, side: u32, bytes: Vec<u8>, deadline: Duration) -> Result<image::RgbaImage, MediaError> {
    let end = Instant::now() + deadline;
    let failed = |why: &str| {
        tracing::warn!("svg helper: {why}");
        MediaError::InvalidImage
    };
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|_| failed("not started"))?;
    let (mut input, output) = (child.stdin.take(), child.stdout.take());
    let longest = 8 + u64::from(side) * u64::from(side) * 4;
    let (send, answer) = mpsc::channel();
    // Its own thread: a child that neither reads nor writes must not hold the caller past the deadline.
    let io = std::thread::Builder::new().spawn(move || {
        if let Some(mut input) = input.take() {
            let _ = input.write_all(&bytes); // a child that stops reading tells why with its exit code
        }
        let mut out = Vec::new();
        let read = output.map(|o| o.take(longest + 1).read_to_end(&mut out));
        let _ = send.send(matches!(read, Some(Ok(_))).then_some(out));
    });
    let out = io.ok().and_then(|_| answer.recv_timeout(deadline).ok()).flatten();
    let status: Option<ExitStatus> = loop {
        if let Ok(Some(status)) = child.try_wait() {
            break Some(status);
        }
        if out.is_none() || Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    match status {
        None => Err(failed("timeout")),
        Some(s) if s.code() == Some(EXIT_TOO_LARGE) => Err(MediaError::TooLarge),
        Some(s) if !s.success() => Err(failed(&s.to_string())),
        Some(_) => out.and_then(|out| parse(&out, side)).ok_or_else(|| failed("bad output")),
    }
}

/// The child's answer, believed only if both sides fit `side` and the length is exact.
fn parse(out: &[u8], side: u32) -> Option<image::RgbaImage> {
    let (head, pixels) = out.split_first_chunk::<8>()?;
    let [w, h] = [0, 4].map(|at| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]));
    let fits = (1..=side).contains(&w) && (1..=side).contains(&h) && pixels.len() as u64 == u64::from(w) * u64::from(h) * 4;
    fits.then(|| image::RgbaImage::from_raw(w, h, pixels.to_vec())).flatten()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str, deadline: Duration) -> Result<image::RgbaImage, MediaError> {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        render_in_child(command, 512, b"<svg/>".to_vec(), deadline)
    }

    /// Header for a `w` x `h` picture as `printf` escapes, then `pixels` zero bytes.
    fn picture(w: u32, h: u32, pixels: usize) -> String {
        let head: String = w.to_le_bytes().into_iter().chain(h.to_le_bytes()).map(|b| format!("\\{b:03o}")).collect();
        format!("cat >/dev/null; printf '{head}'; head -c {pixels} /dev/zero")
    }

    #[test]
    fn only_a_whole_picture_within_the_side_is_believed() {
        const LONG: Duration = Duration::from_secs(20);
        let ok = sh(&picture(2, 3, 24), LONG).unwrap();
        assert_eq!((ok.width(), ok.height()), (2, 3));
        for (what, script) in [
            ("truncated", picture(2, 3, 23)),
            ("too long", picture(2, 3, 25)),
            ("endless", "cat >/dev/null; cat /dev/zero".into()),
            ("too wide", picture(513, 1, 513 * 4)),
            ("no width", picture(0, 1, 0)),
            ("no header", "cat >/dev/null".into()),
            ("error exit", format!("{}; exit 2", picture(2, 3, 24))),
            ("signal", format!("{}; kill -9 $$", picture(2, 3, 24))),
            ("closes stdout and stays", format!("{}; exec >&-; exec sleep 60", picture(2, 3, 24))),
        ] {
            let deadline = if what.ends_with("stays") { Duration::from_secs(1) } else { LONG };
            assert!(matches!(sh(&script, deadline), Err(MediaError::InvalidImage)), "{what}");
        }
        assert!(matches!(sh("exit 3", LONG), Err(MediaError::TooLarge)));
    }

    #[test]
    fn a_child_that_hangs_is_killed_at_the_deadline() {
        let began = Instant::now();
        // never reads its input either
        assert!(matches!(sh("exec sleep 60", Duration::from_millis(300)), Err(MediaError::InvalidImage)));
        assert!(began.elapsed() < Duration::from_secs(10), "{:?}", began.elapsed());
    }
}
