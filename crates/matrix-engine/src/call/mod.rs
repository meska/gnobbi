//! MatrixRTC signalling and media keys for one call in one room; the media itself is elsewhere.
//!
//! Membership is a sticky `m.rtc.member` event (the SDK keeps the map of the others), leaving is
//! guaranteed by a delayed event, frame keys travel by encrypted to-device. No `m.call.*`.

mod ring;
pub mod ringing;
mod wire;
pub(crate) use wire::never_connected;

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::time::Duration;

use futures_util::StreamExt;
use matrix_domain::call::{CallCommand, CallError, Participant};
use matrix_sdk::Room;
use matrix_sdk::encryption::identities::Device;
use matrix_sdk::ruma::api::client::delayed_events::update_delayed_event::UpdateAction;
use matrix_sdk::ruma::api::client::rtc::RtcTransport;
use matrix_sdk::ruma::api::error::ErrorKind;
use matrix_sdk::ruma::events::AnyToDeviceEventContent;
use matrix_sdk::ruma::events::MessageLikeEventType;
use matrix_sdk::ruma::events::room::member::MembershipState;
use matrix_sdk::ruma::events::room::power_levels::RoomPowerLevels;
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{DeviceId, OwnedUserId, UserId};
use matrix_sdk_crypto::CollectStrategy;
use tokio::sync::{broadcast, mpsc, watch};
use tokio::time::{Instant, interval, sleep_until};

use ring::{Ring, Target};
use wire::{Member, ReceivedKey, Transport};

/// The longest the server keeps an event sticky.
const STICKY: Duration = Duration::from_secs(3600);
const RENEW: Duration = Duration::from_secs(45 * 60);
/// Delayed leave kept alive by us (Element Call's values).
const LEAVE_AFTER: Duration = Duration::from_secs(18);
const TICK: Duration = Duration::from_secs(4);
/// Delayed leave kept alive by the server watching the SFU.
const DELEGATED_LEAVE_AFTER: Duration = STICKY;
/// Other SFUs listened to in one call: members choose the URLs.
const MAX_REMOTE_SFUS: usize = 8;
/// Of them, those one user may bring in, or one member would take every place.
const SFUS_PER_SENDER: usize = 2;
/// A token of another server travels over federation; the SDK alone would retry for much longer.
const REMOTE_TOKEN: Duration = Duration::from_secs(15);
/// Keys that arrived before their sender's membership.
const EARLY_KEYS: usize = 64;
/// No sender may take more of them, or made-up member ids would push the others' keys out.
const EARLY_KEYS_PER_SENDER: usize = 8;

enum Control {
    SfuConnected,
    Leave,
}

/// A joined call. Dropping it leaves.
pub struct Call {
    control: mpsc::Sender<Control>,
    task: tokio::task::JoinHandle<()>,
}

impl Call {
    /// The media is connected to the SFU: hand the delayed leave over to the server.
    pub async fn sfu_connected(&self) {
        let _ = self.control.send(Control::SfuConnected).await;
    }

    pub async fn leave(self) {
        let _ = self.control.send(Control::Leave).await;
        let _ = self.task.await;
    }
}

/// Whether `user` may take part in a call: send its membership, and in an encrypted room the
/// envelope the server sees instead.
fn may_join(levels: &RoomPowerLevels, user: &UserId, encrypted: bool) -> bool {
    levels.user_can_send_message(user, MessageLikeEventType::from(wire::MEMBER_TYPE))
        && (!encrypted || levels.user_can_send_message(user, MessageLikeEventType::RoomEncrypted))
}

/// Not known counts as encrypted: a clear event is then not believed.
async fn encrypted(room: &Room) -> bool {
    room.latest_encryption_state()
        .await
        .map_or(true, |s| s.is_encrypted())
}

/// Whether the room's power levels let us start or enter its call.
pub async fn allowed(room: &Room) -> bool {
    let encrypted = encrypted(room).await;
    may_join(
        &room.power_levels_or_default().await,
        room.own_user_id(),
        encrypted,
    )
}

