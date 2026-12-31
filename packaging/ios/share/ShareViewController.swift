// Share extension: chat grid of every account (search, order and account list come from the Rust core: gnobbi-share) -> caption -> Send.
// The send is the app's attachment path (Room::send_attachment, end-to-end encryption) run by the Rust core (crates/gnobbi-nse, share.rs).
// Never logs content, names or keys.
import ImageIO
import Foundation
import Intents
import Security
import UIKit
import UniformTypeIdentifiers
import os

private let group = "group.net.meskatech.gnobbi"
private let keychainService = "gnobbi.sdk-protection-v1"
private let log = Logger(subsystem: "net.meskatech.gnobbi.share", category: "share")
/// The Rust side holds a file whole in memory (about 4.5x its size, measured on the simulator): above this a photo is sent reduced (see `reduce`),
/// any other file is skipped (counted in `skipped`); the Rust side refuses it too.
private let maxBytes = 10 * 1024 * 1024
private let maxItems = 10

private func tr(_ key: String) -> String { NSLocalizedString(key, comment: "") }

/// One chat row of the Rust search.
private struct Row {
    let tag: String, label: String, room: String, name: String, conversation: String
    /// File of the chat's sealed picture (`share-avatars/`); nil = initials.
    let avatar: String?
    /// The same for the picture of the chat's account.
    let accountAvatar: String?
}

/// One shared file, already copied out of the provider (the system deletes its file when the callback returns).
private struct Item {
    let url: URL, name: String, mime: String
    let thumb: UIImage?, symbol: String
}

private func color(_ seed: String) -> UIColor {
    var h: UInt32 = 2166136261
    for b in seed.utf8 { h = (h ^ UInt32(b)) &* 16777619 }
    return UIColor(hue: CGFloat(h % 360) / 360, saturation: 0.45, brightness: 0.55, alpha: 1)
}

private func initials(_ s: String) -> String {
    let words = s.split(whereSeparator: { !$0.isLetter && !$0.isNumber }).prefix(2)
    return words.compactMap { $0.first.map(String.init) }.joined().uppercased()
}

/// The store passphrase of a row's account (`tag` = `<catalog>:<worker>:<dir>`): the app's Keychain item, shared through the
/// keychain access group (same as the notification extension).
private func secret(tag: String) -> String? {
    let parts = tag.split(separator: ":", maxSplits: 2).map(String.init)
    guard parts.count == 3 else { return nil }
    for account in ["profile-id:\(parts[2]):account-\(parts[1])", "account-id:\(parts[1])"] {
        let query: [String: Any] = [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: keychainService,
                                    kSecAttrAccount as String: account, kSecReturnData as String: true, kSecMatchLimit as String: kSecMatchLimitOne]
        var item: CFTypeRef?
        if SecItemCopyMatching(query as CFDictionary, &item) == errSecSuccess, let data = item as? Data { return String(data: data, encoding: .utf8) }
    }
    return nil
}

/// The chats' real pictures: the sealed thumbnails the app publishes in the App Group, opened in memory only (nothing is written),
/// one at a time off the main thread, when a cell asks. The cache is keyed by file name, which changes with chat and picture.
private final class Avatars {
    private let queue = DispatchQueue(label: "net.meskatech.gnobbi.share.avatars", qos: .userInitiated)
    /// An empty image marks a picture that cannot be read: it is not tried again.
    private let cache = NSCache<NSString, UIImage>()

    /// `done` runs on the main thread, at once when the picture is cached.
    func picture(_ file: String, tag: String, base: URL, pixels: CGFloat, done: @escaping (UIImage) -> Void) {
        if let image = cache.object(forKey: file as NSString) { return done(image) }
        queue.async { [cache] in
            let image = cache.object(forKey: file as NSString) ?? Self.open(file, tag: tag, base: base, pixels: pixels) ?? UIImage()
            cache.setObject(image, forKey: file as NSString)
            DispatchQueue.main.async { done(image) }
        }
    }

