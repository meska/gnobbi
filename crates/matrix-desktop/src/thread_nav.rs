//! «Next unread thread»: the order is the list's own (newest activity first). Each request goes to the
//! next unread one further down than the last visited; past the last it starts again from the top.
use matrix_engine::threads::ThreadSummary;

/// `after`: `(latest_ts_ms, root)` of the thread last gone to.
pub fn next_unread<'a>(threads: &'a [ThreadSummary], after: Option<(u64, &str)>) -> Option<&'a ThreadSummary> {
    let unread = || threads.iter().filter(|t| t.unread);
    after.and_then(|cursor| unread().find(|t| (t.latest_ts_ms, t.root.as_str()) < cursor)).or_else(|| unread().next())
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_domain::EventId;

    fn thread(root: &str, ts: u64, unread: bool) -> ThreadSummary {
        ThreadSummary { root: EventId::new(root), root_sender: String::new(), root_name: None, root_body: None, latest_sender: None, latest_name: None, latest_body: None, latest_ts_ms: ts, num_replies: 1, unread: unread, mention: false }
    }

    #[test]
    fn goes_down_the_list_over_the_unread_ones_and_wraps() {
        let list = [thread("$new", 30, true), thread("$read", 20, false), thread("$old", 10, true)];
        let next = |after| next_unread(&list, after).map(|t| t.root.as_str().to_owned());
        assert_eq!(next(None).as_deref(), Some("$new"));
        assert_eq!(next(Some((30, "$new"))).as_deref(), Some("$old"));
        assert_eq!(next(Some((10, "$old"))).as_deref(), Some("$new"), "after the last: the top again");
        assert_eq!(next(Some((25, "$gone"))).as_deref(), Some("$old"), "the visited one left the list");
        assert!(next_unread(&list[1..2], None).is_none(), "nothing unread");
    }
}
