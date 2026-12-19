//! Windows decodes video in a child process of this same executable. The system MP4 parser (`mfmp4srcsnk.dll`) can fault on
//! a malformed file, and a video arrives from anyone in the room without a gesture: the fault must kill the child, never the app.
//! The bytes go down the child's stdin and the pictures come back on its stdout, never through a file. A child that dies,
//! stays silent past a deadline or answers nonsense counts as «no codec»: `None` / `failed()`, the tile keeps its play button.

use crate::video_play::Frame;
use std::{
    io::{self, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    time::{Duration, Instant},
};

const ARG: &str = "--video-child";
/// Longest side accepted from the child: a corrupt size must not ask for gigabytes (4096² RGBA = 64 MB).
pub const MAX_SIDE: usize = 4096;
/// Time the child has to copy the clip, open it and decode the first picture (3.5 MB at 1080p: 0.14 s on a slow machine).
const OPEN_TIMEOUT: Duration = Duration::from_secs(15);

/// A picture or news from the child.
pub enum Msg {
    Ready(f64),
    Frame(f64, Frame),
    /// The clip is over (player) or there are no more posters (poster mode).
    Ended,
    /// Player: it cannot play. Poster: no picture at this time.
    Failed,
}

/// What the app asks of the player in the child.
pub enum Cmd {
    Play,
    Pause,
    Seek(f64),
    Looping(bool),
}

/// What the child is asked to do with the clip that follows.
pub enum Job {
    Play,
    /// Pictures at these times (seconds), one after the other.
    Posters(Vec<f64>),
}

fn bad(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_string())
}

fn get<const N: usize>(from: &mut impl Read) -> io::Result<[u8; N]> {
    let mut buf = [0; N];
    from.read_exact(&mut buf)?;
    Ok(buf)
}

fn seconds(from: &mut impl Read) -> io::Result<f64> {
    let at = f64::from_le_bytes(get(from)?);
    at.is_finite().then_some(at).ok_or_else(|| bad("not a time"))
}

impl Msg {
    pub fn write(&self, to: &mut impl Write) -> io::Result<()> {
        match self {
            Msg::Ready(duration) => {
                to.write_all(&[0])?;
                to.write_all(&duration.to_le_bytes())?;
            }
            Msg::Frame(at, f) => {
                to.write_all(&[1])?;
                to.write_all(&at.to_le_bytes())?;
                to.write_all(&(f.width as u32).to_le_bytes())?;
                to.write_all(&(f.height as u32).to_le_bytes())?;
                to.write_all(&f.rgba)?;
            }
            Msg::Ended => to.write_all(&[2])?,
            Msg::Failed => to.write_all(&[3])?,
        }
        to.flush()
    }

    /// Anything the child could not have meant is an error: the sizes are checked before the buffer is allocated.
    pub fn read(from: &mut impl Read) -> io::Result<Self> {
        Ok(match get::<1>(from)?[0] {
            0 => Msg::Ready(seconds(from)?),
            1 => {
                let at = seconds(from)?;
                let (w, h) = (u32::from_le_bytes(get(from)?) as usize, u32::from_le_bytes(get(from)?) as usize);
                if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
                    return Err(bad("picture size"));
                }
                let mut rgba = vec![0; w * h * 4];
                from.read_exact(&mut rgba)?;
                Msg::Frame(at, Frame { width: w, height: h, rgba })
            }
            2 => Msg::Ended,
            3 => Msg::Failed,
            _ => return Err(bad("unknown message")),
        })
    }
}

impl Cmd {
    fn write(&self, to: &mut impl Write) -> io::Result<()> {
        match self {
            Cmd::Play => to.write_all(&[0])?,
            Cmd::Pause => to.write_all(&[1])?,
            Cmd::Seek(at) => {
                to.write_all(&[2])?;
                to.write_all(&at.to_le_bytes())?;
            }
            Cmd::Looping(on) => to.write_all(&[3, u8::from(*on)])?,
        }
        to.flush()
    }

    pub fn read(from: &mut impl Read) -> io::Result<Self> {
        Ok(match get::<1>(from)?[0] {
            0 => Cmd::Play,
            1 => Cmd::Pause,
            2 => Cmd::Seek(seconds(from)?),
            3 => Cmd::Looping(get::<1>(from)?[0] != 0),
            _ => return Err(bad("unknown command")),
        })
    }
}