/// The call of `room` as the window shows it, joined or not: empty when no call runs. Who speaks
/// and who is muted comes from the media (`CallEvent`), by `identity`.
pub async fn participants(room: &Room) -> Vec<Participant> {
    let own = room.own_user_id();
    let own_device = room.client().device_id().map(ToOwned::to_owned);
    let encrypted = encrypted(room).await;
    let mut participants = Vec::new();
    for member in memberships(room, encrypted).await.into_values() {
        let Ok(user) = UserId::parse(&member.user_id) else {
            continue;
        };
        let profile = room.get_member_no_sync(&user).await.ok().flatten();
        participants.push(Participant {
            name: profile
                .as_ref()
                .map_or_else(|| user.localpart().to_owned(), |m| m.name().to_owned()),
            avatar: profile.and_then(|m| {
                crate::avatar::normalize_avatar(m.avatar_url().map(|u| u.to_string()))
            }),
            own: user == own
                && own_device
                    .as_ref()
                    .is_some_and(|d| d.as_str() == member.device_id),
            identity: member.identity,
            user_id: member.user_id,
        });
    }
    participants.sort_by(|a, b| (&a.name, &a.identity).cmp(&(&b.name, &b.identity)));
    participants
}

/// `participants`, kept up to date while the receiver lives. Needs a running sync.
pub fn watch_participants(room: Room) -> watch::Receiver<Vec<Participant>> {
    let (changes, out) = watch::channel(Vec::new());
    tokio::spawn(async move {
        let mut sticky = room.sticky_events().subscribe();
        // Also catches the memberships that expire and the people who leave the room.
        let mut tick = interval(TICK);
        loop {
            let now = participants(&room).await;
            changes.send_if_modified(|old| {
                let changed = *old != now;
                if changed {
                    *old = now;
                }
                changed
            });
            tokio::select! {
                () = changes.closed() => break,
                update = sticky.recv() => {
                    if matches!(update, Err(broadcast::error::RecvError::Closed)) {
                        break;
                    }
                }
                _ = tick.tick() => {}
            }
        }
    });
    out
}

async fn in_room(room: &Room, user_id: &UserId) -> bool {
    matches!(room.get_member(user_id).await, Ok(Some(m)) if *m.membership() == MembershipState::Join)
}

/// The joined members: live sticky events of senders who are still in the room and may take part.
/// In an encrypted room the server cannot enforce the latter: the power levels are ours to apply.
async fn memberships(room: &Room, encrypted: bool) -> HashMap<(String, String), Member> {
    let mut members = HashMap::new();
    let levels = room.power_levels_or_default().await;
    for event in room.sticky_events().live() {
        if event.key.event_type.to_string() != wire::MEMBER_TYPE {
            continue;
        }
        let Ok(Some(content)) = event.raw().get_field::<serde_json::Value>("content") else {
            continue;
        };
        let device = event
            .encryption_info()
            .and_then(|i| i.sender_device.as_ref())
            .map(|d| d.as_str());
        let sender = &event.key.sender;
        let Some(member) = wire::parse_member(sender.as_str(), content, device, encrypted) else {
            continue;
        };
        if may_join(&levels, sender, encrypted) && in_room(room, sender).await {
            members.insert((member.user_id.clone(), member.member_id.clone()), member);
        }
    }
    members
}

/// Somebody is in the call of `room`: `mine` counts our own devices too (the call we rang).
pub(crate) async fn running(room: &Room, mine: bool) -> bool {
    let own = room.own_user_id();
    memberships(room, encrypted(room).await).await.values().any(|m| mine || m.user_id != own.as_str())
}

