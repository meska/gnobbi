//! Poll bubble view: pure functions (percent, screen-reader label, footer) and the per-option view the timeline draws.
use matrix_domain::Poll;
use crate::i18n;

fn votes(n: u32) -> String {
    i18n::plural(n.into(), "{n} vote", "{n} votes")
}

/// Share of `total` taken by `votes`, in whole percent. Rounds half up (1 of 8 = 12.5 -> 13), so the
/// result is monotonic in `votes`; never above 100; 0 when `total` is 0 (no division by zero).
pub fn percent(votes: u32, total: u32) -> u32 {
    if total == 0 { return 0; }
    ((u64::from(votes) * 100 + u64::from(total) / 2) / u64::from(total)).min(100) as u32
}

/// Text for the screen reader ONLY (`widget_info`), never drawn: «Tuesday 1, 2 votes, selected».
/// `votes` is `None` while results are hidden.
pub fn accessible_label(text: &str, votes_shown: Option<u32>, selected: bool) -> String {
    let mut label = text.to_owned();
    if let Some(n) = votes_shown { label.push_str(&format!(", {}", votes(n))); }
    if selected { label.push_str(&format!(", {}", i18n::t("selected"))); }
    label
}

/// Percent and bar appear once the results are visible AND the user has voted or the poll is closed.
pub fn show_percent(poll: &Poll) -> bool {
    poll.results_visible() && (poll.ended || poll.answers.iter().any(|a| a.own))
}

/// One option as the timeline draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct OptionView {
    pub text: String,
    /// `Some` only when `show_percent`.
    pub percent: Option<u32>,
    /// Bar width, 0..=1 (unrounded share of voters); 0 when the percent is hidden.
    pub bar: f32,
    pub own: bool,
    /// Checkbox for multiple choice, radio otherwise.
    pub checkbox: bool,
    /// Screen-reader label, not for display.
    pub accessible: String,
}

/// Percent is over distinct voters (`Poll::voters`), the same base as the bar.
pub fn option_views(poll: &Poll) -> Vec<OptionView> {
    let shown = show_percent(poll);
    poll.answers.iter().enumerate().map(|(ix, a)| OptionView {
        text: a.text.clone(),
        percent: shown.then(|| percent(a.votes, poll.voters)),
        bar: if shown { poll.share(ix) } else { 0. },
        own: a.own,
        checkbox: poll.multiple,
        accessible: accessible_label(&a.text, poll.results_visible().then_some(a.votes), a.own),
    }).collect()
}

/// «Poll» / «Anonymous poll» (results hidden until the end).
pub fn header(poll: &Poll) -> String {
    (if poll.disclosed { i18n::t("Poll") } else { i18n::t("Anonymous poll") }).to_owned()
}

/// «N votes», plus «Closed» when ended.
pub fn footer(poll: &Poll) -> String {
    let votes = votes(poll.voters);
    if poll.ended { format!("{votes} · {}", i18n::t("Closed")) } else { votes }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_domain::PollAnswer;

    fn poll(own: bool) -> Poll {
        Poll { question: "Q".into(), answers: vec![PollAnswer { id: "a".into(), text: "A".into(), votes: 1, own }, PollAnswer { id: "b".into(), text: "B".into(), votes: 1, own: false }], max_selections: 1, multiple: false, disclosed: true, ended: false, voters: 2, can_end: false }
    }

    #[test]
    fn percent_rounds_half_up_and_survives_zero_total() {
        assert_eq!(percent(0, 0), 0);
        assert_eq!(percent(5, 0), 0);
        assert_eq!(percent(1, 8), 13);
        assert_eq!(percent(1, 3), 33);
        assert_eq!(percent(2, 3), 67);
        assert_eq!(percent(3, 3), 100);
        assert_eq!(percent(9, 3), 100);
        assert_eq!(percent(u32::MAX, u32::MAX), 100);
    }

    #[test]
    fn percent_shows_after_voting_or_when_closed_and_only_if_results_visible() {
        let mut p = poll(false);
        assert!(!show_percent(&p));
        assert_eq!(option_views(&p)[0].percent, None);
        p.answers[0].own = true;
        assert!(show_percent(&p));
        p.disclosed = false;
        assert!(!show_percent(&p));
        p.ended = true;
        assert!(show_percent(&p));
        let v = &option_views(&p)[0];
        assert_eq!((v.percent, v.bar, v.own, v.checkbox), (Some(50), 0.5, true, false));
        p.multiple = true;
        assert!(option_views(&p)[1].checkbox);
    }

    #[test]
    fn labels_follow_language_and_visibility() {
        let mut p = poll(true);
        p.answers.truncate(1);
        p.voters = 1;
        i18n::apply(i18n::Preference::Fixed("en"), None);
        assert_eq!(option_views(&p)[0].accessible, "A, 1 vote, selected");
        assert_eq!(footer(&p), "1 vote");
        assert_eq!(header(&p), "Poll");
        i18n::apply(i18n::Preference::Fixed("it"), None);
        assert_eq!(option_views(&p)[0].accessible, "A, 1 voto, selezionata");
        p.voters = 2;
        assert_eq!(footer(&p), "2 voti");
        assert_eq!(header(&p), "Sondaggio");
        p.disclosed = false;
        assert_eq!(header(&p), "Sondaggio anonimo");
        assert_eq!(option_views(&p)[0].accessible, "A, selezionata");
        p.ended = true;
        assert_eq!(footer(&p), "2 voti · Chiuso");
    }
}
