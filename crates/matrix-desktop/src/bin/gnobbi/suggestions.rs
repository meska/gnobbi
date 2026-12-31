//! iOS: the chats the system suggests in the share sheet. The app donates one `INSendMessageIntent` per send and deletes the
//! donations of what may no longer be suggested (`gnobbi_share::write_index`). Names and pictures only, never message content.
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::mpsc,
};

use block2::RcBlock;
use gnobbi_share::suggest::{Suggestion, suggestion};
use matrix_desktop::notification_avatar;
use matrix_engine::avatar::AvatarPicture;
use zeroize::Zeroizing;
use objc2::AnyThread;
use objc2_foundation::{NSData, NSError, NSString};
use objc2_intents::{INImage, INInteraction, INInteractionDirection, INOutgoingMessageType, INSendMessageIntent, INSpeakableString};

use crate::session::Session;

/// The account's `gnobbi_account`, the same as in its pushes and in the room index.
pub fn tag(data: &Path, root: &Path, s: &Session) -> Option<String> {
    let dir = root.strip_prefix(data).ok()?.to_string_lossy().into_owned();
    Some(matrix_engine::push::account_of(&matrix_engine::push::AccountTag { catalog: s.catalog_id?, dir }, s.account?))
}

/// The passphrase that seals the account's pictures in the App Group.
pub fn secret(data: &Path, s: &Session, tag: &str) -> Option<Zeroizing<String>> {
    matrix_engine::keychain::AccountKeychain::new().store_passphrase(&data.join(gnobbi_share::store_path(tag)?), s.account?)
}

/// Room and contact pictures on their way to the room index: asked to the engine's avatar source (cache first, capped while
/// received), shrunk, and handed to `gnobbi_share::write_index`, which seals them.
pub struct Pictures {
    tx: mpsc::Sender<AvatarPicture>,
    rx: mpsc::Receiver<AvatarPicture>,
    // shortcut: an answer that never comes (worker stopped) is not asked again until the next launch.
    asked: HashSet<String>,
    waiting: usize,
    /// PNG by `mxc`, taken by the next publish.
    pub ready: HashMap<String, Vec<u8>>,
}

impl Default for Pictures {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Pictures { tx, rx, asked: Default::default(), waiting: 0, ready: Default::default() }
    }
}

impl Pictures {
    pub fn ask(&mut self, s: &Session, mxc: &str) {
        if !self.asked.contains(mxc) && s.request_avatar(mxc, self.tx.clone()) {
            self.asked.insert(mxc.to_owned());
            self.waiting += 1;
        }
    }

    /// True once every picture asked for has answered and at least one is there: publish again.
    pub fn arrived(&mut self) -> bool {
        while let Ok(p) = self.rx.try_recv() {
            self.waiting = self.waiting.saturating_sub(1);
            if let Some(png) = p.rgba.and_then(small_png) {
                self.ready.insert(p.mxc, png);
            } else if p.retry {
                // Offline or a server error: asked again at the next publish.
                self.asked.remove(&p.mxc);
            }
        }
        self.waiting == 0 && !self.ready.is_empty()
    }

    /// After a publish: what it took is on disk; a picture that changes later is asked again under its new `mxc`.
    pub fn published(&mut self) {
        for (mxc, _) in self.ready.drain() {
            self.asked.remove(&mxc);
        }
    }
}

fn small_png((w, h, rgba): (u32, u32, Vec<u8>)) -> Option<Vec<u8>> {
    let mut image = image::RgbaImage::from_raw(w, h, rgba)?;
    let side = gnobbi_share::AVATAR_MAX_SIDE;
    if w.max(h) > side {
        image = image::imageops::thumbnail(&image, (w * side / w.max(h)).max(1), (h * side / w.max(h)).max(1));
    }
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(png.into_inner())
}

/// A send left this account for `scope`: donates the chat, with its picture when it arrives in time.
pub fn sent(data: &Path, root: &Path, s: &Session, scope: &matrix_domain::RoomScope) {
    let Some(tag) = tag(data, root, s) else { return };
    let room = scope.room_id.as_str().to_owned();
    if suggestion(data, &tag, &room).is_none() {
        return;
    }
    let picture = s.sidebar.rooms().iter().find(|r| r.scope == *scope).and_then(|r| r.info.avatar.as_deref()).and_then(|mxc| s.picture_of(mxc));
    let data = data.to_owned();
    std::thread::spawn(move || {
        let png = picture.and_then(|rx| notification_avatar::wait(&rx, notification_avatar::WAIT)).and_then(|a| notification_avatar::png(&a));
        // Asked again: hidden, left or signed out while the picture was on its way.
        if let Some(chat) = suggestion(&data, &tag, &room) {
            // A plain thread has no pool: the autoreleased image would leak.
            objc2::rc::autoreleasepool(|_| donate(&chat, png.as_deref()));
        }
    });
}

fn donate(chat: &Suggestion, picture: Option<&[u8]>) {
    let (id, name) = (NSString::from_str(&chat.id), NSString::from_str(&chat.name));
    let failed = RcBlock::new(|error: *mut NSError| {
        // SAFETY: the system passes nil or a valid NSError.
        if let Some(error) = unsafe { error.as_ref() } {
            tracing::warn!(code = error.code(), "share suggestion not donated");
        }
    });
    // SAFETY: documented Intents initialisers and setters with valid, owned arguments; donating is thread safe.
    unsafe {
        let name = INSpeakableString::initWithSpokenPhrase(INSpeakableString::alloc(), &name);
        let intent = INSendMessageIntent::initWithRecipients_outgoingMessageType_content_speakableGroupName_conversationIdentifier_serviceName_sender_attachments(
            INSendMessageIntent::alloc(), None, INOutgoingMessageType::OutgoingMessageText, None, Some(&name), Some(&id), None, None, None,
        );
        if let Some(bytes) = picture {
            intent.setImage_forParameterNamed(Some(&INImage::imageWithImageData(&NSData::with_bytes(bytes))), &NSString::from_str("speakableGroupName"));
        }
        let interaction = INInteraction::initWithIntent_response(INInteraction::alloc(), &intent, None);
        interaction.setDirection(INInteractionDirection::Outgoing);
        interaction.setGroupIdentifier(Some(&id));
        interaction.donateInteractionWithCompletion(Some(&failed));
    }
}

/// Deletes the donations of these conversations (the app's and the extensions'): each uses the identifier as its group.
pub fn forget(conversations: &[String]) {
    for id in conversations {
        // SAFETY: a valid string, no completion handler.
        unsafe { INInteraction::deleteInteractionsWithGroupIdentifier_completion(&NSString::from_str(id), None) };
    }
}

pub fn forget_all() {
    // SAFETY: no arguments but an absent completion handler.
    unsafe { INInteraction::deleteAllInteractionsWithCompletion(None) };
}