    private static func open(_ file: String, tag: String, base: URL, pixels: CGFloat) -> UIImage? {
        guard let pass = secret(tag: tag) else { return nil }
        var out: UnsafeMutablePointer<UInt8>?
        var len = 0
        guard gnobbi_share_avatar(base.path, pass, file, &out, &len) == 0, let out else { return nil }
        let png = Data(bytes: out, count: len)
        gnobbi_nse_free_bytes(out, len)
        guard let src = CGImageSourceCreateWithData(png as CFData, [kCGImageSourceShouldCache: false] as CFDictionary),
              let cg = CGImageSourceCreateThumbnailAtIndex(src, 0, [kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceShouldCacheImmediately: true, kCGImageSourceThumbnailMaxPixelSize: pixels] as CFDictionary) else { return nil }
        return UIImage(cgImage: cg)
    }
}

/// The account of a chat, over the top-right corner of its avatar as in the app's room list: the account's picture, else its
/// initial; a ring in the colour behind it keeps it apart. Proportions of the app: ring 20, picture 17 over a 40 pt avatar.
private final class AccountBadge: UIView {
    static let side: CGFloat = 28
    private let initial = UILabel(), photo = UIImageView()
    private var file: String?
    init(behind: UIColor) {
        super.init(frame: .zero)
        backgroundColor = behind; layer.cornerRadius = Self.side / 2; translatesAutoresizingMaskIntoConstraints = false
        isAccessibilityElement = false
        // The app's avatar fallback colour and `on_accent` of its light and dark themes.
        initial.backgroundColor = UIColor(red: 0x53 / 255, green: 0x93 / 255, blue: 0x6b / 255, alpha: 1)
        initial.textColor = UIColor { $0.userInterfaceStyle == .dark ? UIColor(red: 0x10 / 255, green: 0x19 / 255, blue: 0x22 / 255, alpha: 1) : .white }
        initial.textAlignment = .center; initial.font = .systemFont(ofSize: 13)
        photo.contentMode = .scaleAspectFill
        for v in [initial, photo] {
            v.clipsToBounds = true; v.layer.cornerRadius = 12; v.translatesAutoresizingMaskIntoConstraints = false; addSubview(v)
            NSLayoutConstraint.activate([v.widthAnchor.constraint(equalToConstant: 24), v.heightAnchor.constraint(equalToConstant: 24),
                                         v.centerXAnchor.constraint(equalTo: centerXAnchor), v.centerYAnchor.constraint(equalTo: centerYAnchor)])
        }
        NSLayoutConstraint.activate([widthAnchor.constraint(equalToConstant: Self.side), heightAnchor.constraint(equalToConstant: Self.side)])
    }
    required init?(coder: NSCoder) { fatalError() }
    /// Shown only with several accounts.
    func show(_ r: Row, accounts: Int, avatars: Avatars, base: URL?) {
        isHidden = accounts < 2; photo.image = nil; file = r.accountAvatar
        initial.text = r.label.drop(while: { $0 == "@" }).first.map { $0.uppercased() } ?? "?"
        guard !isHidden, let wanted = r.accountAvatar, let base else { return }
        avatars.picture(wanted, tag: r.tag, base: base, pixels: 24 * traitCollection.displayScale) { [weak self] image in
            guard let self, self.file == wanted, image.size != .zero else { return }
            self.photo.image = image; self.initial.text = nil
        }
    }
}

