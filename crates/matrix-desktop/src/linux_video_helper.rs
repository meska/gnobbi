//! Verification boundary for the optional video helper.
use crate::linux_video_protocol::VideoError;
use sha2::{Digest, Sha256};
use std::{fs::{File, OpenOptions}, io::{Read, Seek, SeekFrom, Write}, os::{fd::FromRawFd, unix::fs::{MetadataExt, OpenOptionsExt}}, path::Path};

#[derive(Clone, Debug)]
pub struct Pin { pub len: u64, pub sha256: [u8; 32] }
pub struct VerifiedHelper { file: File }

/// The returned file is a sealed anonymous copy, never the original path.
pub fn verify_helper(path: &Path, pin: &Pin) -> Result<VerifiedHelper, VideoError> {
    fn verify(path: &Path, pin: &Pin) -> std::io::Result<VerifiedHelper> {
        if pin.len == 0 || pin.len > 128 * 1024 * 1024 { return Err(std::io::ErrorKind::InvalidData.into()); }
        let mut source = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK).open(path)?;
        let meta = source.metadata()?;
        if !meta.is_file() || meta.mode() & 0o111 == 0 || meta.len() != pin.len {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        // SAFETY: name is NUL terminated; on success the fd is owned by File.
        let fd = unsafe { libc::memfd_create(c"gnobbi-video-gst".as_ptr(), libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING) };
        if fd < 0 { return Err(std::io::Error::last_os_error()); }
        let mut file = unsafe { File::from_raw_fd(fd) };
        let copied = std::io::copy(&mut Read::by_ref(&mut source).take(pin.len + 1), &mut file)?;
        if copied != pin.len { return Err(std::io::ErrorKind::InvalidData.into()); }
        let seals = libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL;
        if unsafe { libc::fcntl(fd, libc::F_ADD_SEALS, seals) } < 0 { return Err(std::io::Error::last_os_error()); }
        file.seek(SeekFrom::Start(0))?;
        let mut digest = Sha256::new();
        let mut buffer = [0; 65536];
        loop {
            let n = file.read(&mut buffer)?;
            if n == 0 { break; }
            digest.update(&buffer[..n]);
        }
        if digest.finalize().as_slice() != pin.sha256 { return Err(std::io::ErrorKind::InvalidData.into()); }
        file.flush()?;
        Ok(VerifiedHelper { file })
    }
    verify(path, pin).map_err(|_| VideoError::Unavailable)
}

/// The standalone build has no pin and therefore never looks for a helper.
fn packaged_location() -> Result<(std::path::PathBuf, Pin), VideoError> {
    let len = option_env!("GNOBBI_VIDEO_HELPER_LEN").and_then(|s| s.parse().ok()).ok_or(VideoError::Unavailable)?;
    let hex = option_env!("GNOBBI_VIDEO_HELPER_SHA256").ok_or(VideoError::Unavailable)?;
    if hex.len() != 64 || !hex.is_ascii() { return Err(VideoError::Unavailable); }
    let mut sha256 = [0; 32];
    for (i, byte) in sha256.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).map_err(|_| VideoError::Unavailable)?;
    }
    let path = std::fs::read_link("/proc/self/exe").map_err(|_| VideoError::Unavailable)?;
    let path = path.parent().ok_or(VideoError::Unavailable)?.join("gnobbi-video-gst");
    Ok((path, Pin { len, sha256 }))
}

/// Exit code of `gnobbi --self-check`: 0 the pair matches, 1 this build has no valid pin,
/// 2 the helper is missing, 3 the helper is not the pinned one (length, SHA-256, or not an executable file).
/// `None`: this host could not read the file, which says nothing about the package.
/// Reads files only: no display, no GStreamer, no memfd (a host may refuse it; `verify_helper` still guards the start).
pub fn self_check() -> Option<i32> {
    check(packaged_location())
}

fn check(location: Result<(std::path::PathBuf, Pin), VideoError>) -> Option<i32> {
    let Ok((path, pin)) = location else { return Some(1) };
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(e) => return (e.kind() == std::io::ErrorKind::NotFound).then_some(2),
    };
    if !meta.is_file() || meta.mode() & 0o111 == 0 || meta.len() != pin.len { return Some(3); }
    let bytes = std::fs::read(&path).ok()?;
    Some(if Sha256::digest(bytes).as_slice() == pin.sha256 { 0 } else { 3 })
}

pub fn packaged_probe() -> Result<(), VideoError> {
    let (path, pin) = packaged_location()?;
    probe(&path, &pin, std::time::Duration::from_secs(15))
}

