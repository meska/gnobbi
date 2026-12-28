//! A voice call of one room: the signalling of matrix-engine wired to the media of matrix-call.

pub use matrix_call::{Audio, CallError, CallEvent, PCM_FRAME, PCM_RATE, install_crypto_provider};
use matrix_engine::sdk::Room;
use tokio::sync::mpsc;

use matrix_call::CallCommand;

enum Control {
    Mute(bool),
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

    /// `Ended` follows on `events`.
    pub async fn leave(&self) {
        let _ = self.control.send(Control::Leave).await;
    }
}

/// Join the call of `room`. Needs a running sync and a tokio runtime.
pub async fn join(room: Room, audio: Audio) -> Result<CallSession, CallError> {
    let (call, mut signalling) = matrix_engine::call::join(room).await?;
    let (media, mut media_events) = matrix_call::start(audio);
    let (control, mut controls) = mpsc::channel(4);
    let (events, out) = mpsc::channel(64);
    tokio::spawn(async move {
        let mut call = Some(call);
        let mut signalling_open = true;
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
                    Some(Control::Leave) | None => {
                        if let Some(call) = call.take() {
                            call.leave().await;
                        }
                    }
                },
                event = media_events.recv() => {
                    let event = event.unwrap_or(CallEvent::Ended(Some(CallError::Media)));
                    match event {
                        CallEvent::Connected => {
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
                        _ => {
                            let _ = events.try_send(event);
                        }
                    }
                }
            }
        }
    });
    Ok(CallSession {
        control,
        events: out,
    })
}
