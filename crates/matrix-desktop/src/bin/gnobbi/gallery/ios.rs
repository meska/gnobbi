//! PhotoKit: the newest pictures and videos for the grid, their thumbnails in memory, and the export of the chosen ones to
//! temp files. Full or limited access both work; the system asks for the permission itself the first time (`NotDetermined`)
//! and never again after a refusal, so a refused user simply gets no grid.
use block2::RcBlock;
use objc2::{msg_send, rc::Retained};
use objc2_core_foundation::CGSize;
use objc2_foundation::{NSArray, NSDictionary, NSError, NSSortDescriptor, NSString, NSURL};
use objc2_photos::{
    PHAccessLevel, PHAsset, PHAssetMediaType, PHAssetResource, PHAssetResourceManager, PHAssetResourceRequestOptions, PHAssetResourceType, PHAuthorizationStatus, PHFetchOptions,
    PHImageContentMode, PHImageManager, PHImageManagerMaximumSize, PHImageRequestOptions, PHImageRequestOptionsDeliveryMode, PHImageRequestOptionsResizeMode, PHPhotoLibrary,
};
use objc2_ui_kit::UIImage;
use std::{cell::Cell, path::PathBuf};

use crate::pick::ios::{fresh_path, Done, Gather};

/// Lists the newest `max` items (asking for the permission first when the user was never asked).
pub fn load(max: usize) {
    let level = PHAccessLevel::ReadWrite;
    let allowed = |s: PHAuthorizationStatus| s == PHAuthorizationStatus::Authorized || s == PHAuthorizationStatus::Limited;
    // SAFETY: plain class methods; the handler may run on any queue.
    let status = unsafe { PHPhotoLibrary::authorizationStatusForAccessLevel(level) };
    if allowed(status) {
        list(max);
    } else if status == PHAuthorizationStatus::NotDetermined {
        let handler = RcBlock::new(move |s: PHAuthorizationStatus| if allowed(s) { list(max) });
        unsafe { PHPhotoLibrary::requestAuthorizationForAccessLevel_handler(level, &handler) };
    }
}

fn list(max: usize) {
    // SAFETY: PhotoKit fetches and reads are thread safe.
    let assets: Vec<Retained<PHAsset>> = unsafe {
        let options = PHFetchOptions::new();
        let newest_first = NSSortDescriptor::sortDescriptorWithKey_ascending(Some(&NSString::from_str("creationDate")), false);
        options.setSortDescriptors(Some(&NSArray::from_retained_slice(&[newest_first])));
        options.setFetchLimit(max);
        let found = PHAsset::fetchAssetsWithOptions(Some(&options));
        (0..found.count()).map(|i| found.objectAtIndex(i)).collect()
    };
    let kind = |a: &PHAsset| unsafe { a.mediaType() };
    let assets: Vec<_> = assets.into_iter().filter(|a| kind(a) == PHAssetMediaType::Image || kind(a) == PHAssetMediaType::Video).collect();
    super::set_items(assets.iter().map(|a| (unsafe { a.localIdentifier() }.to_string(), kind(a) == PHAssetMediaType::Video)).collect());
    for asset in &assets {
        let id = unsafe { asset.localIdentifier() }.to_string();
        if !super::needs_thumb(&id) { continue; }
        request_jpeg(asset, CGSize { width: 256., height: 256. }, PHImageContentMode::AspectFill, 0.8, false, move |jpeg| {
            if let Some(jpeg) = jpeg { super::set_thumb(&id, jpeg); }
        });
    }
}

