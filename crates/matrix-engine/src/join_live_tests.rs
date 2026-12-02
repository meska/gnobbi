// A member joins a room the owner has open: the sync's joined count, the members list (`operations::members`) and the
// history status row must all follow, on a real Synapse and Tuwunel (alice, bob are the disposable accounts).
// Included by auth_tests. Run: python3 tools/auth_smoke.py --filter disposable_join_live [--server tuwunel]   (on the CT)

/// Alice's side of the scene: the sliding sync the app runs, and one timeline kept open the whole time.
struct JoinScene {
    sync: crate::room_sync::RoomSync,
    client: matrix_sdk::Client,
    timelines: crate::room_sync::Timelines,
    scope: matrix_domain::RoomScope,
    joined: u64,
}

impl JoinScene {
    async fn open(alice: &AccountSession, rid: &str) -> Self {
        let client = alice.client.clone().unwrap();
        let mut scene = Self {
            sync: crate::room_sync::RoomSync::from_client(AccountId::new(61), client.clone()),
            client,
            timelines: Default::default(),
            scope: matrix_domain::RoomScope { account_id: AccountId::new(61), room_id: matrix_domain::RoomId::new(rid) },
            joined: 0,
        };
        scene.sync_until("room in the list with 1 member", |n| n == 1).await;
        scene.status_rows().await; // the panel is open on this room before anyone joins
        scene
    }

    /// Syncs until the room's joined count (what the members panel watches) satisfies `want`.
    async fn sync_until(&mut self, what: &str, want: impl Fn(u64) -> bool) {
        let start = std::time::Instant::now();
        while !want(self.joined) {
            assert!(start.elapsed() < std::time::Duration::from_secs(45), "timeout: {what}; joined={}", self.joined);
            for d in self.sync.sliding_round().await.unwrap() {
                if let crate::RoomListDiff::Upsert(r) = d
                    && r.scope == self.scope
                {
                    self.joined = r.info.joined_members;
                }
            }
        }
    }

    /// The members list exactly as the panel asks for it: (user id, name shown).
    async fn members(&self) -> Vec<(String, String)> {
        let list = crate::operations::members(&self.client, AccountId::new(61), &self.scope).await.unwrap();
        list.into_iter().map(|m| (m.user_id, m.name)).collect()
    }

    /// History status rows of the room as the app serves them: (status, subject as worded, avatar of the person shown).
    async fn status_rows(&self) -> Vec<(crate::status_line::Status, String, Option<String>)> {
        let (mut out, mut results) = crate::bounded(std::num::NonZeroUsize::new(4).unwrap());
        let mut views = crate::ViewRequests::new();
        let tag = views.start(self.scope.clone()).unwrap();
        let request = crate::history::HistoryRequest { tag, before: None, open: false };
        assert!(crate::room_sync::serve_history(&self.client, &self.timelines, AccountId::new(61), request, &mut out).await);
        let page = tokio::time::timeout(std::time::Duration::from_secs(20), results.recv()).await.expect("history page in 20 s").unwrap().page.unwrap();
        page.events.into_iter().filter_map(|e| e.status_row.map(|r| (r.status, r.subject, e.sender.avatar))).collect()
    }

    /// Waits (syncing) until a status row `status` about `subject` is in the history.
    async fn row(&mut self, status: crate::status_line::Status, subject: &str) -> Option<String> {
        let start = std::time::Instant::now();
        loop {
            let rows = self.status_rows().await;
            if let Some((_, _, avatar)) = rows.iter().find(|(s, who, _)| *s == status && who == subject) {
                return avatar.clone();
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(45), "timeout: no {status:?} row for {subject:?}; rows: {rows:?}");
            self.sync.sliding_round().await.unwrap();
        }
    }
}

/// Alice creates the room (public: a direct join leaves no invite, so the join has no `prev_content`).
async fn join_room(alice: &matrix_sdk::Client, public: bool) -> ruma::OwnedRoomId {
    use ruma::api::client::room::{Visibility, create_room::v3::{Request, RoomPreset}};
    let mut request = Request::new();
    request.preset = Some(if public { RoomPreset::PublicChat } else { RoomPreset::PrivateChat });
    request.visibility = Visibility::Private;
    alice.create_room(request).await.unwrap().room_id().to_owned()
}

