//! One side of an unencrypted call on a bare LiveKit SFU, to measure what the audio settings do:
//! side `a` is the app (devices and settings), side `b` sends a file and writes what it hears.
//!
//! SFU_URL=ws://… SFU_JWT=… SIDE=a|b SECONDS=20 \
//!   cargo test -p matrix-call --test audio_live -- --ignored --nocapture
//! a: CALL_MIC, CALL_SPEAKER (device names), CALL_EC=0, CALL_NS=0, CALL_AGC=0, CALL_KBPS.
//! b: SEND, HEARD (raw s16le, 48 kHz, mono).

use std::time::Duration;

use matrix_call::{Audio, AudioSettings, CallCommand, CallEvent, PCM_FRAME};
use tokio::sync::mpsc;

#[tokio::test]
#[ignore = "needs a LiveKit server and audio devices"]
async fn audio_live() {
    let env = |name: &str| std::env::var(name).ok();
    let number = |name: &str| env(name).and_then(|s| s.parse::<u32>().ok());
    let on = |name: &str| env(name).as_deref() != Some("0");
    let (input, frames) = mpsc::channel(10);
    let (heard_in, mut heard) = mpsc::channel::<(String, Vec<i16>)>(4000);
    let audio = if env("SIDE").as_deref() == Some("a") {
        println!("devices: {:?}", matrix_call::devices());
        drop((frames, heard_in)); // so the recorder below ends
        Audio::Devices(AudioSettings {
            microphone: env("CALL_MIC"),
            speaker: env("CALL_SPEAKER"),
            echo_cancellation: on("CALL_EC"),
            noise_suppression: on("CALL_NS"),
            auto_gain: on("CALL_AGC"),
            kbps: number("CALL_KBPS").unwrap_or(48),
        })
    } else {
        let send = env("SEND").map_or_else(Vec::new, |path| std::fs::read(path).unwrap());
        tokio::spawn(async move {
            let samples = send
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| i16::from_le_bytes(*b));
            let mut samples = samples.cycle();
            let mut tick = tokio::time::interval(Duration::from_millis(10));
            loop {
                tick.tick().await;
                let mut frame: Vec<i16> = samples.by_ref().take(PCM_FRAME).collect();
                frame.resize(PCM_FRAME, 0);
                if input.send(frame).await.is_err() {
                    break;
                }
            }
        });
        Audio::Pcm {
            input: frames,
            output: heard_in,
        }
    };
    let recorder = tokio::spawn(async move {
        let mut all = Vec::<u8>::new();
        while let Some((_, samples)) = heard.recv().await {
            all.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        }
        all
    });

    let (commands, mut events) = matrix_call::start(audio);
    let join = CallCommand::Join {
        sfu_url: env("SFU_URL").expect("SFU_URL"),
        jwt: env("SFU_JWT").expect("SFU_JWT"),
        encrypted: false,
    };
    commands.send(join).await.unwrap();
    let leave = tokio::time::sleep(Duration::from_secs(number("SECONDS").unwrap_or(20).into()));
    tokio::pin!(leave);
    let mut leaving = false;
    loop {
        tokio::select! {
            event = events.recv() => match event.expect("Ended first") {
                CallEvent::Ended(reason) => {
                    assert_eq!(reason, None);
                    break;
                }
                event => println!("{event:?}"),
            },
            () = &mut leave, if !leaving => {
                leaving = true;
                commands.send(CallCommand::Leave).await.unwrap();
            }
        }
    }
    let heard = recorder.await.unwrap();
    if let Some(path) = env("HEARD") {
        std::fs::write(path, heard).unwrap();
    }
}
