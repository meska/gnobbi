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
/// Raw text given to the filter per event, so its cost stays bounded whatever others wrote into it.
const MAX_RAW_BYTES: usize = 16 * 1024;

/// Field names whose value is user content or a secret; matched also as the end of a longer word (`access_token`, `apikey`, `username`).
const KEYS: &[&str] = &[
    "body", "formatted_body", "text", "content", "caption", "filename", "description", "title", "topic", "name", "displayname", "query", "term", "message", "msg",
    "password", "passphrase", "passwd", "pwd", "pass", "pin", "code", "session", "sid", "token", "secret", "key", "authorization", "recovery",
    "user", "localpart", "nickname", "plaintext", "html", "reason", "question", "draft", "preview", "alias", "geo_uri",
];

/// First two bytes of every key: dismisses most positions without trying the whole list.
static KEY_START: [[bool; 256]; 256] = {
    let mut t = [[false; 256]; 256];
    let mut i = 0;
    while i < KEYS.len() {
        let k = KEYS[i].as_bytes();
        t[k[0] as usize][k[1] as usize] = true;
        i += 1;
    }
    t
};

/// End (exclusive) of the quoted string opening at `at`; `esc` backslashes precede its quotes (0 plain, 1+ inside an
/// already escaped string). The end of `s` when it never closes.
fn quoted_end(s: &str, at: usize, esc: usize) -> usize {
    let b = s.as_bytes();
    let mut run = 0;
    for i in at + 1..b.len() {
        // An apostrophe followed by a letter does not close a `'…'` value (`'l'ananas'`).
        let apostrophe = b[i] == b'\'' && b.get(i + 1).is_some_and(u8::is_ascii_alphanumeric);
        if b[i] == b[at] && !apostrophe && (if esc == 0 { run % 2 == 0 } else { run == esc }) {
            return i + 1;
        }
        run = if b[i] == b'\\' { run + 1 } else { 0 };
    }
    s.len()
}

/// End of the bracketed value opening at `at`, brackets inside strings ignored; the end of `s` when it never closes.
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
    s.len()
}

/// Offset of the bracket in a Rust `Debug` value such as `Some(..)`, `Text(..)` or `Login {..}`.
fn type_open(v: &str) -> Option<usize> {
    let n = v.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == ':')).unwrap_or(v.len());
    let open = n + usize::from(v[n..].starts_with(" {"));
    (v.starts_with(|c: char| c.is_ascii_uppercase()) && v[open..].starts_with(['(', '{', '['])).then_some(open)
}

/// Value of a sensitive field (`url_param`: its key follows `?`, `&` or `#` in a word with `://`), from `start`: a quoted string, a
/// bracketed block or a URL parameter. Anything else is free text with no reliable end: it goes to the end of the event.
fn value_end(s: &str, url_param: bool, start: usize) -> usize {
    let rest = &s[start..];
    let esc = rest.len() - rest.trim_start_matches('\\').len();
    let end = match rest[esc..].chars().next() {
        Some('"' | '\'') => quoted_end(s, start + esc, esc),
        Some('{' | '[') => balanced_end(s, start),
        _ => match type_open(rest) {
            Some(open) => balanced_end(s, start + open),
            // A URL parameter cannot hold spaces.
            None if url_param => {
                return start + rest.find(|c: char| c.is_whitespace() || c == '&').unwrap_or(rest.len());
            }
            None => return s.len(),
        },
    };
    // A string or block is the whole value only when structure follows it; words after it mean it was prose.
    if ends_value(&s[end..]) { end } else { s.len() }
}

/// `rest` follows a quoted or bracketed value: the end, a closing bracket or the next field.
fn ends_value(rest: &str) -> bool {
    const CLOSE: [char; 3] = ['}', ')', ']'];
    let field = |s: &str, sep: &[char]| {
        let n = s.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.')).unwrap_or(s.len());
        n > 0 && s[n..].starts_with(sep)
    };
    let after = rest.trim_start_matches([' ', '\t']);
    if let Some(next) = after.strip_prefix(',') {
        // A comma is also punctuation: a key, a string or a closing bracket must come after it.
        let next = next.trim_start();
        return next.is_empty()
            || next.starts_with(CLOSE)
            || next.starts_with(['"', '\''])
            || next.starts_with("\\\"")
            || next.strip_prefix("..").is_some_and(|n| n.trim_start().starts_with(CLOSE))
            || field(next, &[':', '=']);
    }
    if after.starts_with(['\n', '\r']) {
        let next = after.trim_start();
        return next.is_empty() || next.starts_with(CLOSE);
    }
    after.is_empty() || after.starts_with(CLOSE) || (rest.starts_with([' ', '\t']) && field(after, &['=']))
}