impl Job {
    fn write(&self, bytes: &[u8], to: &mut impl Write) -> io::Result<()> {
        let times = match self {
            Job::Play => &[][..],
            Job::Posters(times) => times,
        };
        to.write_all(&[u8::from(matches!(self, Job::Posters(_))), times.len() as u8])?;
        for t in times {
            to.write_all(&t.to_le_bytes())?;
        }
        to.write_all(&(bytes.len() as u64).to_le_bytes())?;
        to.write_all(bytes)?;
        to.flush()
    }

    /// The job and the clip.
    pub fn read(from: &mut impl Read) -> io::Result<(Self, Vec<u8>)> {
        let [posters, count] = get(from)?;
        let times = (0..count).map(|_| seconds(from)).collect::<io::Result<Vec<_>>>()?;
        let len = u64::from_le_bytes(get(from)?);
        let mut bytes = Vec::new();
        from.take(len).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != len {
            return Err(bad("short clip"));
        }
        Ok((if posters == 0 { Job::Play } else { Job::Posters(times) }, bytes))
    }
}

/// A running child: commands go in through a writer thread (a child that does not read never blocks the caller), messages
/// come out of a reader thread. Dropping it kills the child.
struct Host {
    child: Child,
    messages: Receiver<Msg>,
}

impl Host {
    /// The commands arrive through `inbox`, so a caller can hold the sending end before the child exists.
    fn spawn(mut command: Command, job: Job, bytes: Arc<[u8]>, inbox: Receiver<Cmd>) -> Option<Self> {
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let (mut stdin, stdout) = (child.stdin.take()?, child.stdout.take()?);
        let (outbox, messages) = mpsc::channel();
        std::thread::Builder::new().name("video-child-in".into()).spawn(move || {
            if job.write(&bytes, &mut stdin).is_err() {
                return;
            }
            drop(bytes);
            while let Ok(cmd) = inbox.recv() {
                if cmd.write(&mut stdin).is_err() {
                    return;
                }
            }
        }).ok()?;
        std::thread::Builder::new().name("video-child-out".into()).spawn(move || {
            let mut stdout = BufReader::with_capacity(1 << 16, stdout);
            while let Ok(msg) = Msg::read(&mut stdout) {
                if outbox.send(msg).is_err() {
                    return;
                }
            }
        }).ok()?;
        Some(Self { child, messages })
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// This executable again, in child mode (no console window on Windows).
fn this_exe() -> Option<Command> {
    let mut command = Command::new(std::env::current_exe().ok()?);
    command.arg(ARG);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // CREATE_NO_WINDOW
    Some(command)
}

/// The entry of every executable that plays or decodes video, called first thing in `main`: in child mode it serves the
/// parent and never returns. Elsewhere than Windows there is no child.
pub fn run_if_requested() {
    #[cfg(windows)]
    if std::env::args_os().nth(1).is_some_and(|a| a == ARG) {
        // A fault in the system parser ends the child at once, with no «has stopped working» window for the user.
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn SetErrorMode(mode: u32) -> u32;
        }
        unsafe { SetErrorMode(0x8003) }; // FAILCRITICALERRORS | NOGPFAULTERRORBOX | NOOPENFILEERRORBOX
        crate::mf::serve(io::stdin(), &mut io::BufWriter::new(io::stdout().lock()));
        std::process::exit(0);
    }
}

#[derive(Default)]
struct Shared {
    frame: Mutex<Option<Frame>>,
    position: AtomicU64,
    duration: AtomicU64,
    playing: AtomicBool,
    failed: AtomicBool,
    /// Set when the `Player` is dropped: the pump kills the child.
    stop: AtomicBool,
}

fn load(cell: &AtomicU64) -> f64 {
    f64::from_bits(cell.load(Ordering::Relaxed))
}

impl Shared {
    fn fail(&self) {
        self.failed.store(true, Ordering::Relaxed);
        self.playing.store(false, Ordering::Relaxed);
    }
}

/// Plays a clip from memory without sound, decoded by the child. Nothing here waits for the child: `duration()` is 0 until
/// it has the first picture and `failed()` tells it never will.
pub struct Player {
    commands: Sender<Cmd>,
    shared: Arc<Shared>,
    opened: Instant,
    deadline: Duration,
}

impl Player {
    /// Returns at once, whatever the child does; `None` only when no thread can be started.
    pub fn open(bytes: Arc<[u8]>) -> Option<Self> {
        Self::open_with(this_exe(), bytes, OPEN_TIMEOUT)
    }

