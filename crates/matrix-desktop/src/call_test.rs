//! The call test of Settings. No echo service exists on a Matrix homeserver or on LiveKit, so we
//! are both ends: two participants of a private slot, one sends a tone, the other must hear it.
//! It proves token, connection and media through the SFU from this network; not the microphone,
//! not the other person's network, not frame encryption.

use std::time::Duration;

use matrix_call::{Audio, CallCommand, CallEvent, PCM_FRAME, PCM_RATE};
use matrix_domain::call::TestFailure;
use matrix_engine::sdk::Client;
use tokio::sync::mpsc;
use tokio::time::{interval, timeout};

const CONNECT: Duration = Duration::from_secs(15);
const HEAR: Duration = Duration::from_secs(10);
/// Half a second of the tone, in 10 ms frames.
const HEARD: usize = 50;
/// A decoded frame at least this loud is the tone, not comfort noise.
const LOUD: u16 = 1000;

pub async fn run(client: Client) -> Result<(), TestFailure> {
    let access = matrix_engine::call::test_access(&client).await?;
    media(access.sfu_url, access.tokens).await
}

/// One participant: `commands` leaves when dropped.
struct End {
    commands: mpsc::Sender<CallCommand>,
    events: mpsc::Receiver<CallEvent>,
}

impl End {
    async fn connect(audio: Audio, sfu_url: String, jwt: String) -> Result<Self, TestFailure> {
        let (commands, events) = matrix_call::start(audio);
        let mut end = Self { commands, events };
        let join = CallCommand::Join {
            sfu_url,
            jwt,
            encrypted: false,
        };
        end.commands
            .send(join)
            .await
            .map_err(|_| TestFailure::Sfu)?;
        let connected = async {
            while let Some(event) = end.events.recv().await {
                match event {
                    CallEvent::Connected => return true,
                    CallEvent::Ended(_) => break,
                    _ => {}
                }
            }
            false
        };
        match timeout(CONNECT, connected).await {
            Ok(true) => Ok(end),
            _ => Err(TestFailure::Sfu),
        }
    }

    async fn leave(mut self) {
        let _ = self.commands.send(CallCommand::Leave).await;
        let _ = timeout(Duration::from_secs(5), async {
            while self.events.recv().await.is_some() {}
        })
        .await;
    }
}

fn loud(frame: &[i16]) -> bool {
    frame.iter().any(|s| s.unsigned_abs() >= LOUD)
}

/// 10 ms of a 440 Hz tone, the `n`th of it.
fn tone(n: usize) -> Vec<i16> {
    (n * PCM_FRAME..(n + 1) * PCM_FRAME)
        .map(|i| {
            let t = i as f32 / PCM_RATE as f32;
            (8000.0 * (std::f32::consts::TAU * 440.0 * t).sin()) as i16
        })
        .collect()
}

pub async fn media(sfu_url: String, [listen, speak]: [String; 2]) -> Result<(), TestFailure> {
    let (_silent, input) = mpsc::channel(1);
    let (output, mut heard) = mpsc::channel(64);
    let listener = End::connect(Audio::Pcm { input, output }, sfu_url.clone(), listen).await?;
    let (frames, input) = mpsc::channel(8);
    let (output, _unused) = mpsc::channel(1);
    let speaker = match End::connect(Audio::Pcm { input, output }, sfu_url, speak).await {
        Ok(speaker) => speaker,
        Err(failure) => {
            listener.leave().await;
            return Err(failure);
        }
    };
    let came_back = async {
        let mut tick = interval(Duration::from_millis(10));
        let (mut sent, mut got) = (0, 0);
        while got < HEARD {
            tokio::select! {
                _ = tick.tick() => {
                    let _ = frames.try_send(tone(sent));
                    sent += 1;
                }
                // Alone in the slot with the speaker: what arrives is what it sent.
                frame = heard.recv() => match frame {
                    Some((_, samples)) => got += usize::from(loud(&samples)),
                    None => return false,
                },
            }
        }
        true
    };
    let result = match timeout(HEAR, came_back).await {
        Ok(true) => Ok(()),
        _ => Err(TestFailure::Silence),
    };
    speaker.leave().await;
    listener.leave().await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tone_is_loud_and_silence_is_not() {
        assert!(loud(&tone(0)) && loud(&tone(7)));
        assert_eq!(tone(3).len(), PCM_FRAME);
        assert!(!loud(&[0; PCM_FRAME]) && !loud(&[LOUD as i16 - 1; 8]));
        assert!(loud(&[i16::MIN]));
    }

    /// It accepts TCP and then drops it: no SFU there.
    #[tokio::test]
    async fn an_sfu_out_of_reach_is_the_reason() {
        let sfu = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = sfu.local_addr().unwrap().port();
        std::thread::spawn(move || sfu.incoming().for_each(drop));
        let url = format!("ws://127.0.0.1:{port}");
        assert_eq!(
            media(url, ["a".into(), "b".into()]).await,
            Err(TestFailure::Sfu)
        );
    }
}