/// The asset as JPEG bytes (the orientation applied, HEIC converted), `size` px at most; nothing is written to disk. `export` is for the
/// chosen items: it may download an original that lives only in iCloud and answers on the calling thread, which must not be the main one
/// (the grid's thumbnails answer asynchronously from what is on the phone).
fn request_jpeg(asset: &PHAsset, size: CGSize, mode: PHImageContentMode, quality: f64, export: bool, done: impl FnOnce(Option<Vec<u8>>) + Send + 'static) {
    let done = Cell::new(Some(done));
    let handler = RcBlock::new(move |image: *mut UIImage, _info: *mut NSDictionary| {
        // SAFETY: a non-null image is valid for the duration of this handler.
        let jpeg = unsafe { image.as_ref() }.and_then(|i| i.jpeg_representation(quality)).map(|d| d.to_vec());
        if let Some(done) = done.take() { done(jpeg); }
    });
    // SAFETY: the signature is PHImageManager's `requestImageForAsset:targetSize:contentMode:options:resultHandler:` (the UIImage variant, which objc2-photos binds only for AppKit).
    unsafe {
        let options = PHImageRequestOptions::new();
        options.setDeliveryMode(PHImageRequestOptionsDeliveryMode::HighQualityFormat); // one answer, not a blurry one first
        options.setNetworkAccessAllowed(export);
        options.setSynchronous(export);
        options.setResizeMode(if !export { PHImageRequestOptionsResizeMode::Fast } else { PHImageRequestOptionsResizeMode::None });
        let manager = PHImageManager::defaultManager();
        let _: i32 = msg_send![&*manager, requestImageForAsset: asset, targetSize: size, contentMode: mode, options: &*options, resultHandler: &*handler];
    }
}

/// The chosen items as files in the order given: a picture as a JPEG, a video as the library's own file. Items only in iCloud are downloaded;
/// the unreadable ones (offline, removed) are left out. Off the main thread, one picture at a time, so the interface does not stop and
/// only one full-size image is in memory.
pub fn export(ids: Vec<String>, done: Done) {
    if ids.is_empty() { return done(Vec::new()); }
    std::thread::spawn(move || export_now(ids, done));
}

fn export_now(ids: Vec<String>, done: Done) {
    let gather = Gather::new(ids.len(), done);
    // SAFETY: as in `list`.
    let found = unsafe {
        let wanted = NSArray::from_retained_slice(&ids.iter().map(|id| NSString::from_str(id)).collect::<Vec<_>>());
        PHAsset::fetchAssetsWithLocalIdentifiers_options(&wanted, None)
    };
    let assets: Vec<Retained<PHAsset>> = unsafe { (0..found.count()).map(|i| found.objectAtIndex(i)).collect() };
    for (i, id) in ids.iter().enumerate() {
        let Some(asset) = assets.iter().find(|a| unsafe { a.localIdentifier() }.to_string() == *id) else { gather.put(i, None); continue };
        let resources = unsafe { PHAssetResource::assetResourcesForAsset(asset) };
        let name = resources.firstObject().map_or_else(|| "file".to_owned(), |r| unsafe { r.originalFilename() }.to_string());
        let g = gather.clone();
        if unsafe { asset.mediaType() } == PHAssetMediaType::Video {
            let video = resources.iter().find(|r| unsafe { r.r#type() } == PHAssetResourceType::Video);
            let Some((video, to)) = video.zip(fresh_path(&name)) else { g.put(i, None); continue };
            let url = NSURL::fileURLWithPath(&NSString::from_str(&to.to_string_lossy()));
            let handler = RcBlock::new(move |error: *mut NSError| g.put(i, error.is_null().then(|| to.clone())));
            unsafe {
                let options = PHAssetResourceRequestOptions::new();
                options.setNetworkAccessAllowed(true);
                PHAssetResourceManager::defaultManager().writeDataForAssetResource_toFile_options_completionHandler(&video, &url, Some(&options), &handler)
            };
        } else {
            let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s);
            let to: Option<PathBuf> = fresh_path(&format!("{stem}.jpg"));
            request_jpeg(asset, unsafe { PHImageManagerMaximumSize }, PHImageContentMode::AspectFit, 0.9, true, move |jpeg| {
                g.put(i, jpeg.zip(to).and_then(|(bytes, to)| std::fs::write(&to, bytes).ok().map(|_| to)));
            });
        }
    }
}
