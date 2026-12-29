//! A whole call against a disposable MatrixRTC server: sign in, sync like the app, send 440 Hz
//! beeps and record what comes back, decrypted.
//!
//! CALL_CREDS=<creds.json> CALL_SECONDS=90 [CALL_MUTE_AT=60] [CALL_WAV=heard.wav] [CALL_VIDEO=1] \
//!   [CALL_SHARE=1 [CALL_UNSHARE_AT=60]] \
//!   cargo test -p matrix-desktop --features calls --test call_media_live -- --ignored --nocapture

use std::collections::{BTreeMap, HashMap};
use std::f64::consts::TAU;
use std::time::{Duration, Instant};

use matrix_desktop::call::{self, Audio, CallEvent, PCM_FRAME, PCM_RATE, Screen};
use matrix_engine::sdk::room::MessagesOptions;
use matrix_engine::sdk::{Client, ruma::RoomId, sliding_sync::Version};
use matrix_engine::sdk_ui::sync_service::SyncService;
use tokio::sync::mpsc;

/// Beeps of a quarter second, like the other side's: noise suppression eats a constant tone.
fn beep(sample: usize) -> i16 {
    if (sample / 12_000) % 2 == 1 {
        return 0;
    }
    (12_000.0 * (TAU * 440.0 * sample as f64 / f64::from(PCM_RATE)).sin()) as i16
}

/// The loudest frequency between 100 and 3000 Hz (Goertzel over one-second blocks).
fn peak_hz(samples: &[i16]) -> u32 {
    let mut power = BTreeMap::<u32, f64>::new();
    for block in samples.as_chunks::<{ PCM_RATE as usize }>().0 {
        for hz in (100..3000).step_by(10) {
            let k = 2.0 * (TAU * f64::from(hz) / f64::from(PCM_RATE)).cos();
            let (mut a, mut b) = (0.0, 0.0);
            for &s in block {
                (a, b) = (f64::from(s) + k * a - b, a);
            }
            *power.entry(hz).or_default() += a * a + b * b - k * a * b;
        }
    }
    power
        .into_iter()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(0, |p| p.0)
}

fn write_wav(path: &str, samples: &[i16]) {
    let bytes = samples.len() as u32 * 2;
    let mut wav = [b"RIFF".as_slice(), &(36 + bytes).to_le_bytes(), b"WAVEfmt "].concat();
    for field in [16u32, 0x0001_0001, PCM_RATE, PCM_RATE * 2, 0x0010_0002] {
        wav.extend(field.to_le_bytes());
    }
    wav.extend(b"data");
    wav.extend(bytes.to_le_bytes());
    wav.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    std::fs::write(path, wav).unwrap();
}

