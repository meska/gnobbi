//! Calls: the signalling of matrix-engine wired to the media of matrix-call (`join`), and the
//! service that runs them for one account (`Account`), driven by the states of `call_state`.

pub use matrix_call::share::available as share_available;
pub use matrix_call::{
    Audio, AudioSettings, CallError, CallEvent, PCM_FRAME, PCM_RATE, Picture, Preview, Screen, cameras, devices,
    install_crypto_provider,
};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};

use matrix_engine::call::ringing;
use matrix_engine::room_sync::ClientJob;
use matrix_engine::sdk::{Client, Room, ruma::RoomId};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::call_state::{Cmd, Model, Output, Press, Share, SpeakerRoute, Update};

use matrix_call::CallCommand;

enum Control {
    Mute(bool),
    Camera(bool),
    Flip,
    Share(bool),
    Audio(AudioSettings),
    Leave,
}

/// A running call. Dropping it leaves.
pub struct CallSession {
    control: mpsc::Sender<Control>,
    /// Drain it until `Ended`.
    pub events: mpsc::Receiver<CallEvent>,
}

impl CallSession {
    pub async fn mute(&self, muted: bool) {
        let _ = self.control.send(Control::Mute(muted)).await;
    }

    pub async fn camera(&self, on: bool) {
        let _ = self.control.send(Control::Camera(on)).await;
    }

    /// The other camera of a phone.
    pub async fn flip_camera(&self) {
        let _ = self.control.send(Control::Flip).await;
    }

    /// Ask the system what to share, or stop sharing.
    pub async fn share(&self, on: bool) {
        let _ = self.control.send(Control::Share(on)).await;
    }

    /// Other devices or volumes than the ones the call started with.
    pub async fn audio(&self, settings: AudioSettings) {
        let _ = self.control.send(Control::Audio(settings)).await;
    }

    /// `Ended` follows on `events`.
    pub async fn leave(&self) {
        let _ = self.control.send(Control::Leave).await;
    }
}

/// Join the call of `room`. Needs a running sync and a tokio runtime.
pub async fn join(room: Room, audio: Audio) -> Result<CallSession, CallError> {
    join_with(room, audio, None).await
}

/// [`join`] with a `screen` for the video.
pub async fn join_with(room: Room, audio: Audio, screen: Option<Screen>) -> Result<CallSession, CallError> {
    let joined = matrix_engine::call::join(room).await?;
    Ok(wire(joined, audio, screen))
}

/// The media of a joined call.
fn wire(
    (call, mut signalling): (matrix_engine::call::Call, mpsc::Receiver<CallCommand>),
    audio: Audio,
    screen: Option<Screen>,
) -> CallSession {
    let (media, mut media_events) = matrix_call::start_with(audio, screen);
    let (control, mut controls) = mpsc::channel(4);
    let (events, out) = mpsc::channel(64);
    tokio::spawn(async move {
        let mut call = Some(call);
        let mut signalling_open = true;
        let mut connected = false;
        loop {
            tokio::select! {
                command = signalling.recv(), if signalling_open => {
                    // The signalling ended (our `Leave`, or the server's): the media follows.
                    signalling_open = command.is_some();
                    let _ = media.send(command.unwrap_or(CallCommand::Leave)).await;
                }
                control = controls.recv(), if call.is_some() => match control {
                    Some(Control::Mute(muted)) => {
                        let _ = media.send(CallCommand::Mute(muted)).await;
                    }
                    Some(Control::Camera(on)) => {
                        let _ = media.send(CallCommand::Camera(on)).await;
                    }
                    Some(Control::Flip) => {
                        let _ = media.send(CallCommand::FlipCamera).await;
                    }
                    Some(Control::Share(on)) => {
                        let _ = media.send(CallCommand::Share(on)).await;
                    }
                    Some(Control::Audio(settings)) => {
                        let _ = media.send(CallCommand::Audio(settings)).await;
                    }
                    Some(Control::Leave) | None => {
                        if let Some(call) = call.take() {
                            if !connected {
                                // Still on its way: without a reader the media stops and frees the devices now.
                                drop(media_events);
                                // `Ended` after the leave: the app going to the background waits for it.
                                call.leave().await;
                                let _ = events.send(CallEvent::Ended(None)).await;
                                break;
                            }
                            call.leave().await;
                        }
                    }
                },
                event = media_events.recv() => {
                    let event = event.unwrap_or(CallEvent::Ended(Some(CallError::Media)));
                    match event {
                        CallEvent::Connected => {
                            connected = true;
                            if let Some(call) = &call {
                                call.sfu_connected().await;
                            }
                            let _ = events.try_send(event);
                        }
                        CallEvent::Ended(_) => {
                            // The media may end first (SFU lost): take the membership away too.
                            if let Some(call) = call.take() {
                                call.leave().await;
                            }
                            let _ = events.send(event).await;
                            break;
                        }
                        // A state, not news: the bar must not keep a share that is not there.
                        CallEvent::Share(_) => {
                            let _ = events.send(event).await;
                        }
                        _ => {
                            let _ = events.try_send(event);
                        }
                    }
                }
            }
        }
    });
    CallSession {
        control,
        events: out,
    }
}