/// Join the call of `room`. The commands must be drained: the first is `Join`, the last `Leave`.
/// Needs a running sync.
pub async fn join(room: Room) -> Result<(Call, mpsc::Receiver<CallCommand>), CallError> {
    let client = room.client();
    if !client
        .supports_sticky_events()
        .await
        .map_err(|_| CallError::ServerUnsupported)?
    {
        return Err(CallError::ServerUnsupported);
    }
    let sfu_url = client
        .fetch_rtc_transports()
        .await
        .map_err(|_| CallError::NoTransport)?
        .into_iter()
        .flatten()
        .find_map(|t| match t {
            RtcTransport::LiveKit(info) => Some(info.url),
            _ => None,
        })
        .ok_or(CallError::NoTransport)?;
    let user_id = client.user_id().ok_or(CallError::Keys)?.to_owned();
    let device_id = client.device_id().ok_or(CallError::Keys)?.to_owned();
    let encrypted = room
        .latest_encryption_state()
        .await
        .map_err(|_| CallError::Keys)?
        .is_encrypted();
    if !may_join(&room.power_levels_or_default().await, &user_id, encrypted) {
        return Err(CallError::NotAllowed);
    }
    let mut id = [0; 16];
    getrandom::fill(&mut id).map_err(|_| CallError::Keys)?;
    let member_id: String = id.iter().map(|b| format!("{b:02x}")).collect();
    let jwt = client
        .rtc_livekit_get_token(
            sfu_url.clone(),
            room.room_id().to_owned(),
            wire::SLOT_ID.to_owned(),
            member_id.clone(),
            None,
        )
        .await
        .map_err(|_| CallError::Token)?
        .jwt;
    let ring = if encrypted {
        Some(Ring::new(std::time::Instant::now()).map_err(|_| CallError::Keys)?)
    } else {
        None
    };

    // Listen before announcing ourselves: the keys may follow immediately.
    let sticky = room.sticky_events().subscribe();
    let to_device = client.subscribe_to_custom_to_device_messages(vec![wire::KEY_TYPE.into()]);
    let (keys_in, keys) = mpsc::channel(EARLY_KEYS);
    let room_id = room.room_id().to_string();
    let listener = tokio::spawn(async move {
        let mut to_device = std::pin::pin!(to_device);
        while let Some(message) = to_device.next().await {
            // No encryption info: sent in the clear, so anyone could have written it.
            let Some(info) = message.encryption_info else {
                continue;
            };
            let Some(device) = info.sender_device.as_deref() else {
                continue;
            };
            let Ok(event) = message.raw.deserialize_as_unchecked::<serde_json::Value>() else {
                continue;
            };
            if let Some(key) =
                wire::parse_key(&event, &room_id, info.sender.as_str(), device.as_str())
                && keys_in.send(key).await.is_err()
            {
                break;
            }
        }
    });

    let identity = wire::livekit_identity(user_id.as_str(), &member_id);
    let join = wire::join_content(user_id.as_str(), device_id.as_str(), &member_id, &sfu_url);
    let (commands, out) = mpsc::channel(256);
    let mut session = Session {
        room,
        user_id,
        device_id: device_id.to_string(),
        member_id,
        identity,
        sfu_url,
        join,
        remotes: HashMap::new(),
        refused: HashSet::new(),
        publishers: Vec::new(),
        ring,
        members: HashMap::new(),
        early: VecDeque::new(),
        delay_id: String::new(),
        connected: false,
        delegated: false,
        commands,
        listener,
    };
    // The leave is scheduled first: a membership must never exist without it.
    session.delay_id = session.schedule_leave(LEAVE_AFTER).await?;
    if session.send(&session.join).await.is_err() {
        session
            .update_delayed(&session.delay_id, UpdateAction::Cancel)
            .await
            .ok();
        return Err(CallError::ServerUnsupported);
    }
    let _ = session.commands.try_send(CallCommand::Join {
        sfu_url: session.sfu_url.clone(),
        jwt,
        encrypted,
    });
    session.publish_own_key();

    let (control, controls) = mpsc::channel(4);
    let task = tokio::spawn(session.run(controls, sticky, keys));
    Ok((Call { control, task }, out))
}

#[derive(Debug, PartialEq, Eq)]
enum Verdict<'a> {
    /// The LiveKit identity the key belongs to.
    Use(&'a str),
    WrongDevice,
    /// Its membership has not arrived yet.
    Hold,
    Drop,
}

/// A key counts only if the same device encrypted the membership it names; `member` is that
/// membership. Only people of the room may take a place in the buffer.
fn judge<'a>(member: Option<&'a Member>, key: &ReceivedKey, in_room: bool) -> Verdict<'a> {
    match member {
        Some(member) if member.device_id == key.device_id => Verdict::Use(&member.identity),
        Some(_) => Verdict::WrongDevice,
        None if in_room => Verdict::Hold,
        None => Verdict::Drop,
    }
}

