# Gnobbi roadmap

## Now
- **Android**: the same egui interface as desktop and iOS. Remaining: attachments and sharing, app icon, and end-to-end push notifications through a push gateway.
- **iOS**: continuous internal TestFlight builds. External testing waits for a stable build.
- **Repository cleanup** ahead of wider public use.

## Next
- **First desktop release** (Linux, Windows, macOS), once the app is judged ready and the dependency licence audit passes.
- **Accessibility**: screen reader support for dialogs, drawers and account rows, tested with real screen readers.
- **Group settings**: banned members and unban, roles, room name and avatar, member details.
- **GIF / video / WebP library**, stored next to sticker packs, with muted looping video.
- **Matrix links**: an option to open `matrix:` links with Gnobbi.

## Later
- **Voice and video calls** using MatrixRTC, compatible with Element Call. A feasibility spike comes first.
- **Stickers**: space packs, a settings entry.

## Not planned
- In-app auto-update: updates come from app stores and GitHub Releases.
- Non-standard protocols or formats, and Element's integration manager or identity server.

## Recently shipped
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
- Location: map for received positions loads automatically unless switched off in Settings; one Stop button for a live share; the phone send dialog shows the map.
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
- Forward messages to other chats, including files and pictures in encrypted rooms.
- Link previews under messages, with a switch in Settings; encrypted rooms stay off.
- Report a message or a room, with an optional reason and an option to ignore the user.
- Poll bubbles redesigned: option rows, percentages, thin bars, screen-reader labels.
- Full emoji catalog with groups, search and recents.
- New gnome avatar parts; gnomes are drawn on the device.
- Thumbnails and previews cached in an encrypted store with a size and age limit.
- Reactions inside text and caption bubbles.
- Room info tabs for Media, Files and Links.
- Automatic media download limits by type and network.
- Android: direct APK with in-app update; microphone permission asked on first use.
- iOS: notifications show the sender's picture; the shared file is removed after the sheet closes.
- Windows: no console window flashes at start.
- Linux: no second menu entry when an AppImage manager is already set up.
- About page in Settings.
- Update button under the chat list when a new version is available.
- Unified chat list for all accounts, with a setting to switch it off; Unread and All chats count every account.
- Global message search over a local encrypted index; matching messages appear under the chat list.
- Send feedback from the account menu and Settings, with a diagnostics line prefilled.
- Animated GIF, WebP and APNG stickers and pictures; GIFs are sent animated.
- Avatar editor with pinch, twist and pan on touch screens.
- Touch lists: taps register on release, a fling-stopping touch is not a tap; long press on a chat opens the room menu.
- Mention suggestions with member photos; emoji and sticker drawer in the composer.
- Member card with a large picture, opened from senders and mentions in the chat.
- Sticker packs: create and manage, picker with recents, favourites and search, editor.
- Reactions under messages, with counts and who reacted; touch message menu with quick reactions.
- Desktop releases built on GitHub Actions; the updater reads the newest GitHub Release.

Last updated: 2026-12-21