/// Unavailable preserves the existing tile/system-player fallback for callers.
#[derive(Clone)]
pub enum Backend {
    Unavailable,
    Helper { path: std::path::PathBuf, pin: Pin, timeout: std::time::Duration },
}
impl Backend {
    /// Call on a worker only when video is first needed, not at app startup.
    pub fn packaged() -> Self {
        let Ok((path, pin)) = packaged_location() else {
            tracing::warn!("video: this package has no video player component");
            return Self::Unavailable;
        };
        let backend = Self::detect(path, pin, std::time::Duration::from_secs(15));
        if !backend.available() { tracing::warn!("video: the player component did not start (missing or GStreamer not usable)"); }
        backend
    }
    /// The packaged helper, probed once per run, on first use (a worker, never startup).
    pub fn shared() -> Self {
        static SHARED: std::sync::OnceLock<Backend> = std::sync::OnceLock::new();
        SHARED.get_or_init(Self::packaged).clone()
    }
    pub fn detect(path: std::path::PathBuf, pin: Pin, timeout: std::time::Duration) -> Self {
        if probe(&path, &pin, timeout).is_ok() { Self::Helper { path, pin, timeout } } else { Self::Unavailable }
    }
    pub fn available(&self) -> bool { matches!(self, Self::Helper { .. }) }
    /// A new explicit request gets a new process; a failed session never restarts itself.
    pub fn start(&self) -> Result<Session, VideoError> {
        match self {
            Self::Unavailable => Err(VideoError::Unavailable),
            Self::Helper { path, pin, timeout } => Session::start(path, pin, *timeout),
        }
    }
}

/// The first picture of a video, decoded from memory by the helper; `None` when it is missing or cannot decode this clip.
/// Blocking: the engine calls it on a worker thread. Nothing is written to disk.
pub fn poster(video: &[u8]) -> Option<matrix_engine::video_play::Frame> {
    poster_with(&Backend::shared(), video)
}

pub fn poster_with(backend: &Backend, video: &[u8]) -> Option<matrix_engine::video_play::Frame> {
    use crate::linux_video_protocol::{Request, Response};
    let mut session = backend.start().ok()?;
    session.send(Request::Poster(video)).ok()?;
    match session.receive().ok()?? {
        Response::Frame { width, height, rgba, .. } => Some(matrix_engine::video_play::Frame { width: width as usize, height: height as usize, rgba }),
        _ => None,
    }
}

