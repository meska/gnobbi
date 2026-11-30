//! Engine/domain texts shown in the UI are English catalog keys: translated at the call site (or by the
//! domain translator for notification bodies). One test per path, in the same process (global language).
use matrix_desktop::i18n::{self, Preference, t};
use matrix_domain::notifications::notification_body;
use matrix_engine::operations::{OperationError, space_error_line};
use matrix_engine::profile::ProfileError;

#[test]
fn engine_lines_and_notification_bodies_follow_the_language() {
    use ProfileError::*;
    let errors = [NameEmpty, NameTooLong, NotAllowed, FileUnreadable, FileTooLarge, FileInvalid, Network, Rejected];
    let lines = [OperationError::Forbidden, OperationError::Unavailable, OperationError::Transport].map(space_error_line);
    let upgrade_lines = [OperationError::Forbidden, OperationError::Unavailable, OperationError::Transport].map(matrix_engine::operations::upgrade_error_line);
    i18n::apply(Preference::Fixed("en"), None);
    assert_eq!(notification_body(None, true, false), "New messages");
    i18n::apply(Preference::Fixed("it"), None);
    for line in errors.map(ProfileError::message).into_iter().chain(lines).chain(upgrade_lines) {
        assert_ne!(t(line), line, "missing it row: {line}");
    }
    assert_eq!(notification_body(None, true, false), "Nuovi messaggi");
    assert_eq!(notification_body(None, true, true), "1 nuovo messaggio");
    // Every label `latest_event_text` (engine room_sync.rs) can give a chat-list preview: translated, never blank.
    for label in [
        "Image", "Voice message", "Location", "Message without text", "Sticker", "Poll",
        "Message deleted", "Encrypted message", "Call", "Room update", "New message",
    ] {
        let shown = matrix_desktop::row_text::preview_label(label);
        assert!(!shown.trim().is_empty() && (shown != label || label == "Sticker"), "no it translation: {label}");
    }
    assert_eq!(matrix_desktop::row_text::preview_label("Sticker · ciao"), "Sticker · ciao", "the sticker's own words are kept");
    assert_eq!(matrix_desktop::row_text::preview_label("ciao"), "ciao", "a normal text is left as it is");
    // The timeline never gets these words from the engine: a message that says «Call» stays «Call».
    for word in ["Call", "Poll", "Sticker", "New message", "Room update", "Message deleted", "Encrypted message"] {
        assert_eq!(matrix_desktop::row_text::engine_placeholder(word), word, "timeline text translated: {word}");
    }
    i18n::apply(Preference::Fixed("en"), None);
    assert_eq!(notification_body(None, true, false), "New messages");
}
