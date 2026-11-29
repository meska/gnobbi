//! What the badges under a thread root say: mentions (of the unread replies) and the other unread replies.

const CAP: u32 = 99;

fn text(n: u32) -> Option<String> {
    match n {
        0 => None,
        n if n > CAP => Some(format!("{CAP}+")),
        n => Some(n.to_string()),
    }
}

/// `(mentions, unread)` texts; `mentions` is part of `unread`, so the plain badge counts only the rest.
/// Both None once the thread is read (unread 0).
pub fn badges(unread: u32, mentions: u32) -> (Option<String>, Option<String>) {
    let mentions = mentions.min(unread);
    (text(mentions), text(unread - mentions))
}

#[cfg(test)]
mod tests {
    use super::badges;

    fn b(unread: u32, mentions: u32) -> (Option<&'static str>, Option<&'static str>) {
        let (m, u) = badges(unread, mentions);
        (m.map(|s| &*s.leak()), u.map(|s| &*s.leak()))
    }

    #[test]
    fn zero_and_read_show_nothing() {
        assert_eq!(b(0, 0), (None, None));
        assert_eq!(b(0, 3), (None, None), "a read thread has no mentions left");
    }

    #[test]
    fn only_unread() {
        assert_eq!(b(4, 0), (None, Some("4")));
    }

    #[test]
    fn only_mentions() {
        assert_eq!(b(2, 2), (Some("2"), None));
    }

    #[test]
    fn mix_counts_mentions_apart() {
        assert_eq!(b(5, 2), (Some("2"), Some("3")));
    }

    #[test]
    fn caps_at_99() {
        assert_eq!(b(99, 0), (None, Some("99")));
        assert_eq!(b(100, 0), (None, Some("99+")));
        assert_eq!(b(500, 150), (Some("99+"), Some("99+")));
    }
}