/// One bounded handshake. Call off the UI thread; each call starts a new process.
pub fn probe(path: &Path, pin: &Pin, timeout: std::time::Duration) -> Result<(), VideoError> {
    Session::start(path, pin, timeout).map(drop)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionState { Waiting, Poster, Opening, Paused, Playing, Ended, Closed }

/// One process per request. All methods, including Drop, belong on a worker thread.
pub struct Session {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: Option<std::process::ChildStdout>,
    playback_responses: Option<std::sync::mpsc::Receiver<Result<crate::linux_video_protocol::Response, VideoError>>>,
    timeout: std::time::Duration,
    state: SessionState,
    seekable: bool,
    deadline: Option<std::time::Instant>,
}

impl Session {
    pub fn start(path: &Path, pin: &Pin, timeout: std::time::Duration) -> Result<Self, VideoError> {
        use std::{os::{fd::AsRawFd, unix::process::CommandExt}, process::{Command, Stdio}};
        let helper = verify_helper(path, pin)?;
        let fd = helper.file.as_raw_fd();
        // The one variable the child gets: where the user's sound server listens. Built before the fork.
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .and_then(|dir| std::ffi::CString::new([b"XDG_RUNTIME_DIR=".as_slice(), dir.as_encoded_bytes()].concat()).ok());
        let mut command = Command::new("/proc/self/exe");
        command.env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        // SAFETY: this closure performs only async-signal-safe syscalls after fork.
        unsafe { command.pre_exec(move || {
            let limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            if libc::setrlimit(libc::RLIMIT_CORE, &limit) != 0 { return Err(std::io::Error::last_os_error()); }
            // Mark rather than close: execveat and Rust's spawn error pipe still need their FDs.
            if libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, libc::CLOSE_RANGE_CLOEXEC) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            let argv = [c"gnobbi-video-gst".as_ptr() as *mut libc::c_char, std::ptr::null_mut()];
            let runtime = runtime.as_ref().map_or(std::ptr::null_mut(), |v| v.as_ptr() as *mut libc::c_char);
            let env = [runtime, std::ptr::null_mut()];
            libc::execveat(fd, c"".as_ptr(), argv.as_ptr(), env.as_ptr(), libc::AT_EMPTY_PATH);
            Err(std::io::Error::last_os_error())
        }); }
        let mut child = command.spawn().map_err(|_| VideoError::Unavailable)?;
        let stdin = child.stdin.take().ok_or(VideoError::BackendFault)?;
        let stdout = child.stdout.take().ok_or(VideoError::BackendFault)?;
        let mut session = Self { child, stdin, stdout: Some(stdout), playback_responses: None, timeout, state: SessionState::Waiting, seekable: false, deadline: None };
        let fd = session.stdin.as_raw_fd();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(VideoError::Unavailable);
        }
        let deadline = std::time::Instant::now() + timeout;
        session.write(crate::linux_video_protocol::Request::Hello, deadline).map_err(|e| if e == VideoError::BackendFault { VideoError::Unavailable } else { e })?;
        let stdout = session.stdout.take().ok_or(VideoError::BackendFault)?;
        let mut reader = DeadlineReader { stdout, deadline, timed_out: false, eof: false, received: 0 };
        let result = crate::linux_video_protocol::read_response(&mut reader);
        let error = if reader.timed_out { VideoError::Timeout } else if reader.eof && reader.received == 0 { VideoError::Unavailable } else { VideoError::BackendFault };
        session.stdout = Some(reader.stdout);
        match result {
            Ok(crate::linux_video_protocol::Response::Available) => Ok(session),
            Ok(crate::linux_video_protocol::Response::Error(VideoError::Unavailable)) => Err(VideoError::Unavailable),
            Err(VideoError::Unavailable) => Err(VideoError::Unavailable),
            _ => Err(error),
        }
    }

    pub fn state(&self) -> SessionState { self.state }

    fn write(&mut self, request: crate::linux_video_protocol::Request<'_>, deadline: std::time::Instant) -> Result<(), VideoError> {
        let mut writer = DeadlineWriter { stdin: &mut self.stdin, deadline };
        crate::linux_video_protocol::write_request(&mut writer, request)
    }

    pub fn send(&mut self, request: crate::linux_video_protocol::Request<'_>) -> Result<(), VideoError> {
        use crate::linux_video_protocol::Request;
        let next = match (self.state, request) {
            (SessionState::Waiting, Request::Poster(_)) => SessionState::Poster,
            (SessionState::Waiting, Request::Open(_) | Request::OpenPictures(_)) => SessionState::Opening,
            (SessionState::Paused | SessionState::Ended, Request::Play) => SessionState::Playing,
            (SessionState::Playing, Request::Pause) => SessionState::Paused,
            (SessionState::Ended, Request::Seek(_)) if self.seekable => SessionState::Paused,
            (SessionState::Paused | SessionState::Playing, Request::Seek(_)) if self.seekable => self.state,
            (SessionState::Paused | SessionState::Playing | SessionState::Ended, Request::Loop(_) | Request::Mute(_) | Request::Volume(_)) => self.state,
            (state, Request::Close) if state != SessionState::Closed => SessionState::Closed,
            _ => return Err(VideoError::BackendFault),
        };
        let now = std::time::Instant::now();
        let starts_deadline = matches!(request, Request::Open(_) | Request::OpenPictures(_) | Request::Poster(_) | Request::Play);
        let deadline = if starts_deadline { now + self.timeout } else { self.deadline.unwrap_or(now + self.timeout) };
        let write_deadline = if matches!(request, Request::Play | Request::Pause | Request::Seek(_) | Request::Loop(_) | Request::Mute(_) | Request::Volume(_) | Request::Close) {
            deadline.min(now + std::time::Duration::from_millis(100))
        } else { deadline };
        if let Err(err) = self.write(request, write_deadline) { self.close(); return Err(err); }
        self.state = next;
        if starts_deadline { self.deadline = Some(deadline); }
        if next == SessionState::Paused { self.deadline = None; }
        if next == SessionState::Closed { self.close(); }
        Ok(())
    }

    /// In pause, no-data returns None immediately rather than timing out.
    pub fn receive(&mut self) -> Result<Option<crate::linux_video_protocol::Response>, VideoError> {
        use std::os::fd::AsRawFd;
        if !matches!(self.state, SessionState::Poster | SessionState::Opening | SessionState::Paused | SessionState::Playing) { return Err(VideoError::BackendFault); }
        if self.state == SessionState::Paused {
            let fd = self.stdout.as_ref().ok_or(VideoError::BackendFault)?.as_raw_fd();
            let mut poll = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
            let n = unsafe { libc::poll(&mut poll, 1, 0) };
            if n == 0 { return Ok(None); }
            if n < 0 { self.close(); return Err(VideoError::BackendFault); }
        }
        let stdout = self.stdout.take().ok_or(VideoError::BackendFault)?;
        let deadline = self.deadline.unwrap_or_else(|| std::time::Instant::now() + self.timeout);
        let mut reader = DeadlineReader { stdout, deadline, timed_out: false, eof: false, received: 0 };
        let response = crate::linux_video_protocol::read_response(&mut reader);
        let timeout = reader.timed_out;
        self.stdout = Some(reader.stdout);
        let response = match response {
            Ok(response) => response,
            Err(_) => { self.close(); return Err(if timeout { VideoError::Timeout } else { VideoError::BackendFault }); }
        };
        self.accept_response(response)
    }

    /// Separate packet assembly keeps partial frames intact while commands are serviced.
    pub fn start_playback_reader(&mut self) -> Result<(), VideoError> {
        self.start_playback_reader_with(|work| std::thread::Builder::new().spawn(work))
    }

    fn start_playback_reader_with(&mut self, spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<std::thread::JoinHandle<()>>) -> Result<(), VideoError> {
        if self.playback_responses.is_some() { return Err(VideoError::BackendFault); }
        let mut stdout = self.stdout.take().ok_or(VideoError::BackendFault)?;
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        if spawn(Box::new(move || loop {
            let response = crate::linux_video_protocol::read_response(&mut stdout);
            let terminal = response.is_err();
            if tx.send(response).is_err() || terminal { break; }
        })).is_err() {
            self.close();
            return Err(VideoError::BackendFault);
        }
        self.playback_responses = Some(rx);
        Ok(())
    }

    pub fn receive_for(&mut self, timeout: std::time::Duration) -> Result<Option<crate::linux_video_protocol::Response>, VideoError> {
        use std::sync::mpsc::RecvTimeoutError;
        if !matches!(self.state, SessionState::Opening | SessionState::Paused | SessionState::Playing) { return Err(VideoError::BackendFault); }
        let remaining = self.deadline.map(|d| d.saturating_duration_since(std::time::Instant::now()));
        if remaining.is_some_and(|d| d.is_zero()) { self.close(); return Err(VideoError::Timeout); }
        let wait = remaining.map_or(timeout, |d| d.min(timeout));
        let result = self.playback_responses.as_ref().ok_or(VideoError::BackendFault)?.recv_timeout(wait);
        match result {
            Ok(Ok(response)) => self.accept_response(response),
            Ok(Err(err)) => { self.close(); Err(err) },
            Err(RecvTimeoutError::Disconnected) => { self.close(); Err(VideoError::BackendFault) },
            Err(RecvTimeoutError::Timeout) => {
                if self.deadline.is_some_and(|d| std::time::Instant::now() >= d) { self.close(); Err(VideoError::Timeout) } else { Ok(None) }
            }
        }
    }

    fn accept_response(&mut self, response: crate::linux_video_protocol::Response) -> Result<Option<crate::linux_video_protocol::Response>, VideoError> {
        use crate::linux_video_protocol::Response;
        match (&self.state, &response) {
            (SessionState::Opening | SessionState::Paused | SessionState::Playing, Response::Sound(_)) => {},
            (SessionState::Opening, Response::Ready(duration)) => { self.seekable = *duration != 0; self.state = SessionState::Paused; self.deadline = None; },
            (SessionState::Poster, Response::Frame { .. }) => self.close(),
            (SessionState::Paused, Response::Frame { .. }) => {},
            (SessionState::Playing, Response::Frame { .. }) => { self.deadline = Some(std::time::Instant::now() + self.timeout); },
            (SessionState::Playing | SessionState::Paused, Response::Ended) => { self.state = SessionState::Ended; self.deadline = None; },
            (_, Response::Error(err)) => { let err = *err; self.close(); return Err(err); }
            _ => { self.close(); return Err(VideoError::BackendFault); }
        }
        Ok(Some(response))
    }

    fn close(&mut self) {
        self.state = SessionState::Closed;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Drop for Session { fn drop(&mut self) { self.close(); } }

#[cfg(test)]
mod thread_failure_tests {
    use super::*;

    #[test]
    fn self_check_codes() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("gnobbi-video-gst");
        let pin = Pin { len: 6, sha256: Sha256::digest(b"helper").into() };
        let code = |pin: &Pin| check(Ok((path.clone(), pin.clone())));
        assert_eq!(check(Err(VideoError::Unavailable)), Some(1));
        assert_eq!(code(&pin), Some(2));
        std::fs::write(&path, b"helper").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(code(&pin), Some(0));
        assert_eq!(code(&Pin { len: 7, ..pin.clone() }), Some(3));
        std::fs::write(&path, b"helpeR").unwrap();
        assert_eq!(code(&pin), Some(3));
        std::fs::write(&path, b"helper").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(code(&pin), Some(3));
        let real = tmp.path().join("real");
        std::fs::rename(&path, &real).unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink(&real, &path).unwrap();
        assert_eq!(code(&pin), Some(3));
    }

    // The AppImage (and cargo itself) set LD_LIBRARY_PATH and friends: the helper must get none of it,
    // so it loads the system GStreamer. Only the sound server's address goes through.
    #[test]
    fn helper_child_inherits_only_the_runtime_dir() {
        // Without the variable there is nothing to see pass: run again with it, in a process of its own.
        if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
            let again = std::process::Command::new(std::env::current_exe().unwrap()).env("XDG_RUNTIME_DIR", "/run/user/0")
                .args(["--exact", "linux_video_helper::thread_failure_tests::helper_child_inherits_only_the_runtime_dir"])
                .output().unwrap();
            assert!(String::from_utf8_lossy(&again.stdout).contains("1 passed"), "{again:?}");
            return;
        }
        let path = Path::new("/usr/bin/cat");
        let bytes = std::fs::read(path).unwrap();
        let pin = Pin { len: bytes.len() as u64, sha256: Sha256::digest(&bytes).into() };
        let session = Session::start(path, &pin, std::time::Duration::from_secs(3)).unwrap();
        let expected = format!("XDG_RUNTIME_DIR={}\0", std::env::var("XDG_RUNTIME_DIR").unwrap());
        assert_eq!(std::fs::read(format!("/proc/{}/environ", session.child.id())).unwrap(), expected.into_bytes());
    }

    #[test]
    fn reader_spawn_failure_closes_and_reaps_child_without_retry() {
        let path = Path::new("/usr/bin/cat");
        let bytes = std::fs::read(path).unwrap();
        let pin = Pin { len: bytes.len() as u64, sha256: Sha256::digest(&bytes).into() };
        let mut session = Session::start(path, &pin, std::time::Duration::from_secs(3)).unwrap();
        let pid = session.child.id();
        let mut attempts = 0;
        let result = session.start_playback_reader_with(|_| {
            attempts += 1;
            Err(std::io::Error::other("injected thread failure"))
        });
        assert_eq!(result, Err(VideoError::BackendFault));
        assert_eq!(attempts, 1);
        assert_eq!(session.state(), SessionState::Closed);
        assert_eq!(unsafe { libc::kill(pid as i32, 0) }, -1);
        assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
        assert_eq!(session.send(crate::linux_video_protocol::Request::Play), Err(VideoError::BackendFault));
    }
}