/// Keep a key for later, dropping the oldest of its sender (then of anybody) when full.
fn hold(early: &mut VecDeque<ReceivedKey>, key: ReceivedKey) {
    let same = |k: &ReceivedKey| k.user_id == key.user_id;
    if early.iter().filter(|k| same(k)).count() >= EARLY_KEYS_PER_SENDER {
        if let Some(oldest) = early.iter().position(same) {
            early.remove(oldest);
        }
    } else if early.len() >= EARLY_KEYS {
        early.pop_front();
    }
    early.push_back(key);
}

/// Whether one more SFU, brought in by `sender`, is connected to.
fn admits(admitted: &HashMap<Transport, String>, sender: &str, url: &str, own_url: &str) -> bool {
    wire::may_connect(url, own_url)
        && admitted.len() < MAX_REMOTE_SFUS
        && admitted.values().filter(|s| *s == sender).count() < SFUS_PER_SENDER
}

struct Session {
    room: Room,
    user_id: OwnedUserId,
    device_id: String,
    member_id: String,
    identity: String,
    sfu_url: String,
    join: serde_json::Value,
    /// The other SFUs already asked for, with who brought each in.
    remotes: HashMap<Transport, String>,
    /// Those not connected to, so that it is said once.
    refused: HashSet<Transport>,
    /// What the media was last told of who publishes where.
    publishers: Vec<(String, String)>,
    /// `None` in a clear room: no frame encryption.
    ring: Option<Ring>,
    /// The others, by (user id, member id).
    members: HashMap<(String, String), Member>,
    early: VecDeque<ReceivedKey>,
    delay_id: String,
    /// The media reached the SFU at least once.
    connected: bool,
    delegated: bool,
    commands: mpsc::Sender<CallCommand>,
    listener: tokio::task::JoinHandle<()>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

impl Session {
    async fn run(
        mut self,
        mut controls: mpsc::Receiver<Control>,
        mut sticky: broadcast::Receiver<matrix_sdk_base::sticky::StickyEventsUpdate>,
        mut keys: mpsc::Receiver<ReceivedKey>,
    ) {
        let mut tick = interval(TICK);
        let mut renew = interval(RENEW);
        renew.tick().await;
        self.reconcile().await;
        // Every `break` on a server-side end: no renewal and no `announce_again` after it.
        loop {
            let switch_at = self
                .ring
                .as_ref()
                .and_then(Ring::switch_at)
                .map(Instant::from_std);
            tokio::select! {
                control = controls.recv() => match control {
                    Some(Control::SfuConnected) => {
                        self.connected = true;
                        self.delegate().await;
                    }
                    Some(Control::Leave) | None => break,
                },
                update = sticky.recv() => {
                    if matches!(update, Err(broadcast::error::RecvError::Closed)) {
                        break;
                    }
                    let removed = matches!(&update, Ok(u) if u.removed.iter().any(|r| self.is_own(&r.key)));
                    if removed || !self.reconcile().await {
                        break;
                    }
                }
                Some(key) = keys.recv() => self.receive(key).await,
                _ = tick.tick() => {
                    // shortcut: no automatic rejoin, the caller starts a new call.
                    // Also catches kicks, late device keys and sends that failed.
                    if (!self.delegated && !self.restart_leave().await) || !self.reconcile().await {
                        break;
                    }
                }
                _ = renew.tick() => {
                    if !self.alive().await {
                        break;
                    }
                    if self.send(&self.join).await.is_err() {
                        tracing::warn!("call membership not renewed");
                        renew.reset_after(TICK);
                    }
                }
                _ = sleep_until(switch_at.unwrap_or_else(Instant::now)), if switch_at.is_some() => {
                    if self.ring.as_mut().is_some_and(|r| r.switched(std::time::Instant::now())) {
                        self.publish_own_key();
                        // What changed while it travelled.
                        self.share_key().await;
                    }
                }
            }
        }
        // Also reached when the server ended the membership: the leave below then changes nothing.
        // A call whose media never connected says so in its leave, for the row in the chat; the
        // scheduled one cannot, its content was fixed before.
        if !self.connected
            && self
                .send(&wire::failed_leave_content(&self.member_id))
                .await
                .is_ok()
        {
            self.update_delayed(&self.delay_id, UpdateAction::Cancel)
                .await
                .ok();
        // Sending the scheduled leave is one request; the plain event is the fallback.
        } else if self
            .update_delayed(&self.delay_id, UpdateAction::Send)
            .await
            .is_err()
            && self
                .send(&wire::leave_content(&self.member_id))
                .await
                .is_err()
        {
            tracing::warn!("call leave not sent, the delayed leave will expire it");
        }
        let _ = self.commands.send(CallCommand::Leave).await;
    }

