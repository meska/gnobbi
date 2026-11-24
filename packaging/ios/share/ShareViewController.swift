// Spike of the share extension: no UI beyond a spinner. Takes the shared image, sends it to ONE fixed room (App Group file
// `share-spike.json`: {"tag", "room"}) through the Rust core (crates/gnobbi-nse, share.rs) and closes. Never logs content or keys.
import Foundation
import Security
import UIKit
import UniformTypeIdentifiers
import os

private let group = "group.net.meskatech.gnobbi"
private let keychainService = "gnobbi.sdk-protection-v1"
private let log = Logger(subsystem: "net.meskatech.gnobbi.share", category: "share")
/// The Rust side reads the whole file: a bigger one is refused (the app's own limit applies once the real UI exists).
private let maxBytes = 25 * 1024 * 1024

final class ShareViewController: UIViewController {
    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        let spin = UIActivityIndicatorView(style: .large)
        spin.accessibilityLabel = "Sending"
        spin.center = view.center; spin.autoresizingMask = [.flexibleTopMargin, .flexibleBottomMargin, .flexibleLeftMargin, .flexibleRightMargin]
        view.addSubview(spin); spin.startAnimating()
        let t0 = Date()
        DispatchQueue.global(qos: .userInitiated).async {
            let ok = self.send()
            log.notice("share \(ok ? "sent" : "failed", privacy: .public) in \(Int(Date().timeIntervalSince(t0) * 1000), privacy: .public) ms, peak \(gnobbi_nse_peak_footprint() / 1024, privacy: .public) KB")
            DispatchQueue.main.async {
                if ok { self.extensionContext?.completeRequest(returningItems: nil) }
                else { self.extensionContext?.cancelRequest(withError: NSError(domain: "net.meskatech.gnobbi.share", code: 1)) }
            }
        }
    }

    private func send() -> Bool {
        guard let base = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group)?
                .appendingPathComponent("Library/Application Support/Gnobbi"),
              let cfg = (try? Data(contentsOf: base.appendingPathComponent("share-spike.json")))
                .flatMap({ try? JSONSerialization.jsonObject(with: $0) as? [String: String] }),
              let tag = cfg["tag"], let room = cfg["room"] else { log.error("no group or config"); return false }
        let parts = tag.split(separator: ":", maxSplits: 2).map(String.init)
        guard parts.count == 3,
              let pass = Self.secret(account: "profile-id:\(parts[2]):account-\(parts[1])") ?? Self.secret(account: "account-id:\(parts[1])")
        else { log.error("no keychain secret"); return false }
        let providers = (extensionContext?.inputItems as? [NSExtensionItem])?.flatMap { $0.attachments ?? [] } ?? []
        guard let p = providers.first(where: { $0.hasItemConformingToTypeIdentifier(UTType.image.identifier) }) else { log.error("no image"); return false }
        // The system deletes the provider's file when the callback returns: copy it first.
        var copy: URL?, name = "image", mime = "application/octet-stream"
        let sem = DispatchSemaphore(value: 0)
        p.loadFileRepresentation(forTypeIdentifier: UTType.image.identifier) { url, _ in
            defer { sem.signal() }
            guard let url, (try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize).flatMap({ $0 }) ?? Int.max <= maxBytes else { return }
            let dst = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + "." + url.pathExtension)
            guard (try? FileManager.default.copyItem(at: url, to: dst)) != nil else { return }
            copy = dst; name = url.lastPathComponent
            mime = UTType(filenameExtension: url.pathExtension)?.preferredMIMEType ?? mime
        }
        sem.wait()
        guard let copy else { log.error("image not readable or too big"); return false }
        defer { try? FileManager.default.removeItem(at: copy) }
        var out: UnsafeMutablePointer<CChar>?
        guard gnobbi_share_send(base.path, tag, pass, room, copy.path, name, mime, nil, &out) == 0, let out else { return false }
        gnobbi_nse_free(out)
        return true
    }

    /// The store passphrase: the app's Keychain item, shared through the keychain access group (same as the notification extension).
    private static func secret(account: String) -> String? {
        let query: [String: Any] = [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: keychainService,
                                    kSecAttrAccount as String: account, kSecReturnData as String: true, kSecMatchLimit as String: kSecMatchLimitOne]
        var item: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &item) == errSecSuccess, let data = item as? Data else { return nil }
        return String(data: data, encoding: .utf8)
    }
}
