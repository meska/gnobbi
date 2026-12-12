//! Live location (MSC3489), logic only: the SDK's `start_live_location_share` / `send_location_beacon` / `stop_live_location_share`
//! / `live_locations_observer` wrapped with the rules Gnobbi adds (durations, when to send, pause, who may). No drawing, no user
//! strings. A position is never written to a log, not even at debug level: the one log call (a failed stop) carries the error only.
//!
//! The rules are pure (`Session`, `beacon_due`, `distance_m`) and take the clock and the position as arguments, so they are tested
//! without a network; the `sdk` part below only wires them to a room.
use matrix_domain::Fix;

/// How long a share lasts; the only choices the user is offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareDuration {
    Min15,
    Hour1,
    Hour8,
}

impl ShareDuration {
    pub const ALL: [Self; 3] = [Self::Min15, Self::Hour1, Self::Hour8];

    /// The `timeout` of the `beacon_info` event, in milliseconds.
    pub const fn millis(self) -> u64 {
        match self {
            Self::Min15 => 15 * 60_000,
            Self::Hour1 => 60 * 60_000,
            Self::Hour8 => 8 * 60 * 60_000,
        }
    }

    /// When a share started at `start_ms` (ms since the Unix epoch) ends.
    pub const fn expires_at(self, start_ms: u64) -> u64 {
        start_ms.saturating_add(self.millis())
    }
}

/// A beacon goes out at least this often (ms)…
pub const BEACON_INTERVAL_MS: u64 = 30_000;
/// …or as soon as the user is farther than this (metres) from where the last one was sent.
pub const BEACON_MIN_DISTANCE_M: f64 = 20.0;
/// How often the sender looks at the clock and the position (ms).
pub const TICK_MS: u64 = 5_000;

/// Sending beacons is for phones; desktops only receive. Callers pass this to `Session::new` / `start`.
pub const PLATFORM_CAN_SEND: bool = cfg!(any(target_os = "android", target_os = "ios"));

/// Great-circle distance in metres (haversine, mean Earth radius): plenty for a 20 m threshold.
pub fn distance_m(a: &Fix, b: &Fix) -> f64 {
    let (la, lb) = (a.lat.to_radians(), b.lat.to_radians());
    let h = ((lb - la) / 2.).sin().powi(2) + la.cos() * lb.cos() * ((b.lon - a.lon).to_radians() / 2.).sin().powi(2);
    2. * 6_371_008.8 * h.sqrt().min(1.).asin()
}

/// Whether a beacon must be sent now: nothing sent yet, or `BEACON_INTERVAL_MS` passed, or farther than `BEACON_MIN_DISTANCE_M`.
/// `last` is (time ms, position) of the last beacon sent.
pub fn beacon_due(last: Option<&(u64, Fix)>, now_ms: u64, fix: &Fix) -> bool {
    match last {
        None => true,
        Some((at, from)) => now_ms.saturating_sub(*at) >= BEACON_INTERVAL_MS || distance_m(from, fix) > BEACON_MIN_DISTANCE_M,
    }
}

/// State of a share. `Ended` is final.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareState {
    Active,
    /// The app is not active and may not run in the background: no beacons until it is back.
    Paused,
    Ended,
}

/// What the sender must do after a `Session::tick`.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Nothing,
    /// Send this beacon, then call `Session::sent`.
    Send(Fix),
    /// The share expired: call `stop_live_location_share`.
    End,
}

/// The sending side of one share: expiry, pause and the send rule. Clock and position come in as arguments.
#[derive(Debug)]
pub struct Session {
    expires_ms: u64,
    can_send: bool,
    state: ShareState,
    last: Option<(u64, Fix)>,
}

impl Session {
    /// `can_send` false (desktop) makes `tick` never ask for a beacon.
    pub fn new(start_ms: u64, duration: ShareDuration, can_send: bool) -> Self {
        Self { expires_ms: duration.expires_at(start_ms), can_send, state: ShareState::Active, last: None }
    }