private final class ChatCell: UICollectionViewCell {
    static let id = "chat"
    private let avatar = UILabel(), badge = AccountBadge(behind: .systemBackground), name = UILabel(), ring = UIView(), photo = UIImageView()
    /// The picture this cell is waiting for: a reused cell ignores the one of its earlier chat.
    private var file: String?
    override init(frame: CGRect) {
        super.init(frame: frame)
        avatar.textAlignment = .center; avatar.textColor = .white; avatar.clipsToBounds = true; avatar.translatesAutoresizingMaskIntoConstraints = false
        avatar.isAccessibilityElement = false
        avatar.font = .systemFont(ofSize: 20, weight: .semibold); avatar.layer.cornerRadius = 28
        photo.contentMode = .scaleAspectFill; photo.clipsToBounds = true; photo.layer.cornerRadius = 28; photo.translatesAutoresizingMaskIntoConstraints = false
        ring.layer.cornerRadius = 33; ring.layer.borderWidth = 3; ring.layer.borderColor = UIColor.tintColor.cgColor
        ring.isHidden = true; ring.translatesAutoresizingMaskIntoConstraints = false
        name.font = .preferredFont(forTextStyle: .caption1); name.adjustsFontForContentSizeCategory = true
        name.numberOfLines = 2; name.textAlignment = .center; name.translatesAutoresizingMaskIntoConstraints = false
        for v in [ring, avatar, photo, badge, name] { contentView.addSubview(v) }
        NSLayoutConstraint.activate([
            avatar.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 10), avatar.centerXAnchor.constraint(equalTo: contentView.centerXAnchor),
            avatar.widthAnchor.constraint(equalToConstant: 56), avatar.heightAnchor.constraint(equalToConstant: 56),
            photo.topAnchor.constraint(equalTo: avatar.topAnchor), photo.bottomAnchor.constraint(equalTo: avatar.bottomAnchor),
            photo.leadingAnchor.constraint(equalTo: avatar.leadingAnchor), photo.trailingAnchor.constraint(equalTo: avatar.trailingAnchor),
            ring.centerXAnchor.constraint(equalTo: avatar.centerXAnchor), ring.centerYAnchor.constraint(equalTo: avatar.centerYAnchor),
            ring.widthAnchor.constraint(equalToConstant: 66), ring.heightAnchor.constraint(equalToConstant: 66),
            // Top-right: 14 of 40 from the centre in the app, 20 of 56 here; mirrored in right-to-left.
            NSLayoutConstraint(item: badge, attribute: .leading, relatedBy: .equal, toItem: avatar, attribute: .centerX, multiplier: 1, constant: 20 - AccountBadge.side / 2), badge.centerYAnchor.constraint(equalTo: avatar.centerYAnchor, constant: -20),
            name.topAnchor.constraint(equalTo: avatar.bottomAnchor, constant: 8), name.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 2),
            name.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -2), name.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -8),
        ])
        isAccessibilityElement = true
    }
    required init?(coder: NSCoder) { fatalError() }
    func show(_ r: Row, accounts: Int, avatars: Avatars, base: URL?) {
        avatar.text = initials(r.name); avatar.backgroundColor = color(r.room); photo.image = nil
        file = r.avatar
        if let wanted = r.avatar, let base {
            avatars.picture(wanted, tag: r.tag, base: base, pixels: 56 * traitCollection.displayScale) { [weak self] image in
                guard let self, self.file == wanted, image.size != .zero else { return }
                // No initials behind a transparent picture.
                self.photo.image = image; self.avatar.text = nil; self.avatar.backgroundColor = .clear
            }
        }
        badge.show(r, accounts: accounts, avatars: avatars, base: base)
        name.text = r.name
        accessibilityLabel = accounts < 2 ? r.name : "\(r.name), \(r.label)"
        accessibilityTraits = isSelected ? [.button, .selected] : .button
    }
    override var isSelected: Bool { didSet { ring.isHidden = !isSelected; accessibilityTraits = isSelected ? [.button, .selected] : .button } }
}

