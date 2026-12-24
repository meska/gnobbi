//! Local error log: warn/error `tracing` events and panics go, privacy-filtered BEFORE they touch the disk, into a
//! two-file ring buffer in the app data dir (0600 on Unix). Nothing is sent anywhere: the user attaches the text
//! through «Send feedback». No UI toolkit, no new dependency (tracing-subscriber, chrono and build_info are already here).
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, TryLockError};
use tracing_subscriber::{Layer, Registry, filter::LevelFilter};

const CUR: &str = "error-log.0.txt";
const PREV: &str = "error-log.1.txt";
/// Per file: the two files together stay under 768 KiB (the task's 512 KiB–1 MiB window).
const FILE_CAP: u64 = 384 * 1024;
/// One event: a few dozen lines at most.
const MAX_LINES: usize = 40;
const MAX_EVENT_BYTES: usize = 4000;

/// Field names whose value is user content or a secret; matched after a non-alphanumeric char (`display_name`, `access_token`, `room_key`).
const KEYS: &[&str] = &[
    "body", "formatted_body", "text", "content", "caption", "filename", "description", "title", "topic", "name", "displayname", "query", "term",
    "password", "passphrase", "token", "secret", "key", "authorization", "recovery",
];

/// End (exclusive) of the quoted string opening at `at`; `esc` backslashes precede its quotes (0 plain, 1+ inside an
/// already escaped string). The end of `s` when it never closes.
fn quoted_end(s: &str, at: usize, esc: usize) -> usize {
    let b = s.as_bytes();
    let mut run = 0;
    for i in at + 1..b.len() {
        if b[i] == b[at] && (if esc == 0 { run % 2 == 0 } else { run == esc }) {
            return i + 1;
        }
        run = if b[i] == b'\\' { run + 1 } else { 0 };
    }
    s.len()
}

