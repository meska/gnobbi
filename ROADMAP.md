# Gnobbi roadmap

## Now
- **Android**: the same egui interface as desktop and iOS. Remaining: app icon and end-to-end push notifications through a push gateway.
- **iOS**: continuous internal TestFlight builds. External testing waits for a stable build.
- **Repository cleanup** ahead of wider public use.
- **Voice and video calls** using MatrixRTC, compatible with Element Call. In development, off by default.

## Next
- **Accessibility**: screen reader support for dialogs, drawers and account rows, tested with real screen readers.
- **Group settings**: banned members and unban, roles, room name and avatar, member details.
- **GIF / video / WebP library**, stored next to sticker packs, with muted looping video.
- **Matrix links**: an option to open `matrix:` links with Gnobbi.

## Later
- **Stickers**: space packs, a settings entry.

## Not planned
- In-app auto-update: updates come from app stores and GitHub Releases.
- Non-standard protocols or formats, and Element's integration manager or identity server.

## Recently shipped
- Go to date: open a room on a chosen day from a calendar in room search.
- Media, files and links: opens from the chat menu; separate Photos and Videos tabs grouped by month; older history loads by itself; the panel keeps its place after switching apps.
- Videos: Autoplay switch in the Videos tab; WebM (VP9/AV1 with Opus) plays on macOS and iOS where the system has a decoder; recordings show in the right orientation.
- Viewer: on phones media fills the screen and controls fade after a few idle seconds.
- Animated GIF, WebP and APNG play in the viewer and the send preview; APNG stickers move in chat.
- AVIF pictures show in chat and full screen; SVG pictures show in chat on desktop.
- Media cache: choose the maximum size, see the space used, clear it.
- Stickers and GIFs appear at once when sent, with Retry on failure.
- Copy a picture from the message menu (desktop, iOS); paste from the system clipboard on Android.
- Desktop: PageUp, PageDown, Home and End scroll the view in use.
- Room and space info offer only what your permissions allow.
- Rate limits from a homeserver are respected and parallel downloads are capped.
- iOS push notifications carry no message content when message preview is off.
- Desktop builds for Linux, Windows and macOS published on GitHub Releases.
- Media viewer: an item that cannot be opened shows a tile with Retry while swiping keeps working; failed originals are retried automatically; an icon in the bar goes to the message, and closing the viewer scrolls the media panel to the picture; older history keeps loading at the end of the list.
- Android: images from the keyboard (GIF, WebP, PNG) can be sent from the composer.
- iOS: the video Fullscreen icon opens the native player and the viewer resumes where it closed; sign-in fields take typing again on iOS 27.
- Threads: the reply count stays unknown until the server has counted, instead of showing 0.
- Verification: the emoji flow started by the other device is accepted.
- Media, files and links: the Back icon sits on the same row as the tabs.
- Explore rooms on a phone: the server field and the star share one row.
- Email moved to the Account page.
- Debug mode: the Cache section is folded and compact.
- Share into Gnobbi from other apps: the «Share to…» sheet on Android (with Direct Share tiles) and a share extension on iOS; search chats of every account, add a caption, send.
- Release builds for Linux and Windows on ARM64 and a universal macOS dmg; the updater picks the asset for your architecture.
- Spaces: «Organise spaces» lists the spaces of every account in one saved order with the account marked on each row.
- Phone: composer gestures, resizing and overlay fixed; the iOS keyboard follows the app theme.
- Video viewer: fullscreen controls on Apple platforms; the «N / total» counter sits bottom left.
- Stickers: a tap opens a small sheet with favourite and save; «Add to my GIFs» saves a moving picture in the GIF pack.
- Member list highlights your own entry.
- Debug mode: «Copy source JSON» of an encrypted message includes the decryption outcome (attachment keys are masked); a «Sync status» section in About; small origin labels on bubble elements.
- Interface translated into three more languages.
- Debug mode: optional frame-time and layout-box overlays; copy the room state or a member's details as JSON.
- Detached chat window: room header with search and info, and the full composer (emoji and stickers, polls, attachments, voice).
- Linux (Wayland): close to tray works again.
- Video bubbles show the first frame as a poster when the server sends no thumbnail (iOS, macOS); on phones a tap plays the video.
- Global search refreshes faster and shows index hits at once; room search opens the message when its text is clicked.
- Android: documents with spaces or accents in the name open on tap.
- Thumbnails are read from the stored media after a restart.
- Location: pick a point on an interactive map; a globe under a position opens it on OpenStreetMap; the phone hands the point to its maps app.
- Explore rooms: a star saves a server as a favourite, and «Add to servers» saves the one you browsed; the phone dialog fills the screen.
- Message search also asks the server for unencrypted rooms; a result in room search opens the highlighted message on one column.
- Room and space settings: a switch lists the room in the public directory.
- Recovery key: the Keys page and dialogs show the account's address; a new key is checked against secret storage before it is shown; one Recover button.
- Phone: the viewer has a system share icon; a tap on a document opens it; swiping a picture at normal size moves it sideways only.
- Presence is read for every direct chat of every account while the app is in front.
- Verification requests in a direct chat send a push notification; Android also notifies while the app is in the background.
- Stickers can be sent into a thread.
- Received videos show a play tile and one download icon.
- macOS: in-app update of the signed dmg.
- Linux: faster first frame with the glow renderer by default.
- Member list shows your own entry first, marked «(you)».
- Change password moved to Account > Active account.
- Explore rooms loads the next page by itself near the end of the list.
- Message menu redesigned as one block beside the lifted bubble; it closes when the window shrinks under it.
- Pictures show only as pictures, including files with a picture type; Save is in the message menu on pictures.
- Debug mode (About Gnobbi): copy a message's JSON source.
- Account card: Save and Restore buttons; an unsaved draft is dropped when the account changes.
- Media viewer: a flick steps between items on touch, a pinch never steps or closes.
- Android: «Photo or video» uses the system photo picker; the photo and video permissions are gone.
- Windows: app icon with transparent corners.
- Pinned messages: a bar above the chat, jump to the message, a list, and Pin / Unpin in the message menu.
- Links to rooms and messages (matrix.to and matrix:) open in whichever account holds the room, and jump to the linked message.
- Explore rooms opens on your home server's directory and can join through the room's own servers.
- Location: map for received positions loads after a tap, or automatically if switched on in Settings; one Stop button for a live share; the phone send dialog shows the map.
- Device verification dialog shows which device it waits for and offers the recovery key after a timeout.
- Desktop: attachments save into a Downloads folder per room; Save on pictures and videos is a download icon on the corner.
- Chat stays still while a message menu is open; the last open room is restored at start.
- Open a chat in its own window on desktop; paste file paths into the composer to attach the files (Linux, macOS).
- Live location sharing, and sending or receiving a position on an OpenStreetMap map.
- Typing indicators and online status in direct chats, tied to the read-receipts setting.
- Chat backgrounds: Gnomes, Woods, Waves or none, in Settings > Appearance.
- Poll results: see who voted for each option.
- Sticker packs share by link; a link to a pack adds it; opening a room offers its packs.
- File cards use icons for open, share, save, show in folder and download.
- Phone composer redesigned: round attach and mic buttons, emoji button swaps the keyboard for the emoji and sticker panel; recent photos grid in the attach menu.
- Verify a device with a QR code, using the phone camera on iOS and Android.
- Room version upgrade, with a link between the old and the new room; join requests for moderators.
- The spaces rail lists spaces of all accounts when the unified list is on; "Show rooms of all accounts" keeps the merged list when another account is picked.
- Android: Save as and key export write to a chosen document; the copied recovery key is cleared from the clipboard.
- Invitation screen shows the sender's picture; the recovery screen appears only when the server has something to recover.

Last updated: 2026-12-28
