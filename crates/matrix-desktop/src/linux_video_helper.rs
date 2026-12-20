//! Verification boundary for the optional video helper.
use crate::linux_video_protocol::VideoError;
use sha2::{Digest, Sha256};
use std::{fs::{File, OpenOptions}, io::{Read, Seek, SeekFrom, Write}, os::{fd::FromRawFd, unix::fs::{MetadataExt, OpenOptionsExt}}, path::Path};

pub struct Pin { pub len: u64, pub sha256: [u8; 32] }
pub struct VerifiedHelper { file: File }

/// The returned file is a sealed anonymous copy, never the original path.
pub fn verify_helper(path: &Path, pin: &Pin) -> Result<VerifiedHelper, VideoError> {
    fn verify(path: &Path, pin: &Pin) -> std::io::Result<VerifiedHelper> {
        if pin.len == 0 || pin.len > 128 * 1024 * 1024 { return Err(std::io::ErrorKind::InvalidData.into()); }
        let mut source = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(path)?;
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
pub fn packaged_probe() -> Result<(), VideoError> {
    let len = option_env!("GNOBBI_VIDEO_HELPER_LEN").and_then(|s| s.parse().ok()).ok_or(VideoError::Unavailable)?;
    let hex = option_env!("GNOBBI_VIDEO_HELPER_SHA256").ok_or(VideoError::Unavailable)?;
    if hex.len() != 64 || !hex.is_ascii() { return Err(VideoError::Unavailable); }
    let mut sha256 = [0; 32];
    for (i, byte) in sha256.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).map_err(|_| VideoError::Unavailable)?;
    }
    let path = std::fs::read_link("/proc/self/exe").map_err(|_| VideoError::Unavailable)?;
    let path = path.parent().ok_or(VideoError::Unavailable)?.join("gnobbi-video-gst");
    probe(&path, &Pin { len, sha256 }, std::time::Duration::from_secs(15))
}

/// One bounded handshake. Call off the UI thread; each call starts a new process.
pub fn probe(path: &Path, pin: &Pin, timeout: std::time::Duration) -> Result<(), VideoError> {
    use std::{os::{fd::AsRawFd, unix::process::CommandExt}, process::{Command, Stdio}, time::Instant};
    let helper = verify_helper(path, pin)?;
    let fd = helper.file.as_raw_fd();
    let mut command = Command::new("/proc/self/exe");
    command.env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    // SAFETY: this closure performs only async-signal-safe syscalls after fork.
    unsafe { command.pre_exec(move || {
        let limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        if libc::setrlimit(libc::RLIMIT_CORE, &limit) != 0 { return Err(std::io::Error::last_os_error()); }
        let argv = [c"gnobbi-video-gst".as_ptr() as *mut libc::c_char, std::ptr::null_mut()];
        let env: [*mut libc::c_char; 1] = [std::ptr::null_mut()];
        libc::execveat(fd, c"".as_ptr(), argv.as_ptr(), env.as_ptr(), libc::AT_EMPTY_PATH);
        Err(std::io::Error::last_os_error())
    }); }
    let mut child = command.spawn().map_err(|_| VideoError::Unavailable)?;
    let result = (|| {
        let mut stdin = child.stdin.take().ok_or(VideoError::BackendFault)?;
        stdin.write_all(&[1, 2, 0, 0, 0, 1, 0]).map_err(|_| VideoError::Unavailable)?;
        let stdout = child.stdout.take().ok_or(VideoError::BackendFault)?;
        let mut reader = DeadlineReader { stdout, deadline: Instant::now() + timeout, timed_out: false, eof: false, received: 0 };
        match crate::linux_video_protocol::read_response(&mut reader) {
            Ok(crate::linux_video_protocol::Response::Available) => Ok(()),
            Ok(crate::linux_video_protocol::Response::Error(VideoError::Unavailable)) => Err(VideoError::Unavailable),
            Err(_) if reader.timed_out => Err(VideoError::Timeout),
            Err(_) if reader.eof && reader.received == 0 => Err(VideoError::Unavailable),
            _ => Err(VideoError::BackendFault),
        }
    })();
    let _ = child.kill();
    let _ = child.wait();
    result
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