struct DeadlineWriter<'a> { stdin: &'a mut std::process::ChildStdin, deadline: std::time::Instant }
impl Write for DeadlineWriter<'_> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        use std::{os::fd::AsRawFd, time::Instant};
        loop {
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() { return Err(std::io::ErrorKind::TimedOut.into()); }
            let millis = remaining.as_millis().saturating_add(1).min(i32::MAX as u128) as i32;
            let mut fd = libc::pollfd { fd: self.stdin.as_raw_fd(), events: libc::POLLOUT, revents: 0 };
            let ready = unsafe { libc::poll(&mut fd, 1, millis) };
            if ready == 0 { return Err(std::io::ErrorKind::TimedOut.into()); }
            if ready < 0 { let err = std::io::Error::last_os_error(); if err.kind() == std::io::ErrorKind::Interrupted { continue; } return Err(err); }
            match self.stdin.write(data) {
                Err(err) if matches!(err.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) => continue,
                result => return result,
            }
        }
    }
    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}

struct DeadlineReader {
    stdout: std::process::ChildStdout,
    deadline: std::time::Instant,
    timed_out: bool,
    eof: bool,
    received: usize,
}
impl Read for DeadlineReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use std::{os::fd::AsRawFd, time::Instant};
        loop {
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() { self.timed_out = true; return Err(std::io::ErrorKind::TimedOut.into()); }
            let millis = remaining.as_millis().saturating_add(1).min(i32::MAX as u128) as i32;
            let mut fd = libc::pollfd { fd: self.stdout.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            let ready = unsafe { libc::poll(&mut fd, 1, millis) };
            if ready == 0 { self.timed_out = true; return Err(std::io::ErrorKind::TimedOut.into()); }
            if ready < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::Interrupted { continue; }
                return Err(error);
            }
            let n = self.stdout.read(buf)?;
            if n == 0 { self.eof = true; }
            self.received += n;
            return Ok(n);
        }
    }
}