/// Where the value begins and which separator introduced it, when the key ending at `j` is followed by one.
fn value_start(s: &str, mut j: usize) -> Option<(usize, u8)> {
    let blanks = |j: usize| j + s[j..].len() - s[j..].trim_start_matches([' ', '\t']).len();
    if s[j..].starts_with(['s', 'S']) {
        j += 1;
    }
    // Closing quote of a quoted key, possibly escaped (`\"body\":`).
    let q = j + s[j..].len() - s[j..].trim_start_matches('\\').len();
    if s[q..].starts_with(['"', '\'']) {
        j = q + 1;
    }
    j = blanks(j);
    let sep = *s.as_bytes().get(j)?;
    (sep == b'=' || (sep == b':' && !s[j + 1..].starts_with(':'))).then(|| (blanks(j + 1), sep))
}

fn redact_keys(s: &str) -> String {
    // A Matrix user id is at most 255 bytes: the `:` of one is never further.
    const MAX_ID_CHARS: usize = 255;
    let lower = s.to_ascii_lowercase(); // same byte offsets as `s`
    let mut out = String::with_capacity(s.len());
    let (mut last, mut i) = (0, 0);
    // Whether the word holding the key has a `://`, carried forward: looking back from every key is quadratic.
    let (mut seen, mut in_url) = (0, false);
    while i < s.len() {
        let b = lower.as_bytes();
        let found = (i + 1 < b.len() && KEY_START[usize::from(b[i])][usize::from(b[i + 1])] && s.is_char_boundary(i))
            .then(|| KEYS.iter().filter(|k| lower[i..].starts_with(**k)).find_map(|k| value_start(s, i + k.len()).map(|v| (*k, v))))
            .flatten();
        let Some((k, (j, sep))) = found else {
            i += 1;
            continue;
        };
        // `matrix_desktop::session: …` is a log target, not a field.
        let target = sep == b':' && s[..i].trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '_').ends_with("::");
        // `user=@a:server` is an id, cut as such by the word filter: the fields after it stay.
        let id = k == "user" && s[j..].starts_with('@') && s[j..].chars().take(MAX_ID_CHARS).take_while(|c| !c.is_whitespace()).any(|c| c == ':');
        if target || id {
            i += 1;
            continue;
        }
        for (p, c) in s[seen..i].char_indices() {
            in_url = !c.is_whitespace() && (in_url || (c == '/' && s[..=seen + p].ends_with("://")));
        }
        seen = i;
        let url_param = in_url && s[..i].trim_end_matches(|c: char| c.is_ascii_alphanumeric() || "_-.".contains(c)).ends_with(['?', '&', '#']);
        let end = value_end(s, url_param, j);
        out.push_str(&s[last..j]);
        out.push_str("<redacted>");
        last = end;
        i = end.max(i + 1);
    }
    out.push_str(&s[last..]);
    out
}

/// 12 or more groups of four in a row: a Matrix recovery key written out inside a sentence.
fn redact_recovery(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let (mut last, mut from, mut to, mut groups) = (0, 0, 0, 0);
    // The trailing empty word closes a run that reaches the end.
    for w in s.split_whitespace().chain([""]) {
        let core = w.trim_matches(|c: char| !c.is_alphanumeric());
        if core.len() == 4 && core.bytes().all(|b| b.is_ascii_alphanumeric()) {
            let at = core.as_ptr() as usize - s.as_ptr() as usize;
            if groups == 0 {
                from = at;
            }
            (to, groups) = (at + 4, groups + 1);
        } else {
            if groups >= 12 {
                out.push_str(&s[last..from]);
                out.push_str("<secret>");
                last = to;
            }
            groups = 0;
        }
    }
    out.push_str(&s[last..]);
    out
}

