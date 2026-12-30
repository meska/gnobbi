// Thin shell of the notification service extension: reads the push payload, the account's Keychain secret and the App Group
// data dir, calls the Rust core (crates/gnobbi-nse) once, and fills the notification. Never logs text or keys.
import Foundation
import Intents
import Security
import UserNotifications
import os

private let group = "group.net.meskatech.gnobbi"
private let keychainService = "gnobbi.sdk-protection-v1"
private let log = Logger(subsystem: "net.meskatech.gnobbi.nse", category: "nse")

/// Shown when the message is encrypted and its key did not arrive in time. Other languages: English.
private var encryptedText: String {
    Locale.preferredLanguages.first?.hasPrefix("it") == true ? "Nuovo messaggio cifrato" : "New encrypted message"
}

/// Body of a user's verification request; the name is the sender's display name, else the MXID. Other languages: English.
private func verificationText(_ name: String) -> String {
    Locale.preferredLanguages.first?.hasPrefix("it") == true ? "Richiesta di verifica da \(name)" : "Verification request from \(name)"
}

final class NotificationService: UNNotificationServiceExtension {
    private let lock = NSLock()
    private var handler: ((UNNotificationContent) -> Void)?
    private var best: UNMutableNotificationContent?

    override func didReceive(_ request: UNNotificationRequest, withContentHandler contentHandler: @escaping (UNNotificationContent) -> Void) {
        let content = (request.content.mutableCopy() as? UNMutableNotificationContent) ?? UNMutableNotificationContent()
        lock.lock(); handler = contentHandler; best = content; lock.unlock()
        let info = request.content.userInfo
        guard let tag = info["gnobbi_account"] as? String, let room = info["room_id"] as? String, let event = info["event_id"] as? String else {
            return finish(nil) // not ours / not a Matrix push: the server's generic text stays
        }
        DispatchQueue.global(qos: .userInitiated).async {
            let (reply, avatar, roomPicture) = Self.fetch(tag: tag, room: room, event: event)
            self.finish { Self.apply(reply, avatar: avatar, roomPicture: roomPicture, tag: tag, room: room, to: $0) }
        }
    }

    /// The system is about to kill the extension: the generic text (the server's `aps.alert`) goes out now.
    override func serviceExtensionTimeWillExpire() { finish(nil) }

    /// Delivers once; later calls (late reply after the deadline) do nothing. `edit` turns the best attempt into the final content.
    private func finish(_ edit: ((UNMutableNotificationContent) -> UNNotificationContent)?) {
        lock.lock()
        guard let handler, let best else { lock.unlock(); return }
        self.handler = nil
        let content = edit?(best) ?? best
        lock.unlock()
        log.debug("nse done, peak \(gnobbi_nse_peak_footprint() / 1024, privacy: .public) KB")
        handler(content)
    }