    pub fn state(&self) -> ShareState {
        self.state
    }

    pub fn expires_ms(&self) -> u64 {
        self.expires_ms
    }

    /// The app lifecycle: not active and no background permission pauses the share; coming back resumes it.
    pub fn set_app(&mut self, active: bool, background_allowed: bool) {
        if self.state != ShareState::Ended {
            self.state = if active || background_allowed { ShareState::Active } else { ShareState::Paused };
        }
    }

    /// The user stopped it (or the server said it is no longer live).
    pub fn stop(&mut self) {
        self.state = ShareState::Ended;
    }

    /// Records that the beacon for `fix` reached the server.
    pub fn sent(&mut self, now_ms: u64, fix: Fix) {
        self.last = Some((now_ms, fix));
    }

    /// What to do now. Expiry wins over everything; a paused share, a desktop or a missing position do nothing.
    pub fn tick(&mut self, now_ms: u64, fix: Option<&Fix>) -> Action {
        if self.state == ShareState::Ended {
            return Action::Nothing;
        }
        if now_ms >= self.expires_ms {
            self.state = ShareState::Ended;
            return Action::End;
        }
        match fix {
            Some(f) if self.can_send && self.state == ShareState::Active && beacon_due(self.last.as_ref(), now_ms, f) => Action::Send(f.clone()),
            _ => Action::Nothing,
        }
    }
}

/// One user's share as the room shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Received {
    pub user_id: String,
    /// Last position and when it was sent (ms since the Unix epoch); None until a beacon arrives.
    pub last: Option<(Fix, u64)>,
    pub expires_ms: u64,
    /// `Active` or `Ended`: a remote user's pause is not visible in the protocol, so `Paused` is only ever the own `Session`'s.
    pub state: ShareState,
}

/// Active until the `beacon_info` stops being live or its timeout passes.
pub fn received_state(live: bool, expires_ms: u64, now_ms: u64) -> ShareState {
    if live && now_ms < expires_ms { ShareState::Active } else { ShareState::Ended }
}

/// The newest reading of the phone, shared between the window (which writes it) and the share's task (which reads it).
/// A reading older than `LivePosition::FRESH_MS` counts as none, so a stale point is never sent as current.
#[derive(Clone, Default)]
pub struct LivePosition(std::sync::Arc<std::sync::Mutex<Option<(std::time::Instant, Fix)>>>);

impl LivePosition {
    pub const FRESH_MS: u128 = 60_000;

    pub fn set(&self, fix: Fix) {
        *self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((std::time::Instant::now(), fix));
    }

    pub fn get(&self) -> Option<Fix> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().filter(|(at, _)| at.elapsed().as_millis() < Self::FRESH_MS).map(|(_, f)| *f)
    }
}

#[cfg(feature = "sdk")]
pub use sdk::*;

#[cfg(feature = "sdk")]
mod sdk {
    use super::*;
    use crate::operations::OperationError;
    use futures_util::StreamExt;
    use matrix_sdk::{
        BeaconError, Room,
        live_locations_observer::{LiveLocationShare, LiveLocationsObserver},
        ruma::{
            UserId,
            events::{MessageLikeEventType, StateEventType, room::power_levels::RoomPowerLevels},
        },
    };
    use std::sync::{Arc, Mutex, PoisonError};

    /// Whether the user may start a share and send beacons here (`beacon_info` state event and `beacon` event, by the room's power
    /// levels). The UI hides the option when false.
    pub fn can_share(levels: &RoomPowerLevels, user: &UserId) -> bool {
        levels.user_can_send_state(user, StateEventType::BeaconInfo) && levels.user_can_send_message(user, MessageLikeEventType::Beacon)
    }

    /// `can_share` for a room, false when the levels are not known yet.
    pub async fn can_share_in(room: &Room) -> bool {
        match room.power_levels().await {
            Ok(levels) => can_share(&levels, room.own_user_id()),
            Err(_) => false,
        }
    }

