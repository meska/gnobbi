//! Quali regole di accesso offre ogni room version.
#![cfg(feature = "sdk")]
use matrix_engine::{access::offered, sdk::ruma::RoomVersionId};

fn has_knock(v: Option<RoomVersionId>) -> bool {
    offered(v.as_ref()).iter().any(|r| r == "knock")
}

#[test]
fn knock_only_from_version_7() {
    for v in [RoomVersionId::V1, RoomVersionId::V6] {
        assert!(!has_knock(Some(v)));
    }
    for v in [RoomVersionId::V7, RoomVersionId::V9, RoomVersionId::V10, RoomVersionId::V11] {
        assert!(has_knock(Some(v)));
    }
}

#[test]
fn unknown_or_custom_version_hides_knock_but_keeps_the_basics() {
    let custom = RoomVersionId::try_from("org.example.custom").unwrap();
    for v in [None, Some(custom)] {
        assert_eq!(offered(v.as_ref()), ["public", "invite"]);
    }
    assert_eq!(offered(Some(&RoomVersionId::V10)), ["public", "knock", "invite"]);
}