/// What a desktop plays while a call rings in: a second of the two-tone bell, two of silence.
pub fn ringtone(left: Duration) -> Vec<f32> {
    let rate = PCM_RATE as usize;
    (0..(left.as_secs_f32() * rate as f32) as usize)
        .map(|i| {
            if i % (3 * rate) >= rate {
                return 0.0;
            }
            let t = i as f32 / rate as f32 * std::f32::consts::TAU;
            0.15 * ((440.0 * t).sin() + (480.0 * t).sin())
        })
        .collect()
}

/// The calls of one account as the window holds them; the work runs beside its sync.
pub struct Account {
    pub model: Model,
    /// The video of the running call.
    pub screen: Screen,
    /// The sound settings in force, see [`Account::set_audio`].
    audio: AudioSettings,
    commands: mpsc::UnboundedSender<(Cmd, AudioSettings)>,
    updates: std_mpsc::Receiver<Update>,
}

impl Account {
    /// The job goes to the account's worker (`RoomListWorker::run_with_client`).
    pub fn new() -> (Self, ClientJob) {
        let (commands, inbox) = mpsc::unbounded_channel();
        let (outbox, updates) = std_mpsc::channel();
        let mut screen = Screen::new(matrix_engine::wake::now);
        // A made-up camera for tests (`videotestsrc is-live=true`).
        if let Ok(source) = crate::hooks::var("GNOBBI_CAMERA_SRC") {
            screen.camera = source;
        }
        let video = screen.clone();
        let job: ClientJob = Box::new(move |client| Box::pin(serve(client, video, inbox, outbox)));
        let account = Self {
            model: Model::default(),
            screen,
            audio: AudioSettings::default(),
            commands,
            updates,
        };
        (account, job)
    }

    /// The account's worker was started again (the app was away): take its service. The ring and the settings stay.
    pub fn adopt(&mut self, new: Account) {
        // What the old service said while the window did not run (a call that ended in the background).
        self.poll();
        (self.commands, self.updates, self.screen) = (new.commands, new.updates, new.screen);
        self.model.service_restarted();
    }

    fn ask(&mut self, cmd: Option<Cmd>) {
        let Some(cmd) = cmd else { return };
        let join = match cmd {
            Cmd::Join { id, .. } => Some(id),
            _ => None,
        };
        if self.commands.send((cmd, self.audio.clone())).is_err() {
            tracing::warn!("call command lost: the call service is gone");
            if let Some(id) = join {
                let event = CallEvent::Ended(Some(CallError::Media));
                self.model.update(Update::Media { id, event }, Instant::now());
            }
        }
    }

    pub fn start(&mut self, room: &str) {
        let cmd = self.model.start(room.to_owned(), Instant::now());
        self.ask(cmd);
    }

    /// Android: «Answer» was pressed on the ringing notification; `answer` then takes it.
    pub fn ring_pushed(&mut self, room: String, event: String, caller: String) {
        self.model.ring_pushed(room, event, caller, Instant::now());
    }

    pub fn answer(&mut self) {
        let cmd = self.model.answer(Instant::now());
        self.ask(cmd);
    }

    /// The call cannot begin (no microphone): see [`Model::refuse`].
    pub fn refuse(&mut self, room: Option<&str>, error: CallError) {
        self.model.refuse(room, error, Instant::now());
    }

    pub fn decline(&mut self) {
        let cmd = self.model.decline();
        self.ask(cmd);
    }

    pub fn watch(&mut self, rooms: Vec<String>) {
        let cmd = self.model.watch(rooms);
        self.ask(cmd);
    }

    pub fn press(&mut self, press: Press) {
        let cmd = self.model.press(press, Instant::now());
        self.ask(cmd);
    }

    /// The window goes away: nothing of the screen may keep going out unseen.
    pub fn stop_share(&mut self) {
        if matches!(self.model.share(), Share::Picking | Share::On) {
            self.press(Press::Share(false));
        }
    }