#[tokio::test]
#[ignore = "needs a MatrixRTC server"]
async fn call_media_live() {
    call::install_crypto_provider();
    tracing_subscriber::fmt()
        .with_env_filter("matrix_engine=info,matrix_call=info,matrix_desktop=info")
        .init();
    let env = |name: &str| std::env::var(name).ok();
    let number = |name: &str| env(name).and_then(|s| s.parse::<u64>().ok());
    let creds = std::fs::read_to_string(env("CALL_CREDS").expect("CALL_CREDS")).unwrap();
    let creds: serde_json::Value = serde_json::from_str(&creds).unwrap();
    let user = env("CALL_USER").unwrap_or_else(|| "alice".into());
    let seconds = number("CALL_SECONDS").unwrap_or(60);

    let client = Client::builder()
        .homeserver_url(creds["homeserver_url"].as_str().unwrap())
        .disable_well_known_lookup(true)
        .build()
        .await
        .unwrap();
    client.set_sliding_sync_version(Version::Unstable);
    let password = creds["users"][&user]["password"].as_str().unwrap();
    client
        .matrix_auth()
        .login_username(&user, password)
        .send()
        .await
        .unwrap();
    let sync = SyncService::builder(client.clone()).build().await.unwrap();
    sync.start().await;
    let room_id = RoomId::parse(creds["room_id"].as_str().unwrap()).unwrap();
    let room = loop {
        if let Some(room) = client.get_room(&room_id)
            && room
                .latest_encryption_state()
                .await
                .is_ok_and(|s| s.is_encrypted())
        {
            break room;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };

    let (input, frames) = mpsc::channel(10);
    let (heard_in, mut heard) = mpsc::channel(1000);
    // CALL_DEVICES=1: the machine's microphone and speakers, as in the app; nothing is recorded here.
    let audio = if env("CALL_DEVICES").is_some() {
        drop((frames, heard_in)); // so the recorder below ends
        // CALL_MIC, CALL_SPEAKER, CALL_EC=0, CALL_NS=0, CALL_AGC=0, CALL_KBPS: the settings of the app.
        let on = |name: &str| env(name).as_deref() != Some("0");
        Audio::Devices(call::AudioSettings {
            microphone: env("CALL_MIC"),
            speaker: env("CALL_SPEAKER"),
            echo_cancellation: on("CALL_EC"),
            noise_suppression: on("CALL_NS"),
            auto_gain: on("CALL_AGC"),
            kbps: number("CALL_KBPS").map_or(48, |k| k as u32),
            ..Default::default()
        })
    } else {
        Audio::Pcm {
            input: frames,
            output: heard_in,
        }
    };
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(10));
        for frame in 0.. {
            tick.tick().await;
            let start = frame * PCM_FRAME;
            if input
                .send((start..start + PCM_FRAME).map(beep).collect())
                .await
                .is_err()
            {
                break;
            }
        }
    });
    let recorder = tokio::spawn(async move {
        let mut by_identity = HashMap::<String, Vec<i16>>::new();
        while let Some((identity, samples)) = heard.recv().await {
            by_identity.entry(identity).or_default().extend(samples);
        }
        by_identity
    });

    // CALL_VIDEO=1 (Linux): send a made-up camera and count the pictures of the other side.
    // CALL_SHARE=1 (Linux, Wayland with a ScreenCast portal): share the screen once somebody is there.
    let (video, share) = (env("CALL_VIDEO").is_some(), env("CALL_SHARE").is_some());
    let mut unshare_at = number("CALL_UNSHARE_AT");
    let (mut shared, mut unshared) = (0, 0);
    let screen = (video || share || env("CALL_WATCH").is_some()).then(|| {
        let mut screen = Screen::new(|| {});
        screen.camera = "videotestsrc is-live=true".into();
        screen
    });
    let mut look = tokio::time::interval(Duration::from_millis(100));
    let mut pictures = 0;
    let mut session = call::join_with(room.clone(), audio, screen.clone())
        .await
        .expect("join");
    let started = Instant::now();
    let at = |s: u64| tokio::time::Instant::from_std(started + Duration::from_secs(s));
    let mut mute_at = number("CALL_MUTE_AT");
    let mut leaving = false;
    let ended = loop {
        tokio::select! {
            event = session.events.recv() => {
                let event = event.expect("Ended before the channel closes");
                println!("[{:>3}s] {event:?}", started.elapsed().as_secs());
                if event == CallEvent::Connected && video {
                    session.camera(true).await;
                }
                if share && matches!(event, CallEvent::Participant { joined: true, .. }) {
                    session.share(true).await;
                }
                if let CallEvent::Ended(reason) = event {
                    break reason;
                }
            }
            _ = look.tick(), if screen.is_some() => {
                let new = screen.as_ref().and_then(|s| s.remote.take()).flatten();
                pictures += u32::from(new.is_some());
                match screen.as_ref().and_then(|s| s.share.take()) {
                    Some(Some(picture)) => {
                        if shared == 0 {
                            println!("[{:>3}s] shared screen {}x{}, first pixel {:?}", started.elapsed().as_secs(), picture.width, picture.height, &picture.rgba[..4]);
                        }
                        shared += 1;
                    }
                    Some(None) if shared > 0 => {
                        unshared += 1;
                        println!("[{:>3}s] shared screen gone", started.elapsed().as_secs());
                    }
                    _ => {}
                }
            }
            () = tokio::time::sleep_until(at(unshare_at.unwrap_or(0))), if unshare_at.is_some() => {
                unshare_at = None;
                println!("stopping the share");
                session.share(false).await;
            }
            () = tokio::time::sleep_until(at(mute_at.unwrap_or(0))), if mute_at.is_some() => {
                mute_at = None;
                println!("muting");
                session.mute(true).await;
            }
            () = tokio::time::sleep_until(at(seconds)), if !leaving => {
                leaving = true;
                println!("leaving");
                session.leave().await;
            }
        }
    };
    assert_eq!(ended, None, "call failed");
    println!("shared screen pictures of the others: {shared}, gone {unshared} time(s)");
    if video {
        println!("video pictures of the others: {pictures}");
        assert!(pictures > 50, "no video of the other side");
    }

    let mut kinds = BTreeMap::<String, u32>::new();
    let mut options = MessagesOptions::backward();
    options.limit = 100u32.into();
    for event in room.messages(options).await.unwrap().chunk {
        let mut kind = event.raw().get_field::<String>("type").unwrap().unwrap();
        let sticky = event.raw().get_field::<serde_json::Value>("msc4354_sticky");
        if sticky.unwrap().is_some() {
            kind.push_str(" (sticky)");
        }
        *kinds.entry(kind).or_default() += 1;
    }
    println!("room events: {kinds:?}");
    assert!(
        !kinds.keys().any(|k| k.starts_with("m.call.")),
        "legacy call events"
    );
    sync.stop().await;

    let by_identity = tokio::time::timeout(Duration::from_secs(5), recorder)
        .await
        .expect("media stopped")
        .unwrap();
    let mut loudest = Vec::new();
    for (identity, samples) in &by_identity {
        let audible = samples.iter().filter(|s| s.unsigned_abs() > 1000).count();
        let hz = peak_hz(samples);
        println!(
            "heard {identity}: {:.1} s, {:.1} s audible, peak {hz} Hz",
            samples.len() as f64 / f64::from(PCM_RATE),
            audible as f64 / f64::from(PCM_RATE)
        );
        if let Some(path) = env("CALL_WAV") {
            write_wav(&path, samples);
        }
        if audible > PCM_RATE as usize {
            loudest.push(hz);
        }
    }
    if let Some(expected) = number("CALL_EXPECT_HZ") {
        assert!(
            loudest
                .iter()
                .any(|hz| u64::from(*hz).abs_diff(expected) <= 30),
            "expected {expected} Hz, heard {loudest:?}"
        );
    }
}
