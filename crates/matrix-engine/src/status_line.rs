//! Data of the status rows (join, invite, room rename…). The SDK timeline decides what happened;
//! the UI words it in the active language, when it draws. Names are display names, falling back
//! to the user ID.

/// What the SDK timeline item says happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Created,
    Invited,
    Joined,
    Left,
    Banned,
    Unbanned,
    Kicked,
    /// Creation of a direct chat.
    CreatedDirect,
    InvitationRejected,
    InvitationRevoked,
    /// Room name (empty = removed).
    RoomName(String),
    /// Room topic (empty = removed).
    RoomTopic(String),
    RoomAvatar,
    /// Previous display name of the member (None = had none), new one in `subject`.
    DisplayName { old: Option<String>, new: Option<String> },
    MemberAvatar,
    /// An RTC call notification: `mine` = we rang; `live` = it is the newest one and the call is still on.
    Call { mine: bool, live: bool, end: CallEnd },
}

/// How a call went, only as far as the loaded events tell.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum CallEnd {
    #[default]
    Unknown,
    Unanswered,
    Declined,
    /// Seconds from the answer to the first hang up, at least one.
    Lasted(u64),
}

/// One call membership event. `member` tells two devices of a user apart.
pub struct CallStep {
    pub sender: String,
    pub member: String,
    pub join: bool,
    /// A leave of a device whose media never connected.
    pub failed: bool,
    pub at_ms: u64,
}

/// The call rung at `rang_ms`, from the memberships up to the next ring; `steps` in time order.
pub fn call_end(caller: &str, rang_ms: u64, next_ring_ms: Option<u64>, declined: bool, steps: &[CallStep]) -> CallEnd {
    let until = next_ring_ms.unwrap_or(u64::MAX);
    let after = || steps.iter().filter(|s| s.at_ms >= rang_ms && s.at_ms < until);
    let caller_left = after().find(|s| !s.join && s.sender == caller);
    let never_connected = |member: &str| after().any(|s| !s.join && s.failed && s.member == member);
    // A join after the caller hung up answers nothing (it is the call back), nor does a device without media.
    let answer = after().find(|s| s.join && s.sender != caller && caller_left.is_none_or(|left| s.at_ms <= left.at_ms) && !never_connected(&s.member));
    match answer {
        _ if caller_left.is_some_and(|left| left.failed) => if declined { CallEnd::Declined } else { CallEnd::Unanswered },
        // No hang up seen: the duration is not known.
        Some(answer) => after()
            .find(|s| !s.join && s.at_ms >= answer.at_ms && (s.sender == caller || s.member == answer.member))
            .map_or(CallEnd::Unknown, |end| match (end.at_ms - answer.at_ms) / 1000 {
                // In and out within a second: nobody talked.
                0 => CallEnd::Unanswered,
                secs => CallEnd::Lasted(secs),
            }),
        None if declined => CallEnd::Declined,
        // Only the caller's hang up proves that we see this call's memberships.
        None if caller_left.is_some() => CallEnd::Unanswered,
        None => CallEnd::Unknown,
    }
}

#[cfg(test)]
mod call_tests {
    use super::*;

    fn step(sender: &str, join: bool, secs: u64) -> CallStep {
        CallStep { sender: sender.into(), member: format!("{sender}-phone"), join, failed: false, at_ms: secs * 1000 }
    }
    fn end(next: Option<u64>, declined: bool, steps: &[CallStep]) -> CallEnd {
        call_end("@a", 100_000, next.map(|s| s * 1000), declined, steps)
    }

    #[test]
    fn a_call_ends_as_its_memberships_say() {
        use CallEnd::*;
        let (ja, la, jb, lb) = (|t| step("@a", true, t), |t| step("@a", false, t), |t| step("@b", true, t), |t| step("@b", false, t));
        assert_eq!(end(None, false, &[ja(99), jb(105), lb(170), la(171)]), Lasted(65), "the callee hung up");
        assert_eq!(end(None, false, &[ja(99), jb(105), la(115)]), Lasted(10), "the caller hung up");
        assert_eq!(end(None, false, &[ja(99), jb(105)]), Unknown, "no hang up: no duration");
        assert_eq!(end(None, false, &[ja(99), la(130)]), Unanswered);
        assert_eq!(end(None, true, &[ja(99), la(101)]), Declined);
        assert_eq!(end(None, true, &[]), Declined, "the decline is its own proof");
        assert_eq!(end(None, false, &[]), Unknown, "no membership seen: nothing is made up");
        assert_eq!(end(None, false, &[ja(99)]), Unknown, "still ringing");
        assert_eq!(end(Some(200), false, &[la(130), jb(199), lb(260)]), Unanswered, "the call back is not an answer");
        assert_eq!(end(Some(200), false, &[jb(205), la(210)]), Unknown, "another call's events");
        let other = CallStep { sender: "@b".into(), member: "@b-laptop".into(), join: false, failed: false, at_ms: 108_000 };
        assert_eq!(end(None, false, &[jb(105), other, la(125)]), Lasted(20), "another device of theirs leaving ends nothing");
    }