    /// Takes the settings as they are now: a call starts with them, and a running one gets its
    /// devices and volumes changed.
    pub fn set_audio(&mut self, audio: &AudioSettings) {
        if self.audio != *audio {
            self.audio.clone_from(audio);
            self.ask(Some(Cmd::Audio));
        }
    }

    pub fn test(&mut self) {
        let cmd = self.model.start_test();
        self.ask(cmd);
    }

    /// Take what the service said; `true` if anything may have changed.
    pub fn poll(&mut self) -> bool {
        let now = Instant::now();
        let mut changed = false;
        while let Ok(update) = self.updates.try_recv() {
            changed = true;
            let cmd = self.model.update(update, now);
            self.ask(cmd);
        }
        let before = (self.model.call.is_some(), self.model.ring.is_some());
        let cmd = self.model.tick(now);
        // A call given up stays on screen with its error.
        changed |= cmd.is_some();
        self.ask(cmd);
        changed || before != (self.model.call.is_some(), self.model.ring.is_some())
    }
}

#[derive(Clone)]
struct Outbox(std_mpsc::Sender<Update>);

impl Outbox {
    fn send(&self, update: Update) {
        if self.0.send(update).is_ok() {
            matrix_engine::wake::now();
        }
    }
}

async fn serve(
    client: Client,
    screen: Screen,
    mut commands: mpsc::UnboundedReceiver<(Cmd, AudioSettings)>,
    updates: std_mpsc::Sender<Update>,
) {
    let updates = Outbox(updates);
    // Dropped with this job: aborts the watches and hangs the call up.
    let mut tasks = JoinSet::new();
    let (probe, out) = (client.clone(), updates.clone());
    tasks.spawn(async move {
        let mut said = None;
        loop {
            let wait = match ringing::call_blocker(&probe).await {
                Ok(None) => return out.send(Update::Capable(true)),
                Ok(Some(why)) => {
                    // Once per cause, in the error log the user can send.
                    if said.replace(why) != Some(why) {
                        tracing::warn!("call button hidden, {why}");
                    }
                    // The server may be upgraded while the app runs.
                    60
                }
                Err(error) => {
                    tracing::warn!(%error, "call support of the server not known");
                    30
                }
            };
            tokio::time::sleep(Duration::from_secs(wait)).await;
        }
    });
    let mut rings = ringing::watch(&client);
    let mut calls = HashMap::<u64, mpsc::UnboundedSender<(Cmd, AudioSettings)>>::new();
    let mut watches = HashMap::<String, tokio::task::AbortHandle>::new();
    let room_of = |id: &str| client.get_room(&RoomId::parse(id).ok()?);
    loop {
        tokio::select! {
            Some(ring) = rings.recv() => {
                let event = ring.event_id.to_string();
                let caller = ring.room.get_member_no_sync(&ring.caller).await.ok().flatten();
                updates.send(Update::Ring {
                    room: ring.room.room_id().to_string(),
                    event: event.clone(),
                    left: ring.left,
                    caller: caller.map_or_else(|| ring.caller.localpart().to_owned(), |m| m.name().to_owned()),
                    group: ringing::group(&ring.room),
                });
                let out = updates.clone();
                tasks.spawn(async move {
                    ringing::over(&ring).await;
                    out.send(Update::RingOver { event });
                });
            }
            command = commands.recv() => match command {
                None => break,
                Some((Cmd::Audio, audio)) => {
                    for call in calls.values() {
                        let _ = call.send((Cmd::Audio, audio.clone()));
                    }
                }
                Some((Cmd::Test, _)) => {
                    tasks.spawn(test_call(client.clone(), updates.clone()));
                }
                Some((Cmd::Join { id, room, ring }, audio)) => match room_of(&room) {
                    Some(room) => {
                        let (control, controls) = mpsc::unbounded_channel();
                        calls.insert(id, control);
                        tasks.spawn(one_call(room, ring, audio, id, screen.clone(), controls, updates.clone()));
                    }
                    None => updates.send(Update::Media { id, event: CallEvent::Ended(Some(CallError::Keys)) }),
                },
                Some((command @ (Cmd::Mute { id, .. } | Cmd::Camera { id, .. } | Cmd::Flip { id } | Cmd::Share { id, .. } | Cmd::Speaker { id, .. } | Cmd::Leave { id }), _)) => {
                    if let Some(call) = calls.get(&id) {
                        let _ = call.send((command, AudioSettings::default()));
                    }
                }
                Some((Cmd::Watch { rooms }, _)) => {
                    watches.retain(|room, task| {
                        let keep = rooms.contains(room);
                        if !keep {
                            task.abort();
                        }
                        keep
                    });
                    for id in rooms {
                        if !watches.contains_key(&id) {
                            watches.insert(id.clone(), tasks.spawn(watch_room(client.clone(), id, updates.clone())));
                        }
                    }
                }
                Some((Cmd::Decline { room, event }, _)) => {
                    if let (Some(room), Ok(event)) = (room_of(&room), matrix_engine::sdk::ruma::EventId::parse(&event)) {
                        tasks.spawn(async move {
                            ringing::decline(&room, &event).await;
                        });
                    }
                }
            },
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
        }
    }
}

