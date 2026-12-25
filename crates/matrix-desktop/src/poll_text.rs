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
        Poll { question: "Q".into(), answers: vec![PollAnswer { id: "a".into(), text: "A".into(), votes: 1, own, voted_by: Vec::new() }, PollAnswer { id: "b".into(), text: "B".into(), votes: 1, own: false, voted_by: Vec::new() }], max_selections: 1, multiple: false, disclosed: true, ended: false, voters: 2, can_end: false }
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

    fn with_votes(votes: &[u32], voters: u32) -> Poll {
        let mut p = poll(true);
        p.answers = votes.iter().enumerate().map(|(i, v)| PollAnswer { id: i.to_string(), text: format!("O{i}"), votes: *v, own: i == 0, voted_by: Vec::new() }).collect();
        p.voters = voters;
        p
    }

    #[test]
    fn percent_rounding_rule_cases() {
        assert_eq!(percent(1, 6), 17); // 16.67
        assert_eq!(percent(1, 2), 50);
        assert_eq!(percent(1, 200), 1); // 0.5 rounds up
        assert_eq!(percent(1, 201), 0); // 0.4975
        assert_eq!(percent(0, 7), 0);
        assert_eq!(percent(7, 7), 100);
        // Documented rule: each share is rounded on its own (half up), so the sum is NOT forced to 100.
        let sum = |v: &[u32]| option_views(&with_votes(v, v.iter().sum())).iter().map(|o| o.percent.unwrap()).sum::<u32>();
        assert_eq!(sum(&[1, 1, 1]), 99);
        assert_eq!(sum(&[2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2]), 18 * 6);
        assert_eq!(sum(&[1, 1]), 100);
        assert_eq!(sum(&[1, 2]), 100); // 33 + 67
    }

    #[test]
    fn views_zero_total_single_option_and_empty_option() {
        let p = with_votes(&[0, 0], 0); // own vote recorded locally, no tally yet
        let v = option_views(&p);
        assert!(show_percent(&p));
        assert_eq!((v[0].percent, v[0].bar, v[1].percent, v[1].bar), (Some(0), 0., Some(0), 0.));
        let v = option_views(&with_votes(&[4, 0, 0], 4));
        assert_eq!((v[0].percent, v[1].percent, v[2].percent), (Some(100), Some(0), Some(0)));
        assert_eq!((v[0].bar, v[1].bar), (1., 0.));
        assert!(option_views(&Poll { answers: vec![], ..poll(false) }).is_empty());
    }

    #[test]
    fn accessible_label_parts_plural_and_closed() {
        i18n::apply(i18n::Preference::Fixed("en"), None);
        assert_eq!(accessible_label("A", Some(0), false), "A, 0 votes");
        assert_eq!(accessible_label("A", Some(1), false), "A, 1 vote");
        assert_eq!(accessible_label("A", Some(2), true), "A, 2 votes, selected");
        assert_eq!(accessible_label("A", None, false), "A");
        assert_eq!(accessible_label("A", None, true), "A, selected");
        i18n::apply(i18n::Preference::Fixed("it"), None);
        assert_eq!(accessible_label("A", Some(0), false), "A, 0 voti");
        assert_eq!(accessible_label("A", Some(1), false), "A, 1 voto");
        assert_eq!(accessible_label("A", Some(5), true), "A, 5 voti, selezionata");
        // Closed poll keeps the tally in the label even when it was anonymous, selected or not.
        let mut p = with_votes(&[3, 1], 4);
        p.disclosed = false;
        p.ended = true;
        let v = option_views(&p);
        assert_eq!(v[0].accessible, "O0, 3 voti, selezionata");
        assert_eq!(v[1].accessible, "O1, 1 voto");
        // Open and anonymous: no tally leaked to the screen reader.
        p.ended = false;
        assert_eq!(option_views(&p)[1].accessible, "O1");
    }

    #[test]
    fn visible_text_is_the_bare_option_text() {
        i18n::apply(i18n::Preference::Fixed("it"), None);
        for v in option_views(&with_votes(&[3, 1], 4)) {
            assert!(v.text.starts_with('O') && v.text.len() == 2, "{:?}", v.text);
            assert!(!v.text.contains("voti") && !v.text.contains("voto") && !v.text.contains("selezionata"));
            assert!(v.accessible.starts_with(&v.text) && v.accessible.len() > v.text.len());
        }
    }

    #[test]
    fn show_percent_matrix() {
        for (disclosed, ended, own, want) in [
            (true, false, false, false), // open, not voted
            (true, false, true, true),   // voted
            (true, true, false, true),   // closed
            (true, true, true, true),
            (false, false, false, false),
            (false, false, true, false), // anonymous and open: tally hidden even if voted
            (false, true, false, true),  // ended reveals
        ] {
            let mut p = poll(false);
            (p.disclosed, p.ended, p.answers[0].own) = (disclosed, ended, own);
            assert_eq!(show_percent(&p), want, "disclosed={disclosed} ended={ended} own={own}");
        }
    }
}