    /// nil = failure of any kind (no store, signed out, offline...): the generic text stays.
    /// The sender's picture (PNG/JPEG, a small thumbnail) comes along when the sender has one; a group's when it may be suggested.
    static func fetch(tag: String, room: String, event: String) -> ([String: Any]?, Data?, Data?) {
        let parts = tag.split(separator: ":", maxSplits: 2).map(String.init)
        guard parts.count == 3,
              let secret = secret(account: "profile-id:\(parts[2]):account-\(parts[1])") ?? secret(account: "account-id:\(parts[1])"),
              let base = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group)?
                .appendingPathComponent("Library/Application Support/Gnobbi").path else { return (nil, nil, nil) }
        var out: UnsafeMutablePointer<CChar>?
        var picture: UnsafeMutablePointer<UInt8>?
        var pictureLen = 0
        var group: UnsafeMutablePointer<UInt8>?
        var groupLen = 0
        guard gnobbi_nse_fetch(base, tag, secret, room, event, &out, &picture, &pictureLen, &group, &groupLen) == 0, let out else { return (nil, nil, nil) }
        defer { gnobbi_nse_free(out); gnobbi_nse_free_bytes(picture, pictureLen); gnobbi_nse_free_bytes(group, groupLen) }
        let avatar = picture.map { Data(bytes: $0, count: pictureLen) }
        let roomPicture = group.map { Data(bytes: $0, count: groupLen) }
        return ((try? JSONSerialization.jsonObject(with: Data(String(cString: out).utf8))) as? [String: Any], avatar, roomPicture)
    }

    /// The store passphrase: the app's Keychain item, shared through the keychain access group (no group named: the
    /// entitlement lists exactly one). Readable after first unlock.
    private static func secret(account: String) -> String? {
        let query: [String: Any] = [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: keychainService,
                                    kSecAttrAccount as String: account, kSecReturnData as String: true, kSecMatchLimit as String: kSecMatchLimitOne]
        var item: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &item) == errSecSuccess, let data = item as? Data else { return nil }
        return String(data: data, encoding: .utf8)
    }

    static func apply(_ reply: [String: Any]?, avatar: Data?, roomPicture: Data?, tag: String, room: String, to content: UNMutableNotificationContent) -> UNNotificationContent {
        guard let reply, let kind = reply["kind"] as? String else { return content }
        switch kind {
        case "suppress":
            // Edits and redactions: empty content. It only hides the alert with the Apple entitlement
            // com.apple.developer.usernotifications.filtering; without it iOS shows the original alert.
            return UNNotificationContent()
        case "encrypted":
            content.body = encryptedText
        case "verification":
            // The tap opens the room (userInfo below); the app's sync then raises the verification dialog.
            if let title = reply["title"] as? String, !title.isEmpty { content.title = title; content.body = verificationText(title) }
        case "message", "other":
            // Title, subtitle and trimmed body come ready from the Rust formatter (`gnobbi_nse::shown`).
            if let title = reply["title"] as? String, !title.isEmpty { content.title = title }
            if let subtitle = reply["subtitle"] as? String, !subtitle.isEmpty { content.subtitle = subtitle }
            if kind == "message", let body = reply["body"] as? String { content.body = body }
        case "ring", "missed":
            // The words come ready from Rust, in the app's language.
            guard let title = reply["title"] as? String, !title.isEmpty, let body = reply["body"] as? String else { return content }
            content.title = title
            content.subtitle = ""
            content.body = body
            if kind == "ring" {
                // ring.caf sits in the app bundle. Time-sensitive needs the self-service capability in the profile, else iOS
                // treats it as a normal notification.
                content.sound = UNNotificationSound(named: UNNotificationSoundName("ring.caf"))
                content.interruptionLevel = .timeSensitive
            }
        default:
            return content
        }
        content.threadIdentifier = room
        // Same key the app's own alerts carry: `<catalog>:<worker>:<room>`; the tap handler reads it.
        let ids = tag.split(separator: ":", maxSplits: 2)
        var user = content.userInfo
        user["gnobbi"] = "\(ids[0]):\(ids[1]):\(room)"
        // Contract with the tap handler: `room_id` and `event_id` already come with the push; `thread_root` only for a thread message.
        if let root = reply["thread_root"] as? String, !root.isEmpty { user["thread_root"] = root }
        content.userInfo = user
        guard kind != "encrypted" else { return content }
        // Communication Notification: the sender's picture instead of the app icon. Only with a picture; without one, or if
        // the system refuses the intent, the notification stays exactly as built above. The chat is donated either way, when allowed.
        return communication(reply, avatar: avatar, roomPicture: roomPicture, content: content) ?? content
    }

    private static func communication(_ reply: [String: Any], avatar: Data?, roomPicture: Data?, content: UNMutableNotificationContent) -> UNNotificationContent? {
        guard let title = reply["title"] as? String, !title.isEmpty, let conversation = reply["conversation"] as? String else { return nil }
        let senderId = (reply["sender_id"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? title
        let picture = avatar.flatMap { $0.isEmpty ? nil : $0 }
        let sender = INPerson(personHandle: INPersonHandle(value: senderId, type: .unknown), nameComponents: nil, displayName: title,
                              image: picture.map { INImage(imageData: $0) }, contactIdentifier: nil, customIdentifier: senderId)
        // Present only when this chat may be suggested: it then knows the chat's name and whether it is a group.
        let suggest = reply["suggest"] as? [String: Any]
        var group = (reply["group"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        if let suggest { group = suggest["group"] as? Bool == true ? suggest["name"] as? String : nil }
        let intent = INSendMessageIntent(recipients: nil, outgoingMessageType: .outgoingMessageText, content: nil,
                                         speakableGroupName: group.map { INSpeakableString(spokenPhrase: $0) },
                                         conversationIdentifier: conversation, serviceName: nil, sender: sender, attachments: nil)
        // The donation has its own intent: the system reads the chat's name and picture from the named conversation, also in a DM.
        if let suggest, let name = suggest["name"] as? String {
            let chat = INSendMessageIntent(recipients: nil, outgoingMessageType: .outgoingMessageText, content: nil,
                                           speakableGroupName: INSpeakableString(spokenPhrase: name),
                                           conversationIdentifier: conversation, serviceName: nil, sender: sender, attachments: nil)
            donate(chat, conversation: conversation, direction: .incoming, image: suggest["group"] as? Bool == true ? roomPicture : picture, log: log)
        }
        guard picture != nil else { return nil }
        return try? content.updating(from: intent)
    }
}