#[cfg(target_os = "android")]
pub use android::{ring_over, take_pushed_answer};

/// Android: the foreground service that keeps the microphone while the app is away and routes the
/// sound (`CallService.java`, only in `calls` packages). Dropping it stops it.
#[cfg(target_os = "android")]
mod android {
    use std::ffi::c_void;

    use jni::{
        Env,
        EnvUnowned,
        errors::{Error, LogErrorAndDefault},
        jni_sig, jni_str,
        objects::{JClass, JObject, JString, JValue},
    };

    use crate::notifications::parse_remote;
    use matrix_domain::{AccountId, RoomScope};
    use std::sync::Mutex;
    use std::time::Instant;

    /// «Answer» on the ringing notification, waiting for the window of its account.
    static ANSWER: Mutex<Option<(String, String, String, String, Instant)>> = Mutex::new(None);
    /// The room, ring event and caller to answer, when the pressed notification is of this account (`catalog`, `account`).
    pub fn take_pushed_answer(catalog: Option<AccountId>, account: AccountId) -> Option<(RoomScope, String, String)> {
        let mut answer = ANSWER.lock().unwrap_or_else(|e| e.into_inner());
        // A ring is over in 30 s: a longer wait (no account signed in) answers nothing.
        answer.take_if(|a| a.4.elapsed().as_secs() >= 30);
        let (tag, room, ..) = answer.as_ref()?;
        let (of, scope) = parse_remote(tag, room)?;
        let ours = of == catalog && scope == RoomScope { account_id: account, room_id: scope.room_id.clone() };
        ours.then(|| answer.take()).flatten().map(|(_, _, event, caller, _)| (scope, event, caller))
    }

    /// The ring of `event` stopped (caller gone, answered or refused elsewhere): the system stops ringing too.
    pub fn ring_over(event: &str) {
        call_java("net.meskatech.gnobbi.Calls", "ringOver", Some(event));
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Calls_nativeOnAnswer<'l>(
        mut env: EnvUnowned<'l>, _: JClass<'l>, account: JString<'l>, room: JString<'l>, event: JString<'l>, caller: JString<'l>,
    ) {
        env.with_env(|env| -> Result<(), Error> {
            let (account, room, event) = (account.try_to_string(env)?, room.try_to_string(env)?, event.try_to_string(env)?);
            let caller = caller.try_to_string(env)?;
            *ANSWER.lock().unwrap_or_else(|e| e.into_inner()) = Some((account, room, event, caller, Instant::now()));
            matrix_engine::wake::now();
            Ok(())
        })
        .resolve::<LogErrorAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Calls_nativeOnHangUp<'l>(_: EnvUnowned<'l>, _: JClass<'l>) {
        // The system (Telecom: a car, a watch, another call) hung the call up.
        super::HANG_UP.notify_waiters();
    }