    fn is_own(&self, key: &matrix_sdk_base::sticky::StickyKey) -> bool {
        key.event_type.to_string() == wire::MEMBER_TYPE
            && key.sender == self.user_id
            && key.sticky_key == self.member_id
    }

    /// Our delayed leave fired: it is an ordinary update of our key, not a removal.
    fn ended(&self) -> bool {
        self.room.sticky_events().live().iter().any(|event| {
            self.is_own(&event.key)
                && matches!(event.raw().get_field::<serde_json::Value>("content"), Ok(Some(c)) if !wire::is_join(&c))
        })
    }

    /// Ask the server too before announcing again: its leave may not have been synced yet.
    async fn alive(&self) -> bool {
        !self.ended() && self.restart_leave().await
    }

    async fn send(&self, content: &serde_json::Value) -> matrix_sdk::Result<()> {
        self.room
            .send_raw(wire::MEMBER_TYPE, content)
            .with_sticky_duration(STICKY)
            .await?;
        Ok(())
    }

    async fn schedule_leave(&self, after: Duration) -> Result<String, CallError> {
        let content = wire::leave_content(&self.member_id);
        self.room
            .send_raw(wire::MEMBER_TYPE, &content)
            .with_sticky_duration(STICKY)
            .into_delayed(after)
            .await
            .map(|r| r.delay_id)
            .map_err(|_| CallError::ServerUnsupported)
    }

    async fn update_delayed(&self, delay_id: &str, action: UpdateAction) -> matrix_sdk::Result<()> {
        self.room
            .client()
            .update_delayed_event(delay_id.to_owned(), action, None)
            .await?;
        Ok(())
    }

    /// `false`: the server no longer has the delayed leave, so it was sent or lost.
    async fn restart_leave(&self) -> bool {
        match self
            .update_delayed(&self.delay_id, UpdateAction::Restart)
            .await
        {
            Ok(()) => true,
            Err(error) => !matches!(error.client_api_error_kind(), Some(ErrorKind::NotFound)),
        }
    }

    /// Without delegation we go on restarting the short delayed leave ourselves.
    async fn delegate(&mut self) {
        if self.delegated {
            return;
        }
        let Ok(long) = self.schedule_leave(DELEGATED_LEAVE_AFTER).await else {
            return;
        };
        let delegated = self
            .room
            .client()
            .rtc_livekit_delegate_delayed_leave(
                self.sfu_url.clone(),
                self.room.room_id().to_owned(),
                wire::SLOT_ID.to_owned(),
                self.member_id.clone(),
                long.clone(),
            )
            .await;
        match delegated {
            Ok(_) => {
                let short = std::mem::replace(&mut self.delay_id, long);
                self.update_delayed(&short, UpdateAction::Cancel).await.ok();
                self.delegated = true;
                tracing::info!("call delayed leave delegated to the server");
            }
            Err(error) => {
                tracing::warn!(%error, "call delayed leave not delegated");
                self.update_delayed(&long, UpdateAction::Cancel).await.ok();
            }
        }
    }

    fn publish_own_key(&self) {
        let Some(ring) = &self.ring else { return };
        let command = CallCommand::SetKey {
            identity: self.identity.clone(),
            index: ring.index,
            key: ring.key.to_vec(),
        };
        if self.commands.try_send(command).is_err() {
            tracing::warn!("call media is not reading its commands");
        }
    }

