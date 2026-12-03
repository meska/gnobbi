//! Classifies pasted text: file paths/`file://` URIs (e.g. a Wayland screenshot) vs plain text.
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pasted {
    Files(Vec<PathBuf>),
    Text,
}

/// The attachment queue's cap; more lines than this are never probed nor attached.
pub const MAX_FILES: usize = 10;

/// `Files` only if every non-empty line is an absolute path or `file://` URI for which
/// `is_file` is true; anything else is `Text`. Only existence is checked, never contents.
pub fn classify(text: &str, is_file: impl Fn(&Path) -> bool) -> Pasted {
    let mut files = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if files.len() == MAX_FILES {
            return Pasted::Text;
        }
        match line_path(line) {
            Some(path) if is_file(&path) => files.push(path),
            _ => return Pasted::Text,
        }
    }
    if files.is_empty() {
        Pasted::Text
    } else {
        Pasted::Files(files)
    }
}

/// [`classify`] against the real filesystem; only on Linux and macOS desktop. Elsewhere hostile text could make
/// `is_file` open an SMB share (Windows) or probe the app's own files (phones).
pub fn classify_fs(text: &str) -> Pasted {
    if !cfg!(any(target_os = "linux", target_os = "macos")) {
        return Pasted::Text;
    }
    classify(text, Path::is_file)
}

fn line_path(line: &str) -> Option<PathBuf> {
    let path = if line.starts_with("file://") {
        url::Url::parse(line).ok()?.to_file_path().ok()?
    } else {
        PathBuf::from(line)
    };
    path.is_absolute().then_some(path)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn known(p: &Path) -> bool {
        matches!(
            p.to_str(),
            Some("/tmp/dms_capture_1.png" | "/tmp/b c.png" | "/tmp/à.png")
        )
    }

    fn files(paths: &[&str]) -> Pasted {
        Pasted::Files(paths.iter().map(PathBuf::from).collect())
    }

    #[test]
    fn existing_path_is_file() {
        assert_eq!(
            classify("/tmp/dms_capture_1.png\n", known),
            files(&["/tmp/dms_capture_1.png"])
        );
        assert_eq!(
            classify(" /tmp/dms_capture_1.png\r\n\n", known),
            files(&["/tmp/dms_capture_1.png"])
        );
    }

    #[test]
    fn file_uri_is_file_with_percent_decoding() {
        assert_eq!(
            classify("file:///tmp/dms_capture_1.png", known),
            files(&["/tmp/dms_capture_1.png"])
        );
        assert_eq!(
            classify("file:///tmp/b%20c.png", known),
            files(&["/tmp/b c.png"])
        );
        assert_eq!(
            classify("file:///tmp/%C3%A0.png", known),
            files(&["/tmp/à.png"])
        );
    }

    #[test]
    fn multiple_lines_keep_order() {
        let text = "file:///tmp/b%20c.png\r\n/tmp/dms_capture_1.png";
        assert_eq!(
            classify(text, known),
            files(&["/tmp/b c.png", "/tmp/dms_capture_1.png"])
        );
    }

    #[test]
    fn everything_else_is_text() {
        for text in [
            "/tmp/missing.png",
            "tmp/dms_capture_1.png",
            "/tmp/dms_capture_1.png\nciao",
            "/tmp/dms_capture_1.png\n/tmp/missing.png",
            "ciao mondo",
            "",
            "  \n ",
            "file://host/tmp/dms_capture_1.png",
            "https://example.org/tmp/dms_capture_1.png",
            "file:etc/passwd",
            "file:tmp/dms_capture_1.png",
            "file:/tmp/dms_capture_1.png",
            "file:///etc/passwd%00.png",
            "file:///tmp/%ZZ",
            "#comment\nfile:///tmp/dms_capture_1.png",
        ] {
            assert_eq!(classify(text, known), Pasted::Text, "{text:?}");
        }
    }

    #[test]
    fn more_than_the_queue_cap_is_text() {
        let line = "/tmp/dms_capture_1.png\n";
        assert!(matches!(classify(&line.repeat(MAX_FILES), known), Pasted::Files(f) if f.len() == MAX_FILES));
        assert_eq!(classify(&line.repeat(MAX_FILES + 1), known), Pasted::Text);
    }

    #[test]
    fn directory_is_text() {
        let dir = std::env::temp_dir();
        assert_eq!(classify_fs(dir.to_str().unwrap()), Pasted::Text);
    }
}

/// Not under `unix`: it only compiles where the filesystem must never be probed.
#[cfg(all(test, not(any(target_os = "linux", target_os = "macos"))))]
mod other_platforms {
    use super::*;

    #[test]
    fn never_probe_the_filesystem() {
        // A real file: a directory is `Text` anyway, so it would not catch a probe.
        let exe = std::env::current_exe().unwrap();
        assert_eq!(classify_fs(exe.to_str().unwrap()), Pasted::Text);
    }
}