    /// Run `f` with a class of the app and the `Context`; `method` names it in the log.
    fn with_java<T>(class: &str, method: &str, f: impl FnOnce(&mut Env, &JClass, &JObject) -> Result<T, Error>) -> Option<T> {
        let Ok(ctx) = std::panic::catch_unwind(ndk_context::android_context) else {
            return None;
        };
        // SAFETY: the VM pointer comes from android-activity; from_raw is idempotent.
        let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) };
        let res = vm.attach_current_thread(|env: &mut Env| -> Result<T, Error> {
            // SAFETY: the context is a global ref owned by android-activity; JObject has no Drop.
            let context = unsafe { JObject::from_raw(env, ctx.context().cast()) };
            let loader = env
                .call_method(
                    &context,
                    jni_str!("getClassLoader"),
                    jni_sig!("()Ljava/lang/ClassLoader;"),
                    &[],
                )?
                .l()?;
            let name = env.new_string(class)?;
            let class = env
                .call_method(
                    &loader,
                    jni_str!("loadClass"),
                    jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
                    &[JValue::from(&name)],
                )?
                .l()?;
            let class = env.cast_local::<JClass>(class)?;
            f(env, &class, &context)
        });
        res.map_err(|error| tracing::warn!(?error, method, "call into Java"))
            .ok()
    }

    /// Run one static method of a class of the app, with the `Context` and, when given, a string.
    fn call_java(class: &str, method: &'static str, text: Option<&str>) -> bool {
        with_java(class, method, |env, class, context| {
            let method = jni::strings::JNIString::from(method);
            match text {
                Some(text) => {
                    let text = env.new_string(text)?;
                    env.call_static_method(
                        class,
                        &method,
                        jni_sig!("(Landroid/content/Context;Ljava/lang/String;)V"),
                        &[JValue::from(context), JValue::from(&text)],
                    )?;
                }
                None => {
                    env.call_static_method(
                        class,
                        &method,
                        jni_sig!("(Landroid/content/Context;)V"),
                        &[JValue::from(context)],
                    )?;
                }
            }
            Ok(())
        })
        .is_some()
    }

    const SERVICE: &str = "net.meskatech.gnobbi.CallService";

    /// `CallService.output`: 0 earpiece, 1 loudspeaker, 2 anything else; negative: not running yet.
    pub(super) fn output() -> Option<super::Output> {
        let code = with_java(SERVICE, "output", |env, class, _| env.call_static_method(class, jni_str!("output"), jni_sig!("()I"), &[])?.i())?;
        match code {
            0 => Some(super::Output::Earpiece),
            1 => Some(super::Output::Speaker),
            2 => Some(super::Output::External),
            _ => None,
        }
    }

    pub(super) fn speaker(on: bool) {
        call_java(SERVICE, "speaker", Some(if on { "on" } else { "" }));
    }

    pub struct Service;

    impl Service {
        /// Returns once WebRTC has its `Context`, so the media may start.
        pub fn start(title: &str) -> Option<Self> {
            call_java(SERVICE, "start", Some(title)).then_some(Self)
        }
    }

    impl Drop for Service {
        fn drop(&mut self) {
            call_java(SERVICE, "stop", None);
        }
    }

    /// `CallService.nativeInit`: a thread Java entered, as WebRTC needs.
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_CallService_nativeInit(
        _env: *mut c_void,
        _class: *mut c_void,
        context: *mut c_void,
    ) {
        // SAFETY: Java passes a live Context; the VM is the one android-activity runs in.
        if !unsafe { matrix_call::init_android(ndk_context::android_context().vm(), context) } {
            tracing::warn!("call audio of Android not initialised");
        }
    }
}