    /// `false`: the call is over for us.
    async fn reconcile(&mut self) -> bool {
        if self.ended() {
            tracing::warn!("call membership ended by the server");
            return false;
        }
        let mut members = memberships(&self.room, self.ring.is_some()).await;
        members.remove(&(self.user_id.to_string(), self.member_id.clone()));
        let mut newcomer = false;
        if members != self.members {
            for member in members.values().filter(|m| {
                !self
                    .members
                    .contains_key(&(m.user_id.clone(), m.member_id.clone()))
            }) {
                tracing::info!(user = %member.user_id, device = %member.device_id, "call member joined");
                newcomer = true;
            }
            for member in self
                .members
                .values()
                .filter(|m| !members.contains_key(&(m.user_id.clone(), m.member_id.clone())))
            {
                tracing::info!(user = %member.user_id, device = %member.device_id, "call member left");
            }
            self.members = members;
        }
        if newcomer {
            if !self.alive().await {
                tracing::warn!("call membership ended by the server");
                return false;
            }
            self.announce_again().await;
        }
        self.listen_elsewhere();
        for key in std::mem::take(&mut self.early) {
            self.receive(key).await;
        }
        self.share_key().await;
        true
    }

    /// A device created during the call cannot decrypt what we sent before it existed: send the
    /// membership and the leave again, so that the SDK shares the room key with it.
    async fn announce_again(&mut self) {
        if self.send(&self.join).await.is_err() {
            tracing::warn!("call membership not sent again");
            return;
        }
        if std::mem::take(&mut self.delegated) {
            self.delegate().await;
        }
        // Not delegated, or delegating again failed: back to the short leave.
        if !self.delegated
            && let Ok(fresh) = self.schedule_leave(LEAVE_AFTER).await
        {
            let old = std::mem::replace(&mut self.delay_id, fresh);
            self.update_delayed(&old, UpdateAction::Cancel).await.ok();
        }
    }

    /// Members publish on the SFU of their own server: ask a token for each, the way MSC4195
    /// says, and let the media subscribe there. Also when the URL is our own: the server of the
    /// publisher decides the LiveKit room.
    fn listen_elsewhere(&mut self) {
        let own = self.user_id.server_name();
        let elsewhere: Vec<(Transport, &Member)> = self
            .members
            .values()
            .filter_map(|m| Some((m.transport.clone()?, m)))
            .filter(|(t, _)| t.server_name != own || t.url != self.sfu_url)
            .collect();
        let mut publishers: Vec<(String, String)> = elsewhere
            .iter()
            .map(|(t, m)| (t.url.clone(), m.identity.clone()))
            .collect();
        publishers.sort();
        // Before the tokens: the media must know whom to expect when it connects.
        if publishers != self.publishers {
            let command = CallCommand::Publishers(publishers.clone());
            match self.commands.try_send(command) {
                Ok(()) => self.publishers = publishers,
                // Told again at the next tick.
                Err(_) => tracing::warn!("call media is not reading its commands"),
            }
        }
        for (transport, member) in elsewhere {
            // shortcut: asked once per call, a failure is not retried; the next call asks again.
            if self.remotes.contains_key(&transport) {
                continue;
            }
            let allowed = admits(
                &self.remotes,
                &member.user_id,
                &transport.url,
                &self.sfu_url,
            );
            if allowed {
                self.remotes
                    .insert(transport.clone(), member.user_id.clone());
            } else if !self.refused.insert(transport.clone()) {
                continue;
            }
            let (client, commands) = (self.room.client(), self.commands.clone());
            let (room_id, member_id) = (self.room.room_id().to_owned(), self.member_id.clone());
            tokio::spawn(async move {
                let Transport { server_name, url } = transport;
                let jwt = if allowed {
                    let token = client.rtc_livekit_get_token(
                        url.clone(),
                        room_id,
                        wire::SLOT_ID.to_owned(),
                        member_id,
                        Some(server_name.clone()),
                    );
                    match tokio::time::timeout(REMOTE_TOKEN, token).await {
                        Ok(Ok(response)) => Some(response.jwt),
                        Ok(Err(error)) => {
                            tracing::warn!(%server_name, %error, "no call token for another SFU");
                            None
                        }
                        Err(_) => {
                            tracing::warn!(%server_name, "call token for another SFU timed out");
                            None
                        }
                    }
                } else {
                    tracing::warn!(%server_name, "SFU of a call member not connected to");
                    None
                };
                let _ = commands
                    .send(CallCommand::Subscribe { sfu_url: url, jwt })
                    .await;
            });
        }
    }

