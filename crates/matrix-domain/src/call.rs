//! What the MatrixRTC signalling tells the media layer. SDK-free, so the media side needs no
//! Matrix dependency.

/// From signalling to media. `Debug` never shows the token or a key.
#[derive(Clone, PartialEq, Eq)]
pub enum CallCommand {
    /// Connect to the SFU.
    Join { sfu_url: String, jwt: String },
    /// Frame key of one participant (our own included: it encrypts what we publish).
    SetKey {
        identity: String,
        index: u8,
        key: Vec<u8>,
    },
    /// Disconnect. Always the last command.
    Leave,
}

impl std::fmt::Debug for CallCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Join { sfu_url, .. } => write!(f, "Join {{ sfu_url: {sfu_url:?} }}"),
            Self::SetKey {
                identity, index, ..
            } => write!(f, "SetKey {{ identity: {identity:?}, index: {index} }}"),
            Self::Leave => f.write_str("Leave"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallError {
    /// The server advertises no LiveKit transport.
    NoTransport,
    /// Sticky or delayed events are missing.
    ServerUnsupported,
    Token,
    Keys,
    Media,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_hides_secrets() {
        let join = CallCommand::Join {
            sfu_url: "wss://sfu".into(),
            jwt: "secret".into(),
        };
        let key = CallCommand::SetKey {
            identity: "id".into(),
            index: 1,
            key: vec![77; 4],
        };
        let shown = format!("{join:?} {key:?}");
        assert!(
            !shown.contains("secret") && !shown.contains("77"),
            "{shown}"
        );
    }
}
