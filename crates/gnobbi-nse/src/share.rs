//! Share extension spike: sends ONE file to ONE room with the same lite client as the notification extension (real crypto store,
//! in-memory state store). The room is brought in by a single sliding-sync pass that subscribes to it (no room list, no timeline);
//! `Room::send_attachment` then does what the app does: member list, keys query, Megolm session sharing, encrypted upload, event.
use crate::{Fail, lite_client};
use matrix_sdk::{
    attachment::{AttachmentConfig, AttachmentInfo, BaseFileInfo, BaseImageInfo, BaseVideoInfo},
    ruma::{
        RoomId,
        events::room::message::TextMessageEventContent,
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
    send(dir, pass, room_id, file, filename, mime, caption, None).map(|(event_id, _)| event_id)
}

/// [`send_image`]; `picture` = Some(the other user of a direct chat, None in a group) also reads the room's picture afterwards.
#[allow(clippy::too_many_arguments)]
fn send(
    dir: &Path,
    pass: &str,
    room_id: &str,
    file: &Path,
    filename: &str,
    mime: &str,
    caption: Option<&str>,
    picture: Option<Option<String>>,
) -> Result<(String, Option<Vec<u8>>), Fail> {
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
            let (event_id, client) = tokio::time::timeout(BUDGET, async {
                let t0 = std::time::Instant::now();
                let phase = |what: &str| if std::env::var_os("GNOBBI_SHARE_TIMING").is_some() { eprintln!("{what}: {} ms", t0.elapsed().as_millis()) };
                crate::with_room(dir, pass, HOLDER, rid, async |room| {
                    phase("synced");
                    let info = info(&mime, data.len());
                    let caption = caption
                        .filter(|c| !c.is_empty())
                        .map(TextMessageEventContent::plain);
                    let sent = room
                        .send_attachment(filename, &mime, data, AttachmentConfig::new().caption(caption).info(info))
                        .await
                        .map_err(|_| Fail::Net)?;
                    phase("sent");
                    Ok((sent.event_id.to_string(), room.client()))
                })
                .await?
            })
            .await
            .unwrap_or(Err(Fail::Net))?;
            // Outside the budget of the send: a slow picture must never report a sent file as failed.
            let picture = match picture {
                Some(peer) => crate::room_picture(&client, room_id, peer.as_deref()).await,
                None => None,
            };
            Ok((event_id, picture))
        })
}

/// Declared size: without it a receiver (Gnobbi too) shows a download button instead of the picture.
fn info(mime: &mime::Mime, len: usize) -> AttachmentInfo {
    let size = matrix_sdk::ruma::UInt::new(len as u64);
    match mime.type_() {
        mime::IMAGE => AttachmentInfo::Image(BaseImageInfo { size, ..Default::default() }),
        mime::VIDEO => AttachmentInfo::Video(BaseVideoInfo { size, ..Default::default() }),
        _ => AttachmentInfo::File(BaseFileInfo { size }),
    }
}

/// C ABI. 0 = `*out` is a malloc'd JSON `{"event_id": ...}`; else `*out` is NULL: 1 = bad input, 2 = network or server, 3 = account store (missing session, lock held too long). `caption` may be NULL. `picture`/`picture_len` may be NULL; else, when the chat may be suggested in the share sheet, they get the room's picture (free with `gnobbi_nse_free_bytes`). Free with `gnobbi_nse_free`.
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
    picture: *mut *mut u8,
    picture_len: *mut usize,
) -> i32 {
    unsafe { *out = std::ptr::null_mut() };
    if !picture.is_null() {
        unsafe {
            *picture = std::ptr::null_mut();
            *picture_len = 0;
        }
    }
    let wants_picture = !picture.is_null();
    let s = |p: *const c_char| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    let (dir, tag, pass, room, file, filename, mime) =
        (s(data_dir), s(tag), s(pass), s(room), s(file), s(filename), s(mime));
    let caption = (!caption.is_null()).then(|| s(caption));
    let r = std::panic::catch_unwind(|| {
        let peer = crate::suggest::suggestion(Path::new(&dir), &tag, &room).filter(|_| wants_picture).map(|s| s.dm);
        let dir = Path::new(&dir).join(crate::store_path(&tag).ok_or(Fail::BadInput)?);
        send(&dir, &pass, &room, Path::new(&file), &filename, &mime, caption.as_deref(), peer)
    });
    match r {
        Ok(Ok((event_id, bytes))) => {
            if wants_picture {
                unsafe { crate::give(bytes, picture, picture_len) };
            }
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
    fn every_attachment_declares_its_size() {
        let size = |m: &str| match info(&m.parse().unwrap(), 7) {
            AttachmentInfo::Image(i) => ("image", i.size),
            AttachmentInfo::Video(v) => ("video", v.size),
            AttachmentInfo::File(f) => ("file", f.size),
            _ => ("other", None),
        };
        let seven = matrix_sdk::ruma::UInt::new(7);
        assert_eq!(size("image/jpeg"), ("image", seven));
        assert_eq!(size("video/mp4"), ("video", seven));
        assert_eq!(size("application/pdf"), ("file", seven));
    }

    #[test]
    fn refuses_file_over_cap_before_any_network() {
        let f = std::env::temp_dir().join(format!("gnobbi-share-cap-{}", std::process::id()));
        std::fs::File::create(&f).unwrap().set_len(MAX_BYTES + 1).unwrap();
        let r = send_image(Path::new("/nonexistent"), "", "!r:example.org", &f, "a.bin", "application/octet-stream", None);
        std::fs::remove_file(&f).ok();
        assert!(matches!(r, Err(Fail::BadInput)));
    }
}