    #[test]
    fn a_call_that_never_connected_has_no_duration() {
        use CallEnd::*;
        let (ja, la, jb, lb) = (|t| step("@a", true, t), |t| step("@a", false, t), |t| step("@b", true, t), |t| step("@b", false, t));
        let no_media = |s: CallStep| CallStep { failed: true, ..s };
        assert_eq!(end(None, false, &[ja(99), la(101)]), Unanswered, "the other never came in");
        assert_eq!(end(None, false, &[ja(99), jb(105), lb(112), la(130)]), Lasted(7), "both connected: the duration stays");
        assert_eq!(end(None, false, &[ja(99), jb(105), no_media(lb(120)), la(130)]), Unanswered, "their media never connected");
        assert_eq!(end(None, false, &[ja(99), jb(105), no_media(la(120))]), Unanswered, "ours never did");
        assert_eq!(end(None, false, &[ja(99), jb(105), la(110), no_media(lb(120))]), Unanswered, "we hung up while they were connecting");
        let laptop = |join, t| CallStep { member: "@b-laptop".into(), ..step("@b", join, t) };
        assert_eq!(end(None, false, &[jb(105), no_media(lb(108)), laptop(true, 110), laptop(false, 130), la(131)]), Lasted(20), "their other device got through");
    }

    /// «Call (00:00) 11:45» and «Unanswered call 11:45»: two rings, each read from its own events.
    #[test]
    fn two_attempts_in_a_minute_are_two_calls_without_a_duration() {
        let ms = |sender: &str, join, at_ms| CallStep { at_ms, ..step(sender, join, 0) };
        // In and out within the same second, as the old rows that carry no mark.
        let steps = [ms("@a", true, 99_000), ms("@b", true, 104_100), ms("@a", false, 104_600), ms("@a", true, 119_000), ms("@a", false, 150_000)];
        assert_eq!(call_end("@a", 100_000, Some(120_000), false, &steps), CallEnd::Unanswered);
        assert_eq!(call_end("@a", 120_000, None, false, &steps), CallEnd::Unanswered);
    }
}

/// Longest fallback taken from an ID before it is cut with an ellipsis.
const MAX_ID_LABEL: usize = 24;

/// Name shown in a status row: the display name; else the part of the mxid before the domain
/// (a bridge number, masked or not, shows as it is); else the whole ID. IDs are cut with «…».
/// No name and no ID gives an empty string. A name equal to the ID, or the SDK's «Unknown user» placeholder, counts as no name.
pub fn display_label(name: Option<&str>, id: &str) -> String {
    let (id, name) = (id.trim(), name.map(str::trim).unwrap_or_default());
    if !name.is_empty() && !name.eq_ignore_ascii_case(id) && !name.eq_ignore_ascii_case("unknown user") {
        return name.to_owned();
    }
    let local = id.trim_start_matches('@').split(':').next().unwrap_or_default();
    let pick = if local.is_empty() { id } else { local };
    if pick.is_empty() {
        return String::new(); // the UI words «someone»
    }
    if pick.chars().count() <= MAX_ID_LABEL {
        return pick.to_owned();
    }
    format!("{}…", pick.chars().take(MAX_ID_LABEL - 1).collect::<String>())
}

/// What a status row says, without any wording: `actor` did it to `subject` (the same person for
/// self-service changes), `reason` is the one given on the membership event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusRow {
    pub status: Status,
    /// Name of the actor; empty when there is none to show.
    pub actor: String,
    pub subject: String,
    pub reason: Option<String>,
}

/// A leave the SDK could not classify (`MembershipChange::None`, e.g. a backfilled event without
/// `prev_content`): the sender leaving is «Left», anyone else removing them is «Kicked».
pub fn unclassified_leave(sender_is_subject: bool) -> Status {
    if sender_is_subject { Status::Left } else { Status::Kicked }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_fallbacks() {
        let id = "@whatsapp_lid-123:example.com";
        assert_eq!(display_label(Some("Marco"), id), "Marco");
        assert_eq!(display_label(None, id), "whatsapp_lid-123");
        assert_eq!(display_label(Some(""), id), "whatsapp_lid-123");
        assert_eq!(display_label(Some(id), id), "whatsapp_lid-123");
        assert_eq!(display_label(Some("Unknown user"), id), "whatsapp_lid-123");
        assert_eq!(display_label(Some("+39••••••56"), id), "+39••••••56");
        assert_eq!(display_label(None, "@+39••••••56:example.com"), "+39••••••56");
        assert_eq!(display_label(None, ""), "");
        assert_eq!(display_label(None, "@:x.test"), "@:x.test");
        let long = display_label(None, "@whatsapp_lid-12345678901234567890:example.com");
        assert_eq!(long.chars().count(), MAX_ID_LABEL);
        assert!(long.ends_with('…') && !long.contains("example.com"));
    }
}