    /// Even the start of the child happens off the caller's thread.
    fn open_with(command: Option<Command>, bytes: Arc<[u8]>, deadline: Duration) -> Option<Self> {
        let (shared, (commands, inbox)) = (Arc::new(Shared::default()), mpsc::channel());
        let state = shared.clone();
        std::thread::Builder::new().name("video-child-pump".into()).spawn(move || {
            match command.and_then(|c| Host::spawn(c, Job::Play, bytes, inbox)) {
                Some(host) => pump(host, &state, deadline),
                None => state.fail(),
            }
        }).ok()?;
        Some(Self { commands, shared, opened: Instant::now(), deadline })
    }

    pub fn set_looping(&self, on: bool) {
        let _ = self.commands.send(Cmd::Looping(on));
    }
    pub fn play(&self) {
        self.shared.playing.store(true, Ordering::Relaxed);
        let _ = self.commands.send(Cmd::Play);
    }
    pub fn pause(&self) {
        self.shared.playing.store(false, Ordering::Relaxed);
        let _ = self.commands.send(Cmd::Pause);
    }
    pub fn playing(&self) -> bool {
        self.shared.playing.load(Ordering::Relaxed)
    }
    /// The child said so, died, or has not shown a first picture in time (whatever it is stuck on).
    pub fn failed(&self) -> bool {
        self.shared.failed.load(Ordering::Relaxed) || (self.duration() == 0. && self.opened.elapsed() > self.deadline + Duration::from_secs(1))
    }
    pub fn duration(&self) -> f64 {
        load(&self.shared.duration)
    }
    pub fn position(&self) -> f64 {
        load(&self.shared.position)
    }
    pub fn seek(&self, to: f64) {
        let _ = self.commands.send(Cmd::Seek(to));
    }
    pub fn frame(&self) -> Option<Frame> {
        self.shared.frame.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

/// Moves what the child says into `Shared`; ends (and kills the child) when the player is gone, the child is silent past
/// `deadline` before its first picture, or it died.
fn pump(host: Host, shared: &Shared, deadline: Duration) {
    let (start, mut ready) = (Instant::now(), false);
    while !shared.stop.load(Ordering::Relaxed) {
        match host.messages.recv_timeout(Duration::from_millis(100)) {
            Ok(Msg::Ready(duration)) if duration > 0. => {
                shared.duration.store(duration.to_bits(), Ordering::Relaxed);
                ready = true;
            }
            Ok(Msg::Frame(at, frame)) if ready => {
                shared.position.store(at.to_bits(), Ordering::Relaxed);
                *shared.frame.lock().unwrap_or_else(|e| e.into_inner()) = Some(frame);
            }
            Ok(Msg::Ended) if ready => {
                shared.position.store(shared.duration.load(Ordering::Relaxed), Ordering::Relaxed);
                shared.playing.store(false, Ordering::Relaxed);
            }
            Err(RecvTimeoutError::Timeout) if ready || start.elapsed() < deadline => {}
            // Failed, a message out of turn, a silent child, a dead child.
            _ => return shared.fail(),
        }
    }
}

/// The poster candidates: the pictures of `file` at `times`, one at a time. Ends early when the child dies or stalls.
pub fn pictures(file: &[u8], times: &[f64]) -> Box<dyn Iterator<Item = Frame>> {
    match this_exe() {
        Some(command) => pictures_with(command, file, times, OPEN_TIMEOUT),
        None => Box::new(std::iter::empty()),
    }
}

fn pictures_with(command: Command, file: &[u8], times: &[f64], deadline: Duration) -> Box<dyn Iterator<Item = Frame>> {
    let Some(host) = Host::spawn(command, Job::Posters(times.to_vec()), file.into(), mpsc::channel().1) else {
        return Box::new(std::iter::empty());
    };
    Box::new(std::iter::from_fn(move || loop {
        match host.messages.recv_timeout(deadline).ok()? {
            Msg::Frame(_, frame) => return Some(frame),
            Msg::Failed => {} // nothing at this time, the next one
            _ => return None,
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shell that stands in for the child.
    fn shell(script: &str) -> Command {
        let mut c = if cfg!(windows) { Command::new("cmd") } else { Command::new("sh") };
        c.args([if cfg!(windows) { "/C" } else { "-c" }, script]);
        c
    }

    fn clip() -> Arc<[u8]> {
        Arc::from(&b"not a video"[..])
    }

    fn wait_failed(p: &Player) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if p.failed() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    #[test]
    fn a_child_that_dies_or_babbles_fails_the_player_and_ends_the_posters_and_the_caller_lives() {
        for script in ["exit 7", "echo garbage"] {
            let player = Player::open_with(Some(shell(script)), clip(), OPEN_TIMEOUT).expect("a thread starts");
            assert!(wait_failed(&player), "{script}: failed()");
            assert_eq!((player.duration(), player.playing()), (0., false), "{script}");
            // Commands to a dead child go nowhere and never block.
            player.play();
            player.seek(3.);
            player.set_looping(true);
            assert!(player.frame().is_none());
            assert_eq!(pictures_with(shell(script), b"x", &[0.1, 1.], OPEN_TIMEOUT).count(), 0, "{script}: no poster");
        }
        let none = Player::open_with(Some(Command::new("/no/such/child")), clip(), OPEN_TIMEOUT).expect("returns at once");
        assert!(wait_failed(&none), "no child to start: failed()");
        assert_eq!(pictures_with(Command::new("/no/such/child"), b"x", &[0.1], OPEN_TIMEOUT).count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_child_that_stays_silent_past_the_deadline_is_killed_and_fails() {
        let player = Player::open_with(Some(shell("exec sleep 30")), clip(), Duration::from_millis(300)).unwrap();
        assert!(wait_failed(&player));
        let start = Instant::now();
        assert_eq!(pictures_with(shell("exec sleep 30"), b"x", &[0.1], Duration::from_millis(300)).count(), 0);
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn messages_and_commands_survive_the_pipe_and_nonsense_is_refused() {
        let mut wire = Vec::new();
        Msg::Ready(2.5).write(&mut wire).unwrap();
        Msg::Frame(0.5, Frame { width: 2, height: 1, rgba: vec![1, 2, 3, 4, 5, 6, 7, 8] }).write(&mut wire).unwrap();
        let mut at = &wire[..];
        assert!(matches!(Msg::read(&mut at).unwrap(), Msg::Ready(d) if d == 2.5));
        let Msg::Frame(t, f) = Msg::read(&mut at).unwrap() else { panic!("frame") };
        assert_eq!((t, f.width, f.height, f.rgba.len()), (0.5, 2, 1, 8));

        let huge = [&[1u8][..], &0f64.to_le_bytes(), &(MAX_SIDE as u32 + 1).to_le_bytes(), &1u32.to_le_bytes()].concat();
        assert!(Msg::read(&mut &huge[..]).is_err(), "no allocation for an oversized picture");
        let cut = &wire[..wire.len() - 1];
        assert!(Msg::read(&mut { let mut c = cut; Msg::read(&mut c).unwrap(); c }).is_err(), "a cut picture");
        assert!(Msg::read(&mut &[9u8][..]).is_err());
        assert!(Msg::read(&mut &[&[0u8][..], &f64::NAN.to_le_bytes()].concat()[..]).is_err());

        let mut wire = Vec::new();
        for cmd in [Cmd::Play, Cmd::Seek(1.5), Cmd::Looping(true), Cmd::Pause] {
            cmd.write(&mut wire).unwrap();
        }
        let mut at = &wire[..];
        let got: Vec<_> = std::iter::from_fn(|| Cmd::read(&mut at).ok()).collect();
        assert!(matches!(got[..], [Cmd::Play, Cmd::Seek(s), Cmd::Looping(true), Cmd::Pause] if s == 1.5));

        let mut wire = Vec::new();
        Job::Posters(vec![0.1, 4.]).write(b"clip", &mut wire).unwrap();
        let (job, bytes) = Job::read(&mut &wire[..]).unwrap();
        assert!(matches!(job, Job::Posters(t) if t == [0.1, 4.]) && bytes == b"clip");
        assert!(Job::read(&mut &wire[..wire.len() - 1]).is_err(), "a clip cut short");
    }
}