/// `…/download/<server>/<media id>/<file name>`: the file name is the user's.
fn hide_download_name(path: &str) -> Option<String> {
    let i = path.find("/download/")? + "/download/".len();
    let name = i + path[i..].match_indices('/').nth(1)?.0 + 1;
    Some(format!("{}<file>", &path[..name]))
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
    let new = if after_bearer
        || ["bearer%20", "basic%20"].iter().any(|p| core.to_ascii_lowercase().contains(p))
        || (core.len() >= 16 && core.starts_with("eyJ")) // JWT
        || ["syt_", "syr_", "syl_", "mat_", "mar_", "mct_", "sk-"].iter().any(|p| core.starts_with(p))
    {
        "<secret>".to_owned()
    } else if let Some((scheme, rest)) = core.split_once("://") {
        let (rest, cut) = match rest.find(['?', '#']) {
            Some(p) => (&rest[..p], "?…"),
            None => (rest, ""),
        };
        let (auth, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let auth = auth.rsplit('@').next().unwrap_or(auth);
        let path: Vec<String> = path.split('/').map(|seg| {
            redact_word(seg, false).unwrap_or_else(|| seg.to_owned())
        }).collect();
        let path = path.join("/");
        let path = hide_download_name(&path).unwrap_or(path);
        format!("{scheme}://{auth}{path}{cut}")
    } else if let Some(path) = hide_download_name(core) {
        path
    } else if ["matrix:u/", "matrix:r/", "matrix:roomid/"].iter().any(|p| core.contains(p)) {
        "<matrix-uri>".to_owned()
    } else if let Some(p) = core.find('@').filter(|&p| !core[..p].ends_with(char::is_alphanumeric) && w[p + 1..].contains(':')) {
        // Also inside a path or glued to a label: the server needs no dot (`/profile/@a:localhost/x`). `w`, not `core`:
        // before an IPv6 server only `@a:` is left. The rest of the word goes with the id.
        format!("{}<mxid>", &core[..p])
    } else if core.len() > 1 && core.starts_with('#') && core.contains(':') {
        "<alias>".to_owned()
    } else if core.len() > 1 && (core.starts_with('!') || core.starts_with('$')) {
        format!("{}{}", &core[..1], shorten(core[1..].split(':').next().unwrap_or("")))
    } else if core.find('@').is_some_and(|p| p > 0 && core[p..].contains('.')) {
        "<email>".to_owned()
    } else if core.len() >= 32 && core.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/_-.~".contains(&b))
        // With `.` or `~` a slash means a path, not a token.
        && !(core.contains('/') && core.contains(['.', '~']))
        && (core.bytes().any(|b| b.is_ascii_digit()) || core.bytes().all(|b| b.is_ascii_alphabetic()))
    {
        "<secret>".to_owned()
    } else {
        return None;
    };
    Some(format!("{new}{tail}"))
}

/// Cuts query and fragment of every URL to `?…`. Before the split into words: `=` separates words, so afterwards the
/// values would be words of their own.
fn strip_url_queries(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(p) = rest.find("://") {
        let at = p + 3;
        let mark = at + rest[at..].find(|c: char| c.is_whitespace() || matches!(c, '"' | '?' | '#')).unwrap_or(rest.len() - at);
        out.push_str(&rest[..mark]);
        rest = &rest[mark..];
        if rest.starts_with(['?', '#']) {
            // `)` and `'` close the URL unless a letter or digit follows: then they are part of the query.
            let closes = |(i, c): (usize, char)| {
                c.is_whitespace() || c == '"' || (matches!(c, ')' | '\'') && !rest[i + 1..].starts_with(char::is_alphanumeric))
            };
            let end = rest.char_indices().find(|&x| closes(x)).map_or(rest.len(), |(i, _)| i);
            out.push_str("?…");
            // The backslashes of an escaped closing quote stay.
            rest = &rest[rest[..end].trim_end_matches('\\').len()..];
        }
    }
    out.push_str(rest);
    out
}

fn redact_words(s: &str) -> String {
    const DELIMS: &str = "\"'`<>()[]{},;=|";
    let mut out = String::with_capacity(s.len());
    let mut bearer = false;
    let mut start = None;
    let flush = |out: &mut String, from: usize, to: usize, bearer: &mut bool| {
        let w = &s[from..to];
        let new = redact_word(w, *bearer);
        *bearer = matches!(w.trim_end_matches(':').to_ascii_lowercase().as_str(), "bearer" | "basic");
        out.push_str(new.as_deref().unwrap_or(w));
    };
    let mut escape = false;
    for (i, c) in s.char_indices() {
        // A `\n` written by `Debug` separates words too: an id right after it must still be seen.
        let delim = std::mem::take(&mut escape) || c.is_whitespace() || DELIMS.contains(c) || {
            escape = c == '\\' && s[i + 1..].starts_with(['n', 'r', 't']);
            escape
        };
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
            // Account names can have spaces: go up to the next separator when the line has one.
            if let Some(n) = s[a..].find(['/', '\\', '\n', '"']).filter(|&n| s[a + n..].starts_with(['/', '\\'])) {
                b = a + n;
            }
            s.replace_range(a..b, "~");
            from = a + 1;
        }
    }
    s
}