#[test]
#[ignore = "requires disposable Synapse or Tuwunel; run by tools/auth_smoke.py"]
fn disposable_join_live_named_member_without_invite() {
    use crate::status_line::Status;
    let config = fixture();
    runtime().block_on(async {
        let (alice, bob) = (login(&config, "alice", 61).await, login(&config, "bob", 62).await);
        let bob_client = bob.client.clone().unwrap();
        bob_client.account().set_display_name(Some("Roberto Join")).await.unwrap();
        let avatar = "mxc://matrix-desktop.test/joinAvatar";
        bob_client.account().set_avatar_url(Some(avatar.try_into().unwrap())).await.unwrap();
        let rid = join_room(alice.client.as_ref().unwrap(), true).await;
        let mut scene = JoinScene::open(&alice, rid.as_str()).await;
        assert_eq!(scene.members().await.len(), 1);

        bob_client.join_room_by_id(&rid).await.unwrap();

        scene.sync_until("joined count 2 from the sync", |n| n == 2).await;
        let members = scene.members().await;
        assert_eq!(members.len(), 2, "members list after the join: {members:?}");
        assert!(members.iter().any(|(id, name)| id == "@bob:matrix-desktop.test" && name == "Roberto Join"), "{members:?}");
        let shown = scene.row(Status::Joined, "Roberto Join").await;
        println!("join row ok; avatar on the row: {shown:?}");
        assert_eq!(shown.as_deref(), Some(avatar), "the row carries bob's avatar");
    });
}

#[test]
#[ignore = "requires disposable Synapse or Tuwunel; run by tools/auth_smoke.py"]
fn disposable_join_live_member_without_display_name() {
    use crate::status_line::Status;
    let config = fixture();
    runtime().block_on(async {
        let (alice, bob) = (login(&config, "alice", 61).await, login(&config, "bob", 62).await);
        let bob_client = bob.client.clone().unwrap();
        println!("clear display name: {:?}", bob_client.account().set_display_name(None).await);
        println!("profile displayname after clear: {:?}", bob_client.account().get_display_name().await);
        let rid = join_room(alice.client.as_ref().unwrap(), true).await;
        let mut scene = JoinScene::open(&alice, rid.as_str()).await;

        bob_client.join_room_by_id(&rid).await.unwrap();

        scene.sync_until("joined count 2 from the sync", |n| n == 2).await;
        let members = scene.members().await;
        assert_eq!(members.len(), 2, "{members:?}");
        let (_, name) = members.iter().find(|(id, _)| id == "@bob:matrix-desktop.test").expect("bob in the list");
        assert!(!name.is_empty(), "a row without a name is blank");
        // No name: the row falls back to the part of the id before the domain, never blank.
        scene.row(Status::Joined, "bob").await;
    });
}

#[test]
#[ignore = "requires disposable Synapse or Tuwunel; run by tools/auth_smoke.py"]
fn disposable_join_live_invited_then_leaves_at_once() {
    use crate::status_line::Status;
    let config = fixture();
    runtime().block_on(async {
        let (alice, bob) = (login(&config, "alice", 61).await, login(&config, "bob", 62).await);
        let (alice_client, bob_client) = (alice.client.clone().unwrap(), bob.client.clone().unwrap());
        bob_client.account().set_display_name(Some("Roberto Leave")).await.unwrap();
        let rid = join_room(&alice_client, false).await;
        let mut scene = JoinScene::open(&alice, rid.as_str()).await;

        alice_client.get_room(&rid).unwrap().invite_user_by_id(bob_client.user_id().unwrap()).await.unwrap();
        bob_client.join_room_by_id(&rid).await.unwrap();
        scene.sync_until("joined count 2 from the sync", |n| n == 2).await;
        assert_eq!(scene.members().await.len(), 2);
        scene.row(Status::Joined, "Roberto Leave").await;

        bob_client.get_room(&rid).map_or_else(|| unreachable!("bob joined"), |r| r).leave().await.unwrap();

        scene.sync_until("joined count back to 1", |n| n == 1).await;
        let members = scene.members().await;
        assert_eq!(members.len(), 1, "bob is gone from the list: {members:?}");
        assert!(members.iter().all(|(id, _)| id != "@bob:matrix-desktop.test"));
        scene.row(Status::Left, "Roberto Leave").await;
    });
}