    async fn receive(&mut self, key: ReceivedKey) {
        let member = self
            .members
            .get(&(key.user_id.clone(), key.member_id.clone()));
        let in_room = member.is_some()
            || match UserId::parse(&key.user_id) {
                Ok(sender) => in_room(&self.room, &sender).await,
                Err(_) => false,
            };
        match judge(member, &key, in_room) {
            Verdict::Use(identity) => {
                tracing::info!(user = %key.user_id, index = key.index, "call key received");
                let command = CallCommand::SetKey {
                    identity: identity.to_owned(),
                    index: key.index,
                    key: key.key,
                };
                if self.commands.try_send(command).is_err() {
                    tracing::warn!("call media is not reading its commands");
                }
            }
            Verdict::WrongDevice => {
                tracing::warn!(user = %key.user_id, "call key from another device than the member's, dropped")
            }
            Verdict::Hold => hold(&mut self.early, key),
            Verdict::Drop => {}
        }
    }

    async fn share_key(&mut self) {
        let Some(ring) = &mut self.ring else { return };
        let targets: BTreeSet<Target> = self
            .members
            .values()
            // A stale membership of this very device (killed, then rejoined) needs no key.
            .filter(|m| m.user_id != self.user_id.as_str() || m.device_id != self.device_id)
            .map(|m| (m.user_id.clone(), m.device_id.clone(), m.member_id.clone()))
            .collect();
        if let Err(error) = ring.follow(targets, std::time::Instant::now()) {
            // Never go on with a key a leaver holds.
            tracing::error!(%error, "no randomness for a new call key");
            return;
        }
        let missing = ring.missing();
        if missing.is_empty() {
            return;
        }
        let content = wire::key_content(
            self.room.room_id().as_str(),
            &self.member_id,
            &self.device_id,
            ring.index,
            &ring.key,
        );
        let mut devices: Vec<(Target, Device)> = Vec::new();
        for target in missing {
            if let Some(device) = find_device(&self.room, &target.0, &target.1).await {
                devices.push((target, device));
            }
        }
        if devices.is_empty() {
            return;
        }
        let Ok(content) = Raw::new(&content).map(Raw::cast_unchecked::<AnyToDeviceEventContent>)
        else {
            return;
        };
        let recipients = devices.iter().map(|(_, d)| d).collect();
        let sent = self
            .room
            .client()
            .encryption()
            .encrypt_and_send_raw_to_device(
                recipients,
                wire::KEY_TYPE,
                content,
                CollectStrategy::AllDevices,
            )
            .await;
        let failed = match sent {
            Ok(failed) => failed,
            Err(error) => {
                tracing::warn!(%error, "call key not sent");
                return;
            }
        };
        let Some(ring) = &mut self.ring else { return };
        for (target, _) in devices {
            if failed
                .iter()
                .any(|(u, d)| u.as_str() == target.0 && d.as_str() == target.1)
            {
                tracing::warn!(user = %target.0, device = %target.1, "call key not delivered");
            } else {
                tracing::info!(user = %target.0, device = %target.1, index = ring.index, "call key sent");
                ring.delivered(target);
            }
        }
    }
}

/// A device created during the call may be unknown yet: ask the server once.
async fn find_device(room: &Room, user_id: &str, device_id: &str) -> Option<Device> {
    let user_id = UserId::parse(user_id).ok()?;
    let device_id: &DeviceId = device_id.into();
    let encryption = room.client().encryption();
    if let Ok(Some(device)) = encryption.get_device(&user_id, device_id).await {
        return Some(device);
    }
    encryption.request_user_identity(&user_id).await.ok()?;
    encryption.get_device(&user_id, device_id).await.ok()?
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_sdk::ruma::events::room::power_levels::RoomPowerLevelsEventContent;

    fn key(user: &str, device: &str, member_id: &str) -> ReceivedKey {
        ReceivedKey {
            user_id: user.to_owned(),
            device_id: device.to_owned(),
            member_id: member_id.to_owned(),
            index: 0,
            key: vec![0; wire::KEY_LEN],
        }
    }

    fn levels(content: serde_json::Value) -> RoomPowerLevels {
        let content: RoomPowerLevelsEventContent = serde_json::from_value(content).unwrap();
        let version = matrix_sdk::ruma::room_version_rules::RoomVersionRules::V11;
        RoomPowerLevels::new(content.into(), &version.authorization, Vec::new())
    }

    #[test]
    fn joining_a_call_takes_the_power_to_send_its_events() {
        let user = matrix_sdk::ruma::user_id!("@a:x");
        let open = levels(serde_json::json!({}));
        assert!(may_join(&open, user, false) && may_join(&open, user, true));
        let no_calls = levels(serde_json::json!({ "events": { "m.rtc.member": 50 } }));
        assert!(!may_join(&no_calls, user, false) && !may_join(&no_calls, user, true));
        let moderator = levels(
            serde_json::json!({ "events": { "m.rtc.member": 50 }, "users": { "@a:x": 50 } }),
        );
        assert!(may_join(&moderator, user, true));
        // In an encrypted room the server only sees the encrypted envelope.
        let no_envelope = levels(serde_json::json!({ "events": { "m.room.encrypted": 50 } }));
        assert!(may_join(&no_envelope, user, false));
        assert!(!may_join(&no_envelope, user, true));
    }

    #[test]
    fn a_key_needs_the_device_of_its_membership() {
        let member = Member {
            user_id: "@a:x".into(),
            device_id: "DEV".into(),
            member_id: "m1".into(),
            identity: "id".into(),
            transport: None,
        };
        let good = key("@a:x", "DEV", "m1");
        assert_eq!(
            judge(None, &good, true),
            Verdict::Hold,
            "membership not here yet"
        );
        assert_eq!(judge(None, &good, false), Verdict::Drop, "not in the room");
        assert_eq!(judge(Some(&member), &good, true), Verdict::Use("id"));
        assert_eq!(
            judge(Some(&member), &key("@a:x", "OTHER", "m1"), true),
            Verdict::WrongDevice
        );
    }

    #[test]
    fn made_up_sfus_do_not_take_the_places_of_the_real_ones() {
        let transport = |url: &str| Transport {
            server_name: matrix_sdk::ruma::ServerName::parse("x.org").unwrap(),
            url: url.to_owned(),
        };
        let mut admitted = HashMap::new();
        let mut ask = |sender: &str, url: String| {
            let yes = admits(&admitted, sender, &url, "wss://own");
            if yes {
                admitted.insert(transport(&url), sender.to_owned());
            }
            yes
        };
        for n in 0..MAX_REMOTE_SFUS {
            assert!(!ask("@eve:x", format!("https://{n}")));
        }
        assert!(ask("@good:x", "wss://good".into()));
        assert!(ask("@eve:x", "wss://one".into()));
        assert!(ask("@eve:x", "wss://two".into()));
        assert!(!ask("@eve:x", "wss://three".into()), "third of one sender");
        for n in 3..MAX_REMOTE_SFUS {
            assert!(ask(&format!("@u{n}:x"), format!("wss://{n}")));
        }
        assert!(!ask("@late:x", "wss://late".into()), "eight in all");
    }

    #[test]
    fn one_sender_cannot_push_out_the_others_early_keys() {
        let mut early = VecDeque::new();
        hold(&mut early, key("@honest:x", "DEV", "m1"));
        for n in 0..EARLY_KEYS {
            hold(&mut early, key("@eve:x", "E", &format!("fake{n}")));
        }
        assert_eq!(early.len(), 1 + EARLY_KEYS_PER_SENDER);
        assert_eq!(early[0].member_id, "m1");
        assert_eq!(
            early.back().unwrap().member_id,
            format!("fake{}", EARLY_KEYS - 1)
        );
    }
}