/// Absolute, `~` and UNC paths go away whole: up to a quote, `: ` or the line end. Under a home folder, source files
/// (`.rs`, `.cargo`, `.rustup`) stay: they are what a report needs.
fn redact_paths(s: &str) -> String {
    const HOMES: &[&str] = &["/Users/", "/home/", "\\Users\\", "~/", "~\\"];
    const ROOTS: &[&str] = &[
        "/root/", "/var/", "/data/", "/Volumes/", "/tmp/", "/opt/", "/private/", "/storage/", "/sdcard/", "/mnt/", "/media/", "/run/", "/srv/", "/etc/", "/usr/",
        "/Applications/",
    ];
    let b = s.as_bytes();
    let part_of_name = |i: usize| i > 0 && (b[i - 1].is_ascii_alphanumeric() || b"_.".contains(&b[i - 1]));
    let mut out = String::with_capacity(s.len());
    let (mut last, mut i) = (0, 0);
    while i < b.len() {
        // Every root, home, UNC and drive path starts like this.
        if !(matches!(b[i], b'/' | b'\\' | b'~') || b.get(i + 1) == Some(&b':')) || part_of_name(i) || !s.is_char_boundary(i) {
            i += 1;
            continue;
        }
        let at = |r: &&str| b[i..].starts_with(r.as_bytes());
        let drive = b[i].is_ascii_alphabetic() && b.get(i + 1) == Some(&b':') && matches!(b.get(i + 2), Some(b'\\' | b'/'));
        let unc = b[i..].starts_with(b"\\\\") && (i == 0 || b[i - 1] != b'\\') && s[i..].trim_start_matches('\\').starts_with(char::is_alphanumeric);
        let home = HOMES.iter().any(at);
        if !(drive || unc || home || ROOTS.iter().any(at)) {
            i += 1;
            continue;
        }
        let rest = &s[i..];
        if home {
            let word = &rest[..rest.find(|c: char| c.is_whitespace() || c == '"').unwrap_or(rest.len())];
            let file = word.trim_end_matches(|c: char| c.is_ascii_digit() || ":,.)'".contains(c));
            if file.ends_with(".rs") || word.contains("/.cargo/") || word.contains("/.rustup/") {
                i += word.len();
                continue;
            }
        }
        let line = &rest[..rest.find(['"', '\n']).unwrap_or(rest.len())];
        let line = &line[..line.find(": ").unwrap_or(line.len())];
        // A quote closes the path; an apostrophe inside a name does not.
        let quote = line.match_indices('\'').map(|(q, _)| q).find(|&q| !line[q + 1..].starts_with(char::is_alphanumeric));
        let end = i + quote.unwrap_or(line.len());
        out.push_str(&s[last..i]);
        out.push_str("<path>");
        (last, i) = (end, end);
    }
    out.push_str(&s[last..]);
    out
}

/// Undoes URL encoding (also nested, in one pass) and `\u0040` so the filters see ids, keys and paths. Spaces, quotes
/// and `&` stay encoded: decoded they would end a value early.
fn percent_decode(s: &str) -> String {
    let hex = |c: u8| (c as char).to_digit(16);
    let mut out = Vec::with_capacity(s.len());
    for &c in s.as_bytes() {
        out.push(c);
        // What was just decoded can complete another `%xx` (`%2540`): each byte is collapsed once, so this is linear.
        while let [.., b'%', h, l] = out[..]
            && let Some((h, l)) = hex(h).zip(hex(l))
        {
            let d = (h * 16 + l) as u8;
            if d.is_ascii() && !(d.is_ascii_alphanumeric() || b"%@:=/!$#._-".contains(&d)) {
                break;
            }
            out.truncate(out.len() - 3);
            out.push(d);
        }
    }
    String::from_utf8_lossy(&out).replace("\\u0040", "@")
}

