//! Share extension spike: sends ONE file to ONE room with the same lite client as the notification extension (real crypto store,
//! in-memory state store). The room is brought in by a single sliding-sync pass that subscribes to it (no room list, no timeline);
//! `Room::send_attachment` then does what the app does: member list, keys query, Megolm session sharing, encrypted upload, event.
use crate::{Fail, lite_client};
use matrix_sdk::{
    attachment::AttachmentConfig,
    ruma::{
        RoomId, UInt,
        api::client::sync::sync_events::msc4186 as http,
        assign,
        events::{StateEventType, room::message::TextMessageEventContent},
    },
};
use serde_json::json;
use std::{
    ffi::{CStr, CString, c_char},
    path::Path,
    time::Duration,
};

/// Own holder name: the notification extension may run at the same time, and the lock is only exclusive between different holders.
const HOLDER: &str = "gnobbi-share";
/// The system lets a share extension live a long time, but the user is waiting: give up after this.
const BUDGET: Duration = Duration::from_secs(60);
/// Same cap as the iOS extension (the file is held whole in memory); checked here too so the FFI cannot be handed a bigger one.
const MAX_BYTES: u64 = 10 * 1024 * 1024;

/// Sends `file` (read whole: the extension caps size before calling) to `room_id`. Returns the event id.
pub fn send_image(
    dir: &Path,
    pass: &str,
    room_id: &str,
    file: &Path,
    filename: &str,
    mime: &str,
    caption: Option<&str>,
) -> Result<String, Fail> {
    let rid = <&RoomId>::try_from(room_id).map_err(|_| Fail::BadInput)?;
    let mime: mime::Mime = mime.parse().map_err(|_| Fail::BadInput)?;
    if std::fs::metadata(file).map_err(|_| Fail::BadInput)?.len() > MAX_BYTES {
        return Err(Fail::BadInput);
    }
    let data = std::fs::read(file).map_err(|_| Fail::BadInput)?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Fail::Net)?
        .block_on(async {
            tokio::time::timeout(BUDGET, async {
                let t0 = std::time::Instant::now();
                let phase = |what: &str| if std::env::var_os("GNOBBI_SHARE_TIMING").is_some() { eprintln!("{what}: {} ms", t0.elapsed().as_millis()) };
                let client = lite_client(dir, pass, HOLDER).await?;
                client
                    .set_sliding_sync_version(matrix_sdk::sliding_sync::Version::Unstable);
                client
                    .encryption()
                    .enable_cross_process_store_lock(HOLDER.into())
                    .await
                    .map_err(|_| Fail::Store)?;
                let ss = client
                    .sliding_sync("share")
                    .map_err(|_| Fail::Net)?
                    .with_to_device_extension(
                        assign!(http::request::ToDevice::default(), { enabled: true }),
                    )
                    .with_e2ee_extension(
                        assign!(http::request::E2EE::default(), { enabled: true }),
                    )
                    .poll_timeout(Duration::ZERO)
                    .network_timeout(Duration::from_secs(10))
                    .build()
                    .await
                    .map_err(|_| Fail::Net)?;
                phase("client+sync built");
                ss.add_room_subscriptions(
                    &[rid],
                    Some(assign!(http::request::RoomSubscription::default(), {
                        required_state: vec![
                            (StateEventType::RoomEncryption, String::new()),
                            (StateEventType::RoomMember, "$LAZY".into()),
                        ],
                        timeline_limit: UInt::from(0u32),
                    })),
                    false,
                );
                // Held until the block ends (also on error): matrix-sdk 0.20 locks the store only inside preshare_room_key
                // (room/mod.rs:2504), not around query_keys or encrypt_room_event_raw (room/futures.rs:418). Reentrant: the SDK's own take nests.
                let _lock = client
                    .encryption()
                    .spin_lock_store(Some(10_000))
                    .await
                    .map_err(|_| Fail::Store)?;
                ss.sync_once().await.map_err(|_| Fail::Net)?;
                phase("synced");
                let room = client.get_room(rid).ok_or(Fail::Net)?;
                let caption = caption
                    .filter(|c| !c.is_empty())
                    .map(TextMessageEventContent::plain);
                let sent = room
                    .send_attachment(filename, &mime, data, AttachmentConfig::new().caption(caption))
                    .await
                    .map_err(|_| Fail::Net)?;
                phase("sent");
                Ok(sent.event_id.to_string())
            })
            .await
            .unwrap_or(Err(Fail::Net))
        })
}

/// C ABI. 0 = `*out` is a malloc'd JSON `{"event_id": ...}`; else `*out` is NULL: 1 = bad input, 2 = network or server, 3 = account store (missing session, lock held too long). `caption` may be NULL. Free with `gnobbi_nse_free`.
///
/// # Safety
/// All string pointers valid NUL-terminated (`caption` may be NULL); `out` a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn gnobbi_share_send(
    data_dir: *const c_char,
    tag: *const c_char,
    pass: *const c_char,
    room: *const c_char,
    file: *const c_char,
    filename: *const c_char,
    mime: *const c_char,
    caption: *const c_char,
    out: *mut *mut c_char,
) -> i32 {
    unsafe { *out = std::ptr::null_mut() };
    let s = |p: *const c_char| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    let (dir, tag, pass, room, file, filename, mime) =
        (s(data_dir), s(tag), s(pass), s(room), s(file), s(filename), s(mime));
    let caption = (!caption.is_null()).then(|| s(caption));
    let r = std::panic::catch_unwind(|| {
        let dir = Path::new(&dir).join(crate::store_path(&tag).ok_or(Fail::BadInput)?);
        send_image(&dir, &pass, &room, Path::new(&file), &filename, &mime, caption.as_deref())
    });
    match r {
        Ok(Ok(event_id)) => {
            unsafe { *out = CString::new(json!({"event_id": event_id}).to_string()).unwrap_or_default().into_raw() };
            0
        }
        Ok(Err(Fail::Net)) => 2,
        Ok(Err(Fail::Store)) => 3,
        _ => 1,
    }
}

/// Test only: holds the cross-process crypto-store lock as `holder` (the app's is "main") for `secs`, to see how a send behaves meanwhile.
#[doc(hidden)]
pub fn hold_lock(dir: &Path, pass: &str, holder: &str, secs: u64) -> Result<(), Fail> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Fail::Net)?
        .block_on(async {
            let client = lite_client(dir, pass, holder).await?;
            client
                .encryption()
                .enable_cross_process_store_lock(holder.into())
                .await
                .map_err(|_| Fail::Store)?;
            let _guard = client
                .encryption()
                .spin_lock_store(Some(10_000))
                .await
                .map_err(|_| Fail::Store)?;
            tokio::time::sleep(Duration::from_secs(secs)).await;
            Ok(())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_file_over_cap_before_any_network() {
        let f = std::env::temp_dir().join(format!("gnobbi-share-cap-{}", std::process::id()));
        std::fs::File::create(&f).unwrap().set_len(MAX_BYTES + 1).unwrap();
        let r = send_image(Path::new("/nonexistent"), "", "!r:example.org", &f, "a.bin", "application/octet-stream", None);
        std::fs::remove_file(&f).ok();
        assert!(matches!(r, Err(Fail::BadInput)));
    }
}