final class ShareViewController: UIViewController, UICollectionViewDataSource, UICollectionViewDelegate, UISearchBarDelegate {
    private let search = UISearchBar(), error = UILabel(), panel = UIStackView(), to = UILabel(), summary = UILabel()
    private let mark = AccountBadge(behind: .secondarySystemBackground), markSlot = UIView()
    private let caption = UITextField(), send = UIButton(configuration: .filled()), thumb = UIImageView(), spin = UIActivityIndicatorView(style: .medium)
    private var grid: UICollectionView!
    private var rows: [Row] = [], accounts = 0
    private let avatars = Avatars()
    private var items: [Item] = [], skipped = 0, loaded = false
    private var chosen: Row?, sentCount = 0, busy = false
    private var parts: [UIView] = []
    /// The chat of a tapped suggestion, until it is picked (or found to be gone); `suggest` = donations are allowed.
    private var suggested: String?, suggest = false
    private let base = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group)?
        .appendingPathComponent("Library/Application Support/Gnobbi")

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        let bar = UINavigationBar(); bar.translatesAutoresizingMaskIntoConstraints = false
        let nav = UINavigationItem(title: "Gnobbi")
        nav.leftBarButtonItem = UIBarButtonItem(title: tr("Cancel"), style: .plain, target: self, action: #selector(cancel))
        bar.items = [nav]; view.addSubview(bar)

        search.placeholder = tr("Search"); search.delegate = self; search.searchBarStyle = .minimal; search.autocapitalizationType = .none
        search.translatesAutoresizingMaskIntoConstraints = false; search.accessibilityLabel = tr("Search")
        grid = UICollectionView(frame: .zero, collectionViewLayout: Self.layout(view.traitCollection))
        grid.dataSource = self; grid.delegate = self; grid.register(ChatCell.self, forCellWithReuseIdentifier: ChatCell.id)
        grid.keyboardDismissMode = .onDrag; grid.translatesAutoresizingMaskIntoConstraints = false
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (self: Self, _) in self.grid.setCollectionViewLayout(Self.layout(self.traitCollection), animated: false) }

        error.font = .preferredFont(forTextStyle: .footnote); error.adjustsFontForContentSizeCategory = true; error.textColor = .systemRed
        error.numberOfLines = 0; error.textAlignment = .center; error.isHidden = true

        to.font = .preferredFont(forTextStyle: .headline); to.adjustsFontForContentSizeCategory = true; to.numberOfLines = 2
        summary.font = .preferredFont(forTextStyle: .footnote); summary.adjustsFontForContentSizeCategory = true
        summary.textColor = .secondaryLabel; summary.numberOfLines = 2
        thumb.contentMode = .scaleAspectFill; thumb.clipsToBounds = true; thumb.layer.cornerRadius = 8; thumb.tintColor = .secondaryLabel
        thumb.isAccessibilityElement = false
        thumb.widthAnchor.constraint(equalToConstant: 56).isActive = true; thumb.heightAnchor.constraint(equalToConstant: 56).isActive = true
        let texts = UIStackView(arrangedSubviews: [to, summary]); texts.axis = .vertical; texts.spacing = 2
        // The chosen chat's account, at the top-right of the send box.
        markSlot.addSubview(mark)
        NSLayoutConstraint.activate([markSlot.widthAnchor.constraint(equalToConstant: AccountBadge.side), markSlot.heightAnchor.constraint(equalToConstant: 56),
                                     mark.topAnchor.constraint(equalTo: markSlot.topAnchor), mark.centerXAnchor.constraint(equalTo: markSlot.centerXAnchor)])
        let head = UIStackView(arrangedSubviews: [thumb, texts, markSlot]); head.spacing = 12; head.alignment = .center
        caption.placeholder = tr("Caption"); caption.borderStyle = .roundedRect; caption.font = .preferredFont(forTextStyle: .body)
        caption.adjustsFontForContentSizeCategory = true; caption.accessibilityLabel = tr("Caption"); caption.returnKeyType = .done
        caption.addTarget(self, action: #selector(dismissKeyboard), for: .editingDidEndOnExit)
        send.configuration?.title = tr("Send"); send.addTarget(self, action: #selector(doSend), for: .touchUpInside)
        send.configuration?.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { [panel] in var a = $0; a.font = .preferredFont(forTextStyle: .headline, compatibleWith: panel.traitCollection); return a }
        spin.hidesWhenStopped = true; spin.accessibilityLabel = tr("Sending")
        panel.axis = .vertical; panel.spacing = 10; panel.isLayoutMarginsRelativeArrangement = true; panel.layoutMargins = UIEdgeInsets(top: 12, left: 16, bottom: 12, right: 16)
        panel.backgroundColor = .secondarySystemBackground; panel.isHidden = true; panel.translatesAutoresizingMaskIntoConstraints = false
        // Above these sizes the search bar, the panel and the keyboard would leave no room for a whole chat row.
        view.maximumContentSizeCategory = .accessibilityMedium; panel.maximumContentSizeCategory = .extraExtraExtraLarge
        let go = UIStackView(arrangedSubviews: [send, spin]); go.spacing = 12; go.alignment = .center
        parts = [head, caption, go]
        for v in [error] + parts { panel.addArrangedSubview(v); v.isHidden = true }
        // The panel lies over the grid and runs down to the sheet's edge; its margins keep the content in the safe area.
        view.keyboardLayoutGuide.usesBottomSafeArea = false
        for v in [search, grid!, panel] { view.addSubview(v) }
        let g = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            bar.topAnchor.constraint(equalTo: g.topAnchor), bar.leadingAnchor.constraint(equalTo: view.leadingAnchor), bar.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            search.topAnchor.constraint(equalTo: bar.bottomAnchor), search.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 8), search.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -8),
            grid.topAnchor.constraint(equalTo: search.bottomAnchor), grid.leadingAnchor.constraint(equalTo: view.leadingAnchor), grid.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            grid.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            panel.leadingAnchor.constraint(equalTo: view.leadingAnchor), panel.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            panel.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
        ])
        suggested = (extensionContext?.intent as? INSendMessageIntent)?.conversationIdentifier
        reload()
        loadItems()
    }

    /// The grid is as tall as the sheet: what the panel or the keyboard covers becomes scroll space, so the last row can be seen whole.
    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        panel.layoutIfNeeded()
        // `center` and `bounds`, not `frame`: the slide-up transform must not count.
        let edge = panel.center.y + (panel.isHidden ? 1 : -1) * panel.bounds.height / 2
        let inset = max(0, grid.frame.maxY - edge - grid.safeAreaInsets.bottom)
        guard abs(inset - grid.contentInset.bottom) > 0.5 else { return }
        grid.contentInset.bottom = inset; grid.verticalScrollIndicatorInsets.bottom = inset
        revealChosen()
    }

    private func revealChosen() {
        guard let i = grid.indexPathsForSelectedItems?.first, let cell = grid.layoutAttributesForItem(at: i) else { return }
        grid.scrollRectToVisible(cell.frame, animated: false)
    }

    private static func layout(_ t: UITraitCollection) -> UICollectionViewLayout {
        let cols = t.preferredContentSizeCategory.isAccessibilityCategory ? 2 : 4
        let size = NSCollectionLayoutSize(widthDimension: .fractionalWidth(1 / CGFloat(cols)), heightDimension: .estimated(110))
        let row = NSCollectionLayoutGroup.horizontal(layoutSize: NSCollectionLayoutSize(widthDimension: .fractionalWidth(1), heightDimension: .estimated(110)), repeatingSubitem: NSCollectionLayoutItem(layoutSize: size), count: cols)
        return UICollectionViewCompositionalLayout(section: NSCollectionLayoutSection(group: row))
    }

    // MARK: chats

    private func reload() {
        var out: UnsafeMutablePointer<CChar>?
        guard let base, gnobbi_share_search(base.path, search.text ?? "", &out) == 0, let out,
              let json = (try? JSONSerialization.jsonObject(with: Data(bytes: out, count: strlen(out)))) as? [String: Any] else {
            show(error: tr("Sign in to Gnobbi first")); return
        }
        gnobbi_nse_free(out)
        accounts = json["accounts"] as? Int ?? 0
        rows = (json["rows"] as? [[String: Any]] ?? []).compactMap { r in
            guard let tag = r["tag"] as? String, let room = r["room"] as? String, let name = r["name"] as? String else { return nil }
            return Row(tag: tag, label: r["label"] as? String ?? "", room: room, name: name, conversation: r["conversation"] as? String ?? "", avatar: r["avatar"] as? String, accountAvatar: r["account_avatar"] as? String)
        }
        suggest = json["suggest"] as? Bool ?? false
        // A tapped suggestion opens on its chat, of its account. One that no longer exists leaves the plain picker.
        if let wanted = suggested, chosen == nil, let row = rows.first(where: { $0.conversation == wanted }) { pick(row) }
        suggested = nil
        if accounts == 0 { show(error: tr("Sign in to Gnobbi first")) }
        grid.reloadData()
        if let c = chosen, let i = rows.firstIndex(where: { $0.room == c.room && $0.tag == c.tag }) { grid.selectItem(at: IndexPath(item: i, section: 0), animated: false, scrollPosition: []); view.layoutIfNeeded(); revealChosen() }
    }

    func collectionView(_ v: UICollectionView, numberOfItemsInSection s: Int) -> Int { rows.count }
    func collectionView(_ v: UICollectionView, cellForItemAt i: IndexPath) -> UICollectionViewCell {
        let c = v.dequeueReusableCell(withReuseIdentifier: ChatCell.id, for: i) as! ChatCell
        c.show(rows[i.item], accounts: accounts, avatars: avatars, base: base)
        return c
    }
    func collectionView(_ v: UICollectionView, didSelectItemAt i: IndexPath) {
        pick(rows[i.item])
        view.endEditing(true)
    }
    private func pick(_ row: Row) {
        chosen = row; sentCount = 0
        to.text = row.name; mark.show(row, accounts: accounts, avatars: avatars, base: base); markSlot.isHidden = accounts < 2
        clearError(); updatePanel()
    }
    func searchBar(_ s: UISearchBar, textDidChange t: String) { reload() }
    func searchBarSearchButtonClicked(_ s: UISearchBar) { s.resignFirstResponder() }
    @objc private func dismissKeyboard() { view.endEditing(true) }

    // MARK: content

    private func loadItems() {
        let providers = Array(((extensionContext?.inputItems as? [NSExtensionItem])?.flatMap { $0.attachments ?? [] } ?? []).prefix(maxItems))
        DispatchQueue.global(qos: .userInitiated).async {
            var out: [Item] = [], skipped = 0
            for p in providers {
                guard let type = Self.fileType(p) else { skipped += 1; continue }
                let sem = DispatchSemaphore(value: 0)
                var item: Item?
                p.loadFileRepresentation(forTypeIdentifier: type.identifier) { url, _ in
                    defer { sem.signal() }
                    guard let url, let size = try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize else { return }
                    let img = type.conforms(to: .image)
                    // A GIF would lose its animation: it is skipped like any other file.
                    let shrink = size > maxBytes && img && !type.conforms(to: .gif)
                    guard size <= maxBytes || shrink else { return }
                    let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
                    let name = shrink ? url.deletingPathExtension().lastPathComponent + ".jpg" : url.lastPathComponent
                    let dst = dir.appendingPathComponent(name)
                    guard (try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)) != nil,
                          shrink ? Self.reduce(url, to: dst) : (try? FileManager.default.copyItem(at: url, to: dst)) != nil else { try? FileManager.default.removeItem(at: dir); return }
                    item = Item(url: dst, name: name, mime: shrink ? "image/jpeg" : type.preferredMIMEType ?? UTType(filenameExtension: url.pathExtension)?.preferredMIMEType ?? "application/octet-stream",
                                thumb: img ? Self.thumbnail(dst) : nil, symbol: type.conforms(to: .movie) ? "film" : "doc")
                }
                sem.wait()
                if let item { out.append(item) } else { skipped += 1 }
            }
            DispatchQueue.main.async { self.items = out; self.skipped = skipped; self.loaded = true; self.updatePanel() }
        }
    }

    /// Image, then video, then any file the provider can hand over as a file (Files app); links and text are not shared.
    private static func fileType(_ p: NSItemProvider) -> UTType? {
        let types = p.registeredTypeIdentifiers.compactMap { UTType($0) }
        return types.first { $0.conforms(to: .image) } ?? types.first { $0.conforms(to: .movie) }
            ?? types.first { $0.conforms(to: .data) && !$0.conforms(to: .url) && !$0.conforms(to: .text) || $0.conforms(to: .plainText) }
    }

    /// A photo above the cap goes out as a JPEG of at most 2016 px (half of a 12 MP side, a quarter of a 48 MP one), so ImageIO scales while
    /// decoding. Measured on a 48 MP JPEG: 82 MB peak; at 4096 px it was 350-420 MB, far over what iOS grants a share extension.
    private static func reduce(_ url: URL, to dst: URL) -> Bool {
        guard let src = CGImageSourceCreateWithURL(url as CFURL, nil),
              let cg = CGImageSourceCreateThumbnailAtIndex(src, 0, [kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceCreateThumbnailWithTransform: true, kCGImageSourceThumbnailMaxPixelSize: 2016] as CFDictionary),
              let out = CGImageDestinationCreateWithURL(dst as CFURL, UTType.jpeg.identifier as CFString, 1, nil) else { return false }
        CGImageDestinationAddImage(out, cg, [kCGImageDestinationLossyCompressionQuality: 0.85] as CFDictionary)
        return CGImageDestinationFinalize(out) && ((try? dst.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? Int.max) <= maxBytes
    }

    private static func thumbnail(_ url: URL) -> UIImage? {
        guard let src = CGImageSourceCreateWithURL(url as CFURL, nil),
              let cg = CGImageSourceCreateThumbnailAtIndex(src, 0, [kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceCreateThumbnailWithTransform: true, kCGImageSourceThumbnailMaxPixelSize: 160] as CFDictionary) else { return nil }
        return UIImage(cgImage: cg)
    }

    private func updatePanel() {
        for v in parts { v.isHidden = chosen == nil }
        if let first = items.first {
            thumb.image = first.thumb ?? UIImage(systemName: first.symbol); thumb.contentMode = first.thumb == nil ? .center : .scaleAspectFill
            summary.text = items.count == 1 ? first.name : String(format: tr("%d files"), items.count)
        } else {
            thumb.image = nil; summary.text = nil
        }
        if loaded && items.isEmpty { show(error: skipped > 0 ? tr("Too large or not supported") : tr("Nothing to send")) }
        else if skipped > 0 { show(error: String(format: tr("%d skipped: too large or not supported"), skipped)) }
        send.isEnabled = chosen != nil && !items.isEmpty && !busy
        panel.accessibilityLabel = chosen.map { String(format: tr("Send to %@"), accounts < 2 ? $0.name : "\($0.name), \($0.label)") }
        showPanel()
    }

    /// The panel is there for a chosen chat or an error; it slides up when it appears.
    private func showPanel() {
        let hide = chosen == nil && error.isHidden
        guard hide != panel.isHidden else { view.setNeedsLayout(); return }
        panel.isHidden = hide
        view.setNeedsLayout(); view.layoutIfNeeded()
        guard !hide, view.window != nil, !UIAccessibility.isReduceMotionEnabled else { return }
        panel.transform = CGAffineTransform(translationX: 0, y: panel.bounds.height)
        UIView.animate(withDuration: 0.22, delay: 0, options: .curveEaseOut) { self.panel.transform = .identity }
    }

    // MARK: send

    @objc private func cancel() {
        guard !busy else { return }
        cleanup()
        extensionContext?.cancelRequest(withError: NSError(domain: "net.meskatech.gnobbi.share", code: NSUserCancelledError))
    }

    @objc private func doSend() {
        guard let chosen, !busy, let base else { return }
        busy = true; clearError(); send.isEnabled = false; spin.startAnimating(); grid.isUserInteractionEnabled = false
        view.endEditing(true)
        let items = self.items, start = sentCount, text = caption.text ?? "", suggest = self.suggest
        let t0 = Date()
        DispatchQueue.global(qos: .userInitiated).async {
            var code: Int32 = 0, done = start
            var picture: UnsafeMutablePointer<UInt8>?
            var pictureLen = 0
            let parts = chosen.tag.split(separator: ":", maxSplits: 2).map(String.init)
            if parts.count != 3 { code = 1 }
            else if let pass = secret(tag: chosen.tag) {
                for i in start..<items.count {
                    DispatchQueue.main.async { self.summary.text = items.count == 1 ? items[i].name : String(format: tr("Sending %d of %d"), i + 1, items.count) }
                    var out: UnsafeMutablePointer<CChar>?
                    // The chat's picture (for the suggestion) is asked with the last file only.
                    let wanted = suggest && i == items.count - 1
                    code = withUnsafeMutablePointer(to: &picture) { p in
                        gnobbi_share_send(base.path, chosen.tag, pass, chosen.room, items[i].url.path, items[i].name, items[i].mime, i == 0 && !text.isEmpty ? text : nil, &out, wanted ? p : nil, &pictureLen)
                    }
                    if let out { gnobbi_nse_free(out) }
                    if code != 0 { break }
                    done = i + 1
                }
            } else { code = 3 }
            // What one usually shares to comes first next time.
            if code == 0 { gnobbi_share_record(base.path, chosen.tag, chosen.room) }
            let image = picture.map { Data(bytes: $0, count: pictureLen) }
            gnobbi_nse_free_bytes(picture, pictureLen)
            // Asked again: previews or notifications may have been hidden, or the chat left, while sending.
            if done > start && Self.maySuggest(base: base, row: chosen) {
                let intent = INSendMessageIntent(recipients: nil, outgoingMessageType: .outgoingMessageText, content: nil,
                                                 speakableGroupName: INSpeakableString(spokenPhrase: chosen.name),
                                                 conversationIdentifier: chosen.conversation, serviceName: nil, sender: nil, attachments: nil)
                donate(intent, conversation: chosen.conversation, direction: .outgoing, image: image, log: log)
            }
            log.notice("share \(code == 0 ? "sent" : "failed \(code)", privacy: .public) \(items.count - start, privacy: .public) in \(Int(Date().timeIntervalSince(t0) * 1000), privacy: .public) ms, peak \(gnobbi_nse_peak_footprint() / 1024, privacy: .public) KB")
            DispatchQueue.main.async {
                self.busy = false; self.spin.stopAnimating(); self.grid.isUserInteractionEnabled = true; self.sentCount = done
                if code == 0 { self.cleanup(); self.extensionContext?.completeRequest(returningItems: nil); return }
                // What went out stays sent: «Send» again continues with the rest.
                self.updatePanel()
                self.show(error: code == 2 ? tr("Could not send. Check the connection and try again.") : code == 3 ? tr("Gnobbi cannot open this account. Open Gnobbi and try again.") : tr("Could not send this file."))
            }
        }
    }

    private static func maySuggest(base: URL, row: Row) -> Bool {
        var out: UnsafeMutablePointer<CChar>?
        guard gnobbi_share_search(base.path, "", &out) == 0, let out else { return false }
        defer { gnobbi_nse_free(out) }
        let json = (try? JSONSerialization.jsonObject(with: Data(bytes: out, count: strlen(out)))) as? [String: Any]
        return json?["suggest"] as? Bool == true && (json?["rows"] as? [[String: Any]] ?? []).contains { $0["conversation"] as? String == row.conversation }
    }

    private func cleanup() { for i in items { try? FileManager.default.removeItem(at: i.url.deletingLastPathComponent()) } }

    private func show(error text: String) { error.text = text; error.isHidden = false; showPanel(); UIAccessibility.post(notification: .announcement, argument: text) }
    private func clearError() { error.isHidden = true; error.text = nil; showPanel() }
}