/// Tells who is in the call of `room` until aborted.
async fn watch_room(client: Client, room: String, updates: Outbox) {
    let Ok(id) = RoomId::parse(&room) else {
        return;
    };
    // The window may ask before the sync has brought the room.
    let room = loop {
        if let Some(room) = client.get_room(&id) {
            break room;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    let mut people = matrix_engine::call::watch_participants(room.clone());
    let mut told = None;
    loop {
        let news = (matrix_engine::call::allowed(&room).await, people.borrow_and_update().clone());
        if told.as_ref() != Some(&news) {
            told = Some(news.clone());
            let (allowed, people) = news;
            updates.send(Update::Room { room: room.room_id().to_string(), allowed, people });
        }
        tokio::select! {
            changed = people.changed() => if changed.is_err() { break },
            // The power levels change without a word from the call.
            () = tokio::time::sleep(Duration::from_secs(4)) => {}
        }
    }
}

/// The calls of the process as their services run them, and those of them with the media up: what the iOS
/// lifecycle decides on, the window not running in the background.
static RUNNING: AtomicUsize = AtomicUsize::new(0);
static AUDIO: AtomicUsize = AtomicUsize::new(0);
static GIVEN_UP: AtomicU64 = AtomicU64::new(0);
static HANG_UP: tokio::sync::Notify = tokio::sync::Notify::const_new();

struct Count(&'static AtomicUsize);

impl Count {
    fn new(of: &'static AtomicUsize) -> Self {
        of.fetch_add(1, Ordering::AcqRel);
        Self(of)
    }
}

impl Drop for Count {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// (calls running, calls with their media up).
pub fn live() -> (usize, usize) {
    (RUNNING.load(Ordering::Acquire), AUDIO.load(Ordering::Acquire))
}

/// The app cannot keep the calls going: they are left, and end with an error.
pub fn give_up() {
    GIVEN_UP.fetch_add(1, Ordering::AcqRel);
    HANG_UP.notify_waiters();
}

/// Where the sound of the running call comes out; `None` on a desktop, which has nothing to choose.
fn output() -> Option<Output> {
    #[cfg(target_os = "ios")]
    return crate::voice_recorder::call_output();
    #[cfg(target_os = "android")]
    return android::output();
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    None
}

/// Force the loudspeaker, or leave the system's own route (headset, else earpiece).
fn set_speaker(_on: bool) {
    #[cfg(target_os = "ios")]
    crate::voice_recorder::call_speaker(_on);
    #[cfg(target_os = "android")]
    android::speaker(_on);
}

/// Resolves when the call is to be hung up from outside the window: by the system (Android) or by [`give_up`].
async fn hung_up() {
    HANG_UP.notified().await;
}

/// The others of a call as its service sees them. The window ends a one to one call by the same rules
/// (`call_state`), but it does not run in the background: without this the microphone would stay open.
#[derive(Default)]
struct Others {
    here: HashSet<String>,
    met: bool,
    unreachable: bool,
}

impl Others {
    /// `true`: the other one left, a one to one call is over.
    fn left(&mut self, event: &CallEvent) -> bool {
        match event {
            CallEvent::Participant { identity, joined: true } => {
                self.here.insert(identity.clone());
                self.met = true;
            }
            CallEvent::Participant { identity, joined: false } => {
                self.here.remove(identity);
                return self.met && self.here.is_empty();
            }
            CallEvent::Unreachable(unreachable) => self.unreachable = *unreachable,
            _ => {}
        }
        false
    }

    fn unanswered(&self) -> bool {
        !self.met && !self.unreachable
    }
}

async fn test_call(client: Client, updates: Outbox) {
    // As a call: WebRTC needs the Context the call service gives it.
    #[cfg(target_os = "android")]
    let Some(_service) = android::Service::start(crate::i18n::t("Call")) else {
        return updates.send(Update::Tested(Err(crate::call_state::TestFailure::Sfu)));
    };
    updates.send(Update::Tested(crate::call_test::run(client).await));
}

/// Run `step` of the connection unless the call is left meanwhile (`None`); sound settings that change are kept.
async fn unless_left<T>(
    step: impl Future<Output = T>,
    controls: &mut mpsc::UnboundedReceiver<(Cmd, AudioSettings)>,
    audio: &mut AudioSettings,
) -> Option<T> {
    tokio::pin!(step);
    loop {
        tokio::select! {
            done = &mut step => return Some(done),
            command = controls.recv() => match command {
                Some((Cmd::Audio, changed)) => *audio = changed,
                Some((Cmd::Leave { .. }, _)) | None => return None,
                // Nothing else can be pressed before the call is on.
                Some(_) => {}
            },
            () = hung_up() => return None,
        }
    }
}

async fn one_call(
    room: Room,
    ring: bool,
    audio: AudioSettings,
    id: u64,
    screen: Screen,
    mut controls: mpsc::UnboundedReceiver<(Cmd, AudioSettings)>,
    updates: Outbox,
) {
    let running = Count::new(&RUNNING);
    let given_up = GIVEN_UP.load(Ordering::Acquire);
    let report = |event| {
        // Left by us because the app could not go on: not a silent end.
        let event = match event {
            CallEvent::Ended(None) if GIVEN_UP.load(Ordering::Acquire) != given_up => CallEvent::Ended(Some(CallError::Media)),
            event => event,
        };
        updates.send(Update::Media { id, event });
    };
    let group = ringing::group(&room);
    if group {
        updates.send(Update::Group { id });
    }
    #[cfg(target_os = "android")]
    let Some(_service) = android::Service::start(crate::i18n::t("Call")) else {
        return report(CallEvent::Ended(Some(CallError::Media)));
    };
    // Declared before `session`, so it is given back after the media is gone.
    #[cfg(target_os = "ios")]
    let Ok(_audio) = crate::voice_recorder::call_session() else {
        return report(CallEvent::Ended(Some(CallError::Audio)));
    };
    let mut audio = audio;
    // Its own task: a join given up half way must still be left once the server has it.
    let mut joining = tokio::spawn(matrix_engine::call::join(room.clone()));
    let Some(joined) = unless_left(&mut joining, &mut controls, &mut audio).await else {
        tokio::spawn(async move {
            let _running = running;
            if let Ok(Ok((call, _commands))) = joining.await {
                call.leave().await;
            }
        });
        return report(CallEvent::Ended(None));
    };
    let mut session = match joined.unwrap_or(Err(CallError::Media)) {
        Ok(joined) => wire(joined, Audio::Devices(audio), Some(screen.clone())),
        Err(error) => return report(CallEvent::Ended(Some(error))),
    };
    let mut open = true;
    let mut rang = None;
    if ring {
        let mut changed = AudioSettings::default();
        match unless_left(ringing::ring(&room), &mut controls, &mut changed).await {
            Some(sent) => rang = sent,
            None => {
                open = false;
                session.leave().await;
            }
        }
        // Changed while the ring travelled.
        if open && changed != AudioSettings::default() {
            session.audio(changed).await;
        }
    }
    let mut waiting = rang.is_some();
    // Declared after `_audio`: dropped first, while the session of the call is still there.
    let mut route = SpeakerRoute::new(set_speaker);
    let mut camera = false;
    // The system moves the sound by itself (headset, its own picker): read it.
    let mut look = tokio::time::interval(Duration::from_millis(500));
    let refused = async {
        match rang {
            Some(event) => ringing::declined(room.clone(), event).await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(refused);
    let mut others = Others::default();
    let unanswered = tokio::time::sleep(crate::call_state::UNANSWERED);
    tokio::pin!(unanswered);
    let mut waited = false;
    let mut media_up = None;
    loop {
        tokio::select! {
            event = session.events.recv() => {
                let Some(event) = event else { break };
                let last = matches!(event, CallEvent::Ended(_));
                #[cfg(target_os = "ios")]
                if matches!(event, CallEvent::Connected | CallEvent::Participant { joined: true, .. }) {
                    crate::voice_recorder::call_route();
                    route.reapply();
                }
                if event == CallEvent::CameraFailed {
                    camera = false;
                }
                if event == CallEvent::Connected {
                    media_up.get_or_insert_with(|| Count::new(&AUDIO));
                }
                let over = others.left(&event) && !group;
                report(event);
                if last {
                    break;
                }
                if over && open {
                    open = false;
                    session.leave().await;
                }
            }
            command = controls.recv(), if open => match command {
                Some((Cmd::Mute { muted, .. }, _)) => session.mute(muted).await,
                Some((Cmd::Camera { on, .. }, _)) => {
                    camera = on;
                    session.camera(on).await;
                }
                Some((Cmd::Flip { .. }, _)) => session.flip_camera().await,
                Some((Cmd::Share { on, .. }, _)) => session.share(on).await,
                Some((Cmd::Audio, audio)) => session.audio(audio).await,
                Some((Cmd::Speaker { on, .. }, _)) => route.press(on),
                Some(_) | None => {
                    open = false;
                    session.leave().await;
                }
            },
            () = hung_up(), if open => {
                open = false;
                session.leave().await;
            }
            _ = look.tick(), if cfg!(any(target_os = "ios", target_os = "android")) => {
                if let Some(now) = output()
                    && let Some(output) = route.step(now, camera || screen.remote.showing() || screen.share.showing())
                {
                    updates.send(Update::Route { id, output });
                }
            }
            () = &mut refused, if waiting => {
                waiting = false;
                updates.send(Update::Declined { id });
                if !group && others.here.is_empty() && open {
                    open = false;
                    session.leave().await;
                }
            }
            () = &mut unanswered, if open && !waited => {
                waited = true;
                if !group && others.unanswered() {
                    open = false;
                    session.leave().await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window goes to the tray: a share being picked or shown is stopped, and only that.
    #[test]
    fn leaving_the_window_stops_the_share() {
        let (commands, mut sent) = mpsc::unbounded_channel();
        let (_keep, updates) = std_mpsc::channel();
        let mut account = Account {
            model: Model::default(),
            screen: Screen::new(|| {}),
            audio: AudioSettings::default(),
            commands,
            updates,
        };
        let now = Instant::now();
        let media = |event| Update::Media { id: 1, event };
        account.model.update(Update::Capable(true), now);
        account.start("!r");
        account.model.update(media(CallEvent::Connected), now);
        account.model.update(media(CallEvent::Participant { identity: "bob".into(), joined: true }), now);
        let _join = sent.try_recv();
        account.stop_share();
        assert!(sent.try_recv().is_err(), "nothing shared, nothing asked");
        for on in [false, true] {
            account.press(Press::Share(true));
            if on {
                account.model.update(media(CallEvent::Share(matrix_call::ShareState::Active)), now);
            }
            assert_eq!(account.model.share(), if on { Share::On } else { Share::Picking });
            assert_eq!(sent.try_recv().map(|(cmd, _)| cmd), Ok(Cmd::Share { id: 1, on: true }));
            account.stop_share();
            assert_eq!(sent.try_recv().map(|(cmd, _)| cmd), Ok(Cmd::Share { id: 1, on: false }));
            assert_eq!(account.model.share(), Share::Off);
        }
    }

    /// The service is gone (its worker was replaced or stopped): the bar says so instead of waiting.
    #[test]
    fn a_call_asked_of_a_service_that_is_gone_fails_at_once() {
        let (commands, _) = mpsc::unbounded_channel();
        let (_, updates) = std_mpsc::channel();
        let mut account = Account { model: Model::default(), screen: Screen::new(|| {}), audio: AudioSettings::default(), commands, updates };
        account.ring_pushed("!r:x".into(), "$e".into(), String::new());
        account.answer();
        assert_eq!(account.model.phase(Instant::now()), Some(crate::call_state::Phase::Failed(CallError::Media)));
    }

    /// Back from the background the window reads what the old service said: a call over in the meantime stays over.
    #[test]
    fn a_call_that_ended_in_the_background_is_not_said_failed() {
        let (commands, _sent) = mpsc::unbounded_channel();
        let (old, updates) = std_mpsc::channel();
        let mut account = Account { model: Model::default(), screen: Screen::new(|| {}), audio: AudioSettings::default(), commands, updates };
        account.model.update(Update::Capable(true), Instant::now());
        account.start("!r");
        old.send(Update::Media { id: 1, event: CallEvent::Ended(None) }).unwrap();
        account.adopt(Account::new().0);
        assert_eq!(account.model.phase(Instant::now()), None);
    }

    #[test]
    fn the_service_sees_a_one_to_one_call_is_over_without_the_window() {
        let person = |joined| CallEvent::Participant { identity: "bob".into(), joined };
        let mut others = Others::default();
        assert!(others.unanswered() && !others.left(&person(false)), "nobody was there yet");
        assert!(!others.left(&person(true)) && !others.unanswered());
        assert!(others.left(&person(false)));
        let mut others = Others::default();
        others.left(&CallEvent::Unreachable(true));
        assert!(!others.unanswered(), "as in the window: somebody may be there");
    }

    /// No route is ever told on a desktop, so the bar has no speaker button.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    #[test]
    fn a_desktop_has_no_speaker_to_choose() {
        assert_eq!(output(), None);
    }

    #[tokio::test]
    async fn hanging_up_does_not_wait_for_a_connection_that_hangs() {
        let (send, mut controls) = mpsc::unbounded_channel();
        let mut audio = AudioSettings::default();
        let changed = AudioSettings { kbps: 12, ..Default::default() };
        send.send((Cmd::Audio, changed.clone())).unwrap();
        send.send((Cmd::Leave { id: 1 }, AudioSettings::default())).unwrap();
        let step = unless_left(std::future::pending::<()>(), &mut controls, &mut audio);
        let left = tokio::time::timeout(Duration::from_secs(2), step).await;
        assert_eq!(left.ok(), Some(None));
        assert_eq!(audio, changed);
    }

    #[test]
    fn a_call_starts_with_the_sound_settings_in_force() {
        let (commands, mut sent) = mpsc::unbounded_channel();
        let (_, updates) = std_mpsc::channel();
        let mut account = Account {
            model: Model::default(),
            screen: Screen::new(matrix_engine::wake::now),
            audio: AudioSettings::default(),
            commands,
            updates,
        };
        account.audio.echo_cancellation = false;
        account.audio.kbps = 12;
        account.ring_pushed("!r:x".into(), "$e".into(), String::new());
        account.answer();
        let (cmd, audio) = sent.try_recv().unwrap();
        assert!(matches!(cmd, Cmd::Join { .. }), "{cmd:?}");
        assert_eq!(audio, account.audio);
    }

    #[test]
    fn a_change_of_the_sound_settings_reaches_the_service_once() {
        let (commands, mut sent) = mpsc::unbounded_channel();
        let (_, updates) = std_mpsc::channel();
        let mut account = Account { model: Model::default(), screen: Screen::new(matrix_engine::wake::now), audio: AudioSettings::default(), commands, updates };
        account.set_audio(&AudioSettings::default());
        assert!(sent.try_recv().is_err(), "nothing changed");
        let changed = AudioSettings { speaker: Some("Headset".into()), output_volume: 50, ..Default::default() };
        account.set_audio(&changed);
        account.set_audio(&changed);
        assert_eq!(sent.try_recv().ok(), Some((Cmd::Audio, changed)));
        assert!(sent.try_recv().is_err(), "once");
    }
}
