//! What the call test of Settings needs from the server: two LiveKit tokens for a slot of its own.
//! Nothing is written to Matrix: no membership, no ring, no delayed event.

use std::time::Duration;

use matrix_domain::call::TestFailure;
use matrix_sdk::Client;
use tokio::time::timeout;

use super::{ringing, unique_id};

/// Two participants of one LiveKit room that nobody else is in.
pub struct TestAccess {
    pub sfu_url: String,
    /// One to listen, one to speak. Secrets: never log them.
    pub tokens: [String; 2],
}

/// Longest wait of each step. The SDK retries a failing request with growing pauses, so each step
/// has its own limit and reason: a token service that cannot reach LiveKit is not a silent homeserver.
const STEP: Duration = Duration::from_secs(15);

pub async fn test_access(client: &Client) -> Result<TestAccess, TestFailure> {
    access(client, STEP).await
}

async fn access(client: &Client, step: Duration) -> Result<TestAccess, TestFailure> {
    let sfu_url = timeout(step, ringing::transport(client))
        .await
        .map_err(|_| TestFailure::Unreachable)?
        .map_err(|error| {
            tracing::warn!(%error, "call test: homeserver not reached");
            TestFailure::Unreachable
        })??;
    // The token service asks for a room we are in; the slot keeps the test out of its call.
    let room = client
        .joined_rooms()
        .into_iter()
        .next()
        .ok_or(TestFailure::NoRoom)?;
    let slot = format!("m.call#test-{}", unique_id().ok_or(TestFailure::Token)?);
    let token = async || {
        let member = unique_id().ok_or(TestFailure::Token)?;
        client
            .rtc_livekit_get_token(
                sfu_url.clone(),
                room.room_id().to_owned(),
                slot.clone(),
                member,
                None,
            )
            .await
            .map(|response| response.jwt)
            .map_err(|error| {
                tracing::warn!(%error, "call test: no token");
                TestFailure::Token
            })
    };
    let tokens = timeout(step, async { Ok([token().await?, token().await?]) })
        .await
        .map_err(|_| TestFailure::Token)??;
    Ok(TestAccess { tokens, sfu_url })
}

#[cfg(test)]
#[path = "test_tests.rs"]
mod tests;