/// The privacy filter: pure; every text passes through it before it is written.
/// Removes message/room/user names and other user content (by field name), MXIDs, aliases, emails, phone numbers,
/// tokens/keys/passwords, URL credentials and queries, file paths (sources under home excepted); room and event ids are cut to prefix…suffix.
/// Free text with no field name in front of it is NOT recognised. Nor can a quoted value followed by ` name=` inside
/// the user's own text (`body="ciao" a=1 …`) be told from real fields: what follows `name=` is kept.
pub fn redact(text: &str) -> String {
    redact_phones(&redact_words(&strip_url_queries(&redact_recovery(&redact_paths(&redact_homes(&redact_keys(&percent_decode(text))))))))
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

/// Serde messages quote the offending data (`unknown variant `<text>``, `invalid type: string "<text>"`): drop it
/// from every event. Other quoted strings stay, they are often the cause of the error.
fn strip_serde(msg: &str) -> String {
    let t = match (msg.find('`'), msg.rfind('`')) {
        (Some(a), Some(b)) if a < b => format!("{}`…`{}", &msg[..a], &msg[b + 1..]),
        (Some(a), _) => format!("{}`…", &msg[..a]),
        _ => msg.to_owned(),
    };
    let (mut out, mut last) = (String::with_capacity(t.len()), 0);
    for (i, m) in t.match_indices("string ") {
        let at = i + m.len();
        // Escaped quotes when the error is itself inside a Debug string.
        let esc = t[at..].len() - t[at..].trim_start_matches('\\').len();
        if at >= last && t[at + esc..].starts_with('"') {
            out.push_str(&t[last..at]);
            out.push_str("\"…\"");
            last = quoted_end(&t, at + esc, esc);
        }
    }
    out + &t[last..]
}

/// Panic messages quote the offending data between backticks (`byte index .. of `<text>``) or double quotes
/// (`left: "…"`, `Custom("…")`): drop it all.
pub(crate) fn strip_quoted(msg: &str) -> String {
    let msg = match (msg.find('`'), msg.rfind('`')) {
        (Some(a), Some(b)) if a < b => format!("{}`…`{}", &msg[..a], &msg[b + 1..]),
        (Some(a), _) => format!("{}`…", &msg[..a]),
        _ => msg.to_owned(),
    };
    let mut out = String::with_capacity(msg.len());
    let mut from = 0;
    while let Some(p) = msg[from..].find('"') {
        out.push_str(&msg[from..from + p]);
        out.push_str("\"…\"");
        from = quoted_end(&msg, from + p, 0);
    }
    out.push_str(&msg[from..]);
    out
}

/// The first `MAX_LINES` lines within `MAX_RAW_BYTES`. A byte cut goes back to a line (else word) boundary: half a
/// token would pass the filter as a plain word.
pub(crate) fn clip(raw: &str) -> &str {
    let t = &raw[..raw.match_indices('\n').nth(MAX_LINES - 1).map_or(raw.len(), |(i, _)| i)];
    if t.len() <= MAX_RAW_BYTES {
        return t;
    }
    let t = &t[..t.floor_char_boundary(MAX_RAW_BYTES)];
    &t[..t.rfind('\n').or_else(|| t.rfind(char::is_whitespace)).unwrap_or(0)]
}

/// Cuts an event to a few dozen lines, filters it, stamps it.
fn format_event(raw: &str) -> String {
    stamp(&redact(&strip_serde(clip(raw.trim_end()))))
}

fn stamp(filtered: &str) -> String {
    let mut t = filtered.trim_end().lines().take(MAX_LINES).collect::<Vec<_>>().join("\n");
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
        let thread = std::thread::current().name().unwrap_or("unnamed").to_owned();
        let bt = std::backtrace::Backtrace::force_capture();
        // try_lock: a panic inside `record` must not deadlock here; a poisoned ring is still writable.
        let ring = match RING.try_lock() {
            Ok(g) => Some(g),
            Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        };
        if let Some(mut g) = ring && let Some(r) = g.as_mut() {
            // Filtered apart: an unquoted value in the message must not take the backtrace with it.
            let head = redact(&format!("PANIC thread {thread} at {loc}: {}", strip_quoted(clip(&msg))));
            r.append(&stamp(&format!("{head}\n{}", redact(clip(&bt.to_string())))));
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
    fn a_word_of_thousands_of_mxids_does_not_overflow_a_small_stack() {
        let word = "/@a:b".repeat(20_000);
        let t = std::thread::Builder::new().stack_size(512 << 10).spawn(move || redact(&word)).unwrap().join().unwrap();
        // The rest of the word goes with the first id.
        assert_eq!(t, "/<mxid>");
    }

    #[test]
    fn the_raw_text_is_cut_before_the_filter_and_drops_the_split_word() {
        let at = std::time::Instant::now();
        format_event(&"key=[\n".repeat(50_000));
        assert!(at.elapsed().as_millis() < 200, "{:?}", at.elapsed());
        let token = "Tok3n".repeat(8);
        let long = format!("{}{token} tail", "a ".repeat(MAX_RAW_BYTES / 2 - 10));
        assert!(clip(&long).ends_with('a') && !clip(&long).contains("Tok3n"));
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