/// End of the bracketed value opening at `at`, brackets inside strings ignored; the end of the line when it never closes.
fn balanced_end(s: &str, at: usize) -> usize {
    let (mut depth, mut i) = (0usize, at);
    while i < s.len() {
        match s.as_bytes()[i] {
            b'"' | b'\'' => {
                i = quoted_end(s, i, 0);
                continue;
            }
            b'{' | b'[' | b'(' => depth += 1,
            b'}' | b']' | b')' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    at + s[at..].find('\n').unwrap_or(s.len() - at)
}

/// End of a bare value: the next ` ident=` field or the end of the line (names and messages have spaces and commas).
fn bare_end(s: &str, start: usize) -> usize {
    let line = &s[start..start + s[start..].find('\n').unwrap_or(s.len() - start)];
    let field = |i: usize| {
        let rest = &line[i + 1..];
        let n = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.')).unwrap_or(rest.len());
        n > 0 && rest[n..].starts_with('=')
    };
    start + line.match_indices(' ').map(|(i, _)| i).find(|&i| field(i)).unwrap_or(line.len())
}

/// Value of the sensitive field whose key starts at `key`, from `start`: a quoted string, a `{..}`/`[..]`/`Some(..)`
/// block, a URL parameter or a bare run.
fn value_end(s: &str, key: usize, start: usize) -> usize {
    let rest = &s[start..];
    let esc = rest.len() - rest.trim_start_matches('\\').len();
    match rest[esc..].chars().next() {
        Some('"' | '\'') => quoted_end(s, start + esc, esc),
        Some('{' | '[') => balanced_end(s, start),
        _ if rest.starts_with("Some(") => balanced_end(s, start + 4),
        // Inside a URL a value cannot hold spaces.
        _ if s[..key].rsplit(char::is_whitespace).next().is_some_and(|w| w.contains("://")) => {
            start + rest.find(|c: char| c.is_whitespace() || c == '&').unwrap_or(rest.len())
        }
        _ => bare_end(s, start),
    }
}

fn redact_keys(s: &str) -> String {
    let lower = s.to_ascii_lowercase(); // same byte offsets as `s`
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let (mut last, mut i) = (0, 0);
    while i < s.len() {
        // A key starts a word, or a camelCase part (`accessToken`).
        let inside_word = i > 0 && b[i - 1].is_ascii_alphanumeric() && !(b[i - 1].is_ascii_lowercase() && b[i].is_ascii_uppercase());
        if !s.is_char_boundary(i) || inside_word {
            i += 1;
            continue;
        }
        let Some(k) = KEYS.iter().find(|k| lower[i..].starts_with(**k)) else {
            i += 1;
            continue;
        };
        let mut j = i + k.len();
        if lower[j..].starts_with('s') {
            j += 1;
        }
        // Closing quote of a quoted key, possibly escaped (`\"body\":`).
        let q = j + s[j..].len() - s[j..].trim_start_matches('\\').len();
        if matches!(s[q..].chars().next(), Some('"' | '\'')) {
            j = q + 1;
        }
        let sep = s[j..].chars().next();
        if !matches!(sep, Some('=' | ':')) || (sep == Some(':') && s[j + 1..].starts_with(':')) {
            i += 1;
            continue;
        }
        j += 1;
        j += s[j..].len() - s[j..].trim_start_matches(' ').len();
        let end = value_end(s, i, j);
        out.push_str(&s[last..j]);
        out.push_str("<redacted>");
        last = end;
        i = end.max(i + 1);
    }
    out.push_str(&s[last..]);
    out
}

/// `abcd…wxyz`: enough to tell two ids apart, not enough to use them.
fn shorten(id: &str) -> String {
    let c: Vec<char> = id.chars().collect();
    if c.len() <= 10 { "…".to_owned() } else { format!("{}…{}", c[..4].iter().collect::<String>(), c[c.len() - 4..].iter().collect::<String>()) }
}

/// One whitespace/punctuation-delimited word: `Some(replacement)` when it is an id, address or secret.
fn redact_word(w: &str, after_bearer: bool) -> Option<String> {
    let core = w.trim_end_matches(['.', ':', '!', '?']);
    let tail = &w[core.len()..];
    let new = if after_bearer {
        "<secret>".to_owned()
    } else if let Some((scheme, rest)) = core.split_once("://") {
        let (rest, cut) = match rest.find(['?', '#']) {
            Some(p) => (&rest[..p], "?…"),
            None => (rest, ""),
        };
        let (auth, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let auth = auth.rsplit('@').next().unwrap_or(auth);
        let path: Vec<String> = path.split('/').map(|seg| {
            let seg = seg.replace("%21", "!").replace("%24", "$").replace("%40", "@").replace("%23", "#").replace("%3A", ":").replace("%3a", ":");
            redact_word(&seg, false).unwrap_or(seg)
        }).collect();
        format!("{scheme}://{auth}{}{cut}", path.join("/"))
    } else if let Some(p) = core.find('@').filter(|&p| (p == 0 || core[..p].ends_with(['/', ':'])) && core[p + 1..].contains(':')) {
        // Also inside a path or glued to a label: the server needs no dot (`/profile/@a:localhost/x`).
        let after = core[p..].find('/').map_or("", |n| &core[p + n..]);
        format!("{}<mxid>{}", &core[..p], redact_word(after, false).as_deref().unwrap_or(after))
    } else if core.len() > 1 && core.starts_with('#') && core.contains(':') {
        "<alias>".to_owned()
    } else if core.len() > 1 && (core.starts_with('!') || core.starts_with('$')) {
        format!("{}{}", &core[..1], shorten(core[1..].split(':').next().unwrap_or("")))
    } else if core.find('@').is_some_and(|p| p > 0 && core[p..].contains('.')) {
        "<email>".to_owned()
    } else if core.len() >= 32 && core.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/_-".contains(&b))
        && (core.bytes().any(|b| b.is_ascii_digit()) || core.bytes().all(|b| b.is_ascii_alphabetic()))
    {
        "<secret>".to_owned()
    } else {
        return None;
    };
    Some(format!("{new}{tail}"))
}

fn redact_words(s: &str) -> String {
    const DELIMS: &str = "\"'`<>()[]{},;=|";
    let mut out = String::with_capacity(s.len());
    let mut bearer = false;
    let mut start = None;
    let flush = |out: &mut String, from: usize, to: usize, bearer: &mut bool| {
        let w = &s[from..to];
        let new = redact_word(w, *bearer);
        *bearer = matches!(w.to_ascii_lowercase().as_str(), "bearer" | "basic");
        out.push_str(new.as_deref().unwrap_or(w));
    };
    for (i, c) in s.char_indices() {
        let delim = c.is_whitespace() || DELIMS.contains(c);
        match (start, delim) {
            (None, false) => start = Some(i),
            (Some(from), true) => {
                flush(&mut out, from, i, &mut bearer);
                start = None;
            }
            _ => {}
        }
        if delim {
            out.push(c);
        }
    }
    if let Some(from) = start {
        flush(&mut out, from, s.len(), &mut bearer);
    }
    out
}

/// `+39 333 123 4567`, `(02) 1234-5678`: 9+ digits with separators, or `+` and 7+. Shortcut: also hits IPv4 and long dated numbers; fine for a privacy filter.
fn redact_phones(s: &str) -> String {
    let cs: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < cs.len() {
        let starts = (cs[i].is_ascii_digit() || cs[i] == '+') && (i == 0 || !cs[i - 1].is_alphanumeric());
        if starts {
            let mut j = i + 1;
            while j < cs.len() && (cs[j].is_ascii_digit() || (" -.()".contains(cs[j]) && cs.get(j + 1).is_some_and(|n| n.is_ascii_digit() || *n == '('))) {
                j += 1;
            }
            let digits = cs[i..j].iter().filter(|c| c.is_ascii_digit()).count();
            if digits >= if cs[i] == '+' { 7 } else { 9 } && !cs.get(j).is_some_and(|c| c.is_alphanumeric()) {
                out.push_str("<phone>");
                i = j;
                continue;
            }
        }
        out.push(cs[i]);
        i += 1;
    }
    out
}

fn redact_homes(s: &str) -> String {
    let mut s = s.to_owned();
    for marker in ["/Users/", "/home/", "\\Users\\"] {
        let mut from = 0;
        while let Some(p) = s[from..].find(marker) {
            let mut a = from + p + marker.len();
            a += s[a..].len() - s[a..].trim_start_matches('\\').len(); // Debug-escaped `\\Users\\name`
            let word = |c: char| matches!(c, '/' | '\\') || c.is_whitespace();
            let mut b = a + s[a..].find(word).unwrap_or(s.len() - a);
            // Windows account names have spaces: go up to the next separator when the line has one.
            if marker.starts_with('\\') && let Some(n) = s[a..].find(['/', '\\', '\n', '"']).filter(|&n| s[a + n..].starts_with(['/', '\\'])) {
                b = a + n;
            }
            s.replace_range(a..b, "~");
            from = a + 1;
        }
    }
    s
}

/// The privacy filter: pure; every text passes through it before it is written.
/// Removes message/room/user names and other user content (by field name), MXIDs, aliases, emails, phone numbers,
/// tokens/keys/passwords, URL credentials and queries, home folders; room and event ids are cut to prefix…suffix.
pub fn redact(text: &str) -> String {
    redact_phones(&redact_words(&redact_homes(&redact_keys(text))))
}

/// The two-file ring: `CUR` grows until `cap`, then becomes `PREV` (the older `PREV` is dropped).
struct Ring {
    dir: PathBuf,
    cap: u64,
    len: u64,
}

fn open_private(path: &Path, append: bool) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.create(true).write(true);
    if append { o.append(true) } else { o.truncate(true) };
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)
}

impl Ring {
    fn new(dir: &Path, cap: u64) -> Self {
        Ring { dir: dir.to_owned(), cap, len: std::fs::metadata(dir.join(CUR)).map_or(0, |m| m.len()) }
    }

    fn append(&mut self, text: &str) {
        let n = text.len() as u64;
        if self.len > 0 && self.len + n > self.cap {
            // A failed rename empties the file instead: the cap holds anyway.
            if std::fs::rename(self.dir.join(CUR), self.dir.join(PREV)).is_err() {
                let _ = open_private(&self.dir.join(CUR), false);
            }
            self.len = 0;
        }
        if let Ok(mut f) = open_private(&self.dir.join(CUR), true) && f.write_all(text.as_bytes()).is_ok() {
            self.len += n;
        }
    }

    fn events(&self) -> String {
        [PREV, CUR].iter().filter_map(|n| std::fs::read_to_string(self.dir.join(n)).ok()).collect()
    }

    fn clear(&mut self) {
        for n in [CUR, PREV] {
            let _ = std::fs::remove_file(self.dir.join(n));
        }
        self.len = 0;
    }
}

static RING: Mutex<Option<Ring>> = Mutex::new(None);
/// Theme, zoom and the local account label, set by the app (never an MXID).
static CONTEXT: Mutex<String> = Mutex::new(String::new());

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Panic messages quote the offending data between backticks (`byte index .. of `<text>``): drop it all.
pub(crate) fn strip_quoted(msg: &str) -> String {
    match (msg.find('`'), msg.rfind('`')) {
        (Some(a), Some(b)) if a < b => format!("{}`…`{}", &msg[..a], &msg[b + 1..]),
        (Some(a), _) => format!("{}`…", &msg[..a]),
        _ => msg.to_owned(),
    }
}

/// Cuts an event to a few dozen lines, filters it, stamps it.
fn format_event(raw: &str) -> String {
    let mut t = redact(raw.trim_end()).lines().take(MAX_LINES).collect::<Vec<_>>().join("\n");
    t.truncate(t.floor_char_boundary(MAX_EVENT_BYTES));
    format!("{} {t}\n", chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ"))
}

fn record(raw: &str) {
    let line = format_event(raw);
    if let Some(r) = lock(&RING).as_mut() {
        r.append(&line);
    }
}

struct Sink;
impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        record(&String::from_utf8_lossy(buf));
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The `tracing` layer: warn and error events only, formatted then filtered by `redact` before writing. Compose it with the app's other layers.
pub fn layer() -> Box<dyn Layer<Registry> + Send + Sync> {
    tracing_subscriber::fmt::layer().with_ansi(false).without_time().log_internal_errors(false).with_writer(|| Sink).with_filter(LevelFilter::WARN).boxed()
}

/// Starts the log in `dir` (the app data dir) and installs the panic hook, chained to the previous one. Call once, early.
pub fn init(dir: &Path) {
    *lock(&RING) = Some(Ring::new(dir, FILE_CAP));
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = info.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| info.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
        let loc = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let msg = strip_quoted(&msg);
        let thread = std::thread::current().name().unwrap_or("unnamed").to_owned();
        let bt = std::backtrace::Backtrace::force_capture();
        // try_lock: a panic inside `record` must not deadlock here; a poisoned ring is still writable.
        let ring = match RING.try_lock() {
            Ok(g) => Some(g),
            Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        };
        if let Some(mut g) = ring && let Some(r) = g.as_mut() {
            r.append(&format_event(&format!("PANIC thread {thread} at {loc}: {msg}\n{bt}")));
        }
        prev(info);
    }));
}