    /// A share this device sends: dropping it stops the beacons (not the share on the server: use `stop`).
    pub struct LiveShare {
        room: Room,
        session: Arc<Mutex<Session>>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for LiveShare {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    impl LiveShare {
        pub fn state(&self) -> ShareState {
            self.session.lock().unwrap_or_else(PoisonError::into_inner).state()
        }

        pub fn expires_ms(&self) -> u64 {
            self.session.lock().unwrap_or_else(PoisonError::into_inner).expires_ms()
        }

        /// To call from the app lifecycle; see `Session::set_app`.
        pub fn set_app(&self, active: bool, background_allowed: bool) {
            self.session.lock().unwrap_or_else(PoisonError::into_inner).set_app(active, background_allowed);
        }

        /// Stops sending at once, then ends the share in the room. The sending stays stopped when the room refuses: the handle is kept
        /// and `stop` can be called again.
        pub async fn stop(&self) -> Result<(), OperationError> {
            self.session.lock().unwrap_or_else(PoisonError::into_inner).stop();
            self.task.abort();
            stop_room(&self.room).await
        }
    }

    /// The SDK's stop reads the user's `beacon_info` from the local store, which the sync fills: right after the start it is still
    /// missing (`NotFound`) or still the previous, stopped share (`NotLive`). Then the server is asked and the same content is sent
    /// with `live: false`; a network error is an `Err` the user can retry, never an `Ok` for a stop that was not sent.
    pub(crate) async fn stop_room(room: &Room) -> Result<(), OperationError> {
        let e = match room.stop_live_location_share().await {
            Ok(_) => return Ok(()),
            Err(e @ (BeaconError::NotFound | BeaconError::NotLive)) => e,
            Err(e) => {
                tracing::warn!("live location stop failed: {e}");
                return Err(stop_error(&e));
            }
        };
        match stop_from_server(room).await {
            Ok(done) => done.then_some(()).ok_or_else(|| stop_error(&e)),
            Err(e) => {
                tracing::warn!("live location stop failed: {e:?}");
                Err(e)
            }
        }
    }

    /// Reads the own `beacon_info` from the server and ends it. `Ok(false)`: the server has none (nothing to stop).
    async fn stop_from_server(room: &Room) -> Result<bool, OperationError> {
        use matrix_sdk::ruma::{api::client::state::get_state_event_for_key, events::beacon_info::BeaconInfoEventContent};
        let request = get_state_event_for_key::v3::Request::new(room.room_id().to_owned(), StateEventType::BeaconInfo, room.own_user_id().to_string());
        let response = match room.client().send(request).await {
            Ok(r) => r,
            Err(e) if e.as_client_api_error().is_some_and(|a| a.status_code.as_u16() == 404) => return Ok(false),
            Err(e) => return Err(stop_error_http(e.as_client_api_error())),
        };
        // An unreadable event is not live for anyone: nothing to stop.
        let Ok(mut content) = serde_json::from_str::<BeaconInfoEventContent>(response.event_or_content.get()) else { return Ok(false) };
        if content.live {
            content.stop();
            room.send_state_event_for_key(room.own_user_id(), content).await.map_err(|e| stop_error_http(e.as_client_api_error()))?;
        }
        Ok(true)
    }

    fn stop_error_http(api: Option<&matrix_sdk::ruma::api::error::Error>) -> OperationError {
        if api.is_some_and(|a| a.status_code.as_u16() == 403) { OperationError::Forbidden } else { OperationError::Transport }
    }

    /// What the user can act on: refused by the room (403), nothing to stop, or a network/server problem to retry.
    fn stop_error(e: &BeaconError) -> OperationError {
        let api = match e {
            BeaconError::Network(h) => h.as_client_api_error(),
            BeaconError::Other(h) => h.as_client_api_error(),
            _ => None,
        };
        match e {
            _ if api.is_some_and(|a| a.status_code.as_u16() == 403) => OperationError::Forbidden,
            BeaconError::NotFound | BeaconError::Redacted => OperationError::NotFound,
            BeaconError::Stripped => OperationError::Unavailable,
            _ => OperationError::Transport,
        }
    }

    /// Starts a share of `duration` in `room` and the task that sends the beacons. `can_send` is `PLATFORM_CAN_SEND` (a desktop gets
    /// `Unsupported`); the room must allow it (`Forbidden`). `clock` gives ms since the Unix epoch, `position` the latest known fix.
    pub async fn start(
        room: &Room,
        duration: ShareDuration,
        can_send: bool,
        clock: impl Fn() -> u64 + Send + 'static,
        mut position: impl FnMut() -> Option<Fix> + Send + 'static,
    ) -> Result<LiveShare, OperationError> {
        if !can_send {
            return Err(OperationError::Unsupported);
        }
        if !can_share_in(room).await {
            return Err(OperationError::Forbidden);
        }
        room.start_live_location_share(duration.millis(), None).await.map_err(|_| OperationError::Transport)?;
        let session = Arc::new(Mutex::new(Session::new(clock(), duration, can_send)));
        let task = tokio::spawn({
            let (room, session) = (room.clone(), session.clone());
            async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_millis(TICK_MS)).await;
                    let now = clock();
                    let action = session.lock().unwrap_or_else(PoisonError::into_inner).tick(now, position().as_ref());
                    match action {
                        Action::Nothing => {}
                        Action::Send(fix) => match room.send_location_beacon(fix.geo_uri()).await {
                            Ok(_) => session.lock().unwrap_or_else(PoisonError::into_inner).sent(now, fix),
                            // The share is over on the server (stopped elsewhere, expired, redacted): nothing left to send.
                            Err(BeaconError::NotLive | BeaconError::Redacted | BeaconError::Stripped | BeaconError::NotFound) => {
                                session.lock().unwrap_or_else(PoisonError::into_inner).stop();
                                break;
                            }
                            // A network error: the next tick tries again.
                            Err(_) => {}
                        },
                        Action::End => {
                            let _ = stop_room(&room).await;
                            break;
                        }
                    }
                }
            }
        });
        Ok(LiveShare { room: room.clone(), session, task })
    }

    /// The shares of a room, as `Received`, kept up to date by the SDK observer (alive as long as this is).
    pub struct Shares {
        observer: LiveLocationsObserver,
        updates: eyeball_im::VectorSubscriberBatchedStream<LiveLocationShare>,
    }

    fn received(s: &LiveLocationShare, now_ms: u64) -> Received {
        let expires_ms = u64::from(s.beacon_info.ts.get()).saturating_add(s.beacon_info.timeout.as_millis().try_into().unwrap_or(u64::MAX));
        Received {
            user_id: s.user_id.to_string(),
            last: s.last_location.as_ref().and_then(|l| Some((Fix::parse(&l.location.uri)?, u64::from(l.ts.get())))),
            expires_ms,
            state: received_state(s.beacon_info.is_live(), expires_ms, now_ms),
        }
    }

    pub fn room_of(client: &matrix_sdk::Client, scope: &matrix_domain::RoomScope) -> Option<Room> {
        client.get_room(<&matrix_sdk::ruma::RoomId>::try_from(scope.room_id.as_str()).ok()?)
    }

    /// The observed room's answer: its shares and what the user may do there.
    pub async fn shares_result(client: &matrix_sdk::Client, scope: matrix_domain::RoomScope, shares: Vec<Received>) -> crate::operations::OperationResult {
        let room = room_of(client, &scope);
        let can_share = match &room {
            Some(r) => can_share_in(r).await,
            None => false,
        };
        let own = room.map(|r| r.own_user_id().to_string()).unwrap_or_default();
        crate::operations::OperationResult::LiveShares { scope, can_share, own, shares }
    }

    pub async fn stop_unowned(client: &matrix_sdk::Client, scope: &matrix_domain::RoomScope) -> Result<(), OperationError> {
        let room = room_of(client, scope).ok_or(OperationError::Unavailable)?;
        stop_room(&room).await
    }

    /// `start` for a command: the room of the scope, the wall clock, and the share kept in `own` under its room.
    pub async fn start_in(
        client: &matrix_sdk::Client,
        account: matrix_domain::AccountId,
        scope: &matrix_domain::RoomScope,
        duration: ShareDuration,
        position: LivePosition,
        own: &mut std::collections::HashMap<String, LiveShare>,
    ) -> Result<(), OperationError> {
        let room = room_of(client, scope).filter(|_| scope.account_id == account).ok_or(OperationError::Unavailable)?;
        let clock = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        let share = start(&room, duration, PLATFORM_CAN_SEND, clock, move || position.get()).await?;
        own.insert(scope.room_id.as_str().to_owned(), share);
        Ok(())
    }

    impl Shares {
        pub async fn new(room: &Room) -> Self {
            let observer = room.live_locations_observer().await;
            let (_, updates) = observer.subscribe();
            Self { observer, updates }
        }

        /// The shares now, evaluated at `now_ms`.
        pub fn snapshot(&self, now_ms: u64) -> Vec<Received> {
            self.observer.subscribe().0.iter().map(|s| received(s, now_ms)).collect()
        }

        /// Waits for the next change and returns all the shares; None when the observer is gone.
        pub async fn next(&mut self, now_ms: u64) -> Option<Vec<Received>> {
            self.updates.next().await?;
            Some(self.snapshot(now_ms))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shared_position_is_the_newest_one_and_none_before_the_first() {
        let p = LivePosition::default();
        assert_eq!(p.get(), None);
        p.set(at(45., 9.));
        p.set(at(46., 9.));
        assert_eq!(p.clone().get(), Some(at(46., 9.)));
    }

    fn at(lat: f64, lon: f64) -> Fix {
        Fix::new(lat, lon, None).unwrap()
    }

    // 0.0001° of latitude ≈ 11.1 m.
    fn north(m: f64) -> Fix {
        at(45. + m / 111_195., 9.)
    }

    #[test]
    fn durations_are_15_minutes_1_hour_8_hours_and_end_at_start_plus_duration() {
        assert_eq!(ShareDuration::ALL.map(ShareDuration::millis), [900_000, 3_600_000, 28_800_000]);
        assert_eq!(ShareDuration::Hour1.expires_at(1_000), 3_601_000);
        assert_eq!(ShareDuration::Hour8.expires_at(u64::MAX), u64::MAX);
    }

    #[test]
    fn distance_matches_known_values() {
        assert!((distance_m(&at(0., 0.), &at(0., 1.)) - 111_195.).abs() < 100.);
        assert_eq!(distance_m(&at(45., 9.), &at(45., 9.)), 0.);
        assert!((distance_m(&at(90., 0.), &at(-90., 0.)) - 20_015_087.).abs() < 1_000.);
    }

    #[test]
    fn a_beacon_is_due_every_30_seconds_or_beyond_20_metres() {
        let last = (1_000, north(0.));
        assert!(beacon_due(None, 0, &north(0.)));
        assert!(!beacon_due(Some(&last), 1_000 + 29_999, &north(0.)));
        assert!(beacon_due(Some(&last), 1_000 + 30_000, &north(0.)));
        assert!(!beacon_due(Some(&last), 2_000, &north(19.)));
        assert!(!beacon_due(Some(&last), 2_000, &north(19.9)));
        assert!(beacon_due(Some(&last), 2_000, &north(20.5)));
        // a clock that went back does not panic and does not send by itself
        assert!(!beacon_due(Some(&last), 0, &north(0.)));
    }

    #[test]
    fn a_session_sends_once_then_waits_for_time_or_movement() {
        let mut s = Session::new(0, ShareDuration::Min15, true);
        let f = north(0.);
        assert_eq!(s.tick(1_000, Some(&f)), Action::Send(f.clone()));
        s.sent(1_000, f.clone());
        assert_eq!(s.tick(6_000, Some(&f)), Action::Nothing);
        assert_eq!(s.tick(6_000, Some(&north(25.))), Action::Send(north(25.)));
        assert_eq!(s.tick(31_000, Some(&f)), Action::Send(f.clone()));
        // a failed send is not recorded: the next tick asks again
        assert_eq!(s.tick(32_000, Some(&f)), Action::Send(f));
        assert_eq!(s.tick(32_000, None), Action::Nothing);
    }

    #[test]
    fn a_desktop_session_never_sends() {
        let mut s = Session::new(0, ShareDuration::Min15, false);
        assert_eq!(s.tick(1_000, Some(&north(0.))), Action::Nothing);
        assert_eq!(s.tick(900_000, Some(&north(0.))), Action::End);
    }

    #[test]
    fn expiry_ends_the_share_once() {
        let mut s = Session::new(10, ShareDuration::Min15, true);
        assert_eq!(s.expires_ms(), 900_010);
        assert_eq!(s.tick(900_009, None), Action::Nothing);
        assert_eq!(s.tick(900_010, Some(&north(0.))), Action::End);
        assert_eq!(s.state(), ShareState::Ended);
        assert_eq!(s.tick(900_011, Some(&north(0.))), Action::Nothing);
    }

    #[test]
    fn pause_follows_the_app_and_ended_is_final() {
        let mut s = Session::new(0, ShareDuration::Hour1, true);
        assert_eq!(s.state(), ShareState::Active);
        s.set_app(false, false);
        assert_eq!(s.state(), ShareState::Paused);
        assert_eq!(s.tick(1_000, Some(&north(0.))), Action::Nothing);
        s.set_app(false, true);
        assert_eq!(s.state(), ShareState::Active);
        s.set_app(false, false);
        s.set_app(true, false);
        assert_eq!(s.state(), ShareState::Active);
        assert!(matches!(s.tick(1_000, Some(&north(0.))), Action::Send(_)));
        s.stop();
        s.set_app(true, true);
        assert_eq!(s.state(), ShareState::Ended);
        assert_eq!(s.tick(2_000, Some(&north(0.))), Action::Nothing);
    }

    #[test]
    fn a_received_share_is_active_only_while_live_and_before_its_timeout() {
        assert_eq!(received_state(true, 100, 99), ShareState::Active);
        assert_eq!(received_state(true, 100, 100), ShareState::Ended);
        assert_eq!(received_state(false, 100, 0), ShareState::Ended);
    }

    #[cfg(feature = "sdk")]
    mod levels {
        use super::super::*;
        use matrix_sdk::ruma::{
            Int, UserId,
            events::{MessageLikeEventType, StateEventType, room::power_levels::*},
            room_version_rules::AuthorizationRules,
        };

        fn pl(state: i32, beacon: Option<i32>, users: &[(&str, i32)]) -> RoomPowerLevels {
            let rules = AuthorizationRules::V10;
            let mut c = RoomPowerLevelsEventContent::new(&rules);
            c.events.insert(StateEventType::BeaconInfo.into(), Int::from(state));
            if let Some(b) = beacon {
                c.events.insert(MessageLikeEventType::Beacon.into(), Int::from(b));
            }
            for (u, l) in users {
                c.users.insert(UserId::parse(*u).unwrap(), Int::from(*l));
            }
            RoomPowerLevels::new(c.into(), &rules, [])
        }

        #[test]
        fn sharing_needs_the_level_of_both_events() {
            let me = UserId::parse("@me:x").unwrap();
            assert!(can_share(&pl(0, None, &[]), &me));
            assert!(!can_share(&pl(50, None, &[]), &me));
            assert!(can_share(&pl(50, None, &[("@me:x", 50)]), &me));
            assert!(!can_share(&pl(0, Some(50), &[("@me:x", 49)]), &me));
            assert!(can_share(&pl(0, Some(50), &[("@me:x", 100)]), &me));
        }
    }
}