/// Theme, zoom and the local account label (not the MXID) for the header of `read_log`.
pub fn set_context(theme: &str, zoom: f32, account_label: Option<&str>) {
    *lock(&CONTEXT) = format!("Theme: {theme}\nZoom: {zoom:.2}\nAccount: {}\n", account_label.map_or_else(|| "-".to_owned(), redact));
}

fn header() -> String {
    let b = &crate::build_info::BUILD_INFO;
    format!(
        "Gnobbi {} (build {}, {})\nPlatform: {} {}\nSystem: {}\n{}\n",
        b.version, b.build, b.git_sha, std::env::consts::OS, std::env::consts::ARCH, crate::build_info::system_version(), lock(&CONTEXT),
    )
}

/// Header plus the recorded events, or `None` when there is nothing to report.
pub fn read_log() -> Option<String> {
    let events = lock(&RING).as_ref()?.events();
    (!events.trim().is_empty()).then(|| header() + events.as_str())
}

/// Deletes the recorded events (both files).
pub fn clear() {
    if let Some(r) = lock(&RING).as_mut() {
        r.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(d: &Path) -> u64 {
        [CUR, PREV].iter().map(|n| std::fs::metadata(d.join(n)).map_or(0, |m| m.len())).sum()
    }

    #[test]
    fn rotation_keeps_the_total_under_the_cap_and_the_newest_lines() {
        let d = tempfile::tempdir().unwrap();
        let mut r = Ring::new(d.path(), 1000);
        for i in 0..200 {
            r.append(&format!("{i:04} {}\n", "x".repeat(40)));
        }
        assert!(size(d.path()) <= 2000, "{}", size(d.path()));
        let ev = r.events();
        assert!(ev.contains("0199 ") && !ev.contains("0000 "));
        assert!(ev.find("0198 ").unwrap() < ev.find("0199 ").unwrap());
        const { assert!(FILE_CAP * 2 < 1024 * 1024) };
    }

    #[cfg(unix)]
    #[test]
    fn files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let mut r = Ring::new(d.path(), 100);
        for _ in 0..10 {
            r.append(&"y".repeat(60));
        }
        for n in [CUR, PREV] {
            assert_eq!(std::fs::metadata(d.path().join(n)).unwrap().permissions().mode() & 0o777, 0o600, "{n}");
        }
    }

    #[test]
    fn clear_empties_and_an_event_is_capped() {
        let d = tempfile::tempdir().unwrap();
        let mut r = Ring::new(d.path(), 1000);
        r.append("a\n");
        r.clear();
        assert!(r.events().is_empty());
        let e = format_event(&"line\n".repeat(500));
        assert!(e.lines().count() <= MAX_LINES && e.len() <= MAX_EVENT_BYTES + 30);
    }

    #[test]
    fn filter_removes_the_basics() {
        let t = redact("send failed body=\"ciao Mario, il mio IBAN\" user=@mario:example.org room=!AbCdEfGhIjKlMnOp:example.org ev=$0123456789abcdefABCDEF mail a.b@example.com tel +39 333 123 4567 https://u:pw@srv.org/x?access_token=abc /Users/alice/src/a.rs Bearer abcdef");
        for gone in ["Mario", "IBAN", "@mario", "example.org", "AbCdEfGhIjKlMnOp", "0123456789abcdef", "a.b@", "333", "u:pw", "access_token=abc", "alice", "abcdef"] {
            assert!(!t.contains(gone), "{gone} in {t}");
        }
        assert!(t.contains("send failed") && t.contains("!AbCd…MnOp") && t.contains("~/src/a.rs"), "{t}");
    }

    #[test]
    fn layer_records_warn_filtered_and_skips_info() {
        use tracing_subscriber::layer::SubscriberExt;
        let d = tempfile::tempdir().unwrap();
        assert!(read_log().is_none());
        *lock(&RING) = Some(Ring::new(d.path(), FILE_CAP));
        tracing::subscriber::with_default(tracing_subscriber::registry().with(layer()), || {
            tracing::info!("not recorded");
            tracing::warn!(user = "@mario:example.org", "sync failed");
        });
        let log = read_log().unwrap();
        assert!(log.starts_with("Gnobbi ") && log.contains("WARN") && log.contains("sync failed"), "{log}");
        assert!(!log.contains("mario") && !log.contains("not recorded"), "{log}");
        clear();
        assert!(read_log().is_none());
    }
}
