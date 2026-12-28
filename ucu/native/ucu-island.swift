// ucu-island: MacBook Notch Dynamic Island UI and encrypted secret vault for ucu.
//
// Runs as a single shared per-user daemon so concurrent chats queue cleanly on the notch and
// plaintext secrets stay inside one native process (CryptoKit AES-256-GCM + macOS Keychain master
// key + LocalAuthentication), never entering the LLM context or process arguments.
//
//   ucu-island serve                            run the Unix socket daemon (island.sock)
//   ucu-island version                          print version
//   ucu-island vault list                       list stored entries (metadata only)
//   ucu-island vault add <id> [--kind ...]      add or update an entry (secret read from stdin)
//   ucu-island vault remove <id>                delete an entry
//   ucu-island demo <passkey|approve|login|toast>   preview a Notch Island state live
//
// Build: `ucu install` (swiftc -O native/ucu-island.swift -o ~/.local/bin/ucu-island)
import AppKit
import CryptoKit
import Darwin
import Foundation
import LocalAuthentication
import QuartzCore
import Security

// 2: a notice for a macOS dialog, in the banner's place. 3: asks which of several, and keeps a site's saved account
let VERSION = "ucu-island 4"
let APP_SUPPORT = NSHomeDirectory() + "/Library/Application Support/ucu"
let SOCKET_PATH = ProcessInfo.processInfo.environment["UCU_ISLAND_SOCKET"] ?? (APP_SUPPORT + "/island.sock")
let LOCK_PATH = ProcessInfo.processInfo.environment["UCU_ISLAND_LOCK"] ?? (APP_SUPPORT + "/island.lock")
let VAULT_PATH = ProcessInfo.processInfo.environment["UCU_VAULT_PATH"] ?? (APP_SUPPORT + "/vault.enc")
let APPROVALS_PATH = ProcessInfo.processInfo.environment["UCU_APPROVALS_PATH"] ?? (APP_SUPPORT + "/approvals.json")
let AUTH_PREFS_PATH = ProcessInfo.processInfo.environment["UCU_AUTH_PREFS_PATH"] ?? (APP_SUPPORT + "/auth-prefs.json")
let ACCOUNTS_PATH = ProcessInfo.processInfo.environment["UCU_ACCOUNTS_PATH"] ?? (APP_SUPPORT + "/accounts.json")
let KEYCHAIN_SERVICE = ProcessInfo.processInfo.environment["UCU_KEYCHAIN_SERVICE"] ?? "com.ucu.vault.master"
let KEYCHAIN_ACCOUNT = "default"
let SESSIONS_DIR = APP_SUPPORT + "/sessions"
let IDLE_EXIT_SECONDS: TimeInterval = 300
let PERMISSIONS_STAY_SECONDS: TimeInterval = 12

#if UCU_TESTING
// Built only for the unit tests (`swiftc -D UCU_TESTING`): the daemon then draws nothing and never becomes an app, and
// takes what a user would answer at the notch from a file. `ucu install` doesn't set the flag, so the installed
// binary has none of this.
enum TestSeam {
    static let answersPath = ProcessInfo.processInfo.environment["UCU_ISLAND_TEST_ANSWERS"]
    static let promptsPath = ProcessInfo.processInfo.environment["UCU_ISLAND_TEST_PROMPTS"]

    // The next answer, one per line: allow, always, deny, show, `fill <username> <secret> [remember]`, or
    // `pick <row>`. With none left the prompt waits, as it does for a user who is away.
    static func nextAnswer() -> String? {
        guard let answersPath, let text = try? String(contentsOfFile: answersPath, encoding: .utf8) else { return nil }
        var lines = text.split(separator: "\n", omittingEmptySubsequences: true).map(String.init)
        guard !lines.isEmpty else { return nil }
        let answer = lines.removeFirst()
        try? lines.joined(separator: "\n").write(toFile: answersPath, atomically: true, encoding: .utf8)
        return answer
    }

    // What the notch would have shown, one JSON object per line.
    static func record(_ prompt: [String: Any]) {
        guard let promptsPath, var data = try? JSONSerialization.data(withJSONObject: prompt, options: [.sortedKeys]) else {
            return
        }
        data.append(10)
        if let handle = FileHandle(forWritingAtPath: promptsPath) {
            handle.seekToEndOfFile()
            handle.write(data)
            handle.closeFile()
        } else {
            FileManager.default.createFile(atPath: promptsPath, contents: data)
        }
    }
}
#endif

func fail(_ message: String, _ code: Int32 = 1) -> Never {
    FileHandle.standardError.write((message + "\n").data(using: .utf8)!)
    exit(code)
}

func colorFromHex(_ hex: String?) -> NSColor {
    guard let hex, hex.hasPrefix("#"), hex.count == 7,
          let value = UInt32(hex.dropFirst(), radix: 16) else {
        return NSColor(srgbRed: 0.35, green: 0.65, blue: 1.0, alpha: 1.0)
    }
    return NSColor(
        srgbRed: CGFloat((value >> 16) & 255) / 255.0,
        green: CGFloat((value >> 8) & 255) / 255.0,
        blue: CGFloat(value & 255) / 255.0,
        alpha: 1.0
    )
}

// Normalize a URL or host to a lowercase bare hostname without port or trailing dot.
func normalizeHost(_ raw: String?) -> String? {
    guard let raw else { return nil }
    let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !trimmed.isEmpty else { return nil }
    if trimmed.contains("://"), let url = URL(string: trimmed), let host = url.host {
        return host.lowercased().trimmingCharacters(in: CharacterSet(charactersIn: "."))
    }
    if let url = URL(string: "https://" + trimmed), let host = url.host, !host.isEmpty {
        return host.lowercased().trimmingCharacters(in: CharacterSet(charactersIn: "."))
    }
    return trimmed.lowercased().trimmingCharacters(in: CharacterSet(charactersIn: "."))
}

// Strict dot-boundary domain match: "github.com" matches "github.com" and "gist.github.com",
// never "evilgithub.com".
func hostMatches(_ host: String, allowed: String) -> Bool {
    guard let h = normalizeHost(host), let a = normalizeHost(allowed), !h.isEmpty, !a.isEmpty else {
        return false
    }
    return h == a || h.hasSuffix("." + a)
}

func slugify(_ text: String) -> String {
    let lowered = text.lowercased()
    var out = ""
    var dash = false
    for scalar in lowered.unicodeScalars {
        if CharacterSet.alphanumerics.contains(scalar) {
            out.unicodeScalars.append(scalar)
            dash = false
        } else if !dash && !out.isEmpty {
            out.append("-")
            dash = true
        }
    }
    let trimmed = out.trimmingCharacters(in: CharacterSet(charactersIn: "-"))
    return trimmed.isEmpty ? "secret-\(Int(Date().timeIntervalSince1970))" : String(trimmed.prefix(48))
}

// The provider a prompt asks to sign in with, when its title is a sign-in and nothing else, such as `Click "Continue
// with Google"`. Such a prompt shows the provider's logo, and "Always" in it is for that sign-in.
func oauthProvider(inTitle title: String) -> String? {
    let pattern = #"^\W*(?:click\W+)?(?:continue|sign\s*in|log\s*in)\s+with\s+(google|apple|github|microsoft)\W*$"#
    guard let regex = try? NSRegularExpression(pattern: pattern, options: [.caseInsensitive]),
          let match = regex.firstMatch(in: title, range: NSRange(title.startIndex..., in: title)),
          let found = Range(match.range(at: 1), in: title) else { return nil }
    return title[found].lowercased()
}

func maskedPreview(_ secret: String, kind: String) -> String {
    if kind == "login" || secret.count <= 8 {
        return "••••••••"
    }
    return "\(secret.prefix(4))…\(secret.suffix(4))"
}

// MARK: - Keychain Master Key & Encrypted Vault

struct VaultEntry: Codable {
    var id: String
    var kind: String            // "login" | "api_key" | "secret"
    var label: String
    var domains: [String]       // normalized hosts allowed for this credential/secret
    var app: String?
    var username: String?
    var secret: String
    var autoApprove: Bool
    var allowedDestinations: [String]
    var createdAt: Double
    var lastUsedAt: Double?
    var ephemeral: Bool

    func metadata() -> [String: Any] {
        var dict: [String: Any] = [
            "id": id,
            "kind": kind,
            "label": label,
            "domains": domains,
            "preview": maskedPreview(secret, kind: kind),
            "auto_approve": autoApprove,
            "ephemeral": ephemeral,
            "created_at": createdAt,
        ]
        if let app, !app.isEmpty { dict["app"] = app }
        if let username, !username.isEmpty { dict["username"] = username }
        if !allowedDestinations.isEmpty { dict["allowed_destinations"] = allowedDestinations }
        if let lastUsedAt { dict["last_used_at"] = lastUsedAt }
        return dict
    }
}

struct AuthPref: Codable {
    var method: String          // "oauth" | "passkey" | "password" | "quick_login"
    var provider: String?       // "google" | "apple" | "github" | "microsoft"
    var account: String?        // optional email / profile name to pick automatically
    var updatedAt: Double
    var kind: String? = nil     // of a "saved_account", the browser's own: "passkey" | "password"
    var chosen: Bool? = nil     // the user turned on that this is used without asking: see `STORED`

    func toDict() -> [String: Any] {
        var d: [String: Any] = ["method": method, "updated_at": updatedAt]
        if let provider, !provider.isEmpty { d["provider"] = provider }
        if let account, !account.isEmpty { d["account"] = account }
        if let kind, !kind.isEmpty { d["kind"] = kind }
        return d
    }
}

// Learned account identity (no password needed — powers Google/Passkey 2-step sign-ins and account choosers!).
struct AccountProfile: Codable {
    var id: String
    var email: String
    var provider: String        // "google" | "apple" | "microsoft" | "email"
    var label: String
    var purpose: String         // e.g. "personal, dev, github" or "work, ommatrucking"
    var domains: [String]       // domains where this account has been used (learns over time!)
    var isDefault: Bool
    var useCount: Int
    var lastUsedAt: Double

    func toDict() -> [String: Any] {
        [
            "id": id,
            "email": email,
            "provider": provider,
            "label": label,
            "purpose": purpose,
            "domains": domains,
            "is_default": isDefault,
            "use_count": useCount,
            "last_used_at": lastUsedAt,
        ]
    }
}

// The version of what is kept of the user's answers. Before version 2 "Always" was on in a prompt until it was turned
// off, one Allow of a sign-in set how that site signs in, and an agent could choose any name to be remembered by. So
// what was kept then says little of what the user wanted. It isn't followed, and the user is asked once more.
let STORED = 2

struct VaultFile: Codable {
    var version: Int = STORED
    var entries: [VaultEntry] = []
}

struct ApprovalsFile: Codable {  // a plain list of names before version 2
    var version: Int = STORED
    var approved: [String] = []
}

// A vault that can't be read or saved says why, and that it was left as it is.
func vaultError(_ code: Int, _ message: String) -> NSError {
    NSError(domain: "ucu-island", code: code, userInfo: [NSLocalizedDescriptionKey: message])
}

final class VaultStore {
    private enum KeychainRead {
        case found(String)
        case missing
        case failed(Int32)
    }

    private let lock = NSLock()
    private var entries: [String: VaultEntry] = [:]
    private var rememberedKeys = Set<String>()
    private var loadedStamp: String?
    private var cachedKey: SymmetricKey?
    // The secrets in the vault file as this process last read or wrote it, to tell a save that loses one.
    private var savedSecrets: [String: String] = [:]
    private var keyFailure: (at: Date, error: NSError)?

    // Read the 32-byte AES-256 master key from macOS Keychain via `security -i` (stdin pipe, never argv) so
    // rebuilding `ucu-island` never triggers Keychain signature prompts. A key is made only for a vault that doesn't
    // exist yet and only when the Keychain says it has none: a vault file is sealed with its key, so a new key for
    // one that exists, or for one whose key just couldn't be read, would leave it unreadable for good.
    private func masterKey() throws -> SymmetricKey {
        if let cachedKey { return cachedKey }
        if let envHex = ProcessInfo.processInfo.environment["UCU_VAULT_TEST_KEY"] {
            guard let bytes = Self.decodeHex(envHex), bytes.count == 32 else {
                throw vaultError(5, "UCU_VAULT_TEST_KEY is not a key of 64 hex characters.")
            }
            let key = SymmetricKey(data: bytes)
            cachedKey = key
            return key
        }
        // A Keychain that can't be read is asked again after a moment, not at every call.
        if let keyFailure, -keyFailure.at.timeIntervalSinceNow < 5 { throw keyFailure.error }
        do {
            let key = try keychainKey()
            cachedKey = key
            keyFailure = nil
            return key
        } catch let error as NSError {
            keyFailure = (Date(), error)
            throw error
        }
    }

    private func keychainKey() throws -> SymmetricKey {
        let item = "the Keychain item \(KEYCHAIN_SERVICE)"
        switch Self.readKeychainSecret(service: KEYCHAIN_SERVICE, account: KEYCHAIN_ACCOUNT) {
        case .found(let hex):
            guard let bytes = Self.decodeHex(hex), bytes.count == 32 else {
                throw vaultError(2, "The vault key in \(item) is not a 32-byte key. Nothing was changed.")
            }
            return SymmetricKey(data: bytes)
        case .failed(let status):
            throw vaultError(2, "The vault key could not be read from \(item) (security exited with \(status)). "
                + "Nothing was changed.")
        case .missing:
            guard !FileManager.default.fileExists(atPath: VAULT_PATH) else {
                throw vaultError(2, "\(VAULT_PATH) exists, but its key is not in \(item), so it can't be read. "
                    + "Nothing was changed: restore the key, or move the file away to start an empty vault.")
            }
        }
        var raw = [UInt8](repeating: 0, count: 32)
        guard SecRandomCopyBytes(kSecRandomDefault, raw.count, &raw) == errSecSuccess else {
            throw vaultError(1, "Failed to generate random key")
        }
        let hex = raw.map { String(format: "%02x", $0) }.joined()
        if Self.writeKeychainSecret(service: KEYCHAIN_SERVICE, account: KEYCHAIN_ACCOUNT, secret: hex) {
            return SymmetricKey(data: Data(raw))
        }
        // Another ucu-island may have made the key in the same moment: then that one is the vault's.
        if case .found(let other) = Self.readKeychainSecret(service: KEYCHAIN_SERVICE, account: KEYCHAIN_ACCOUNT),
           let bytes = Self.decodeHex(other), bytes.count == 32 {
            return SymmetricKey(data: bytes)
        }
        throw vaultError(2, "Could not store the vault key in \(item).")
    }

    private static func decodeHex(_ hex: String) -> Data? {
        let clean = hex.trimmingCharacters(in: .whitespacesAndNewlines)
        guard clean.count % 2 == 0 else { return nil }
        var data = Data(capacity: clean.count / 2)
        var index = clean.startIndex
        while index < clean.endIndex {
            let next = clean.index(index, offsetBy: 2)
            guard let byte = UInt8(clean[index..<next], radix: 16) else { return nil }
            data.append(byte)
            index = next
        }
        return data
    }

    private static func runSecurity(stdin: String) -> (Int32, String) {
        let task = Process()
        #if UCU_TESTING
        let tool = ProcessInfo.processInfo.environment["UCU_SECURITY_TOOL"] ?? "/usr/bin/security"
        #else
        let tool = "/usr/bin/security"
        #endif
        task.executableURL = URL(fileURLWithPath: tool)
        task.arguments = ["-i"]
        let inputPipe = Pipe(), outputPipe = Pipe(), errorPipe = Pipe()
        task.standardInput = inputPipe
        task.standardOutput = outputPipe
        task.standardError = errorPipe
        do {
            try task.run()
        } catch {
            return (-1, "")
        }
        if let data = stdin.data(using: .utf8) {
            inputPipe.fileHandleForWriting.write(data)
        }
        try? inputPipe.fileHandleForWriting.close()
        let outData = outputPipe.fileHandleForReading.readDataToEndOfFile()
        task.waitUntilExit()
        return (task.terminationStatus, String(data: outData, encoding: .utf8) ?? "")
    }

    // `security` exits with 44 (errSecItemNotFound) when the Keychain has no such item. Any other failure, such as a
    // locked Keychain, says nothing about whether the key exists.
    private static func readKeychainSecret(service: String, account: String) -> KeychainRead {
        let cmd = "find-generic-password -s \(service) -a \(account) -w\n"
        let (status, out) = runSecurity(stdin: cmd)
        if status == 44 { return .missing }
        let value = out.trimmingCharacters(in: .whitespacesAndNewlines)
        return status == 0 && !value.isEmpty ? .found(value) : .failed(status)
    }

    // Without -U, so that a key that is there is never written over.
    private static func writeKeychainSecret(service: String, account: String, secret: String) -> Bool {
        let cmd = "add-generic-password -s \(service) -a \(account) -w \(secret)\n"
        let (status, _) = runSecurity(stdin: cmd)
        return status == 0
    }

    // Tells one state of the vault file from another, and nil only where there is none. A folder that can't be
    // searched, or a link whose file is away, hides a vault that may well exist.
    private func diskStamp() throws -> String? {
        var st = stat()
        if stat(VAULT_PATH, &st) == 0 {
            return "\(st.st_ino)-\(st.st_size)-\(st.st_mtimespec.tv_sec)-\(st.st_mtimespec.tv_nsec)"
        }
        let reason = errno
        if reason == ENOENT, lstat(VAULT_PATH, &st) != 0 { return nil }
        throw vaultError(6, "\(VAULT_PATH) could not be read (\(String(cString: strerror(reason)))). Nothing was changed.")
    }

    // Change what is in memory and save it. What couldn't be saved is taken back, or the next save would write it.
    private func changeLocked(_ id: String, to entry: VaultEntry?) throws {
        let before = entries[id]
        entries[id] = entry
        guard [before, entry].contains(where: { $0?.ephemeral == false }) else { return }
        do {
            try persistLocked()
        } catch {
            entries[id] = before
            throw error
        }
    }

    private static func open(_ cipher: Data, with key: SymmetricKey) throws -> [VaultEntry] {
        let plain = try AES.GCM.open(try AES.GCM.SealedBox(combined: cipher), using: key)
        let file = try JSONDecoder().decode(VaultFile.self, from: plain)
        guard file.version < STORED else { return file.entries }
        return file.entries.map { entry in
            var entry = entry
            entry.allowedDestinations = []
            if entry.kind != "login" { (entry.domains, entry.app) = ([], nil) }  // an agent could add places unseen
            return entry
        }
    }

    // What is in memory is replaced, and the file counted as read, only once the file has opened. A file that
    // didn't open is tried again at the next call, which fails the same way, so nothing is ever saved over it.
    private func ensureLoadedLocked() throws {
        let current = try diskStamp()
        if current == loadedStamp { return }
        var persisted: [VaultEntry] = []
        if current != nil {
            let cipher: Data
            do {
                cipher = try Data(contentsOf: URL(fileURLWithPath: VAULT_PATH))
            } catch {
                throw vaultError(6, "\(VAULT_PATH) could not be read (\(error.localizedDescription)). "
                    + "Nothing was changed.")
            }
            let key = try masterKey()
            do {
                persisted = try Self.open(cipher, with: key)
            } catch {
                throw vaultError(6, "\(VAULT_PATH) does not open with the vault key: the file is damaged, or it "
                    + "was sealed with another key. Nothing was changed. \(VAULT_PATH).bak, if there is one, is the "
                    + "vault as it was before a secret was last removed or replaced.")
            }
        }
        // Keep in-memory ephemeral entries; refresh persisted entries from disk.
        entries = entries.filter { $0.value.ephemeral }
        for entry in persisted {
            entries[entry.id] = entry
        }
        savedSecrets = Dictionary(persisted.map { ($0.id, $0.secret) }, uniquingKeysWith: { _, last in last })
        loadedStamp = current
    }

    private func persistLocked() throws {
        let persisted = entries.values.filter { !$0.ephemeral }.sorted { $0.id < $1.id }
        let file = VaultFile(entries: persisted)
        let plain = try JSONEncoder().encode(file)
        let key = try masterKey()
        let sealed = try AES.GCM.seal(plain, using: key)
        guard let combined = sealed.combined else {
            throw vaultError(3, "AES-GCM seal failed")
        }
        let dir = (VAULT_PATH as NSString).deletingLastPathComponent
        try FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        let tmp = VAULT_PATH + ".tmp-\(ProcessInfo.processInfo.processIdentifier)"
        _ = unlink(tmp)
        // The file that takes the vault's place has to be whole and has to open, which a full disk can prevent.
        guard FileManager.default.createFile(atPath: tmp, contents: combined, attributes: [.posixPermissions: 0o600]),
              chmod(tmp, 0o600) == 0,
              let written = try? Data(contentsOf: URL(fileURLWithPath: tmp)),
              (try? Self.open(written, with: key))?.count == persisted.count else {
            _ = unlink(tmp)
            throw vaultError(4, "The new vault file could not be written, so \(VAULT_PATH) was left as it is.")
        }
        // Only the vault this process read is replaced: what is in memory is not what another file holds. It is looked
        // at last, because reading the key and writing the new file take a while.
        guard try diskStamp() == loadedStamp else {
            _ = unlink(tmp)
            throw vaultError(4, "\(VAULT_PATH) changed while it was being saved, so nothing was saved. Try again.")
        }
        // A save that removes or replaces a secret keeps the vault as it was, beside it.
        let saving = Dictionary(uniqueKeysWithValues: persisted.map { ($0.id, $0.secret) })
        if savedSecrets.contains(where: { saving[$0.key] != $0.value }) {
            let backup = VAULT_PATH + ".bak", linked = backup + ".tmp-\(ProcessInfo.processInfo.processIdentifier)"
            _ = unlink(linked)
            guard link(VAULT_PATH, linked) == 0, rename(linked, backup) == 0 else {
                _ = unlink(linked)
                _ = unlink(tmp)
                throw vaultError(4, "\(VAULT_PATH) could not be kept as \(backup), so nothing was saved.")
            }
        }
        if rename(tmp, VAULT_PATH) != 0 {
            _ = unlink(tmp)
            throw vaultError(4, "Failed to save vault file")
        }
        _ = chmod(VAULT_PATH, 0o600)
        savedSecrets = saving
        loadedStamp = try? diskStamp()
    }

    func hasSecrets() throws -> Bool {
        lock.lock(); defer { lock.unlock() }
        try ensureLoadedLocked()
        return !entries.isEmpty
    }

    func list(domain: String? = nil, app: String? = nil, kind: String? = nil) throws -> [[String: Any]] {
        lock.lock(); defer { lock.unlock() }
        try ensureLoadedLocked()
        let wantedHost = normalizeHost(domain)
        let wantedApp = app?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return entries.values
            .filter { entry in
                if let kind, !kind.isEmpty, entry.kind != kind { return false }
                if let wantedHost {
                    guard entry.domains.contains(where: { hostMatches(wantedHost, allowed: $0) }) else { return false }
                }
                if let wantedApp, !wantedApp.isEmpty {
                    guard entry.app?.lowercased() == wantedApp else { return false }
                }
                return true
            }
            .sorted { $0.id < $1.id }
            .map { $0.metadata() }
    }

    // Whose place a new secret may take under an id that is in use.
    enum Replacing {
        case nothing    // it gets an id of its own
        case sameThing  // that of one of the same kind, name, place and user, which the user typed or signed in with
        case any        // the user named the id themself, on the command line, and what they leave out stays as it was
    }

    // An id is the caller's word for a secret, so nothing goes by it alone. A new secret takes over nothing that was
    // the old one's: not its sites and app, and not the destinations the user allowed it. And it doesn't take the
    // place of another unless it is a new one for the same thing, so that a key an agent captures, a second account
    // or a code for one use never costs the user a secret they saved.
    func store(id requestedId: String?, kind: String, label: String, domains: [String], app: String?,
               username: String?, secret: String, autoApprove: Bool, ephemeral: Bool, replacing: Replacing = .nothing,
               allowedDestinations: [String] = []) throws -> VaultEntry {
        lock.lock(); defer { lock.unlock() }
        try ensureLoadedLocked()
        let normDomains = Array(Set(domains.compactMap(normalizeHost))).sorted()
        let app = app?.isEmpty == false ? app : nil, username = username?.isEmpty == false ? username : nil
        let wanted = (requestedId?.isEmpty == false ? slugify(requestedId!) : nil)
            ?? slugify(label.isEmpty ? (normDomains.first ?? kind) : label)
        func givesWay(_ old: VaultEntry) -> Bool {
            switch replacing {
            case .nothing: return false
            case .sameThing:
                // A site is the whole of a place. A login from before could have an app beside it, which goes.
                return old.kind == kind && old.label == label && old.ephemeral == ephemeral
                    && old.domains == normDomains && (old.app == app || !normDomains.isEmpty)
                    && (old.username == nil || username == nil || old.username == username)
            case .any: return true
            }
        }
        var id = wanted, number = 2
        while let old = entries[id], !givesWay(old) {
            // The same secret captured once more. What is kept with it is the user's, and stays.
            if replacing == .nothing, old.secret == secret, old.ephemeral == ephemeral { return old }
            id = "\(wanted)-\(number)"
            number += 1
        }
        let old = entries[id], byUser = replacing == .any
        let same = old?.secret == secret ? old : nil
        let entry = VaultEntry(
            id: id,
            kind: kind,
            label: label.isEmpty ? id : label,
            domains: normDomains.isEmpty ? ((byUser ? old : same)?.domains ?? []) : normDomains,
            app: app ?? (byUser ? old?.app : normDomains.isEmpty ? same?.app : nil),
            username: username ?? old?.username,
            secret: secret,
            // One the user wants to be asked about each time stays one, unless they say otherwise themself.
            autoApprove: autoApprove && (byUser || old?.autoApprove ?? true),
            allowedDestinations: Array(Set((same?.allowedDestinations ?? []) + allowedDestinations)).sorted(),
            createdAt: same?.createdAt ?? Date().timeIntervalSince1970,
            lastUsedAt: same?.lastUsedAt,
            ephemeral: ephemeral
        )
        try changeLocked(id, to: entry)
        return entry
    }

    func find(id: String?, domain: String?, app: String?, kind: String?, account: String? = nil) throws -> VaultEntry? {
        lock.lock(); defer { lock.unlock() }
        try ensureLoadedLocked()
        if let id, !id.isEmpty {
            return entries[id] ?? entries[slugify(id)]
        }
        let wantedHost = normalizeHost(domain)
        let wantedApp = app?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let wantedAcct = account?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let matches = entries.values.filter { entry in
            if let kind, !kind.isEmpty, entry.kind != kind { return false }
            if let wantedHost {
                return entry.domains.contains { hostMatches(wantedHost, allowed: $0) }
            }
            if let wantedApp, !wantedApp.isEmpty {
                return entry.app?.lowercased() == wantedApp
            }
            return false
        }.sorted { ($0.lastUsedAt ?? $0.createdAt) > ($1.lastUsedAt ?? $1.createdAt) }
        if let wantedAcct, !wantedAcct.isEmpty {
            if let exact = matches.first(where: { ($0.username?.lowercased() == wantedAcct) || ($0.label.lowercased() == wantedAcct) }) {
                return exact
            }
            if let partial = matches.first(where: { ($0.username?.lowercased().contains(wantedAcct) == true) || ($0.label.lowercased().contains(wantedAcct)) }) {
                return partial
            }
        }
        return matches.first
    }

    func recordUse(id: String, addDestination: String? = nil) {
        lock.lock(); defer { lock.unlock() }
        guard (try? ensureLoadedLocked()) != nil, var entry = entries[id] else { return }
        entry.lastUsedAt = Date().timeIntervalSince1970
        if let addDestination, !addDestination.isEmpty, !entry.allowedDestinations.contains(addDestination) {
            entry.allowedDestinations.append(addDestination)
            entry.allowedDestinations.sort()
        }
        try? changeLocked(id, to: entry)
    }

    func delete(id: String) throws -> Bool {
        lock.lock(); defer { lock.unlock() }
        try ensureLoadedLocked()
        guard let found = [id, slugify(id)].first(where: { entries[$0] != nil }) else { return false }
        try changeLocked(found, to: nil)
        return true
    }

    func redact(_ text: String) -> String {
        lock.lock()
        try? ensureLoadedLocked()
        let pairs = entries.values
            .filter { $0.secret.count >= 8 }
            .map { ($0.id, $0.secret) }
            .sorted { $0.1.count > $1.1.count }
        lock.unlock()
        guard !pairs.isEmpty, !text.isEmpty else { return text }
        var out = text
        for (id, secret) in pairs {
            if out.contains(secret) {
                out = out.replacingOccurrences(of: secret, with: "[REDACTED:vault:\(id)]")
            }
        }
        return out
    }

    private var approvalsLoaded = false

    private func ensureApprovalsLoadedLocked() {
        guard !approvalsLoaded else { return }
        approvalsLoaded = true
        guard let data = try? Data(contentsOf: URL(fileURLWithPath: APPROVALS_PATH)),
              let file = try? JSONDecoder().decode(ApprovalsFile.self, from: data), file.version >= STORED else { return }
        rememberedKeys.formUnion(file.approved)
    }

    private func persistApprovalsLocked() {
        guard let data = try? JSONEncoder().encode(ApprovalsFile(approved: rememberedKeys.sorted())) else { return }
        let dir = (APPROVALS_PATH as NSString).deletingLastPathComponent
        try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        let tmp = APPROVALS_PATH + ".tmp-\(ProcessInfo.processInfo.processIdentifier)"
        FileManager.default.createFile(atPath: tmp, contents: data, attributes: [.posixPermissions: 0o600])
        _ = chmod(tmp, 0o600)
        _ = rename(tmp, APPROVALS_PATH)
    }

    func isRemembered(_ key: String) -> Bool {
        lock.lock(); defer { lock.unlock() }
        ensureApprovalsLoadedLocked()
        return rememberedKeys.contains(key)
    }

    func rememberApproval(_ key: String, persist: Bool = true) {
        lock.lock(); defer { lock.unlock() }
        ensureApprovalsLoadedLocked()
        rememberedKeys.insert(key)
        if persist { persistApprovalsLocked() }
    }

    // Per-site remembered preferred sign-in method (e.g. github.com -> oauth:google, linear.app -> passkey)
    private var authPrefs: [String: AuthPref] = [:]
    private var authPrefsLoaded = false

    private func ensureAuthPrefsLoadedLocked() {
        guard !authPrefsLoaded else { return }
        authPrefsLoaded = true
        guard let data = try? Data(contentsOf: URL(fileURLWithPath: AUTH_PREFS_PATH)),
              let map = try? JSONDecoder().decode([String: AuthPref].self, from: data) else { return }
        authPrefs = map.filter { $0.value.method != "oauth" || $0.value.chosen == true }
    }

    private func persistAuthPrefsLocked() {
        guard let data = try? JSONEncoder().encode(authPrefs) else { return }
        let dir = (AUTH_PREFS_PATH as NSString).deletingLastPathComponent
        try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        let tmp = AUTH_PREFS_PATH + ".tmp-\(ProcessInfo.processInfo.processIdentifier)"
        FileManager.default.createFile(atPath: tmp, contents: data, attributes: [.posixPermissions: 0o600])
        _ = chmod(tmp, 0o600)
        _ = rename(tmp, AUTH_PREFS_PATH)
    }

    func authPref(for domain: String) -> AuthPref? {
        lock.lock(); defer { lock.unlock() }
        ensureAuthPrefsLoadedLocked()
        guard let host = normalizeHost(domain) else { return nil }
        if let exact = authPrefs[host] { return exact }
        for (saved, pref) in authPrefs where hostMatches(host, allowed: saved) {
            return pref
        }
        return nil
    }

    /// `onlyIf` keeps what the site has: "unset" writes only where it has nothing, "same_method" also over an
    /// entry of the same method. False when nothing was written.
    @discardableResult
    func setAuthPref(domain: String, method: String, provider: String? = nil, account: String? = nil,
                     kind: String? = nil, onlyIf: String? = nil) -> Bool {
        lock.lock(); defer { lock.unlock() }
        ensureAuthPrefsLoadedLocked()
        guard let host = normalizeHost(domain) else { return false }
        let existing = authPrefs[host]
        if let existing, onlyIf == "unset" || (onlyIf == "same_method" && existing.method != method) { return false }
        let chosenAccount = (account?.isEmpty == false) ? account : existing?.account
        authPrefs[host] = AuthPref(
            method: method,
            provider: (provider?.isEmpty == false) ? provider?.lowercased() : nil,
            account: chosenAccount,
            updatedAt: Date().timeIntervalSince1970,
            kind: (kind?.isEmpty == false) ? kind : nil,
            chosen: true
        )
        persistAuthPrefsLocked()
        return true
    }

    // Learned account profiles (most-used accounts & which sites/purposes they belong to).
    private var accounts: [String: AccountProfile] = [:]
    private var accountsLoaded = false

    private func ensureAccountsLoadedLocked() {
        guard !accountsLoaded else { return }
        accountsLoaded = true
        guard let data = try? Data(contentsOf: URL(fileURLWithPath: ACCOUNTS_PATH)),
              let list = try? JSONDecoder().decode([AccountProfile].self, from: data) else { return }
        for a in list { accounts[a.id] = a }
    }

    private func persistAccountsLocked() {
        let sorted = accounts.values.sorted { ($0.useCount, $0.lastUsedAt) > ($1.useCount, $1.lastUsedAt) }
        guard let data = try? JSONEncoder().encode(sorted) else { return }
        let dir = (ACCOUNTS_PATH as NSString).deletingLastPathComponent
        try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        let tmp = ACCOUNTS_PATH + ".tmp-\(ProcessInfo.processInfo.processIdentifier)"
        FileManager.default.createFile(atPath: tmp, contents: data, attributes: [.posixPermissions: 0o600])
        _ = chmod(tmp, 0o600)
        _ = rename(tmp, ACCOUNTS_PATH)
    }

    func listAccounts() -> [[String: Any]] {
        lock.lock(); defer { lock.unlock() }
        ensureAccountsLoadedLocked()
        return accounts.values
            .sorted { ($0.isDefault ? 1 : 0, $0.useCount, $0.lastUsedAt) > ($1.isDefault ? 1 : 0, $1.useCount, $1.lastUsedAt) }
            .map { $0.toDict() }
    }

    func saveAccount(email: String, provider: String = "google", label: String = "", purpose: String = "",
                     domains: [String] = [], isDefault: Bool = false) -> AccountProfile {
        lock.lock(); defer { lock.unlock() }
        ensureAccountsLoadedLocked()
        let cleanEmail = email.trimmingCharacters(in: .whitespacesAndNewlines)
        let id = slugify(cleanEmail)
        let existing = accounts[id]
        let normDomains = Array(Set((existing?.domains ?? []) + domains.compactMap(normalizeHost))).sorted()
        let prov = provider.lowercased()
        if isDefault {
            for (k, var other) in accounts where other.provider == prov && k != id {
                other.isDefault = false
                accounts[k] = other
            }
        }
        let prof = AccountProfile(
            id: id,
            email: cleanEmail,
            provider: prov,
            label: label.isEmpty ? (existing?.label ?? cleanEmail) : label,
            purpose: purpose.isEmpty ? (existing?.purpose ?? "") : purpose,
            domains: normDomains,
            isDefault: isDefault || (existing?.isDefault ?? accounts.values.filter { $0.provider == prov }.isEmpty),
            useCount: (existing?.useCount ?? 0) + 1,
            lastUsedAt: Date().timeIntervalSince1970
        )
        accounts[id] = prof
        persistAccountsLocked()
        return prof
    }

    // Pick the best learned account for a login page (e.g. accounts.google.com for app_domain=github.com).
    // When `requireMatch` is true, an account must match the target/context domain, inferred provider, or explicit hint
    // (a default Google account must never be auto-filled onto an unrelated site like apple.com).
    func bestAccount(domain: String?, contextDomain: String?, provider: String?, hint: String?,
                     requireMatch: Bool = false) -> AccountProfile? {
        lock.lock(); defer { lock.unlock() }
        ensureAccountsLoadedLocked()
        guard !accounts.isEmpty else { return nil }
        let all = Array(accounts.values)
        let normDom = normalizeHost(domain)
        let normCtx = normalizeHost(contextDomain)
        let inferredProv: String? = {
            if let provider, !provider.isEmpty { return provider.lowercased() }
            if let normDom {
                if normDom.contains("google") { return "google" }
                if normDom.contains("apple") || normDom.contains("icloud") { return "apple" }
                if normDom.contains("microsoft") || normDom.contains("live.com") { return "microsoft" }
            }
            return nil
        }()
        if let hint, !hint.isEmpty {
            let low = hint.lowercased()
            if let exact = all.first(where: { $0.email.lowercased() == low }) { return exact }
            if let fuzzy = all.first(where: { $0.email.lowercased().contains(low) || $0.purpose.lowercased().contains(low) || $0.label.lowercased().contains(low) }) {
                return fuzzy
            }
        }
        func matchPoints(_ a: AccountProfile) -> Int {
            var s = 0
            if let normCtx, a.domains.contains(where: { hostMatches(normCtx, allowed: $0) }) { s += 100 }
            if let normDom, a.domains.contains(where: { hostMatches(normDom, allowed: $0) }) { s += 40 }
            if let inferredProv, a.provider == inferredProv { s += 50 }
            return s
        }
        func score(_ a: AccountProfile) -> (Int, Int, Double) {
            let m = matchPoints(a)
            let bonus = (a.isDefault && (!requireMatch || m > 0)) ? 20 : 0
            return (m + bonus, a.useCount, a.lastUsedAt)
        }
        let ranked = all.sorted { score($0) > score($1) }
        guard let top = ranked.first else { return nil }
        if requireMatch {
            guard matchPoints(top) > 0 else { return nil }
        } else {
            guard score(top).0 > 0 else { return nil }
        }
        return top
    }

    func recordAccountUse(email: String, domain: String?, contextDomain: String?) {
        lock.lock(); defer { lock.unlock() }
        ensureAccountsLoadedLocked()
        let id = slugify(email)
        guard var prof = accounts[id] else { return }
        prof.useCount += 1
        prof.lastUsedAt = Date().timeIntervalSince1970
        for d in [domain, contextDomain].compactMap(normalizeHost) where !prof.domains.contains(d) {
            prof.domains.append(d)
        }
        prof.domains.sort()
        accounts[id] = prof
        persistAccountsLocked()
    }
}

// MARK: - Notch Geometry & Dynamic Island Visual Surface

struct NotchGeometry {
    let screen: NSScreen
    let hasNotch: Bool
    let notchWidth: CGFloat
    let notchHeight: CGFloat
    let centerX: CGFloat
    let topY: CGFloat

    static func detect() -> NotchGeometry {
        // An agent's desktop is told by its display's vendor number: macOS numbers the names of two of them.
        let realScreens = NSScreen.screens.filter { screen in
            let id = (screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)?.uint32Value
            return id.map { CGDisplayVendorNumber($0) != 0x55C1 } ?? true
        }
        let pointer = NSEvent.mouseLocation
        let chosen = realScreens.first { $0.frame.contains(pointer) }
            ?? realScreens.first { $0.safeAreaInsets.top > 0 }
            ?? NSScreen.main
            ?? realScreens.first
            ?? NSScreen.screens[0]

        let safeTop = chosen.safeAreaInsets.top
        if safeTop > 0, let left = chosen.auxiliaryTopLeftArea, let right = chosen.auxiliaryTopRightArea {
            let width = max(140, right.minX - left.maxX)
            let center = (left.maxX + right.minX) / 2.0
            return NotchGeometry(
                screen: chosen,
                hasNotch: true,
                notchWidth: width,
                notchHeight: safeTop,
                centerX: center,
                topY: chosen.frame.maxY
            )
        }
        return NotchGeometry(
            screen: chosen,
            hasNotch: false,
            notchWidth: 160,
            notchHeight: 34,
            centerX: chosen.frame.midX,
            topY: chosen.frame.maxY - 8
        )
    }
}

// Pure black Dynamic Island panel that never steals focus unless the user clicks a credential field.
final class NotchPanel: NSPanel {
    var allowKeyFocus = false
    override var canBecomeKey: Bool { allowKeyFocus }
    override var canBecomeMain: Bool { false }
}

final class IslandBackdropView: NSView {
    static let padX: CGFloat = 24
    static let padBottom: CGFloat = 28

    var hasNotch = true { didSet { needsLayout = true } }
    var leftEar = true { didSet { needsLayout = true } }
    var rightEar = true { didSet { needsLayout = true } }
    var useShadowPadding = true { didSet { needsLayout = true } }
    var accentColor: NSColor = NSColor(white: 1.0, alpha: 0.25) {
        didSet { updateAccentRim() }
    }
    let contentContainer = NSView(frame: .zero)
    private let shapeLayer = CAShapeLayer()
    private let rimLayer = CAShapeLayer()
    private let pulseRimLayer = CAShapeLayer()

    var islandRect: CGRect {
        guard useShadowPadding else { return bounds }
        let px = bounds.width > Self.padX * 2 ? Self.padX : 0
        let pb = bounds.height > Self.padBottom ? Self.padBottom : 0
        return CGRect(x: px, y: pb, width: max(0, bounds.width - px * 2), height: max(0, bounds.height - pb))
    }

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layer?.masksToBounds = false
        shapeLayer.fillColor = NSColor.black.cgColor
        shapeLayer.shadowColor = NSColor.black.cgColor
        shapeLayer.shadowOpacity = 0.28
        shapeLayer.shadowRadius = 10
        shapeLayer.shadowOffset = CGSize(width: 0, height: -3)

        rimLayer.fillColor = NSColor.clear.cgColor
        rimLayer.strokeColor = NSColor(white: 1.0, alpha: 0.13).cgColor
        rimLayer.lineWidth = 1.0

        pulseRimLayer.fillColor = NSColor.clear.cgColor
        pulseRimLayer.strokeColor = NSColor.clear.cgColor
        pulseRimLayer.lineWidth = 1.6
        pulseRimLayer.lineCap = .round
        pulseRimLayer.opacity = 0

        layer?.addSublayer(shapeLayer)
        layer?.addSublayer(rimLayer)
        layer?.addSublayer(pulseRimLayer)
        contentContainer.wantsLayer = true
        addSubview(contentContainer)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not implemented") }

    // Clicks in the transparent shadow buffer pass straight through to the user's windows beneath.
    override func hitTest(_ point: NSPoint) -> NSView? {
        guard islandRect.contains(point) else { return nil }
        return super.hitTest(point)
    }

    private func updateAccentRim() {
        pulseRimLayer.strokeColor = accentColor.withAlphaComponent(0.85).cgColor
        pulseRimLayer.shadowColor = accentColor.cgColor
        pulseRimLayer.shadowRadius = 6
        pulseRimLayer.shadowOpacity = 0.85
        pulseRimLayer.shadowOffset = .zero
    }

    // Futuristic holographic rim scan sweep along the island contour on open / agent switch.
    func sweepGlow(color: NSColor, duration: CFTimeInterval = 0.62) {
        accentColor = color
        pulseRimLayer.removeAllAnimations()
        pulseRimLayer.opacity = 1.0

        let startAnim = CABasicAnimation(keyPath: "strokeStart")
        startAnim.fromValue = 0.0
        startAnim.toValue = 0.72
        startAnim.duration = duration
        startAnim.timingFunction = CAMediaTimingFunction(controlPoints: 0.22, 1.0, 0.36, 1.0)

        let endAnim = CABasicAnimation(keyPath: "strokeEnd")
        endAnim.fromValue = 0.18
        endAnim.toValue = 1.0
        endAnim.duration = duration
        endAnim.timingFunction = CAMediaTimingFunction(controlPoints: 0.16, 1.0, 0.30, 1.0)

        let fade = CAKeyframeAnimation(keyPath: "opacity")
        fade.values = [0.0, 0.95, 0.75, 0.0]
        fade.keyTimes = [0.0, 0.18, 0.62, 1.0]
        fade.duration = duration

        let group = CAAnimationGroup()
        group.animations = [startAnim, endAnim, fade]
        group.duration = duration
        group.fillMode = .forwards
        group.isRemovedOnCompletion = true
        pulseRimLayer.add(group, forKey: "rimSweep")
        pulseRimLayer.opacity = 0.0
    }

    override func layout() {
        super.layout()
        let rect = islandRect
        contentContainer.frame = rect
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        let localRect = CGRect(origin: .zero, size: rect.size)
        let body = Self.islandPath(in: localRect, hasNotch: hasNotch, leftEar: leftEar, rightEar: rightEar)
        let rim = Self.rimPath(in: localRect, hasNotch: hasNotch, leftEar: leftEar, rightEar: rightEar)
        shapeLayer.frame = rect
        shapeLayer.path = body
        shapeLayer.shadowPath = body
        rimLayer.frame = rect
        rimLayer.path = rim
        pulseRimLayer.frame = rect
        pulseRimLayer.path = rim
        CATransaction.commit()
    }

    // Concave top-ear silhouette flowing seamlessly out of the MacBook notch, or floating pill without one.
    static func islandPath(in rect: CGRect, hasNotch: Bool, leftEar: Bool = true, rightEar: Bool = true) -> CGPath {
        if !hasNotch {
            let r = min(20, rect.height / 2, rect.width / 2)
            return CGPath(roundedRect: rect.insetBy(dx: 0.5, dy: 0.5), cornerWidth: r, cornerHeight: r, transform: nil)
        }
        let earL: CGFloat = leftEar ? min(12, rect.height * 0.28) : 0
        let earR: CGFloat = rightEar ? min(12, rect.height * 0.28) : 0
        let bottomR: CGFloat = min(22, max(11, (rect.height - max(earL, earR)) * 0.65))
        let w = rect.width, h = rect.height
        let p = CGMutablePath()
        // In AppKit's non-flipped layer coordinates, y = h is the top edge (flush with display bezel).
        p.move(to: CGPoint(x: 0, y: h))
        if earL > 0 {
            p.addQuadCurve(to: CGPoint(x: earL, y: h - earL), control: CGPoint(x: earL, y: h))
        }
        p.addLine(to: CGPoint(x: earL, y: bottomR))
        p.addQuadCurve(to: CGPoint(x: earL + bottomR, y: 0), control: CGPoint(x: earL, y: 0))
        p.addLine(to: CGPoint(x: w - earR - bottomR, y: 0))
        p.addQuadCurve(to: CGPoint(x: w - earR, y: bottomR), control: CGPoint(x: w - earR, y: 0))
        if earR > 0 {
            p.addLine(to: CGPoint(x: w - earR, y: h - earR))
            p.addQuadCurve(to: CGPoint(x: w, y: h), control: CGPoint(x: w - earR, y: h))
        } else {
            p.addLine(to: CGPoint(x: w, y: h))
        }
        p.closeSubpath()
        return p
    }

    // Open hairline along the ears, sides and bottom only — never across the top display bezel.
    static func rimPath(in rect: CGRect, hasNotch: Bool, leftEar: Bool = true, rightEar: Bool = true) -> CGPath {
        if !hasNotch {
            return islandPath(in: rect, hasNotch: false)
        }
        let earL: CGFloat = leftEar ? min(12, rect.height * 0.28) : 0
        let earR: CGFloat = rightEar ? min(12, rect.height * 0.28) : 0
        let bottomR: CGFloat = min(22, max(11, (rect.height - max(earL, earR)) * 0.65))
        let w = rect.width, h = rect.height
        let p = CGMutablePath()
        p.move(to: CGPoint(x: 0.5, y: h))
        if earL > 0 {
            p.addQuadCurve(to: CGPoint(x: earL + 0.5, y: h - earL), control: CGPoint(x: earL + 0.5, y: h))
        }
        p.addLine(to: CGPoint(x: earL + 0.5, y: bottomR))
        p.addQuadCurve(to: CGPoint(x: earL + bottomR, y: 0.5), control: CGPoint(x: earL + 0.5, y: 0.5))
        p.addLine(to: CGPoint(x: w - earR - bottomR, y: 0.5))
        p.addQuadCurve(to: CGPoint(x: w - earR - 0.5, y: bottomR), control: CGPoint(x: w - earR - 0.5, y: 0.5))
        if earR > 0 {
            p.addLine(to: CGPoint(x: w - earR - 0.5, y: h - earR))
            p.addQuadCurve(to: CGPoint(x: w - 0.5, y: h), control: CGPoint(x: w - earR - 0.5, y: h))
        } else {
            p.addLine(to: CGPoint(x: w - 0.5, y: h))
        }
        return p
    }
}

final class PillButton: NSButton {
    var fillColor: NSColor
    var hoverColor: NSColor
    var textColor: NSColor
    private let labelText: String
    private let symbolName: String?
    private var tracking: NSTrackingArea?
    private var hovered = false

    init(title: String, symbol: String? = nil, fill: NSColor, hover: NSColor, text: NSColor,
         target: AnyObject?, action: Selector?) {
        self.fillColor = fill
        self.hoverColor = hover
        self.textColor = text
        self.labelText = title
        self.symbolName = symbol
        super.init(frame: .zero)
        self.target = target
        self.action = action
        self.title = ""
        isBordered = false
        wantsLayer = true
        layer?.cornerRadius = 13
        layer?.masksToBounds = true
        updateBackground()
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not implemented") }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let tracking { removeTrackingArea(tracking) }
        tracking = NSTrackingArea(rect: bounds, options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect],
                                  owner: self, userInfo: nil)
        addTrackingArea(tracking!)
    }

    override func mouseEntered(with event: NSEvent) { hovered = true; updateBackground() }
    override func mouseExited(with event: NSEvent) { hovered = false; updateBackground() }

    private func updateBackground() {
        layer?.backgroundColor = (hovered ? hoverColor : fillColor).cgColor
        needsDisplay = true
    }

    override func draw(_ dirtyRect: NSRect) {
        let attrs: [NSAttributedString.Key: Any] = [
            .foregroundColor: textColor,
            .font: NSFont.systemFont(ofSize: 12, weight: .semibold),
        ]
        let textSize = (labelText as NSString).size(withAttributes: attrs)
        var iconImg: NSImage?
        var iconSize = NSSize.zero
        if let symbolName, let raw = NSImage(systemSymbolName: symbolName, accessibilityDescription: labelText) {
            let cfg = NSImage.SymbolConfiguration(pointSize: 11.5, weight: .semibold)
            let styled = raw.withSymbolConfiguration(cfg) ?? raw
            iconSize = styled.size
            let tint = textColor
            iconImg = NSImage(size: iconSize, flipped: false) { dst in
                styled.draw(in: dst)
                tint.set()
                dst.fill(using: .sourceAtop)
                return true
            }
        }
        let gap: CGFloat = (iconImg != nil && !labelText.isEmpty) ? 5 : 0
        let groupW = iconSize.width + gap + textSize.width
        let startX = round((bounds.width - groupW) / 2)
        if let iconImg {
            iconImg.draw(in: NSRect(x: startX, y: round((bounds.height - iconSize.height) / 2),
                                    width: iconSize.width, height: iconSize.height))
        }
        if !labelText.isEmpty {
            (labelText as NSString).draw(
                at: CGPoint(x: startX + iconSize.width + gap, y: round((bounds.height - textSize.height) / 2) + 0.5),
                withAttributes: attrs
            )
        }
    }
}

// Compact toggle pill for single-line notch approval ("Once" by default, click to switch to "Always").
final class ScopeTogglePill: NSButton {
    private let onLabel: String
    private let offLabel: String
    private var tracking: NSTrackingArea?
    private var hovered = false

    init(onLabel: String, offLabel: String = "Once", on: Bool = false) {
        self.onLabel = onLabel
        self.offLabel = offLabel
        super.init(frame: .zero)
        setButtonType(.toggle)
        self.state = on ? .on : .off
        self.title = ""
        isBordered = false
        wantsLayer = true
        layer?.cornerRadius = 11.5
        layer?.masksToBounds = true
        target = self
        action = #selector(toggled)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not implemented") }

    @objc private func toggled() { needsDisplay = true }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let tracking { removeTrackingArea(tracking) }
        tracking = NSTrackingArea(rect: bounds, options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect],
                                  owner: self, userInfo: nil)
        addTrackingArea(tracking!)
    }

    override func mouseEntered(with event: NSEvent) { hovered = true; needsDisplay = true }
    override func mouseExited(with event: NSEvent) { hovered = false; needsDisplay = true }

    override func draw(_ dirtyRect: NSRect) {
        let isOn = (state == .on)
        let bg = isOn
            ? NSColor(srgbRed: 0.16, green: 0.72, blue: 0.48, alpha: hovered ? 0.36 : 0.25)
            : NSColor(white: 1.0, alpha: hovered ? 0.18 : 0.10)
        let border = isOn
            ? NSColor(srgbRed: 0.24, green: 0.86, blue: 0.60, alpha: 0.55)
            : NSColor(white: 1.0, alpha: 0.16)
        let fg = isOn
            ? NSColor(srgbRed: 0.45, green: 0.96, blue: 0.72, alpha: 1.0)
            : NSColor(white: 1.0, alpha: 0.65)
        layer?.backgroundColor = bg.cgColor
        layer?.borderWidth = 1
        layer?.borderColor = border.cgColor

        let text = isOn ? onLabel : offLabel
        let attrs: [NSAttributedString.Key: Any] = [
            .foregroundColor: fg,
            .font: NSFont.systemFont(ofSize: 11, weight: .semibold),
        ]
        let sz = (text as NSString).size(withAttributes: attrs)
        var iconImg: NSImage?
        var iconSize = NSSize.zero
        let symName = isOn ? "infinity" : "1.circle"
        if let raw = NSImage(systemSymbolName: symName, accessibilityDescription: text) {
            let styled = raw.withSymbolConfiguration(.init(pointSize: 10.5, weight: .semibold)) ?? raw
            iconSize = styled.size
            iconImg = NSImage(size: iconSize, flipped: false) { dst in
                styled.draw(in: dst)
                fg.set()
                dst.fill(using: .sourceAtop)
                return true
            }
        }
        let gap: CGFloat = iconImg != nil ? 4 : 0
        let total = iconSize.width + gap + sz.width
        let x = round((bounds.width - total) / 2)
        if let iconImg {
            iconImg.draw(in: NSRect(x: x, y: round((bounds.height - iconSize.height) / 2),
                                    width: iconSize.width, height: iconSize.height))
        }
        (text as NSString).draw(at: CGPoint(x: x + iconSize.width + gap, y: round((bounds.height - sz.height) / 2) + 0.5),
                                withAttributes: attrs)
    }
}

// One-tap OAuth / Passkey button rendered inside the expanded Login Form when a page offers Google, Passkey, Apple, etc.
final class QuickAuthPill: NSButton {
    let authMethod: String
    let authProvider: String?
    private let labelText: String
    private var tracking: NSTrackingArea?
    private var hovered = false

    init(method: String, provider: String?, title: String, target: AnyObject?, action: Selector?) {
        self.authMethod = method
        self.authProvider = provider
        self.labelText = title
        super.init(frame: .zero)
        self.target = target
        self.action = action
        self.title = ""
        isBordered = false
        wantsLayer = true
        layer?.cornerRadius = 9
        layer?.masksToBounds = true
        updateBg()
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not implemented") }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let tracking { removeTrackingArea(tracking) }
        tracking = NSTrackingArea(rect: bounds, options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect],
                                  owner: self, userInfo: nil)
        addTrackingArea(tracking!)
    }

    override func mouseEntered(with event: NSEvent) { hovered = true; updateBg() }
    override func mouseExited(with event: NSEvent) { hovered = false; updateBg() }

    private func updateBg() {
        layer?.backgroundColor = NSColor(white: 1.0, alpha: hovered ? 0.18 : 0.10).cgColor
        layer?.borderWidth = 1
        layer?.borderColor = NSColor(white: 1.0, alpha: hovered ? 0.30 : 0.16).cgColor
        needsDisplay = true
    }

    override func draw(_ dirtyRect: NSRect) {
        let attrs: [NSAttributedString.Key: Any] = [
            .foregroundColor: NSColor.white,
            .font: NSFont.systemFont(ofSize: 12, weight: .semibold),
        ]
        let textSz = (labelText as NSString).size(withAttributes: attrs)
        let iconSide: CGFloat = 16
        let gap: CGFloat = 6
        let totalW = iconSide + gap + textSz.width
        let x0 = round((bounds.width - totalW) / 2)
        let iconRect = NSRect(x: x0, y: round((bounds.height - iconSide) / 2), width: iconSide, height: iconSide)

        if let provider = authProvider {
            let v = ProviderLogoView(provider: provider.lowercased(), size: iconSide)
            v.frame = NSRect(origin: .zero, size: iconRect.size)
            let img = NSImage(size: iconRect.size, flipped: false) { _ in
                v.draw(v.bounds)
                return true
            }
            img.draw(in: iconRect)
        } else if authMethod == "passwords", let sym = NSImage(systemSymbolName: "key.icloud.fill", accessibilityDescription: "Passwords") {
            let styled = sym.withSymbolConfiguration(.init(pointSize: 13.5, weight: .semibold)) ?? sym
            let sky = NSColor(srgbRed: 0.45, green: 0.74, blue: 1.0, alpha: 1.0)
            let tinted = NSImage(size: iconRect.size, flipped: false) { dst in
                styled.draw(in: dst)
                sky.set()
                dst.fill(using: .sourceAtop)
                return true
            }
            tinted.draw(in: iconRect)
        } else if authMethod == "passkey", let sym = NSImage(systemSymbolName: "touchid", accessibilityDescription: "Passkey") {
            let styled = sym.withSymbolConfiguration(.init(pointSize: 14, weight: .medium)) ?? sym
            let rose = NSColor(srgbRed: 1.0, green: 0.27, blue: 0.42, alpha: 1.0)
            let tinted = NSImage(size: iconRect.size, flipped: false) { dst in
                styled.draw(in: dst)
                rose.set()
                dst.fill(using: .sourceAtop)
                return true
            }
            tinted.draw(in: iconRect)
        }
        (labelText as NSString).draw(at: CGPoint(x: x0 + iconSide + gap, y: round((bounds.height - textSz.height) / 2) + 0.5),
                                     withAttributes: attrs)
    }
}

// High-contrast dark-mode checkbox that renders crisp on pure black regardless of system Light/Dark appearance.
final class DarkCheckButton: NSButton {
    private let labelText: String

    init(title: String, checked: Bool) {
        self.labelText = title
        super.init(frame: .zero)
        setButtonType(.toggle)
        self.state = checked ? .on : .off
        self.title = ""
        isBordered = false
        target = self
        action = #selector(toggled)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not implemented") }

    @objc private func toggled() { needsDisplay = true }

    override func draw(_ dirtyRect: NSRect) {
        guard let ctx = NSGraphicsContext.current?.cgContext else { return }
        ctx.setAllowsAntialiasing(true)
        let boxSize: CGFloat = 14
        let boxRect = CGRect(x: 0.5, y: round((bounds.height - boxSize) / 2), width: boxSize, height: boxSize)
        let boxPath = CGPath(roundedRect: boxRect, cornerWidth: 4, cornerHeight: 4, transform: nil)
        if state == .on {
            ctx.setFillColor(NSColor.white.cgColor)
            ctx.addPath(boxPath); ctx.fillPath()
            // Crisp black checkmark (NSButton is flipped: y grows downward)
            ctx.setStrokeColor(NSColor.black.cgColor)
            ctx.setLineWidth(1.85)
            ctx.setLineCap(.round); ctx.setLineJoin(.round)
            ctx.move(to: CGPoint(x: boxRect.minX + 3.2, y: boxRect.midY + 0.4))
            ctx.addLine(to: CGPoint(x: boxRect.minX + 5.8, y: boxRect.maxY - 3.6))
            ctx.addLine(to: CGPoint(x: boxRect.maxX - 3.0, y: boxRect.minY + 3.6))
            ctx.strokePath()
        } else {
            ctx.setFillColor(NSColor(white: 1.0, alpha: 0.08).cgColor)
            ctx.addPath(boxPath); ctx.fillPath()
            ctx.setStrokeColor(NSColor(white: 1.0, alpha: 0.42).cgColor)
            ctx.setLineWidth(1.1)
            ctx.addPath(boxPath); ctx.strokePath()
        }
        let attrs: [NSAttributedString.Key: Any] = [
            .foregroundColor: NSColor(white: 1.0, alpha: 0.78),
            .font: NSFont.systemFont(ofSize: 11.5, weight: .regular),
        ]
        let sz = (labelText as NSString).size(withAttributes: attrs)
        (labelText as NSString).draw(at: CGPoint(x: boxSize + 8, y: round((bounds.height - sz.height) / 2)),
                                     withAttributes: attrs)
    }
}

final class PaddedTextFieldCell: NSTextFieldCell {
    private func textRect(_ rect: NSRect) -> NSRect {
        let lineH: CGFloat = 17
        let dy = max(2, floor((rect.height - lineH) / 2))
        return NSRect(x: rect.minX + 10, y: rect.minY + dy, width: max(0, rect.width - 20), height: lineH)
    }
    override func drawingRect(forBounds rect: NSRect) -> NSRect { textRect(rect) }
    override func edit(withFrame rect: NSRect, in controlView: NSView, editor textObj: NSText, delegate: Any?, event: NSEvent?) {
        super.edit(withFrame: textRect(rect), in: controlView, editor: textObj, delegate: delegate, event: event)
    }
    override func select(withFrame rect: NSRect, in controlView: NSView, editor textObj: NSText, delegate: Any?, start selStart: Int, length selLength: Int) {
        super.select(withFrame: textRect(rect), in: controlView, editor: textObj, delegate: delegate, start: selStart, length: selLength)
    }
}

final class PaddedSecureFieldCell: NSSecureTextFieldCell {
    private func textRect(_ rect: NSRect) -> NSRect {
        let lineH: CGFloat = 17
        let dy = max(2, floor((rect.height - lineH) / 2))
        return NSRect(x: rect.minX + 10, y: rect.minY + dy, width: max(0, rect.width - 20), height: lineH)
    }
    override func drawingRect(forBounds rect: NSRect) -> NSRect { textRect(rect) }
    override func edit(withFrame rect: NSRect, in controlView: NSView, editor textObj: NSText, delegate: Any?, event: NSEvent?) {
        super.edit(withFrame: textRect(rect), in: controlView, editor: textObj, delegate: delegate, event: event)
    }
    override func select(withFrame rect: NSRect, in controlView: NSView, editor textObj: NSText, delegate: Any?, start selStart: Int, length selLength: Int) {
        super.select(withFrame: textRect(rect), in: controlView, editor: textObj, delegate: delegate, start: selStart, length: selLength)
    }
}

final class PaddedTextField: NSTextField {
    override class var cellClass: AnyClass? {
        get { PaddedTextFieldCell.self }
        set {}
    }
}

final class PaddedSecureField: NSSecureTextField {
    override class var cellClass: AnyClass? {
        get { PaddedSecureFieldCell.self }
        set {}
    }
}

private enum SecretPaste: String {
    case cleared = "Pasted. Clipboard cleared."
    case kept = "Pasted. Clipboard kept."
    case changed = "Clipboard changed. Try again."
    case noText = "Copy one text item first."
    case failed = "Couldn’t paste. Try again."

    private static func singleText(on board: NSPasteboard) -> String? {
        guard let items = board.pasteboardItems, items.count == 1,
              !items[0].types.contains(.fileURL) else { return nil }
        return items[0].string(forType: .string)
    }

    static func perform(from board: NSPasteboard, insert: (String) -> Bool) -> Self {
        let version = board.changeCount
        guard let text = singleText(on: board), !text.isEmpty else { return .noText }
        guard board.changeCount == version else { return .changed }
        guard insert(text) else { return .failed }
        guard board.changeCount == version,
              singleText(on: board)?.utf8.elementsEqual(text.utf8) == true,
              board.changeCount == version else { return .kept }
        let cleared = board.clearContents()
        guard cleared != version, board.changeCount == cleared, board.pasteboardItems?.isEmpty == true else {
            return .kept
        }
        return .cleared
    }
}

// MARK: - Agent Identity & Vector Harness Logos

struct AgentIdentity {
    let harness: String
    let harnessId: String
    let agent: String
    let color: NSColor
    var taskTitle: String?

    static func from(_ req: [String: Any]) -> AgentIdentity {
        let who = (req["who"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let explicitHarness = (req["harness"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let explicitId = (req["harness_id"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let explicitAgent = (req["agent"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)

        let parts = who.split(separator: ":", maxSplits: 1).map(String.init)
        let rawHarness = !explicitHarness.isEmpty ? explicitHarness : (parts.first ?? "Agent")
        let rawAgent = !explicitAgent.isEmpty ? explicitAgent : (parts.count > 1 ? parts[1] : "session")

        let probe = (explicitId.isEmpty ? rawHarness : explicitId).lowercased()
        let (hid, hname): (String, String) = {
            if probe.contains("claude") { return ("claude", explicitHarness.isEmpty ? "Claude Code" : explicitHarness) }
            if probe.contains("cursor") { return ("cursor", explicitHarness.isEmpty ? "Cursor" : explicitHarness) }
            if probe.contains("codex") || probe.contains("openai") || probe.contains("chatgpt") {
                return ("codex", explicitHarness.isEmpty ? "Codex" : explicitHarness)
            }
            if probe.contains("opencode") { return ("opencode", explicitHarness.isEmpty ? "opencode" : explicitHarness) }
            if probe.contains("windsurf") || probe.contains("codeium") {
                return ("windsurf", explicitHarness.isEmpty ? "Windsurf" : explicitHarness)
            }
            let clean = rawHarness.isEmpty || rawHarness == "unknown" ? "Agent" : rawHarness
            return ("generic", clean)
        }()

        return AgentIdentity(
            harness: hname,
            harnessId: hid,
            agent: rawAgent.isEmpty || rawAgent == "?" ? "session" : rawAgent,
            color: colorFromHex(req["color"] as? String),
            taskTitle: req["op"] as? String == "agent_state" ? req["task_title"] as? String : nil
        )
    }
}

/// The outline of a vendor's own mark: the `d` of an SVG path and the box it is drawn in. They are the outlines
/// Usagebar shows, filled in one color with no tile behind them.
struct MarkOutline {
    let box: CGRect
    let path: CGPath

    init(box: CGRect, d: String) {
        self.box = box
        self.path = MarkOutline.parse(d)
    }

    static let claudeSpark = MarkOutline(
        box: CGRect(x: 0, y: 0, width: 100, height: 101),
        d: "m19.6 66.5 19.7-11 .3-1-.3-.5h-1l-3.3-.2-11.2-.3L14 53l-9.5-.5-2.4-.5L0 49" +
        "l.2-1.5 2-1.3 2.9.2 6.3.5 9.5.6 6.9.4L38 49.1h1.6l.2-.7-.5-.4-.4-.4L29 41" +
        "l-10.6-7-5.6-4.1-3-2-1.5-2-.6-4.2 2.7-3 3.7.3.9.2 3.7 2.9 8 6.1L37 36l1.5 1.2.6-.4.1-.3-.7-1.1" +
        "L33 25l-6-10.4-2.7-4.3-.7-2.6c-.3-1-.4-2-.4-3l3-4.2L28 0l4.2.6L33.8 2l2.6 6 4.1 9.3L47 29.9" +
        "l2 3.8 1 3.4.3 1h.7v-.5l.5-7.2 1-8.7 1-11.2.3-3.2 1.6-3.8 3-2L61 2.6l2 2.9-.3 1.8-1.1 7.7" +
        "L59 27.1l-1.5 8.2h.9l1-1.1 4.1-5.4 6.9-8.6 3-3.5L77 13l2.3-1.8h4.3" +
        "l3.1 4.7-1.4 4.9-4.4 5.6-3.7 4.7-5.3 7.1-3.2 5.7.3.4h.7" +
        "l12-2.6 6.4-1.1 7.6-1.3 3.5 1.6.4 1.6-1.4 3.4-8.2 2-9.6 2-14.3 3.4-.2.1.2.3 6.4.6 2.8.2h6.8" +
        "l12.6 1 3.3 2 1.9 2.7-.3 2-5.1 2.6-6.8-1.6-16-3.8-5.4-1.3h-.8v.4l4.6 4.5 8.3 7.5L89 80.1" +
        "l.5 2.4-1.3 2-1.4-.2-9.2-7-3.6-3-8-6.8h-.5v.7" +
        "l1.8 2.7 9.8 14.7.5 4.5-.7 1.4-2.6 1-2.7-.6-5.8-8-6-9-4.7-8.2-.5.4-2.9 30.2-1.3 1.5-3 1.2-2.5-2-1.4-3 1.4-6.2 1.6-8 1.3-6.4 1.2-7.9.7-2.6" +
        "v-.2H49L43 72l-9 12.3-7.2 7.6-1.7.7-3-1.5.3-2.8L24 86l10-12.8 6-7.9 4-4.6-.1-.5h-.3L17.2 77.4" +
        "l-4.7.6-2-2 .2-3 1-1 8-5.5Z")
    static let codexGlyph = MarkOutline(
        box: CGRect(x: 181, y: 93, width: 356, height: 356),
        d: "M335.388 93.5425C360.306 93.5427 382.865 103.64 399.199 119.964" +
        "C406.656 117.97 414.493 116.906 422.579 116.906C472.432 116.906 512.846 157.32 512.846 207.172" +
        "C512.846 215.258 511.781 223.096 509.787 230.553C526.112 246.887 536.209 269.446 536.209 294.364" +
        "C536.209 336.131 507.841 371.272 469.322 381.573C459.021 420.091 423.881 448.458 382.114 448.458" +
        "C357.197 448.458 334.636 438.362 318.302 422.038C310.846 424.032 303.008 425.097 294.923 425.097" +
        "C245.07 425.097 204.656 384.682 204.656 334.83C204.656 326.744 205.719 318.905 207.714 311.448" +
        "C191.389 295.114 181.293 272.555 181.293 247.638C181.293 205.871 209.66 170.73 248.179 160.429" +
        "C258.48 121.91 293.621 93.5425 335.388 93.5425ZM289.933 215.379" +
        "C286.192 208.618 277.676 206.17 270.915 209.911C264.153 213.652 261.705 222.167 265.446 228.928" +
        "L290.102 273.486L265.58 315.843C261.708 322.531 263.991 331.091 270.678 334.963" +
        "C277.366 338.835 285.928 336.553 289.8 329.865L316.68 283.433L316.995 282.869" +
        "C320.04 277.186 320.107 270.367 317.172 264.626L316.868 264.056L289.933 215.379ZM371.177 307.745" +
        "C363.45 307.745 357.185 314.01 357.185 321.738C357.185 329.466 363.45 335.731 371.177 335.731" +
        "H437.862C445.59 335.731 451.855 329.465 451.855 321.738" +
        "C451.855 314.01 445.59 307.745 437.862 307.745H371.177Z")

    /// Reads the move, line, curve and close commands of an SVG path, absolute or relative. An outline that uses
    /// another command is drawn up to it.
    static func parse(_ d: String) -> CGPath {
        var commands: [(Character, [CGFloat])] = []
        var digits = ""
        func flush() {
            if let value = Double(digits), !commands.isEmpty { commands[commands.count - 1].1.append(CGFloat(value)) }
            digits = ""
        }
        for character in d {
            if character.isLetter {
                flush()
                commands.append((character, []))
            } else if character == "-" || character == "+" {
                flush()
                digits.append(character)
            } else if character == "." {
                if digits.contains(".") { flush() }
                digits.append(character)
            } else if character.isNumber {
                digits.append(character)
            } else {
                flush()
            }
        }
        flush()

        let path = CGMutablePath()
        var at = CGPoint.zero, start = CGPoint.zero
        for (command, values) in commands {
            let relative = command.isLowercase
            func point(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
                relative ? CGPoint(x: at.x + x, y: at.y + y) : CGPoint(x: x, y: y)
            }
            switch Character(command.lowercased()) {
            case "m":
                for index in stride(from: 0, to: values.count - 1, by: 2) {
                    at = point(values[index], values[index + 1])
                    if index == 0 {
                        path.move(to: at)
                        start = at
                    } else {
                        path.addLine(to: at)
                    }
                }
            case "l":
                for index in stride(from: 0, to: values.count - 1, by: 2) {
                    at = point(values[index], values[index + 1])
                    path.addLine(to: at)
                }
            case "h":
                for value in values {
                    at = CGPoint(x: relative ? at.x + value : value, y: at.y)
                    path.addLine(to: at)
                }
            case "v":
                for value in values {
                    at = CGPoint(x: at.x, y: relative ? at.y + value : value)
                    path.addLine(to: at)
                }
            case "c":
                for index in stride(from: 0, to: values.count - 5, by: 6) {
                    let first = point(values[index], values[index + 1])
                    let second = point(values[index + 2], values[index + 3])
                    let end = point(values[index + 4], values[index + 5])
                    path.addCurve(to: end, control1: first, control2: second)
                    at = end
                }
            case "z":
                path.closeSubpath()
                at = start
            default:
                return path
            }
        }
        return path
    }
}

// The mark of each agent's harness, drawn as vectors so it stays crisp at any size and needs no image file. Each is
// one bare mark in its vendor's color on the black of the notch, as Usagebar shows them.
final class HarnessLogoView: NSView {
    static let known = ["claude", "cursor", "codex", "opencode", "windsurf", "generic"]
    let harnessId: String
    let tint: NSColor

    init(harnessId: String, tint: NSColor, size: CGFloat) {
        self.harnessId = harnessId
        self.tint = tint
        super.init(frame: NSRect(x: 0, y: 0, width: size, height: size))
        wantsLayer = true
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not implemented") }

    /// Fill a vendor's outline as large as fits in `rect`. An SVG's y runs down, and this view's up.
    private func fillOutline(_ ctx: CGContext, _ outline: MarkOutline, _ color: NSColor, in rect: CGRect) {
        let scale = min(rect.width / outline.box.width, rect.height / outline.box.height)
        var place = CGAffineTransform(translationX: rect.midX, y: rect.midY)
            .scaledBy(x: scale, y: -scale)
            .translatedBy(x: -outline.box.midX, y: -outline.box.midY)
        guard let placed = outline.path.copy(using: &place) else { return }
        ctx.addPath(placed)
        ctx.setFillColor(color.cgColor)
        ctx.fillPath(using: .evenOdd)
    }

    override func draw(_ dirtyRect: NSRect) {
        guard let ctx = NSGraphicsContext.current?.cgContext else { return }
        ctx.setAllowsAntialiasing(true)
        ctx.setShouldAntialias(true)
        let w = bounds.width
        let center = CGPoint(x: bounds.midX, y: bounds.midY)
        func at(_ degrees: CGFloat, _ distance: CGFloat) -> CGPoint {
            let a = degrees * .pi / 180
            return CGPoint(x: center.x + cos(a) * distance, y: center.y + sin(a) * distance)
        }
        func fill(_ color: NSColor, _ points: [CGPoint]) {
            ctx.setFillColor(color.cgColor)
            ctx.beginPath()
            ctx.addLines(between: points)
            ctx.closePath()
            ctx.fillPath()
        }

        switch harnessId {
        case "claude":
            // Claude's spark, in Claude's orange.
            fillOutline(ctx, .claudeSpark, NSColor(srgbRed: 0.851, green: 0.467, blue: 0.341, alpha: 1), in: bounds)

        case "codex":
            // Codex's glyph, a cloud with a prompt cut out of it, in white.
            fillOutline(ctx, .codexGlyph, NSColor(white: 0.98, alpha: 1), in: bounds)

        case "cursor":
            // A cube seen from a corner, in greys, with one white face shaped like the head of an arrow.
            let r = w * 0.50
            let top = at(90, r), topRight = at(30, r), bottomRight = at(-30, r)
            let bottom = at(-90, r), bottomLeft = at(-150, r), topLeft = at(150, r)
            fill(NSColor(white: 0.40, alpha: 1), [top, topRight, topLeft])
            fill(NSColor(white: 0.54, alpha: 1), [topLeft, center, bottom, bottomLeft])
            fill(NSColor(white: 0.30, alpha: 1), [topRight, bottomRight, bottom])
            fill(NSColor(white: 0.80, alpha: 1), [topRight, bottom, center])
            fill(NSColor(white: 0.99, alpha: 1), [topLeft, topRight, center])

        case "opencode":
            // The "o" of its block letters: a squared ring, its lower half filled in.
            let outer = CGRect(x: center.x - w * 0.34, y: center.y - w * 0.46, width: w * 0.68, height: w * 0.92)
            let inner = outer.insetBy(dx: w * 0.16, dy: w * 0.16)
            ctx.setFillColor(NSColor(white: 0.42, alpha: 1).cgColor)
            ctx.fill(CGRect(x: inner.minX, y: inner.minY, width: inner.width, height: inner.height * 0.55))
            ctx.addRect(outer)
            ctx.addRect(inner)
            ctx.setFillColor(NSColor(white: 0.96, alpha: 1).cgColor)
            ctx.fillPath(using: .evenOdd)

        case "windsurf":
            // Three leaning strokes that rise to the right, like a sail's seams.
            ctx.setStrokeColor(NSColor(srgbRed: 0.35, green: 0.92, blue: 0.84, alpha: 1).cgColor)
            ctx.setLineWidth(w * 0.14)
            ctx.setLineCap(.butt)
            ctx.setLineJoin(.miter)
            let left = bounds.minX + w * 0.03, low = bounds.minY + w * 0.22, high = bounds.minY + w * 0.78
            ctx.move(to: CGPoint(x: left, y: high))
            ctx.addLine(to: CGPoint(x: left + w * 0.18, y: high))
            ctx.addLine(to: CGPoint(x: left + w * 0.37, y: low))
            ctx.addLine(to: CGPoint(x: left + w * 0.55, y: high))
            ctx.addLine(to: CGPoint(x: left + w * 0.74, y: low))
            ctx.addLine(to: CGPoint(x: left + w * 0.92, y: high))
            ctx.strokePath()

        default:
            // A harness with no mark of its own: a spark of four points in the chat's own color.
            ctx.setFillColor(tint.cgColor)
            let long = w * 0.50, waist = w * 0.12
            ctx.beginPath()
            ctx.move(to: at(90, long))
            for quarter in 0..<4 {
                let turn = CGFloat(quarter) * 90
                ctx.addQuadCurve(to: at(turn + 180, long), control: at(turn + 135, waist * 1.42))
            }
            ctx.closePath()
            ctx.fillPath()
        }
    }
}

final class UCUWordmark: NSView {
    override func draw(_ dirtyRect: NSRect) {
        guard let ctx = NSGraphicsContext.current?.cgContext else { return }
        ctx.saveGState()
        defer { ctx.restoreGState() }
        ctx.scaleBy(x: bounds.width / 337, y: bounds.height / 134)
        NSColor(srgbRed: 240 / 255, green: 239 / 255, blue: 236 / 255, alpha: 1).setFill()
        NSBezierPath(roundedRect: NSRect(x: 0, y: 0, width: 337, height: 134), xRadius: 67, yRadius: 67).fill()
        ctx.translateBy(x: 46, y: 30)
        ctx.scaleBy(x: 0.74, y: 0.74)
        let letters = NSBezierPath()
        for x: CGFloat in [0, 231] {
            letters.move(to: NSPoint(x: x + 9, y: 91))
            letters.line(to: NSPoint(x: x + 9, y: 50))
            letters.appendArc(withCenter: NSPoint(x: x + 50, y: 50), radius: 41, startAngle: 180, endAngle: 360)
            letters.line(to: NSPoint(x: x + 91, y: 91))
        }
        letters.move(to: NSPoint(x: 205, y: 91))
        letters.line(to: NSPoint(x: 164, y: 91))
        letters.appendArc(withCenter: NSPoint(x: 164, y: 50), radius: 41, startAngle: 90, endAngle: 270)
        letters.line(to: NSPoint(x: 205, y: 9))
        letters.lineCapStyle = .round
        letters.lineWidth = 18
        NSColor.black.setStroke()
        letters.stroke()
    }
}

// Crisp vector OAuth / sign-in provider marks (Google 4-color G, Apple, GitHub, Microsoft).
final class ProviderLogoView: NSView {
    let provider: String

    init(provider: String, size: CGFloat) {
        self.provider = provider
        super.init(frame: NSRect(x: 0, y: 0, width: size, height: size))
        wantsLayer = true
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not implemented") }

    override func draw(_ dirtyRect: NSRect) {
        guard let ctx = NSGraphicsContext.current?.cgContext else { return }
        ctx.setAllowsAntialiasing(true)
        ctx.setShouldAntialias(true)
        let rect = bounds.insetBy(dx: 0.5, dy: 0.5)

        switch provider {
        case "google":
            // Clean white circular badge with crisp 4-color Google "G" arcs + crossbar
            ctx.setFillColor(NSColor.white.cgColor)
            ctx.fillEllipse(in: rect)
            let c = CGPoint(x: rect.midX, y: rect.midY)
            let r = rect.width * 0.31
            let lw = max(2.1, rect.width * 0.145)
            ctx.setLineWidth(lw)
            ctx.setLineCap(.butt)
            func arc(_ startDeg: CGFloat, _ endDeg: CGFloat, _ color: NSColor) {
                ctx.setStrokeColor(color.cgColor)
                ctx.addArc(center: c, radius: r, startAngle: startDeg * .pi / 180,
                           endAngle: endDeg * .pi / 180, clockwise: false)
                ctx.strokePath()
            }
            let red = NSColor(srgbRed: 0.92, green: 0.26, blue: 0.21, alpha: 1)
            let yellow = NSColor(srgbRed: 0.98, green: 0.74, blue: 0.02, alpha: 1)
            let green = NSColor(srgbRed: 0.20, green: 0.66, blue: 0.33, alpha: 1)
            let blue = NSColor(srgbRed: 0.26, green: 0.52, blue: 0.96, alpha: 1)
            // AppKit CGContext y grows upward: 0° right, 90° top, 180° left, 270° bottom
            arc(42, 152, red)
            arc(152, 212, yellow)
            arc(212, 316, green)
            arc(316, 362, blue)
            // Horizontal blue crossbar of the "G"
            ctx.setStrokeColor(blue.cgColor)
            ctx.setLineWidth(lw * 0.92)
            ctx.setLineCap(.butt)
            ctx.move(to: CGPoint(x: c.x - lw * 0.12, y: c.y))
            ctx.addLine(to: CGPoint(x: c.x + r + lw * 0.45, y: c.y))
            ctx.strokePath()

        case "microsoft":
            let pad = rect.width * 0.16
            let gap: CGFloat = 1.4
            let s = (rect.width - pad * 2 - gap) / 2
            let x0 = rect.minX + pad, y0 = rect.minY + pad
            let colors: [(CGFloat, CGFloat, NSColor)] = [
                (x0, y0 + s + gap, NSColor(srgbRed: 0.95, green: 0.31, blue: 0.13, alpha: 1)),
                (x0 + s + gap, y0 + s + gap, NSColor(srgbRed: 0.50, green: 0.73, blue: 0.00, alpha: 1)),
                (x0, y0, NSColor(srgbRed: 0.00, green: 0.64, blue: 0.94, alpha: 1)),
                (x0 + s + gap, y0, NSColor(srgbRed: 1.00, green: 0.73, blue: 0.00, alpha: 1)),
            ]
            for (x, y, col) in colors {
                ctx.setFillColor(col.cgColor)
                ctx.fill(CGRect(x: x, y: y, width: s, height: s))
            }

        case "apple":
            if let sym = NSImage(systemSymbolName: "apple.logo", accessibilityDescription: "Apple") {
                let sz = NSSize(width: rect.width * 0.76, height: rect.height * 0.86)
                let white = NSImage(size: sz, flipped: false) { dst in
                    sym.draw(in: dst)
                    NSColor.white.set()
                    dst.fill(using: .sourceAtop)
                    return true
                }
                white.draw(in: NSRect(x: rect.midX - sz.width / 2, y: rect.midY - sz.height / 2,
                                      width: sz.width, height: sz.height))
            }

        default:
            ctx.setFillColor(NSColor(white: 1.0, alpha: 0.14).cgColor)
            ctx.fillEllipse(in: rect)
            if let sym = NSImage(systemSymbolName: "person.badge.key.fill", accessibilityDescription: provider) {
                let sz = NSSize(width: rect.width * 0.62, height: rect.height * 0.62)
                let white = NSImage(size: sz, flipped: false) { dst in
                    sym.draw(in: dst)
                    NSColor.white.set()
                    dst.fill(using: .sourceAtop)
                    return true
                }
                white.draw(in: NSRect(x: rect.midX - sz.width / 2, y: rect.midY - sz.height / 2,
                                      width: sz.width, height: sz.height))
            }
        }
    }
}

// Crisp vector site badge (recognizes common domains, falls back cleanly to a deterministic colored monogram for any site).
final class SiteLogoView: NSView {
    let domain: String

    static func appIcon(named name: String?) -> NSImage? {
        guard let name = name?.trimmingCharacters(in: .whitespacesAndNewlines),
              !name.isEmpty, !name.contains("/") else { return nil }
        let workspace = NSWorkspace.shared
        if let url = workspace.urlForApplication(withBundleIdentifier: name) {
            return workspace.icon(forFile: url.path)
        }
        if let icon = workspace.runningApplications.first(where: {
            $0.localizedName?.caseInsensitiveCompare(name) == .orderedSame
        })?.icon { return icon }

        let file = name.lowercased().hasSuffix(".app") ? name : name + ".app"
        let folders = FileManager.default.urls(for: .applicationDirectory,
                                               in: [.userDomainMask, .localDomainMask, .systemDomainMask])
        for folder in folders {
            let url = folder.appendingPathComponent(file)
            if (try? url.resourceValues(forKeys: [.isApplicationKey]).isApplication) == true {
                return workspace.icon(forFile: url.path)
            }
        }
        return nil
    }

    init(domain: String, size: CGFloat) {
        self.domain = domain.lowercased()
        super.init(frame: NSRect(x: 0, y: 0, width: size, height: size))
        wantsLayer = true
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not implemented") }

    private static func monogramColor(for host: String) -> NSColor {
        let palette: [NSColor] = [
            NSColor(srgbRed: 0.25, green: 0.52, blue: 0.96, alpha: 1),
            NSColor(srgbRed: 0.45, green: 0.36, blue: 0.96, alpha: 1),
            NSColor(srgbRed: 0.14, green: 0.68, blue: 0.54, alpha: 1),
            NSColor(srgbRed: 0.88, green: 0.42, blue: 0.22, alpha: 1),
            NSColor(srgbRed: 0.84, green: 0.28, blue: 0.56, alpha: 1),
            NSColor(srgbRed: 0.10, green: 0.62, blue: 0.78, alpha: 1),
        ]
        var h: UInt64 = 5381
        for b in host.utf8 { h = ((h << 5) &+ h) &+ UInt64(b) }
        return palette[Int(h % UInt64(palette.count))]
    }

    override func draw(_ dirtyRect: NSRect) {
        guard let ctx = NSGraphicsContext.current?.cgContext else { return }
        ctx.setAllowsAntialiasing(true)
        ctx.setShouldAntialias(true)
        let rect = bounds.insetBy(dx: 0.5, dy: 0.5)

        if domain.contains("google") {
            let g = ProviderLogoView(provider: "google", size: bounds.width)
            g.frame = bounds
            g.draw(dirtyRect)
            return
        }
        if domain.contains("vercel") {
            ctx.setFillColor(NSColor(white: 0.14, alpha: 1).cgColor)
            ctx.fillEllipse(in: rect)
            ctx.setStrokeColor(NSColor(white: 1.0, alpha: 0.24).cgColor)
            ctx.setLineWidth(0.9); ctx.strokeEllipse(in: rect)
            let cx = rect.midX, cy = rect.midY, s = rect.width * 0.28
            ctx.setFillColor(NSColor.white.cgColor)
            ctx.beginPath()
            ctx.move(to: CGPoint(x: cx, y: cy + s))
            ctx.addLine(to: CGPoint(x: cx + s * 1.12, y: cy - s * 0.78))
            ctx.addLine(to: CGPoint(x: cx - s * 1.12, y: cy - s * 0.78))
            ctx.closePath(); ctx.fillPath()
            return
        }
        if domain.contains("github") {
            ctx.setFillColor(NSColor(white: 0.16, alpha: 1).cgColor)
            ctx.fillEllipse(in: rect)
            ctx.setStrokeColor(NSColor(white: 1.0, alpha: 0.28).cgColor)
            ctx.setLineWidth(0.9); ctx.strokeEllipse(in: rect)
            // Crisp minimal GitHub cat-head silhouette
            let cx = rect.midX, cy = rect.midY - rect.height * 0.04
            let rx = rect.width * 0.27, ry = rect.height * 0.22
            ctx.setFillColor(NSColor.white.cgColor)
            ctx.fillEllipse(in: CGRect(x: cx - rx, y: cy - ry, width: rx * 2, height: ry * 2))
            // Left & right cat ears
            for sign in [-1.0, 1.0] as [CGFloat] {
                ctx.beginPath()
                ctx.move(to: CGPoint(x: cx + sign * rx * 0.82, y: cy + ry * 0.35))
                ctx.addLine(to: CGPoint(x: cx + sign * rx * 0.76, y: cy + ry * 1.38))
                ctx.addLine(to: CGPoint(x: cx + sign * rx * 0.18, y: cy + ry * 0.85))
                ctx.closePath(); ctx.fillPath()
            }
            return
        }
        if domain.contains("stripe") {
            ctx.setFillColor(NSColor(srgbRed: 0.39, green: 0.36, blue: 1.0, alpha: 1).cgColor)
            let p = CGPath(roundedRect: rect, cornerWidth: rect.width * 0.28, cornerHeight: rect.width * 0.28, transform: nil)
            ctx.addPath(p); ctx.fillPath()
            drawLetter("S", in: rect, color: .white)
            return
        }
        if domain.contains("facebook") {
            ctx.setFillColor(NSColor(srgbRed: 0.09, green: 0.47, blue: 0.95, alpha: 1).cgColor)
            ctx.fillEllipse(in: rect)
            drawLetter("f", in: rect, color: .white)
            return
        }
        if domain.contains("apple") {
            let a = ProviderLogoView(provider: "apple", size: bounds.width)
            a.frame = bounds
            a.draw(dirtyRect)
            return
        }
        // Universal fallback: crisp colored monogram badge for any domain
        let base = domain.replacingOccurrences(of: "www.", with: "")
        let initial = String((base.first ?? Character("•"))).uppercased()
        let col = Self.monogramColor(for: base)
        ctx.setFillColor(col.withAlphaComponent(0.92).cgColor)
        let p = CGPath(roundedRect: rect, cornerWidth: rect.width * 0.28, cornerHeight: rect.width * 0.28, transform: nil)
        ctx.addPath(p); ctx.fillPath()
        drawLetter(initial, in: rect, color: .white)
    }

    private func drawLetter(_ ch: String, in rect: CGRect, color: NSColor) {
        let attrs: [NSAttributedString.Key: Any] = [
            .font: NSFont.systemFont(ofSize: rect.width * 0.56, weight: .bold),
            .foregroundColor: color,
        ]
        let sz = (ch as NSString).size(withAttributes: attrs)
        (ch as NSString).draw(at: CGPoint(x: rect.midX - sz.width / 2, y: rect.midY - sz.height / 2 + 0.5),
                              withAttributes: attrs)
    }
}

// MARK: - Pending UI Requests

enum IslandDecision {
    case approved(remembered: Bool, global: Bool)
    case denied
    case show
    case filled(username: String, secret: String, remember: Bool)
    case chooseAuth(method: String, provider: String?, remember: Bool)
    case chose(index: Int)
    case timeout
}

// One of the things the user is asked to choose between: an account, by its name and what it is.
struct ChoiceOption {
    let label: String
    let detail: String
    let icon: String

    init(_ dict: [String: Any]) {
        label = dict["label"] as? String ?? ""
        detail = dict["detail"] as? String ?? ""
        icon = dict["icon"] as? String ?? "person.crop.circle"
    }
}

final class InteractiveRequest {
    enum Kind {
        case approve(title: String, detail: String, badge: String, canShow: Bool, canRemember: Bool,
                     rememberLabel: String, canRememberGlobal: Bool, globalLabel: String,
                     requireTouchID: Bool, icon: String)
        case credential(kind: String, title: String, subtitle: String, badge: String, usernameHint: String,
                        canShow: Bool, defaultRemember: Bool, rememberLabel: String,
                        availableOAuth: [String], hasPasskey: Bool, appIcon: NSImage? = nil)
        case choose(title: String, badge: String, note: String, options: [ChoiceOption])
    }
    let id = UUID()
    let identity: AgentIdentity
    let kind: Kind
    // A prompt about a secret of the vault always shows which one, and where it goes or that it goes: it opens with
    // its second line, which begins with the secret's name and ends with that. The title beside the notch has room
    // for about a dozen letters of a name.
    let secretName: String?
    var namesSecret: Bool { secretName != nil }
    let completion: (IslandDecision) -> Void
    var resolved = false

    init(identity: AgentIdentity, kind: Kind, secretName: String? = nil,
         completion: @escaping (IslandDecision) -> Void) {
        self.identity = identity
        self.kind = kind
        self.secretName = secretName
        self.completion = completion
    }

    // The provider's logo a prompt shows in place of its title. It stands for signing in with that provider and for
    // nothing else, so any other prompt shows its title, whoever it mentions.
    func logoProvider(title: String) -> String? {
        namesSecret ? nil : oauthProvider(inTitle: title)
    }

    func finish(_ decision: IslandDecision) {
        guard !resolved else { return }
        resolved = true
        completion(decision)
    }
}

// One thing ucu's tools need from macOS or a browser, as a chat's server read it: the notch app reads none itself.
struct PermissionRow {
    let key: String
    let name: String
    let state: String  // granted, missing or unknown
    let purpose: String
    let grant: String
    let pane: String?  // the pane of System Settings that grants it, where there is one

    init(_ told: [String: Any]) {
        key = told["key"] as? String ?? ""
        name = told["name"] as? String ?? ""
        state = told["state"] as? String ?? "unknown"
        purpose = told["for"] as? String ?? ""
        grant = told["grant"] as? String ?? ""
        pane = told["pane"] as? String
    }
}

// The list a chat shows when it starts and something is missing. It only says and points: it grants nothing, asks
// macOS for nothing, and a press on a row opens the pane where the user grants it themselves.
struct PermissionCard {
    let sessionId: String
    let identity: AgentIdentity
    let host: String
    let rows: [PermissionRow]

    var missing: Int { rows.filter { $0.state == "missing" }.count }

    /// The line under the rows. While Screen Recording is missing it says what to answer macOS, which offers to
    /// quit the app once it is turned on: ucu needs no restart, and quitting the app ends the chat that asked.
    var footnote: String {
        let owner = host.isEmpty ? "the app that runs your agent" : host
        if rows.contains(where: { $0.key == "screen_recording" && $0.state == "missing" }) {
            return "If macOS offers to quit \(owner), choose Later: quitting ends your chat."
        }
        return "These belong to \(owner). You grant them: ucu asks for nothing."
    }
}

// What the Touch ID banner says of the sheet it stands for.
enum TouchPhase: String {
    case waiting  // the user's hands are busy: the finger isn't read
    case ready    // the finger is read now
    case reading  // the sheet took a touch, and is signing in
    case done     // it signed in
}

struct PasskeyBanner {
    let identity: AgentIdentity
    var prompt: String
    let detail: String
    var phase: TouchPhase = .ready
    // What the banner is for: a touch of the sensor, or ("dialog") a dialog of macOS's that only the user can
    // answer, which `label` names. That one shows no Touch ID mark and stays until its chat says the dialog went.
    var mark = "touch"
    var label = ""
}

// The Touch ID mark at the left of the banner, and what it does in each phase: it breathes while it waits, sends
// out a ring while the finger is read, turns an arc while the sheet signs in, and becomes a check mark. Its ring
// and arc are layers of their own, placed by their middles on the middle of the icon. A view's own layer scales
// about its bottom-left corner, which is where the ring used to grow from, off the icon.
final class TouchIDBadgeView: NSView {
    static let rose = NSColor(srgbRed: 1.0, green: 0.27, blue: 0.42, alpha: 1.0)
    static let green = NSColor(srgbRed: 0.20, green: 0.84, blue: 0.42, alpha: 1.0)
    private let icon = CALayer(), ring = CAShapeLayer(), arc = CAShapeLayer()
    private let animated: Bool
    private(set) var phase: TouchPhase

    init(size: CGFloat, phase: TouchPhase, animated: Bool) {
        self.phase = phase
        self.animated = animated
        super.init(frame: NSRect(x: 0, y: 0, width: size, height: size))
        wantsLayer = true
        layer?.masksToBounds = false
        let middle = CGPoint(x: size / 2, y: size / 2), radius = size / 2 + 2
        for shape in [ring, arc] {
            shape.bounds = CGRect(x: 0, y: 0, width: radius * 2, height: radius * 2)
            shape.position = middle
            shape.path = CGPath(ellipseIn: shape.bounds.insetBy(dx: 0.8, dy: 0.8), transform: nil)
            shape.fillColor = NSColor.clear.cgColor
            shape.lineWidth = 1.2
            shape.opacity = 0
            layer?.addSublayer(shape)
        }
        arc.lineWidth = 1.7
        arc.lineCap = .round
        arc.strokeEnd = 0.3
        icon.bounds = CGRect(x: 0, y: 0, width: size, height: size)
        icon.position = middle
        icon.contentsGravity = .center
        layer?.addSublayer(icon)
        show(phase, after: nil)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not implemented") }

    func set(_ next: TouchPhase) {
        guard next != phase else { return }
        let was = phase
        phase = next
        show(next, after: was)
    }

    // A symbol in its colours, drawn in the middle of a square: the symbol's own image isn't square.
    private func mark(_ name: String, colors: [NSColor]) -> Any? {
        let style = NSImage.SymbolConfiguration(pointSize: bounds.width * 0.82, weight: .medium)
            .applying(NSImage.SymbolConfiguration(paletteColors: colors))
        guard let symbol = NSImage(systemSymbolName: name, accessibilityDescription: nil)?
            .withSymbolConfiguration(style) else { return nil }
        let side = bounds.width, scale = max(2, window?.backingScaleFactor ?? 2)
        let square = NSImage(size: NSSize(width: side, height: side), flipped: false) { box in
            let fit = min(1, min(box.width / symbol.size.width, box.height / symbol.size.height))
            let size = NSSize(width: symbol.size.width * fit, height: symbol.size.height * fit)
            symbol.draw(in: NSRect(x: (box.width - size.width) / 2, y: (box.height - size.height) / 2,
                                   width: size.width, height: size.height))
            return true
        }
        icon.contentsScale = scale
        return square.layerContents(forContentsScale: scale)
    }

    private func show(_ phase: TouchPhase, after was: TouchPhase?) {
        let tint = phase == .done ? Self.green : Self.rose
        [icon, ring, arc].forEach { $0.removeAllAnimations() }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        // The check is the island's own black on a green disc: in one colour the disc swallowed it.
        icon.contents = phase == .done ? mark("checkmark.circle.fill", colors: [.black, tint])
            : mark("touchid", colors: [tint])
        icon.opacity = phase == .waiting ? 0.55 : 1
        ring.strokeColor = tint.withAlphaComponent(0.8).cgColor
        arc.strokeColor = tint.cgColor
        ring.opacity = !animated && phase == .ready ? 0.4 : 0
        arc.opacity = phase == .reading ? 1 : 0
        CATransaction.commit()
        guard animated else { return }
        if was != nil, was != phase {  // one mark gives way to the next
            let change = CATransition()
            change.type = .fade
            change.duration = 0.16
            icon.add(change, forKey: "change")
        }
        switch phase {
        case .waiting:
            icon.add(Self.swing("opacity", from: 0.38, to: 0.68, every: 1.7), forKey: "breathe")
        case .ready:
            icon.add(Self.swing("opacity", from: 1.0, to: 0.62, every: 1.05), forKey: "pulse")
            let grow = CABasicAnimation(keyPath: "transform.scale")
            (grow.fromValue, grow.toValue) = (0.86, 1.5)
            let fade = CABasicAnimation(keyPath: "opacity")
            (fade.fromValue, fade.toValue) = (0.8, 0.0)
            let radar = CAAnimationGroup()
            radar.animations = [grow, fade]
            radar.duration = 1.5
            radar.repeatCount = .infinity
            radar.timingFunction = CAMediaTimingFunction(name: .easeOut)
            ring.add(radar, forKey: "radar")
        case .reading:
            let turn = CABasicAnimation(keyPath: "transform.rotation.z")
            (turn.fromValue, turn.toValue) = (0.0, -2 * Double.pi)
            turn.duration = 0.75
            turn.repeatCount = .infinity
            arc.add(turn, forKey: "turn")
        case .done:
            let pop = CASpringAnimation(keyPath: "transform.scale")
            (pop.fromValue, pop.toValue) = (0.55, 1.0)
            (pop.mass, pop.stiffness, pop.damping) = (0.6, 380, 16)
            pop.duration = pop.settlingDuration
            icon.add(pop, forKey: "pop")
            let grow = CABasicAnimation(keyPath: "transform.scale")
            (grow.fromValue, grow.toValue) = (0.9, 1.7)
            let fade = CABasicAnimation(keyPath: "opacity")
            (fade.fromValue, fade.toValue) = (0.85, 0.0)
            let flash = CAAnimationGroup()
            flash.animations = [grow, fade]
            flash.duration = 0.55
            flash.timingFunction = CAMediaTimingFunction(name: .easeOut)
            ring.add(flash, forKey: "flash")
        }
    }

    private static func swing(_ key: String, from: Double, to: Double, every seconds: Double) -> CABasicAnimation {
        let swing = CABasicAnimation(keyPath: key)
        (swing.fromValue, swing.toValue) = (from, to)
        swing.duration = seconds
        swing.autoreverses = true
        swing.repeatCount = .infinity
        swing.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
        return swing
    }
}

struct ActiveAgent {
    let sessionId: String
    var pid: pid_t?
    var identity: AgentIdentity
    var app: String
    var windowTitle: String
    var cgWindowId: CGWindowID?
    var action: String
    var cursorNorm: CGPoint?
    var updatedAt: Date
    // What the chat's server says of a page in a browser: that no window shows it, with a line on where it is, or
    // where the chat's own window lies when the window server's number for it isn't known.
    var unpictured = false
    var note = ""
    var windowPlace: CGPoint? = nil

    // A browser step says where the chat's page is. In no window of its own, nothing is pictured, least of all the
    // user's own window in its place, and the number kept from before goes. A step that says nothing of it, in
    // another app or from an older server, is pictured as it always was.
    mutating func take(_ page: PageHint, namesApp: Bool) {
        guard page.pictured != nil || namesApp else { return }
        unpictured = page.pictured == false
        windowPlace = page.pictured == true ? page.place : nil
        if unpictured || windowPlace != nil { cgWindowId = nil }
        note = page.note ?? ""
    }

    // Which window a picture of this agent's work is of. A picture taken of another one isn't shown for it.
    var pictureTarget: String {
        "\(app)|\(unpictured)|\(cgWindowId ?? 0)|\(windowPlace.map { "\($0.x),\($0.y)" } ?? "-")"
    }
}

// Where a browser page of a chat's is, as its server says with the agent's state. `pictured` is nil when the server
// says nothing of it: an older server, or a step in another app.
/// Why a try gave no picture of an agent's window: none was found to take one of, or macOS gave none of it.
enum PreviewMiss: String {
    case noWindow, refused
}

struct PageHint {
    var pictured: Bool? = nil
    var note: String? = nil
    var place: CGPoint? = nil
}

// The exact same rounded dart cursor that `ucu-window.swift` draws on screen, scaled for the notch pile.
// Highlighted state uses separation, lift, luminous glow and a crisp bottom accent bar — never a circle.
final class CursorDartView: NSView {
    let sessionId: String
    let tint: NSColor
    var selected: Bool
    var dimmed: Bool
    var onHover: ((String) -> Void)?
    var onClick: ((String) -> Void)?
    private var tracking: NSTrackingArea?

    init(sessionId: String, tint: NSColor, size: CGFloat, selected: Bool = false, dimmed: Bool = false) {
        self.sessionId = sessionId
        self.tint = tint
        self.selected = selected
        self.dimmed = dimmed
        super.init(frame: NSRect(x: 0, y: 0, width: size, height: size))
        wantsLayer = true
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not implemented") }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let tracking { removeTrackingArea(tracking) }
        tracking = NSTrackingArea(rect: bounds.insetBy(dx: -4, dy: -4),
                                  options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect],
                                  owner: self, userInfo: nil)
        addTrackingArea(tracking!)
    }

    override func mouseEntered(with event: NSEvent) {
        onHover?(sessionId)
    }

    override func mouseDown(with event: NSEvent) {
        onClick?(sessionId)
    }

    // Matches `AgentCursor.arrowPath` in `ucu-window.swift`.
    static func dartPath(center: CGPoint, scale: CGFloat) -> CGPath {
        let corners: [(x: CGFloat, y: CGFloat, r: CGFloat)] = [
            (-6, -6, 1.6), (10.4, 0.4, 1.4), (3.4, 3.4, 2.5), (0.4, 10.4, 1.4),
        ]
        let pts = corners.map { CGPoint(x: center.x + $0.x * scale, y: center.y - $0.y * scale) }
        let p = CGMutablePath()
        p.move(to: CGPoint(x: (pts[0].x + pts[3].x) / 2, y: (pts[0].y + pts[3].y) / 2))
        for (i, c) in corners.enumerated() {
            p.addArc(tangent1End: pts[i], tangent2End: pts[(i + 1) % 4], radius: c.r * scale)
        }
        p.closeSubpath()
        return p
    }

    override func draw(_ dirtyRect: NSRect) {
        guard let ctx = NSGraphicsContext.current?.cgContext else { return }
        ctx.setAllowsAntialiasing(true)
        ctx.setShouldAntialias(true)
        ctx.saveGState()
        if dimmed { ctx.setAlpha(0.42) }

        let liftY: CGFloat = selected ? 2.2 : 0.0
        let center = CGPoint(x: bounds.midX, y: bounds.midY + liftY)

        // Soft directional aura glow (brighter & wider when highlighted, no circle border!)
        let glowAlpha: CGFloat = selected ? 0.85 : 0.48
        if let grad = CGGradient(
            colorsSpace: CGColorSpaceCreateDeviceRGB(),
            colors: [tint.withAlphaComponent(glowAlpha).cgColor,
                     tint.withAlphaComponent(selected ? 0.22 : 0.06).cgColor,
                     tint.withAlphaComponent(0.0).cgColor] as CFArray,
            locations: [0.0, 0.45, 1.0]
        ) {
            ctx.drawRadialGradient(grad, startCenter: center, startRadius: 0,
                                   endCenter: center, endRadius: bounds.width * (selected ? 0.54 : 0.46), options: [])
        }

        let scale = (bounds.width / 26.0) * (selected ? 1.18 : 0.96)
        let path = Self.dartPath(center: CGPoint(x: center.x - 1.1 * scale, y: center.y + 1.1 * scale), scale: scale)
        let bodyColor = selected ? tint : (tint.blended(withFraction: 0.24, of: .black) ?? tint)
        ctx.addPath(path)
        ctx.setFillColor(bodyColor.cgColor)
        ctx.fillPath()
        ctx.addPath(path)
        ctx.setStrokeColor(NSColor.white.withAlphaComponent(selected ? 1.0 : 0.88).cgColor)
        ctx.setLineWidth(max(1.0, (selected ? 1.55 : 1.15) * scale))
        ctx.setLineJoin(.round)
        ctx.strokePath()

        // Crisp glowing underline bar beneath the highlighted cursor
        if selected {
            let barW: CGFloat = 11
            let barH: CGFloat = 2.2
            let barRect = CGRect(x: bounds.midX - barW / 2, y: 1.5, width: barW, height: barH)
            ctx.setFillColor(tint.cgColor)
            ctx.addPath(CGPath(roundedRect: barRect, cornerWidth: 1.1, cornerHeight: 1.1, transform: nil))
            ctx.fillPath()
        }
        ctx.restoreGState()
    }
}

final class HoverHostView: NSView {
    var onEnter: (() -> Void)?
    var onExit: (() -> Void)?
    var onMove: ((NSPoint) -> Void)?
    var onScroll: ((CGFloat) -> Void)?
    private var tracking: NSTrackingArea?

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let tracking { removeTrackingArea(tracking) }
        tracking = NSTrackingArea(rect: bounds.insetBy(dx: -8, dy: -6),
                                  options: [.mouseEnteredAndExited, .mouseMoved, .activeAlways, .inVisibleRect],
                                  owner: self, userInfo: nil)
        addTrackingArea(tracking!)
    }

    override func mouseEntered(with event: NSEvent) { onEnter?() }
    override func mouseExited(with event: NSEvent) { onExit?() }
    override func mouseMoved(with event: NSEvent) {
        onMove?(convert(event.locationInWindow, from: nil))
    }
    override func scrollWheel(with event: NSEvent) {
        onScroll?(event.scrollingDeltaY != 0 ? event.scrollingDeltaY : event.scrollingDeltaX)
    }
}

final class ClickablePreviewBox: NSView {
    var onClick: (() -> Void)?
    override func mouseDown(with event: NSEvent) { onClick?() }
}

// MARK: - Notch Island UI Controller (Main Thread Only)

final class NotchIslandController: NSObject, NSTextFieldDelegate, NSWindowDelegate {
    private var panel: NotchPanel?
    private var backdrop: IslandBackdropView?
    private var contentHost: NSView?
    private var queue: [InteractiveRequest] = []
    private var active: InteractiveRequest?
    private var passkey: PasskeyBanner?
    private var passkeyTimer: Timer?
    private var passkeyFinishing = false  // it is saying that the sign-in is done, and goes by itself after
    private weak var passkeyBadge: TouchIDBadgeView?
    private weak var passkeyPrompt: NSTextField?
    private var shownScene: String?  // what the island shows, where drawing it again would only replay its entrance
    private var lastWiggle = [String: Date]()
    private var toastTimer: Timer?
    private var permissionCard: PermissionCard?
    private var permissionTimer: Timer?
    private var permissionsClosed: [String] = []
    private var hotkeyMonitor: Any?
    private var previousApp: NSRunningApplication?

    // Active form controls
    private var usernameField: PaddedTextField?
    private var secretField: PaddedSecureField?
    private weak var pasteStatus: NSTextField?
    private var pastingSecret = false
    private var rememberCheck: NSButton?
    private var globalRememberCheck: NSButton?
    private var approvalAlwaysOn = false  // Allow is for this once until the user turns the prompt's switch on
    private var approvalExpanded = false
    private var credentialExpanded = false
    private var credentialPinned = false
    private var credentialHoverExitTimer: Timer?
    private var authenticatingTouchID = false
    private var lastSecretLen = 0
    private var lastUsernameAutoAt = Date.distantPast
    private var autoSubmitWork: DispatchWorkItem?
    private var menuInstalled = false

    // Active agents using the computer (piled cursors on the left side of the notch + hover live preview)
    private(set) var activeAgents: [ActiveAgent] = []
    private var hoveredAgentId: String?
    private var cursorHitZones: [(String, CGRect)] = []
    private var hoverExitTimer: Timer?
    private var hoverRefreshTimer: Timer?
    private var ambientWiggleTimer: Timer?
    private var globalMouseMonitor: Any?
    private var lastScrollCycle = Date.distantPast
    private var previewImages: [String: NSImage] = [:]
    private var previewMisses: [String: PreviewMiss] = [:]  // why the last try gave no picture of an agent's window
    private var lastCaptureAt: [String: Date] = [:]
    private var capturingSessions = Set<String>()
    private weak var livePreviewImageView: NSImageView?
    private weak var hoverActionLabel: NSTextField?
    private weak var hoverCursorView: NSView?
    private weak var hoverReasonLabel: NSTextField?
    private var hoverBoxSize = CGSize.zero
    var offscreen = false           // a self-test draws the island without putting it on a screen
    private(set) var hoverDraws = 0  // times the hover preview was drawn whole
    var hoverActionText: String? { hoverActionLabel?.stringValue }
    var hoverKeepsPicture: Bool { livePreviewImageView != nil }
    var hoverShowsPicture: Bool { livePreviewImageView?.image != nil }
    var hoverReasonText: String? { hoverReasonLabel?.stringValue }
    private(set) var captureRequests = 0  // times a picture of an agent's window was asked for
    private(set) var hoverRefreshSession: String?  // the agent whose window is pictured again while it is hovered
    var hoveredSession: String? { hoveredAgentId }
    var bannerMark: String? { passkey?.mark }
    private var toastActive = false
    private let captureQueue = DispatchQueue(label: "ucu.island.preview", qos: .userInitiated)

    var isBusy: Bool {
        active != nil || passkey != nil || !queue.isEmpty || !activeAgents.isEmpty || permissionCard != nil
    }

    // Standard Edit menu so Cmd+V and macOS Passwords AutoFill work cleanly inside our borderless panel.
    private func installEditMenuIfNeeded() {
        guard !menuInstalled else { return }
        menuInstalled = true
        let main = NSMenu()
        let appItem = NSMenuItem()
        main.addItem(appItem)
        let editItem = NSMenuItem(title: "Edit", action: nil, keyEquivalent: "")
        let editMenu = NSMenu(title: "Edit")
        editMenu.addItem(withTitle: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
        editMenu.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        editMenu.addItem(withTitle: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
        editMenu.addItem(withTitle: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
        editMenu.addItem(.separator())
        let pwItem = NSMenuItem(title: "Passwords…", action: NSSelectorFromString("_handleInsertFromPasswordsCommand:"), keyEquivalent: "")
        editMenu.addItem(pwItem)
        editItem.submenu = editMenu
        main.addItem(editItem)
        NSApplication.shared.mainMenu = main
    }

    private func ensurePanel() -> (NotchPanel, IslandBackdropView, NSView) {
        installEditMenuIfNeeded()
        if let panel, let backdrop, let contentHost {
            return (panel, backdrop, contentHost)
        }
        NSApplication.shared.setActivationPolicy(.accessory)
        let panel = NotchPanel(
            contentRect: NSRect(x: 0, y: 0, width: 200, height: 34),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = false
        panel.level = NSWindow.Level(rawValue: Int(CGWindowLevelForKey(.statusWindow)) + 2)
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle]
        panel.hidesOnDeactivate = false
        panel.delegate = self
        panel.becomesKeyOnlyIfNeeded = true

        let backdrop = IslandBackdropView(frame: NSRect(x: 0, y: 0, width: 248, height: 62))
        backdrop.autoresizingMask = [.width, .height]
        backdrop.useShadowPadding = true
        let host = HoverHostView(frame: backdrop.contentContainer.bounds)
        host.autoresizingMask = [.width, .height]
        host.wantsLayer = true
        host.onEnter = { [weak self] in self?.onPointerEnteredIsland() }
        host.onExit = { [weak self] in self?.scheduleHoverExit() }
        host.onMove = { [weak self] pt in self?.onPointerMovedInIsland(pt) }
        host.onScroll = { [weak self] delta in self?.onScrollCycleAgents(delta) }
        backdrop.contentContainer.addSubview(host)
        panel.contentView = backdrop

        self.panel = panel
        self.backdrop = backdrop
        self.contentHost = host
        return (panel, backdrop, host)
    }

    // MARK: Public API (call on main thread)

    func enqueue(_ request: InteractiveRequest) {
        queue.append(request)
        if active == nil {
            showNext()
        } else {
            refreshQueueBadge()
        }
    }

    func cancel(id: UUID) {
        if let idx = queue.firstIndex(where: { $0.id == id }) {
            let item = queue.remove(at: idx)
            item.finish(.timeout)
            refreshQueueBadge()
            return
        }
        if active?.id == id {
            finishActive(.timeout)
        }
    }

    func setPasskey(active isActive: Bool, identity: AgentIdentity, prompt: String?, detail: String?,
                    timeout: TimeInterval, phase: TouchPhase = .ready, mark: String = "touch", label: String = "") {
        #if UCU_TESTING
        return
        #else
        guard isActive else {
            // A banner goes only for what lit it: a dialog that went leaves a touch that is being asked for, and
            // a sheet that closed leaves the notice of a dialog.
            if let lit = passkey, lit.mark != mark { return }
            if passkeyFinishing { return }  // it goes by itself once it has said that it is done
            passkeyTimer?.invalidate()
            passkeyTimer = nil
            passkey = nil
            if active == nil { showIdleState() }
            return
        }
        if mark == "dialog", let lit = passkey, lit.mark != mark { return }  // a touch that is asked for stays
        passkeyTimer?.invalidate()
        passkeyFinishing = false
        if phase == .done { return finishPasskey(identity: identity) }
        let asked = mark == "dialog" ? "Needs your answer" : "Please touch the key"
        let banner = PasskeyBanner(identity: identity, prompt: prompt?.isEmpty == false ? prompt! : asked,
                                   detail: detail ?? "", phase: phase, mark: mark, label: label)
        let shown = passkey != nil && passkey?.mark == mark
        passkey = banner
        // A dialog can wait for its answer longer than a sheet waits for a touch.
        let longest: TimeInterval = mark == "dialog" ? 600 : 120
        passkeyTimer = Timer.scheduledTimer(withTimeInterval: max(5, min(timeout, longest)), repeats: false) { [weak self] _ in
            self?.setPasskey(active: false, identity: identity, prompt: nil, detail: nil, timeout: 0)
        }
        guard active == nil else { return }
        toastTimer?.invalidate()
        toastTimer = nil
        showPasskey(banner, again: shown)
        #endif
    }

    // A banner that is on the island already changes where it is: drawn anew for each thing it has to say, it came
    // in again each time.
    private func showPasskey(_ banner: PasskeyBanner, again: Bool) {
        guard again, let badge = passkeyBadge, badge.superview != nil, let label = passkeyPrompt else {
            return renderPasskey(banner)
        }
        badge.set(banner.phase)
        guard label.stringValue != banner.prompt else { return }
        let change = CATransition()
        change.type = .fade
        change.duration = 0.18
        label.layer?.add(change, forKey: "text")
        label.stringValue = banner.prompt
    }

    // The sheet took the touch. As the sheet itself does, the banner thinks for a moment, says that it is done, and
    // goes, in about the time the sheet takes to close.
    private func finishPasskey(identity: AgentIdentity) {
        passkeyFinishing = true
        var banner = passkey ?? PasskeyBanner(identity: identity, prompt: "", detail: "")
        (banner.phase, banner.prompt) = (.reading, "Signing in…")
        let shown = passkey != nil
        passkey = banner
        if active == nil { showPasskey(banner, again: shown) }
        passkeyTimer = Timer.scheduledTimer(withTimeInterval: 0.45, repeats: false) { [weak self] _ in
            guard let self, self.passkeyFinishing, var banner = self.passkey else { return }
            (banner.phase, banner.prompt) = (.done, "Done")
            self.passkey = banner
            if self.active == nil { self.showPasskey(banner, again: true) }
            self.passkeyTimer = Timer.scheduledTimer(withTimeInterval: 0.9, repeats: false) { [weak self] _ in
                guard let self, self.passkeyFinishing else { return }
                self.passkeyFinishing = false
                self.setPasskey(active: false, identity: identity, prompt: nil, detail: nil, timeout: 0)
            }
        }
    }

    func showToast(identity: AgentIdentity, icon: String, text: String, duration: TimeInterval = 2.6) {
        #if UCU_TESTING
        TestSeam.record(["kind": "toast", "text": text])
        #else
        // Never interrupt an active approval, credential form, or Touch ID prompt.
        guard active == nil, passkey == nil else { return }
        toastTimer?.invalidate()
        toastActive = true
        renderToast(identity: identity, icon: icon, text: text)
        toastTimer = Timer.scheduledTimer(withTimeInterval: duration, repeats: false) { [weak self] _ in
            guard let self else { return }
            self.toastActive = false
            guard self.active == nil, self.passkey == nil else { return }
            self.showIdleState()
        }
        #endif
    }

    // MARK: Active Agent Cursor Pile & Compact Hover Preview

    func updateAgent(sessionId: String, pid: pid_t?, identity: AgentIdentity, active isActive: Bool,
                     app: String?, windowTitle: String?, cgWindowId: CGWindowID?, action: String?,
                     cursorNorm: CGPoint?, page: PageHint = PageHint()) {
        #if UCU_TESTING
        return
        #else
        var moved = false  // the agent went on to something new
        let namesApp = !(app ?? "").isEmpty
        if !isActive {
            activeAgents.removeAll { $0.sessionId == sessionId }
            lastWiggle[sessionId] = nil
            previewImages.removeValue(forKey: sessionId)
            previewMisses.removeValue(forKey: sessionId)
            lastCaptureAt.removeValue(forKey: sessionId)
            if hoveredAgentId == sessionId {
                // The preview goes on to another agent, and so does the picturing: it went on for the one that left.
                hoveredAgentId = activeAgents.first?.sessionId
                if let next = hoveredAgentId { startHoverRefresh(for: next) } else { stopHoverRefresh() }
            }
        } else if let idx = activeAgents.firstIndex(where: { $0.sessionId == sessionId }) {
            let pictured = activeAgents[idx].pictureTarget
            activeAgents[idx].identity = identity
            if let pid { activeAgents[idx].pid = pid }
            if let app, !app.isEmpty {
                // The window number kept is of the app the agent was in. In another app it names nothing of use.
                if app != activeAgents[idx].app { activeAgents[idx].cgWindowId = nil }
                activeAgents[idx].app = app
            }
            if let windowTitle, !windowTitle.isEmpty { activeAgents[idx].windowTitle = windowTitle }
            if let cgWindowId, cgWindowId != 0 { activeAgents[idx].cgWindowId = cgWindowId }
            activeAgents[idx].take(page, namesApp: namesApp)
            // The picture kept is of the window the agent was in: it isn't shown for another, or for none.
            // While its preview is open it is asked for again at once: the last try was for the window before.
            // An agent nobody looks at is pictured no more often than before.
            if activeAgents[idx].pictureTarget != pictured {
                previewImages.removeValue(forKey: sessionId)
                previewMisses.removeValue(forKey: sessionId)
                if hoveredAgentId == sessionId { lastCaptureAt.removeValue(forKey: sessionId) }
            }
            if let action, !action.isEmpty, action != activeAgents[idx].action {
                activeAgents[idx].action = action
                moved = true
            }
            if let cursorNorm { activeAgents[idx].cursorNorm = cursorNorm }
            activeAgents[idx].updatedAt = Date()
            prewarmCapture(for: sessionId)
        } else {
            var agent = ActiveAgent(
                sessionId: sessionId,
                pid: pid,
                identity: identity,
                app: app ?? "",
                windowTitle: windowTitle ?? "",
                cgWindowId: (cgWindowId ?? 0) != 0 ? cgWindowId : nil,
                action: action ?? "Working…",
                cursorNorm: cursorNorm,
                updatedAt: Date()
            )
            agent.take(page, namesApp: namesApp)
            activeAgents.append(agent)
            prewarmCapture(for: sessionId)
        }
        syncGlobalMouseMonitor()
        syncAmbientWiggle()
        if active == nil && passkey == nil && !toastActive {
            showIdleState()
            // Its cursor stirs at something new only once in a while, and not each time: an agent takes several
            // steps a second, and a cursor that answered each of them never stood still.
            if isActive, moved, hoveredAgentId == nil, Int.random(in: 0..<3) == 0,
               -(lastWiggle[sessionId] ?? .distantPast).timeIntervalSinceNow > 8 {
                wiggleCursor(sessionId: sessionId, subtle: true)
            }
        }
        #endif
    }

    // Occasional organic micro-wiggle so piled cursors feel subtly alive while driving the Mac (not constant!).
    private func syncAmbientWiggle() {
        if activeAgents.isEmpty {
            ambientWiggleTimer?.invalidate()
            ambientWiggleTimer = nil
        } else if ambientWiggleTimer == nil {
            scheduleNextWiggle()
        }
    }

    private func scheduleNextWiggle() {
        ambientWiggleTimer?.invalidate()
        guard !activeAgents.isEmpty else { ambientWiggleTimer = nil; return }
        let delay = Double.random(in: 7...17)
        ambientWiggleTimer = Timer.scheduledTimer(withTimeInterval: delay, repeats: false) { [weak self] _ in
            guard let self else { return }
            if self.active == nil && self.passkey == nil && !self.toastActive && self.hoveredAgentId == nil,
               let pick = self.activeAgents.randomElement() {
                self.wiggleCursor(sessionId: pick.sessionId, subtle: false)
            }
            self.scheduleNextWiggle()
        }
    }

    private func wiggleCursor(sessionId: String, subtle: Bool) {
        guard let host = contentHost,
              let dart = host.subviews.compactMap({ $0 as? CursorDartView }).first(where: { $0.sessionId == sessionId }),
              let layer = dart.layer else { return }
        lastWiggle[sessionId] = Date()
        // Pivot around the dart's center
        let frame = layer.frame
        if layer.anchorPoint != CGPoint(x: 0.5, y: 0.5) {
            layer.anchorPoint = CGPoint(x: 0.5, y: 0.5)
            layer.position = CGPoint(x: frame.midX, y: frame.midY)
        }
        layer.removeAnimation(forKey: "aliveWiggle")
        // One slow movement there and back, a different one each time: a tilt, a small step, or a lean. Three quick
        // turns in a third of a second, as it was, read as shaking.
        let size: CGFloat = subtle ? 0.7 : 1.0
        func path(_ key: String, _ values: [CGFloat]) -> CAKeyframeAnimation {
            let move = CAKeyframeAnimation(keyPath: key)
            move.values = values
            move.calculationMode = .cubic
            return move
        }
        let group = CAAnimationGroup()
        switch Int.random(in: 0..<3) {
        case 0:
            group.animations = [path("transform.rotation.z", [0, -0.075 * size, 0.022 * size, 0])]
            group.duration = 0.8
        case 1:
            group.animations = [path("transform.translation.x", [0, -1.3 * size, 0]),
                                path("transform.translation.y", [0, 1.3 * size, 0])]
            group.duration = 0.6
        default:
            group.animations = [path("transform.rotation.z", [0, 0.05 * size, 0]),
                                path("transform.translation.x", [0, 0.9 * size, 0])]
            group.duration = 1.0
        }
        group.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
        layer.add(group, forKey: "aliveWiggle")
    }

    private func syncGlobalMouseMonitor() {
        let needsMonitor = !activeAgents.isEmpty || isActiveCredential
        if !needsMonitor {
            if let globalMouseMonitor {
                NSEvent.removeMonitor(globalMouseMonitor)
                self.globalMouseMonitor = nil
            }
        } else if globalMouseMonitor == nil {
            globalMouseMonitor = NSEvent.addGlobalMonitorForEvents(matching: .mouseMoved) { [weak self] _ in
                DispatchQueue.main.async { self?.handleGlobalPointerMove() }
            }
        }
    }

    private var isActiveCredential: Bool {
        if let active, case .credential = active.kind { return true }
        return false
    }

    // Responsive 120Hz proximity & glide detection even while another app (Cursor, Chrome, etc.) is frontmost!
    private func handleGlobalPointerMove() {
        guard let panel, panel.isVisible, let backdrop else { return }
        let mouse = NSEvent.mouseLocation
        let islandInWindow = backdrop.islandRect
        let islandOnScreen = NSRect(
            x: panel.frame.minX + islandInWindow.minX,
            y: panel.frame.minY + islandInWindow.minY,
            width: islandInWindow.width,
            height: islandInWindow.height
        )

        // Compact single-line Login pill expands on hover (and stays pinned once you click into a field!).
        if let active, case .credential = active.kind {
            if credentialPinned { return }
            let pad: CGFloat = credentialExpanded ? 12 : 8
            if islandOnScreen.insetBy(dx: -pad, dy: -pad).contains(mouse) {
                credentialHoverExitTimer?.invalidate()
                credentialHoverExitTimer = nil
                if !credentialExpanded {
                    credentialExpanded = true
                    renderCredential(active, expanded: true)
                }
            } else if credentialExpanded {
                if credentialHoverExitTimer == nil {
                    credentialHoverExitTimer = Timer.scheduledTimer(withTimeInterval: 0.24, repeats: false) { [weak self] _ in
                        guard let self, let cur = self.active, case .credential = cur.kind, !self.credentialPinned else { return }
                        self.credentialHoverExitTimer = nil
                        self.credentialExpanded = false
                        self.renderCredential(cur, expanded: false)
                    }
                }
            }
            return
        }

        guard active == nil, passkey == nil, !toastActive, !activeAgents.isEmpty else { return }
        let pad: CGFloat = hoveredAgentId == nil ? 12 : 10
        if islandOnScreen.insetBy(dx: -pad, dy: -pad).contains(mouse) {
            cancelHoverExit()
            let localPt = NSPoint(x: mouse.x - islandOnScreen.minX, y: mouse.y - islandOnScreen.minY)
            if hoveredAgentId == nil {
                let pick = cursorHitZones.min(by: { abs($0.1.midX - localPt.x) < abs($1.1.midX - localPt.x) })?.0
                    ?? activeAgents.first?.sessionId
                if let pick { hoverAgent(pick) }
            } else {
                onPointerMovedInIsland(localPt)
            }
        } else if hoveredAgentId != nil {
            scheduleHoverExit()
        }
    }

    private func prewarmCapture(for sessionId: String) {
        if let last = lastCaptureAt[sessionId], -last.timeIntervalSinceNow < 2.0 { return }
        requestCapture(for: sessionId)
    }

    func sweepStaleAgents() {
        let now = Date()
        let before = activeAgents.count
        activeAgents.removeAll { agent in
            if let pid = agent.pid, kill(pid, 0) != 0 { return true }
            return now.timeIntervalSince(agent.updatedAt) > 150
        }
        if activeAgents.count != before {
            syncGlobalMouseMonitor()
            syncAmbientWiggle()
            if let hid = hoveredAgentId, !activeAgents.contains(where: { $0.sessionId == hid }) {
                hoveredAgentId = nil
                stopHoverRefresh()
            }
            if active == nil && passkey == nil && !toastActive {
                showIdleState()
            }
        }
    }

    private func showIdleState() {
        guard active == nil, passkey == nil else { return }
        if let permissionCard {
            renderPermissions(permissionCard)
            return
        }
        if let hid = hoveredAgentId, let agent = activeAgents.first(where: { $0.sessionId == hid }) {
            renderAgentHover(agent)
            return
        }
        stopHoverRefresh()
        if !activeAgents.isEmpty {
            renderCursorPile()
        } else {
            collapse()
        }
    }

    func hoverAgent(_ sessionId: String) {
        guard active == nil, passkey == nil, permissionCard == nil else { return }
        cancelHoverExit()
        let changed = (hoveredAgentId != sessionId)
        hoveredAgentId = sessionId
        toastTimer?.invalidate()
        toastActive = false
        guard let agent = activeAgents.first(where: { $0.sessionId == sessionId }) else { return }
        if changed || livePreviewImageView == nil {
            renderAgentHover(agent)
        }
        startHoverRefresh(for: sessionId)
    }

    private func onPointerEnteredIsland() {
        cancelHoverExit()
        // Getting close to the resting left-side cursor pile immediately opens the first agent's preview!
        if active == nil && passkey == nil && !toastActive && hoveredAgentId == nil, let first = activeAgents.first {
            hoverAgent(first.sessionId)
        }
    }

    private func onPointerMovedInIsland(_ point: NSPoint) {
        guard active == nil, passkey == nil, !toastActive, !cursorHitZones.isEmpty else { return }
        // Glide horizontally across the piled cursors (or nearby) to cycle smoothly through active screens.
        if let hit = cursorHitZones.first(where: { $0.1.contains(point) }) {
            if hoveredAgentId != hit.0 {
                hoverAgent(hit.0)
            }
            return
        }
        // Magnetic nearest-cursor cycling while pointer stays in the top cursor band.
        if let firstZone = cursorHitZones.first?.1, point.y >= firstZone.minY - 8 && point.y <= firstZone.maxY + 8,
           let minX = cursorHitZones.map(\.1.minX).min(), let maxX = cursorHitZones.map(\.1.maxX).max(),
           point.x >= minX - 10 && point.x <= maxX + 10 {
            if let nearest = cursorHitZones.min(by: { abs($0.1.midX - point.x) < abs($1.1.midX - point.x) }),
               hoveredAgentId != nearest.0 {
                hoverAgent(nearest.0)
            }
        }
    }

    private func onScrollCycleAgents(_ delta: CGFloat) {
        guard active == nil, passkey == nil, activeAgents.count > 1, abs(delta) > 2,
              -lastScrollCycle.timeIntervalSinceNow > 0.22 else { return }
        lastScrollCycle = Date()
        let currentIdx = activeAgents.firstIndex(where: { $0.sessionId == hoveredAgentId }) ?? 0
        let nextIdx = (currentIdx + (delta < 0 ? 1 : -1) + activeAgents.count) % activeAgents.count
        hoverAgent(activeAgents[nextIdx].sessionId)
    }

    private func cancelHoverExit() {
        hoverExitTimer?.invalidate()
        hoverExitTimer = nil
    }

    private func scheduleHoverExit() {
        guard hoveredAgentId != nil else { return }
        hoverExitTimer?.invalidate()
        let timer = Timer(timeInterval: 0.18, repeats: false) { [weak self] _ in
            guard let self else { return }
            self.hoverExitTimer = nil
            if self.pointerIsOverIsland() { return }
            self.hoveredAgentId = nil
            self.stopHoverRefresh()
            if self.active == nil && self.passkey == nil && !self.toastActive {
                self.showIdleState()
            }
        }
        RunLoop.main.add(timer, forMode: .common)
        hoverExitTimer = timer
    }

    private func startHoverRefresh(for sessionId: String) {
        stopHoverRefresh()
        hoverRefreshSession = sessionId
        requestCapture(for: sessionId)
        let timer = Timer(timeInterval: 0.45, repeats: true) { [weak self] _ in
            guard let self, self.hoveredAgentId == sessionId else { return }
            // The island is drawn again and changes its size under a pointer that doesn't move, and no event says
            // whether the pointer is still over it: where the pointer is says so.
            if !self.offscreen, !self.pointerIsOverIsland() {
                self.scheduleHoverExit()
                return
            }
            self.requestCapture(for: sessionId)
        }
        RunLoop.main.add(timer, forMode: .common)
        hoverRefreshTimer = timer
    }

    // The view the picture is shown in goes with the preview it is part of, and not here: dropped here, as it was,
    // a new picture reached the preview only when the whole preview was drawn anew.
    private func stopHoverRefresh() {
        hoverRefreshTimer?.invalidate()
        hoverRefreshTimer = nil
        hoverRefreshSession = nil
    }

    /// Whether the pointer is over the island or just beside it.
    private func pointerIsOverIsland(pad: CGFloat = 10) -> Bool {
        guard let panel, panel.isVisible, let backdrop else { return false }
        let island = backdrop.islandRect
        let onScreen = NSRect(x: panel.frame.minX + island.minX, y: panel.frame.minY + island.minY,
                              width: island.width, height: island.height)
        return onScreen.insetBy(dx: -pad, dy: -pad).contains(NSEvent.mouseLocation)
    }

    private func requestCapture(for sessionId: String) {
        guard !capturingSessions.contains(sessionId),
              let agent = activeAgents.first(where: { $0.sessionId == sessionId }) else { return }
        captureRequests += 1
        lastCaptureAt[sessionId] = Date()
        if offscreen { return }  // a self-test says what a try gave, with `tookPicture`
        capturingSessions.insert(sessionId)
        captureQueue.async { [weak self] in
            let (img, miss) = Self.captureWindowThumbnail(for: agent)
            DispatchQueue.main.async {
                self?.capturingSessions.remove(sessionId)
                self?.tookPicture(of: agent, image: img, miss: miss)
            }
        }
    }

    /// What a try at picturing an agent's window gave: the picture, or why there is none. A preview without a
    /// picture says why in its place, so it is drawn anew when the first picture comes and when the reason changes.
    func tookPicture(of agent: ActiveAgent, image: NSImage?, miss: PreviewMiss?) {
        let sessionId = agent.sessionId
        guard let now = activeAgents.first(where: { $0.sessionId == sessionId }) else { return }
        // The agent may have moved on meanwhile: a picture of where it was isn't shown as where it is, and the
        // window it is in now is pictured without waiting for its next step.
        guard now.pictureTarget == agent.pictureTarget else {
            if hoveredAgentId == sessionId { requestCapture(for: sessionId) }
            return
        }
        let hovered = hoveredAgentId == sessionId
        guard let image else {
            // A window that was pictured keeps its last picture through a try that failed.
            guard previewImages[sessionId] == nil, previewMisses[sessionId] != miss else { return }
            previewMisses[sessionId] = miss
            if hovered { renderAgentHover(now) }
            return
        }
        let first = previewImages[sessionId] == nil
        previewImages[sessionId] = image
        previewMisses.removeValue(forKey: sessionId)
        if hovered {
            // A box drawn without a picture holds the page's name in its place: it is drawn anew with it.
            if first { renderAgentHover(now) } else { refreshAgentHover(now) }
        }
    }

    /// What a preview says in place of a picture: what the agent is in, and why no picture of it is shown.
    static func emptyPreviewLines(for agent: ActiveAgent, miss: PreviewMiss?) -> (title: String, reason: String) {
        let title = agent.windowTitle.isEmpty ? (agent.app.isEmpty ? "Working in background" : agent.app)
            : agent.windowTitle
        if agent.unpictured {
            return (title, agent.note.isEmpty ? "No window of its own shows this page, so there is no picture"
                : "\(agent.note), where it can't be pictured")
        }
        switch miss {
        case .noWindow?:
            return (title, agent.app.isEmpty ? "No window was found to picture"
                : "No window of \(agent.app) was found to picture")
        case .refused?:
            return (title, "macOS gave no picture of this window")
        case nil:
            return (title, "Getting a picture…")
        }
    }

    // The window a picture of the agent's work is taken of. The chat's server names it where it can: by the window
    // server's number, or by where the chat's own window lies, and then it is that window or none. Told that no
    // window shows the agent's page, none is pictured. Only when the server says nothing is a window of the app
    // looked for, by its title and then the one in front, which for a browser is the user's own.
    static func resolveCGWindowID(for agent: ActiveAgent) -> CGWindowID? {
        if agent.unpictured { return nil }
        if let wid = agent.cgWindowId, wid != 0 { return wid }
        guard !agent.app.isEmpty else { return nil }
        let wantApp = agent.app.lowercased()
        let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
            as? [[String: Any]] ?? []
        let matches = list.filter { info in
            guard (info[kCGWindowLayer as String] as? Int) == 0,
                  let owner = (info[kCGWindowOwnerName as String] as? String)?.lowercased(),
                  let bounds = (info[kCGWindowBounds as String] as? NSDictionary).flatMap({ CGRect(dictionaryRepresentation: $0) }),
                  bounds.width > 120 && bounds.height > 80 else { return false }
            return owner == wantApp || owner.contains(wantApp) || wantApp.contains(owner)
        }
        if let place = agent.windowPlace {
            return matches.first(where: { info in
                guard let at = (info[kCGWindowBounds as String] as? NSDictionary)
                    .flatMap({ CGRect(dictionaryRepresentation: $0) }) else { return false }
                return abs(at.minX - place.x) < 4 && abs(at.minY - place.y) < 4
            })?[kCGWindowNumber as String] as? CGWindowID
        }
        if !agent.windowTitle.isEmpty,
           let titled = matches.first(where: { ($0[kCGWindowName as String] as? String)?.localizedCaseInsensitiveContains(agent.windowTitle) == true }),
           let num = titled[kCGWindowNumber as String] as? CGWindowID {
            return num
        }
        return matches.first?[kCGWindowNumber as String] as? CGWindowID
    }

    static func captureWindowThumbnail(for agent: ActiveAgent) -> (NSImage?, PreviewMiss?) {
        guard let wid = resolveCGWindowID(for: agent) else { return (nil, .noWindow) }
        let tmp = NSTemporaryDirectory() + "ucu-thumb-\(wid)-\(ProcessInfo.processInfo.processIdentifier).jpg"
        defer { try? FileManager.default.removeItem(atPath: tmp) }
        let task = Process()
        task.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
        task.arguments = ["-x", "-o", "-t", "jpg", "-l\(wid)", tmp]
        task.standardOutput = FileHandle.nullDevice
        task.standardError = FileHandle.nullDevice
        do { try task.run() } catch { return (nil, .refused) }
        task.waitUntilExit()
        guard task.terminationStatus == 0, let image = NSImage(contentsOfFile: tmp) else { return (nil, .refused) }
        return (image, nil)
    }

    // A click on a chat's preview asks to see what that chat has of the app. Its window may be on the agent's
    // desktop, where bringing the app forward shows nothing, and a browser a chat works in is sent back when it comes
    // forward by itself. So the chat's own helper is told, as "<the chat's process> <the app>", and brings it.
    private func focusAgentApp(_ agent: ActiveAgent) {
        guard !agent.app.isEmpty, let pid = agent.pid else { return }
        DistributedNotificationCenter.default().postNotificationName(
            Notification.Name("com.ucu.asked-at-notch"), object: "\(pid) \(agent.app)", userInfo: nil,
            deliverImmediately: true)
    }

    // MARK: Queue Progression

    private func showNext() {
        removeHotkeyMonitor()
        autoSubmitWork?.cancel()
        autoSubmitWork = nil
        usernameField = nil
        secretField = nil
        rememberCheck = nil
        globalRememberCheck = nil
        approvalAlwaysOn = false
        approvalExpanded = false
        credentialExpanded = false
        credentialPinned = false
        credentialHoverExitTimer?.invalidate()
        credentialHoverExitTimer = nil
        authenticatingTouchID = false
        lastSecretLen = 0
        lastUsernameAutoAt = .distantPast

        guard !queue.isEmpty else {
            active = nil
            syncGlobalMouseMonitor()
            if let passkey {
                renderPasskey(passkey)
            } else {
                showIdleState()
            }
            return
        }
        toastTimer?.invalidate()
        toastActive = false
        stopHoverRefresh()
        hoveredAgentId = nil
        toastTimer = nil
        let next = queue.removeFirst()
        active = next
        #if UCU_TESTING
        answerFromScript(next)
        #else
        syncGlobalMouseMonitor()
        switch next.kind {
        case .approve:
            approvalExpanded = next.namesSecret
            renderApproval(next, expanded: approvalExpanded)
            installHotkeyMonitor()
        case .credential:
            renderCredential(next, expanded: false)
        case .choose:
            renderChoice(next)
        }
        #endif
    }

    #if UCU_TESTING
    // Answer a prompt as the answers file says, through the same actions its buttons run, so that what a plain Allow
    // remembers is what it remembers on screen. Touch ID is never asked for: a prompt that needs it is denied.
    private func answerFromScript(_ request: InteractiveRequest) {
        switch request.kind {
        case let .approve(title, detail, badge, canShow, canRemember, rememberLabel, canRememberGlobal, globalLabel,
                          requireTouchID, _):
            TestSeam.record([
                "kind": "approve", "title": title, "detail": detail, "badge": badge, "can_show": canShow,
                "can_remember": canRemember, "remember_label": rememberLabel,
                "can_remember_global": canRememberGlobal, "global_label": globalLabel, "touch_id": requireTouchID,
                "secret_name": request.secretName ?? "", "logo": request.logoProvider(title: title) ?? "",
            ])
            guard let answer = TestSeam.nextAnswer() else { return }
            if requireTouchID || answer == "deny" { return onDenyClicked() }
            if answer == "show" { return onShowClicked() }
            if answer == "always" { approvalAlwaysOn = true }  // what turning the prompt's switch on does
            if answer == "always" || answer == "allow" { onApproveClicked() }
        case let .credential(kind, title, subtitle, badge, usernameHint, _, defaultRemember, rememberLabel, _, _):
            TestSeam.record([
                "kind": "credential", "secret_kind": kind, "title": title, "subtitle": subtitle, "badge": badge,
                "username_hint": usernameHint, "default_remember": defaultRemember, "remember_label": rememberLabel,
            ])
            guard let answer = TestSeam.nextAnswer() else { return }
            let words = answer.split(separator: " ").map(String.init)
            guard words.first == "fill", words.count >= 3 else { return onDenyClicked() }
            finishActive(.filled(username: words[1] == "-" ? "" : words[1], secret: words[2],
                                 remember: words.count > 3 && words[3] == "remember"))
        case let .choose(title, badge, note, options):
            TestSeam.record([
                "kind": "choose", "title": title, "badge": badge, "note": note, "options": options.map(\.label),
            ])
            guard let answer = TestSeam.nextAnswer() else { return }
            let words = answer.split(separator: " ").map(String.init)
            guard words.first == "pick", words.count == 2, let row = Int(words[1]) else { return onDenyClicked() }
            finishActive(.chose(index: row))
        }
    }
    #endif

    private func finishActive(_ decision: IslandDecision) {
        let current = active
        active = nil
        if panel?.allowKeyFocus == true { panel?.makeFirstResponder(nil) }
        if case .show = decision {
            // Do NOT reactivate the previous app when bringing the browser tab/window to the very front!
            panel?.allowKeyFocus = false
            previousApp = nil
        } else {
            restorePreviousAppIfNeeded()
        }
        current?.finish(decision)
        showNext()
    }

    private func refreshQueueBadge() {
        guard let active else { return }
        if case .approve = active.kind {
            renderApproval(active, expanded: approvalExpanded)
        }
    }

    // MARK: Focus Helpers

    func windowDidBecomeKey(_ notification: Notification) {
        guard isActiveCredential else { return }
        pinCredential()
        previousApp = userApp
    }

    private func pinCredential() {
        credentialPinned = true
        credentialHoverExitTimer?.invalidate()
        credentialHoverExitTimer = nil
    }

    // Return stray activations unless the user is editing a credential or authenticating.
    private var userApp: NSRunningApplication?
    func giveStrayFrontBack() {
        let own = ProcessInfo.processInfo.processIdentifier
        userApp = NSWorkspace.shared.frontmostApplication.flatMap { $0.processIdentifier == own ? nil : $0 }
        NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: .main
        ) { [weak self] note in
            guard let self,
                  let app = note.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication else { return }
            guard app.processIdentifier == own else {
                self.userApp = app
                return
            }
            // Nor while the user is asked for their finger by this app itself, which macOS may bring forward for it.
            guard self.panel?.isKeyWindow != true, !self.authenticatingTouchID, let back = self.userApp,
                  !back.isTerminated else { return }
            back.activate(options: [])
        }
    }

    private func restorePreviousAppIfNeeded() {
        panel?.allowKeyFocus = false
        if let prev = previousApp, !prev.isTerminated, NSApp.isActive {
            prev.activate(options: [])
        }
        previousApp = nil
    }

    // MARK: Hotkeys for Zero-Focus-Steal Approve/Deny

    private func installHotkeyMonitor() {
        removeHotkeyMonitor()
        hotkeyMonitor = NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self, self.active != nil else { return }
            let mods = event.modifierFlags.intersection([.control, .option, .command, .shift])
            guard mods == [.control, .option] else { return }
            if event.keyCode == 36 || event.keyCode == 76 {  // Control+Option+Return -> Approve
                DispatchQueue.main.async { self.onApproveClicked() }
            } else if event.keyCode == 53 {  // Control+Option+Escape -> Deny
                DispatchQueue.main.async { self.onDenyClicked() }
            }
        }
    }

    private func removeHotkeyMonitor() {
        if let hotkeyMonitor {
            NSEvent.removeMonitor(hotkeyMonitor)
            self.hotkeyMonitor = nil
        }
    }

    // MARK: Frame & Futuristic Spring Animations

    private func paddedFrame(islandX: CGFloat, islandBottomY: CGFloat, islandW: CGFloat, islandH: CGFloat) -> NSRect {
        let px = IslandBackdropView.padX
        let pb = IslandBackdropView.padBottom
        return NSRect(
            x: round(islandX - px),
            y: round(islandBottomY - pb),
            width: round(islandW + px * 2),
            height: round(islandH + pb)
        )
    }

    private func present(width: CGFloat, height: CGFloat, geometry: NotchGeometry,
                         allowKey: Bool = false, glowColor: NSColor? = nil) {
        let (panel, backdrop, host) = ensurePanel()
        shownScene = nil
        panel.allowKeyFocus = allowKey
        backdrop.hasNotch = geometry.hasNotch
        backdrop.leftEar = true
        backdrop.rightEar = true
        let earPad: CGFloat = geometry.hasNotch ? 24 : 0
        let islandW = width + earPad
        let target = paddedFrame(
            islandX: geometry.centerX - islandW / 2.0,
            islandBottomY: geometry.topY - height,
            islandW: islandW,
            islandH: height
        )
        animateFrame(panel: panel, backdrop: backdrop, host: host, target: target,
                     geometry: geometry, glowColor: glowColor)
    }

    // Asymmetric notch extension — anchors flush to the hardware notch's right edge so ONLY the left side opens!
    private func presentAsymmetric(leftExtra: CGFloat, rightExtra: CGFloat, height: CGFloat,
                                   geometry: NotchGeometry, glowColor: NSColor? = nil) {
        let (panel, backdrop, host) = ensurePanel()
        shownScene = nil
        panel.allowKeyFocus = false
        backdrop.hasNotch = geometry.hasNotch
        backdrop.leftEar = geometry.hasNotch && leftExtra > 0
        backdrop.rightEar = geometry.hasNotch && rightExtra > 0
        let target: NSRect
        if geometry.hasNotch {
            let earL: CGFloat = leftExtra > 0 ? 12 : 0
            let earR: CGFloat = rightExtra > 0 ? 12 : 0
            let notchLeft = geometry.centerX - geometry.notchWidth / 2.0
            let islandW = earL + leftExtra + geometry.notchWidth + rightExtra + earR
            target = paddedFrame(
                islandX: notchLeft - leftExtra - earL,
                islandBottomY: geometry.topY - height,
                islandW: islandW,
                islandH: height
            )
        } else {
            let islandW = max(90, leftExtra + rightExtra + 28)
            target = paddedFrame(
                islandX: geometry.centerX - islandW / 2.0,
                islandBottomY: geometry.topY - height,
                islandW: islandW,
                islandH: height
            )
        }
        animateFrame(panel: panel, backdrop: backdrop, host: host, target: target,
                     geometry: geometry, glowColor: glowColor)
    }

    private func animateFrame(panel: NotchPanel, backdrop: IslandBackdropView, host: NSView,
                              target: NSRect, geometry: NotchGeometry, glowColor: NSColor?) {
        let openingFromNotch = !panel.isVisible || panel.alphaValue < 0.05
        if openingFromNotch {
            let startW = geometry.hasNotch ? geometry.notchWidth : min(110, target.width - IslandBackdropView.padX * 2)
            let startH = geometry.notchHeight
            let start = paddedFrame(
                islandX: geometry.centerX - startW / 2.0,
                islandBottomY: geometry.topY - startH,
                islandW: startW,
                islandH: startH
            )
            panel.setFrame(start, display: false)
            panel.alphaValue = 0.0
            if !offscreen { panel.orderFrontRegardless() }
        }
        // Futuristic elastic spring morph out of the hardware notch
        NSAnimationContext.runAnimationGroup { ctx in
            ctx.duration = openingFromNotch ? 0.34 : 0.28
            ctx.timingFunction = CAMediaTimingFunction(controlPoints: 0.16, 1.12, 0.28, 1.0)
            panel.animator().setFrame(target, display: true)
            panel.animator().alphaValue = 1.0
        }
        animateContentEntrance(host: host, strong: openingFromNotch)
        if let glowColor {
            backdrop.sweepGlow(color: glowColor, duration: openingFromNotch ? 0.68 : 0.48)
        }
    }

    // A scale about the middle of a view's layer, with a shift up or down. AppKit anchors such a layer at its
    // bottom-left corner, so a plain scale grew the island's contents out of that corner, and shrank them into it.
    private static func scaled(_ factor: CGFloat, in layer: CALayer, lifted: CGFloat = 0) -> CATransform3D {
        let off = CGPoint(x: (0.5 - layer.anchorPoint.x) * layer.bounds.width,
                          y: (0.5 - layer.anchorPoint.y) * layer.bounds.height)
        var transform = CATransform3DMakeTranslation(off.x, off.y + lifted, 0)
        transform = CATransform3DScale(transform, factor, factor, 1)
        return CATransform3DTranslate(transform, -off.x, -off.y, 0)
    }

    private func animateContentEntrance(host: NSView, strong: Bool) {
        guard let layer = host.layer else { return }
        layer.removeAnimation(forKey: "contentIn")
        // What a close left behind kept the new contents unseen until the close had ended.
        layer.removeAnimation(forKey: "contentOut")
        let fade = CABasicAnimation(keyPath: "opacity")
        fade.fromValue = strong ? 0.0 : 0.62
        fade.toValue = 1.0
        fade.duration = strong ? 0.24 : 0.16
        fade.timingFunction = CAMediaTimingFunction(name: .easeOut)

        let settle = CASpringAnimation(keyPath: "transform")
        settle.fromValue = NSValue(caTransform3D: Self.scaled(strong ? 0.94 : 0.985, in: layer, lifted: strong ? 7 : 3))
        settle.toValue = NSValue(caTransform3D: CATransform3DIdentity)
        settle.mass = 0.7
        settle.stiffness = 340
        settle.damping = 24
        settle.duration = settle.settlingDuration

        let group = CAAnimationGroup()
        group.animations = [fade, settle]
        group.duration = 0.32
        layer.add(group, forKey: "contentIn")
    }

    // Staged futuristic close: content micro-scales & dissolves first, then silhouette snaps cleanly into the notch.
    private func collapse() {
        removeHotkeyMonitor()
        restorePreviousAppIfNeeded()
        cursorHitZones = []
        shownScene = nil
        guard let panel, panel.isVisible else { return }
        let geo = NotchGeometry.detect()
        let startW = geo.hasNotch ? geo.notchWidth : 92
        let startH = geo.hasNotch ? geo.notchHeight : 22
        let tucked = paddedFrame(
            islandX: geo.centerX - startW / 2.0,
            islandBottomY: geo.topY - startH,
            islandW: startW,
            islandH: startH
        )
        if let layer = contentHost?.layer {
            let fadeOut = CABasicAnimation(keyPath: "opacity")
            fadeOut.fromValue = 1.0
            fadeOut.toValue = 0.0
            fadeOut.duration = 0.12
            let shrink = CABasicAnimation(keyPath: "transform")
            shrink.fromValue = NSValue(caTransform3D: CATransform3DIdentity)
            shrink.toValue = NSValue(caTransform3D: Self.scaled(0.92, in: layer))
            shrink.duration = 0.12
            let g = CAAnimationGroup()
            g.animations = [fadeOut, shrink]
            g.duration = 0.12
            g.fillMode = .forwards
            g.isRemovedOnCompletion = false
            layer.add(g, forKey: "contentOut")
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.07) { [weak self] in
            guard let self, self.active == nil, self.passkey == nil, self.activeAgents.isEmpty else {
                self?.contentHost?.layer?.removeAnimation(forKey: "contentOut")
                return
            }
            NSAnimationContext.runAnimationGroup({ ctx in
                ctx.duration = 0.22
                ctx.timingFunction = CAMediaTimingFunction(controlPoints: 0.55, 0.0, 0.85, 0.18)
                panel.animator().setFrame(tucked, display: true)
                panel.animator().alphaValue = 0.0
            }, completionHandler: { [weak self] in
                guard let self, self.active == nil, self.passkey == nil, self.activeAgents.isEmpty else {
                    self?.contentHost?.layer?.removeAnimation(forKey: "contentOut")
                    return
                }
                self.contentHost?.layer?.removeAnimation(forKey: "contentOut")
                self.panel?.orderOut(nil)
                self.contentHost?.subviews.forEach { $0.removeFromSuperview() }
            })
        }
    }

    // MARK: Renderers (shared by live NSPanel and offscreen `render-preview`)

    // 0a. Active Agents Cursor Pile — super tight overlapping stack on ONLY the LEFT side of the notch!
    private func renderCursorPile() {
        // Every step an agent takes is told here, several times a second. Drawn anew for each, the pile faded,
        // slid and glowed without end: it is drawn again only when who is in it changes.
        let scene = "pile:" + activeAgents.prefix(4).map { "\($0.sessionId) \($0.identity.color)" }
            .joined(separator: ",") + " +\(max(0, activeAgents.count - 4))"
        if shownScene == scene, panel?.isVisible == true { return }
        let geo = NotchGeometry.detect()
        let (_, _, host) = ensurePanel()
        let layout = populateCursorPile(in: host, agents: activeAgents, geo: geo)
        presentAsymmetric(leftExtra: layout.leftExtra, rightExtra: 0, height: layout.height,
                          geometry: geo, glowColor: activeAgents.last?.identity.color)
        shownScene = scene
    }

    @discardableResult
    func populateCursorPile(in host: NSView, agents: [ActiveAgent], geo: NotchGeometry) -> (leftExtra: CGFloat, height: CGFloat) {
        host.subviews.forEach { $0.removeFromSuperview() }
        cursorHitZones = []
        let shown = Array(agents.prefix(4))
        let overflow = max(0, agents.count - shown.count)
        let dartSize: CGFloat = 21
        let step: CGFloat = 9.5  // ultra-close overlapping deck!
        let pileW = dartSize + CGFloat(max(0, shown.count - 1)) * step + (overflow > 0 ? 18 : 0)
        let leftExtra = pileW + 14
        let height = max(geo.notchHeight, 32)
        let earL: CGFloat = geo.hasNotch ? 12 : 0
        let startX = geo.hasNotch ? (earL + 8) : 12

        for (i, agent) in shown.enumerated() {
            let x = startX + CGFloat(i) * step
            let frame = NSRect(x: x, y: round((height - dartSize) / 2), width: dartSize, height: dartSize)
            let dart = CursorDartView(sessionId: agent.sessionId, tint: agent.identity.color, size: dartSize)
            dart.frame = frame
            dart.onHover = { [weak self] sid in self?.hoverAgent(sid) }
            dart.onClick = { [weak self] sid in self?.hoverAgent(sid) }
            host.addSubview(dart)
            cursorHitZones.append((agent.sessionId, frame))
        }
        if overflow > 0 {
            let more = makeLabel("+\(overflow)", size: 10, weight: .semibold, color: NSColor(white: 1.0, alpha: 0.65))
            more.frame = NSRect(x: startX + CGFloat(shown.count - 1) * step + dartSize - 2,
                                y: round((height - 14) / 2), width: 18, height: 14)
            host.addSubview(more)
        }
        return (leftExtra, height)
    }

    // 0b. Symmetrical Centered Hover Live Preview (ONLY while hovering — resting pile stays strictly on the left!).
    //     Larger, clearer, proportional live viewport right beneath the notch with instant hover & glide cycling.
    private func renderAgentHover(_ agent: ActiveAgent) {
        // Every step an agent takes is told here, several times a second. Drawn anew for each, the preview faded
        // in and glowed without end, and its cursors were made again under the pointer. It is drawn whole only
        // when what it is made of changes: whose it is, who is in the pile, and whether there is a picture. The
        // line that says what the agent does, its picture and its cursor are changed in place.
        let pictured = previewImages[agent.sessionId] != nil
        let scene = "hover:\(agent.sessionId) \(agent.identity.harnessId) \(agent.identity.agent) \(agent.app) "
            + "\(agent.identity.taskTitle ?? "") "
            + "picture=\(pictured) cursor=\(agent.cursorNorm != nil && !agent.unpictured) "
            + (pictured ? "" : "\(agent.windowTitle) \(agent.note) \(previewMisses[agent.sessionId]?.rawValue ?? "-") ")
            + activeAgents.map { "\($0.sessionId) \($0.identity.color)" }.joined(separator: ",")
        if shownScene == scene, offscreen || panel?.isVisible == true, livePreviewImageView != nil {
            refreshAgentHover(agent)
            return
        }
        hoverDraws += 1
        let geo = NotchGeometry.detect()
        let (_, _, host) = ensurePanel()
        let size = populateAgentHover(in: host, agents: activeAgents, selected: agent,
                                      thumbnail: previewImages[agent.sessionId], geo: geo,
                                      miss: previewMisses[agent.sessionId])
        present(width: size.width, height: size.height, geometry: geo, allowKey: false, glowColor: agent.identity.color)
        shownScene = scene
    }

    /// Bring the preview that is up to date with its agent, without drawing it anew.
    private func refreshAgentHover(_ agent: ActiveAgent) {
        hoverActionLabel?.stringValue = "· " + agent.action
        if let image = previewImages[agent.sessionId] { livePreviewImageView?.image = image }
        if let norm = agent.cursorNorm, let cursor = hoverCursorView {
            let at = Self.hoverCursorPoint(norm, image: previewImages[agent.sessionId], box: hoverBoxSize)
            cursor.setFrameOrigin(NSPoint(x: at.x - cursor.frame.width / 2, y: at.y - cursor.frame.height / 2))
        }
    }

    /// Where an agent's cursor lies in the preview's box: its place in the window, in the picture as it is fitted.
    static func hoverCursorPoint(_ norm: CGPoint, image: NSImage?, box: CGSize) -> CGPoint {
        var fitted = CGRect(origin: .zero, size: box)
        if let image, image.size.width > 0, image.size.height > 0 {
            let scale = min(box.width / image.size.width, box.height / image.size.height)
            let width = image.size.width * scale, height = image.size.height * scale
            fitted = CGRect(x: (box.width - width) / 2, y: (box.height - height) / 2, width: width, height: height)
        }
        return CGPoint(x: max(10, min(box.width - 10, fitted.minX + norm.x * fitted.width)),
                       y: max(10, min(box.height - 10, fitted.minY + (1.0 - norm.y) * fitted.height)))
    }

    @discardableResult
    func populateAgentHover(in host: NSView, agents: [ActiveAgent], selected: ActiveAgent,
                            thumbnail: NSImage?, geo: NotchGeometry, miss: PreviewMiss? = nil) -> CGSize {
        host.subviews.forEach { $0.removeFromSuperview() }
        // The views taken out live on until the run loop turns: what the preview held isn't taken for what it holds.
        hoverReasonLabel = nil
        hoverCursorView = nil
        cursorHitZones = []
        let ear: CGFloat = geo.hasNotch ? 12 : 0
        let topH = max(geo.notchHeight, 34)
        let innerW: CGFloat = max(geo.notchWidth + 216, 402)  // symmetrical wings flanking notch (~108pt each side)
        let previewH: CGFloat = 248                           // crisp, readable ~1.50:1 proportional window preview
        let footerH: CGFloat = selected.identity.taskTitle == nil ? 34 : 54
        let totalH = topH + previewH + footerH + 16
        let totalW = innerW + ear * 2
        let topBandY = totalH - topH

        // Top-left wing (beside notch): closely grouped cursors with the hovered one cleanly separated & highlighted!
        let shown = Array(agents.prefix(4))
        let dartSize: CGFloat = 22
        let tightStep: CGFloat = 11
        let splitGap: CGFloat = 8
        var curX = ear + 10
        let selIdx = shown.firstIndex(where: { $0.sessionId == selected.sessionId }) ?? 0
        for (i, agent) in shown.enumerated() {
            let isSel = (i == selIdx)
            if i > 0 {
                let prevWasSel = (i - 1 == selIdx)
                curX += (isSel || prevWasSel) ? (tightStep + splitGap) : tightStep
            }
            let frame = NSRect(x: curX, y: topBandY + round((topH - dartSize) / 2), width: dartSize, height: dartSize)
            let dart = CursorDartView(sessionId: agent.sessionId, tint: agent.identity.color,
                                      size: dartSize, selected: isSel, dimmed: !isSel)
            dart.frame = frame
            dart.onHover = { [weak self] sid in self?.hoverAgent(sid) }
            dart.onClick = { [weak self] sid in
                self?.hoverAgent(sid)
                if let target = self?.activeAgents.first(where: { $0.sessionId == sid }) {
                    self?.focusAgentApp(target)
                }
            }
            host.addSubview(dart)
            cursorHitZones.append((agent.sessionId, frame))
        }

        if let topDart = host.subviews.compactMap({ $0 as? CursorDartView }).first(where: { $0.selected }) {
            topDart.removeFromSuperview()
            host.addSubview(topDart)
        }

        // Top-right wing (symmetrical beside notch): [Harness Logo 16x16] Harness
        let rightStart = geo.hasNotch ? (totalW / 2.0 + geo.notchWidth / 2.0 + 8) : (totalW / 2.0)
        let rightEnd = totalW - ear - 14
        let hMaxW = max(56, rightEnd - rightStart - 22)
        let hW = min(hMaxW, ceil((selected.identity.harness as NSString).size(withAttributes: [.font: NSFont.systemFont(ofSize: 11.5, weight: .semibold)]).width) + 6)
        let hLabel = makeLabel(selected.identity.harness, size: 11.5, weight: .semibold, color: NSColor(white: 1.0, alpha: 0.90))
        hLabel.alignment = .right
        hLabel.lineBreakMode = .byTruncatingTail
        hLabel.frame = NSRect(x: rightEnd - hW, y: topBandY + (topH - 15) / 2, width: hW, height: 15)
        host.addSubview(hLabel)

        let logo = HarnessLogoView(harnessId: selected.identity.harnessId, tint: selected.identity.color, size: 16)
        logo.frame = NSRect(x: rightEnd - hW - 21, y: topBandY + (topH - 16) / 2, width: 16, height: 16)
        host.addSubview(logo)

        // Symmetrical centered live screen preview viewport ("what it's seeing")
        let bodyLeft = ear + 14
        let bodyW = innerW - 28
        let boxRect = NSRect(x: bodyLeft, y: footerH + 6, width: bodyW, height: previewH)
        let previewBox = ClickablePreviewBox(frame: boxRect)
        previewBox.wantsLayer = true
        previewBox.layer?.cornerRadius = 11
        previewBox.layer?.masksToBounds = true
        previewBox.layer?.backgroundColor = NSColor(srgbRed: 0.07, green: 0.08, blue: 0.11, alpha: 1).cgColor
        previewBox.layer?.borderWidth = 1
        previewBox.layer?.borderColor = selected.identity.color.withAlphaComponent(0.32).cgColor
        previewBox.onClick = { [weak self] in self?.focusAgentApp(selected) }

        let imgView = NSImageView(frame: previewBox.bounds)
        imgView.imageScaling = .scaleProportionallyUpOrDown
        imgView.image = thumbnail
        previewBox.addSubview(imgView)
        livePreviewImageView = imgView

        if thumbnail == nil {
            // With no picture the box says what the agent is in and why none is shown, in type that reads at a
            // glance: a faint line in a dark box looked like a preview that failed.
            let lines = Self.emptyPreviewLines(for: selected, miss: miss)
            let ph = makeLabel(lines.title, size: 13, weight: .semibold, color: NSColor(white: 1.0, alpha: 0.88))
            ph.alignment = .center
            ph.lineBreakMode = .byTruncatingTail
            ph.frame = NSRect(x: 16, y: previewH / 2 + 6, width: boxRect.width - 32, height: 18)
            previewBox.addSubview(ph)
            let reason = makeLabel(lines.reason, size: 11.5, weight: .regular, color: NSColor(white: 1.0, alpha: 0.60))
            reason.alignment = .center
            reason.lineBreakMode = .byWordWrapping
            reason.maximumNumberOfLines = 2
            reason.cell?.wraps = true
            reason.frame = NSRect(x: 24, y: previewH / 2 - 30, width: boxRect.width - 48, height: 32)
            previewBox.addSubview(reason)
            hoverReasonLabel = reason
        }

        // Miniature colored dart cursor mapped cleanly into the aspect-fitted image rect. With no window pictured
        // there is no place in it to point at.
        if let norm = selected.cursorNorm, !selected.unpictured {
            let at = Self.hoverCursorPoint(norm, image: thumbnail, box: boxRect.size)
            let miniCursor = CursorDartView(sessionId: selected.sessionId, tint: selected.identity.color, size: 18)
            miniCursor.frame = NSRect(x: at.x - 9, y: at.y - 9, width: 18, height: 18)
            previewBox.addSubview(miniCursor)
            hoverCursorView = miniCursor
        }

        // Frosted app pill in bottom-left + agent counter in bottom-right of thumbnail
        if !selected.app.isEmpty {
            let appTag = selected.app
            let tagW = min(130, ceil((appTag as NSString).size(withAttributes: [.font: NSFont.systemFont(ofSize: 10, weight: .semibold)]).width) + 14)
            let pill = makeLabel(appTag, size: 10, weight: .semibold, color: NSColor(white: 1.0, alpha: 0.92))
            pill.alignment = .center
            pill.wantsLayer = true
            pill.layer?.backgroundColor = NSColor(white: 0.0, alpha: 0.72).cgColor
            pill.layer?.cornerRadius = 6
            pill.frame = NSRect(x: 8, y: 8, width: tagW, height: 17)
            previewBox.addSubview(pill)
        }
        if agents.count > 1 {
            let cnt = "\(selIdx + 1) / \(agents.count)"
            let cntPill = makeLabel(cnt, size: 10, weight: .semibold, color: NSColor(white: 1.0, alpha: 0.82))
            cntPill.alignment = .center
            cntPill.wantsLayer = true
            cntPill.layer?.backgroundColor = NSColor(white: 0.0, alpha: 0.68).cgColor
            cntPill.layer?.cornerRadius = 6
            cntPill.frame = NSRect(x: boxRect.width - 40, y: 8, width: 32, height: 17)
            previewBox.addSubview(cntPill)
        }

        host.addSubview(previewBox)

        // The task gets its own line so a long title can't push the agent or its action off the card.
        if let title = selected.identity.taskTitle {
            let label = makeLabel(title, size: 12.5, weight: .semibold, color: .white)
            label.lineBreakMode = .byTruncatingTail
            label.frame = NSRect(x: bodyLeft + 2, y: 31, width: bodyW - 4, height: 18)
            host.addSubview(label)
        }
        let footMidY: CGFloat = 20
        let dot = NSView(frame: NSRect(x: bodyLeft + 2, y: footMidY - 3.5, width: 7, height: 7))
        dot.wantsLayer = true
        dot.layer?.cornerRadius = 3.5
        dot.layer?.backgroundColor = selected.identity.color.cgColor
        host.addSubview(dot)

        let agentW = min(104, ceil((selected.identity.agent as NSString).size(withAttributes: [.font: NSFont.systemFont(ofSize: 11.5, weight: .semibold)]).width) + 6)
        let aLabel = makeLabel(selected.identity.agent, size: 11.5, weight: .semibold, color: NSColor(white: 1.0, alpha: 0.92))
        aLabel.lineBreakMode = .byTruncatingTail
        aLabel.frame = NSRect(x: bodyLeft + 14, y: footMidY - 8, width: agentW, height: 16)
        host.addSubview(aLabel)

        let actX = bodyLeft + 14 + agentW + 3
        let actW = max(80, bodyLeft + bodyW - 2 - actX)
        let actLabel = makeLabel("· " + selected.action, size: 11.5, weight: .regular, color: NSColor(white: 1.0, alpha: 0.68))
        actLabel.lineBreakMode = .byTruncatingTail
        actLabel.frame = NSRect(x: actX, y: footMidY - 8, width: actW, height: 16)
        host.addSubview(actLabel)
        hoverActionLabel = actLabel
        hoverBoxSize = boxRect.size

        return CGSize(width: innerW, height: totalH)
    }

    // 1. Minimal Passkey / Touch ID Split Island:
    //    ONLY the Touch ID icon on the left of the notch and "Please touch the key" on the right.
    private func renderPasskey(_ banner: PasskeyBanner) {
        let geo = NotchGeometry.detect()
        let (_, _, host) = ensurePanel()
        let size = populatePasskey(in: host, banner: banner, geo: geo, animate: true)
        let rose = NSColor(srgbRed: 1.0, green: 0.27, blue: 0.42, alpha: 1.0)
        present(width: size.width, height: size.height, geometry: geo, allowKey: false,
                glowColor: banner.mark == "dialog" ? Self.dialogAmber : rose)
    }

    static let dialogAmber = NSColor(srgbRed: 1.0, green: 0.72, blue: 0.22, alpha: 1.0)

    @discardableResult
    func populatePasskey(in host: NSView, banner: PasskeyBanner, geo: NotchGeometry, animate: Bool) -> CGSize {
        host.subviews.forEach { $0.removeFromSuperview() }
        let ear: CGFloat = geo.hasNotch ? 12 : 0
        let topH = max(geo.notchHeight, 36) + 4
        let innerW: CGFloat = max(geo.notchWidth + 320, 508)
        let totalW = innerW + ear * 2

        // Left wing: the Touch ID mark, which shows what the sheet is doing, and "Touch ID". For a dialog of
        // macOS's it is a mark of a dialog and whose it is: nothing there is for a finger.
        let leftX = ear + 16
        let forDialog = banner.mark == "dialog"
        var badge: TouchIDBadgeView? = nil
        if forDialog {
            let sign = NSImageView(frame: NSRect(x: leftX, y: round((topH - 20) / 2), width: 22, height: 20))
            sign.image = NSImage(systemSymbolName: "exclamationmark.bubble.fill", accessibilityDescription: "Dialog")
            sign.contentTintColor = Self.dialogAmber
            sign.imageScaling = .scaleProportionallyUpOrDown
            host.addSubview(sign)
        } else {
            let touch = TouchIDBadgeView(size: 22, phase: banner.phase, animated: animate)
            touch.setFrameOrigin(NSPoint(x: leftX, y: round((topH - 22) / 2)))
            host.addSubview(touch)
            badge = touch
        }

        let leftEnd = geo.hasNotch ? (totalW / 2.0 - geo.notchWidth / 2.0 - 8) : (leftX + 120)
        let tidLabel = makeLabel(forDialog ? (banner.label.isEmpty ? "macOS asks" : banner.label) : "Touch ID",
                                 size: 12.5, weight: .semibold, color: NSColor(white: 1.0, alpha: 0.92))
        tidLabel.lineBreakMode = .byTruncatingTail
        tidLabel.frame = NSRect(x: leftX + 28, y: (topH - 16) / 2, width: forDialog ? max(92, leftEnd - leftX - 28) : 92,
                                height: 16)
        host.addSubview(tidLabel)

        // Right wing: what is asked of the user, or what the sheet is doing
        let rightStart = geo.hasNotch ? (totalW / 2.0 + geo.notchWidth / 2.0 + 10) : (leftX + 126)
        let rightW = max(130, totalW - ear - rightStart - 16)
        let promptLabel = makeLabel(banner.prompt, size: 12.5, weight: .semibold, color: .white)
        promptLabel.alignment = .right
        promptLabel.lineBreakMode = .byTruncatingTail
        promptLabel.wantsLayer = true
        promptLabel.frame = NSRect(x: rightStart, y: (topH - 17) / 2, width: rightW, height: 17)
        host.addSubview(promptLabel)
        if animate { (passkeyBadge, passkeyPrompt) = (badge, promptLabel) }

        return CGSize(width: innerW, height: topH)
    }

    // 2. Autonomous Toast Pill (wings-only, zero clicks, auto-collapses after ~2.6s)
    private func renderToast(identity: AgentIdentity, icon: String, text: String) {
        let geo = NotchGeometry.detect()
        let (_, _, host) = ensurePanel()
        let size = populateToast(in: host, identity: identity, icon: icon, text: text, geo: geo)
        present(width: size.width, height: size.height, geometry: geo, allowKey: false, glowColor: identity.color)
    }

    @discardableResult
    func populateToast(in host: NSView, identity: AgentIdentity, icon: String, text: String, geo: NotchGeometry) -> CGSize {
        host.subviews.forEach { $0.removeFromSuperview() }
        let ear: CGFloat = geo.hasNotch ? 12 : 0
        let topH = max(geo.notchHeight, 36) + 4
        let innerW = geo.hasNotch ? max(geo.notchWidth + 360, 546) : 410
        let totalW = innerW + ear * 2

        // Left wing: [Harness Logo] Harness  [● dot] agent
        let logo = HarnessLogoView(harnessId: identity.harnessId, tint: identity.color, size: 18)
        logo.frame = NSRect(x: ear + 14, y: (topH - 18) / 2, width: 18, height: 18)
        host.addSubview(logo)

        let leftEdgeEnd = geo.hasNotch ? (totalW / 2.0 - geo.notchWidth / 2.0 - 10) : (ear + 190)
        let hW = min(94, ceil((identity.harness as NSString).size(withAttributes: [.font: NSFont.systemFont(ofSize: 12, weight: .semibold)]).width) + 8)
        let hLabel = makeLabel(identity.harness, size: 12, weight: .semibold, color: NSColor(white: 1.0, alpha: 0.92))
        hLabel.lineBreakMode = .byTruncatingTail
        hLabel.frame = NSRect(x: ear + 38, y: (topH - 16) / 2, width: hW, height: 16)
        host.addSubview(hLabel)

        let dotX = ear + 38 + hW + 4
        if dotX + 16 < leftEdgeEnd {
            let dot = NSView(frame: NSRect(x: dotX, y: (topH - 6) / 2, width: 6, height: 6))
            dot.wantsLayer = true
            dot.layer?.cornerRadius = 3
            dot.layer?.backgroundColor = identity.color.cgColor
            host.addSubview(dot)

            let aLabel = makeLabel(identity.agent, size: 11.5, weight: .medium, color: NSColor(white: 1.0, alpha: 0.60))
            aLabel.lineBreakMode = .byTruncatingTail
            aLabel.frame = NSRect(x: dotX + 10, y: (topH - 15) / 2, width: max(24, leftEdgeEnd - (dotX + 10)), height: 15)
            host.addSubview(aLabel)
        }

        // Right wing: [icon] action summary
        let rightStart = geo.hasNotch ? (totalW / 2.0 + geo.notchWidth / 2.0 + 10) : (ear + 200)
        let rightAvail = max(140, totalW - ear - rightStart - 16)
        let label = makeLabel(text, size: 12, weight: .semibold, color: .white)
        label.alignment = .right
        label.lineBreakMode = .byTruncatingTail
        let textW = min(rightAvail - 20, ceil((text as NSString).size(withAttributes: [.font: NSFont.systemFont(ofSize: 12, weight: .semibold)]).width) + 8)
        label.frame = NSRect(x: totalW - ear - 16 - textW, y: (topH - 16) / 2, width: textW, height: 16)
        host.addSubview(label)

        let glyph = NSImageView(frame: NSRect(x: totalW - ear - 16 - textW - 19, y: (topH - 15) / 2, width: 15, height: 15))
        if let sym = NSImage(systemSymbolName: icon, accessibilityDescription: "UCU") {
            glyph.image = sym.withSymbolConfiguration(.init(pointSize: 12.5, weight: .semibold))
            glyph.contentTintColor = identity.color
        }
        host.addSubview(glyph)

        return CGSize(width: innerW, height: topH)
    }

    // MARK: Permission list

    /// Show a chat's list of what ucu needs, or bring the one that is up to date. An update for a list that is no
    /// longer up changes nothing and says so. The list stays only while its chat keeps reading it again: a chat that
    /// ended, or stopped reading, leaves no list at the notch.
    @discardableResult
    func setPermissions(_ card: PermissionCard, update: Bool) -> Bool {
        #if UCU_TESTING
        return false
        #else
        if update, permissionCard?.sessionId != card.sessionId { return false }
        permissionCard = card
        permissionTimer?.invalidate()
        // The last one granted while the list was up: say so, then go. Otherwise wait for the chat's next reading.
        let stays = update && card.missing == 0 ? 2.5 : PERMISSIONS_STAY_SECONDS
        permissionTimer = Timer.scheduledTimer(withTimeInterval: stays, repeats: false) { [weak self] _ in
            self?.dismissPermissions()
        }
        if active == nil, passkey == nil, !toastActive { showIdleState() }
        return true
        #endif
    }

    /// Whether the user closed this chat's list themself, which puts off what is still missing.
    func closedPermissions(_ sessionId: String) -> Bool { permissionsClosed.contains(sessionId) }

    @objc private func onPermissionCloseClicked() {
        if let card = permissionCard {
            permissionsClosed = Array((permissionsClosed + [card.sessionId]).suffix(32))
        }
        dismissPermissions()
    }

    private func dismissPermissions() {
        permissionTimer?.invalidate()
        permissionTimer = nil
        guard permissionCard != nil else { return }
        permissionCard = nil
        shownScene = nil
        if active == nil, passkey == nil, !toastActive { showIdleState() }
    }

    @objc private func onPermissionOpenClicked(_ sender: NSButton) {
        guard let card = permissionCard, card.rows.indices.contains(sender.tag),
              let pane = card.rows[sender.tag].pane, pane.hasPrefix("x-apple.systempreferences:"),
              let url = URL(string: pane) else { return }
        NSWorkspace.shared.open(url)
    }

    private func renderPermissions(_ card: PermissionCard) {
        // Every step an agent takes brings the idle state back: the list is drawn again only when it has changed.
        let scene = "permissions:\(card.sessionId):" + card.rows.map { "\($0.key)=\($0.state)" }.joined(separator: ",")
        if shownScene == scene, panel?.isVisible == true { return }
        let geo = NotchGeometry.detect()
        let (_, _, host) = ensurePanel()
        let size = populatePermissions(in: host, card: card, geo: geo)
        present(width: size.width, height: size.height, geometry: geo, allowKey: false, glowColor: card.identity.color)
        shownScene = scene
    }

    @discardableResult
    func populatePermissions(in host: NSView, card: PermissionCard, geo: NotchGeometry) -> CGSize {
        host.subviews.forEach { $0.removeFromSuperview() }
        let ear: CGFloat = geo.hasNotch ? 12 : 0
        let topH = max(geo.notchHeight, 36) + 4
        let rowH: CGFloat = 40, footH: CGFloat = 44
        let innerW = geo.hasNotch ? max(geo.notchWidth + 360, 546) : 410
        let totalW = innerW + ear * 2
        let totalH = topH + rowH * CGFloat(card.rows.count) + footH
        let topBandY = totalH - topH

        let logo = HarnessLogoView(harnessId: card.identity.harnessId, tint: card.identity.color, size: 18)
        logo.frame = NSRect(x: ear + 16, y: topBandY + (topH - 18) / 2, width: 18, height: 18)
        host.addSubview(logo)
        let leftAvail = geo.hasNotch ? max(64, (totalW - geo.notchWidth) / 2 - ear - 44) : 160
        let left = makeLabel("ucu access", size: 12, weight: .semibold, color: NSColor(white: 1.0, alpha: 0.92))
        left.lineBreakMode = .byTruncatingTail
        left.frame = NSRect(x: ear + 40, y: topBandY + (topH - 16) / 2, width: leftAvail, height: 16)
        host.addSubview(left)

        let summary = card.missing == 0 ? "All granted" : "\(card.missing) to grant"
        let tint: NSColor = card.missing == 0 ? .systemGreen : .systemOrange
        let rightStart = geo.hasNotch ? (totalW / 2.0 + geo.notchWidth / 2.0 + 10) : (ear + 200)
        let right = makeLabel(summary, size: 12, weight: .semibold, color: .white)
        right.alignment = .right
        right.frame = NSRect(x: rightStart, y: topBandY + (topH - 16) / 2, width: totalW - ear - 16 - rightStart, height: 16)
        host.addSubview(right)

        let buttonW: CGFloat = 108
        for (index, row) in card.rows.enumerated() {
            let y = topBandY - rowH * CGFloat(index + 1)
            if index > 0 { addDivider(to: host, x: ear + 16, y: y + rowH, width: totalW - ear * 2 - 32) }
            let (symbol, color): (String, NSColor) = row.state == "granted"
                ? ("checkmark.circle.fill", .systemGreen)
                : row.state == "missing" ? ("exclamationmark.circle.fill", .systemOrange)
                : ("questionmark.circle", NSColor(white: 1.0, alpha: 0.45))
            let glyph = NSImageView(frame: NSRect(x: ear + 16, y: y + (rowH - 16) / 2, width: 16, height: 16))
            if let image = NSImage(systemSymbolName: symbol, accessibilityDescription: row.state) {
                glyph.image = image.withSymbolConfiguration(.init(pointSize: 13, weight: .semibold))
                glyph.contentTintColor = color
            }
            host.addSubview(glyph)

            let opens = row.state != "granted" && row.pane != nil
            let textW = totalW - ear * 2 - 40 - 16 - (opens ? buttonW + 10 : 0)
            let name = makeLabel(row.name, size: 12, weight: .semibold,
                                 color: NSColor(white: 1.0, alpha: row.state == "granted" ? 0.72 : 0.95))
            name.lineBreakMode = .byTruncatingTail
            name.frame = NSRect(x: ear + 40, y: y + 20, width: textW, height: 16)
            host.addSubview(name)
            // What is granted says what it is for. What isn't says how the user grants it.
            let said = row.state == "granted" ? "For " + row.purpose : row.grant
            let detail = makeLabel(said, size: 10.5, weight: .regular, color: NSColor(white: 1.0, alpha: 0.52))
            detail.lineBreakMode = .byTruncatingTail
            detail.toolTip = row.state == "granted" ? said : "For \(row.purpose). \(row.grant)"
            detail.frame = NSRect(x: ear + 40, y: y + 5, width: textW, height: 14)
            host.addSubview(detail)

            if opens {
                let open = PillButton(title: "Open Settings", symbol: "gearshape", fill: NSColor(white: 1.0, alpha: 0.14),
                                      hover: NSColor(white: 1.0, alpha: 0.24), text: .white,
                                      target: self, action: #selector(onPermissionOpenClicked(_:)))
                open.tag = index
                open.toolTip = "Opens System Settings where you grant this. ucu grants nothing itself."
                open.layer?.cornerRadius = 11
                open.frame = NSRect(x: totalW - ear - 16 - buttonW, y: y + (rowH - 22) / 2, width: buttonW, height: 22)
                host.addSubview(open)
            }
        }

        addDivider(to: host, x: ear + 16, y: footH, width: totalW - ear * 2 - 32)
        let doneW: CGFloat = 64
        let note = makeLabel(card.footnote, size: 10.5, weight: .regular, color: NSColor(white: 1.0, alpha: 0.52))
        note.toolTip = card.footnote
        note.lineBreakMode = .byTruncatingTail
        note.frame = NSRect(x: ear + 16, y: (footH - 14) / 2, width: totalW - ear * 2 - 32 - doneW - 10, height: 14)
        host.addSubview(note)
        let done = PillButton(title: card.missing == 0 ? "Done" : "Later", fill: .white,
                              hover: NSColor(white: 0.90, alpha: 1.0), text: .black,
                              target: self, action: #selector(onPermissionCloseClicked))
        done.layer?.cornerRadius = 12
        done.frame = NSRect(x: totalW - ear - 16 - doneW, y: (footH - 24) / 2, width: doneW, height: 24)
        host.addSubview(done)
        return CGSize(width: innerW, height: totalH)
    }

    // 2b. Which of several: the accounts a browser has saved for a site, one row each. The user's click on a row is
    //     the answer, and the cross is "none of these".
    static let choiceRows = 6

    private func renderChoice(_ request: InteractiveRequest) {
        let geo = NotchGeometry.detect()
        let (_, _, host) = ensurePanel()
        let size = populateChoice(in: host, request: request, geo: geo)
        present(width: size.width, height: size.height, geometry: geo, allowKey: false,
                glowColor: request.identity.color)
    }

    @discardableResult
    func populateChoice(in host: NSView, request: InteractiveRequest, geo: NotchGeometry) -> CGSize {
        guard case let .choose(title, badge, note, options) = request.kind else { return .zero }
        host.subviews.forEach { $0.removeFromSuperview() }
        let ear: CGFloat = geo.hasNotch ? 12 : 0
        let topH = max(geo.notchHeight, 36) + 4
        let rowH: CGFloat = 40, footH: CGFloat = 40
        let innerW = geo.hasNotch ? max(geo.notchWidth + 300, 486) : 390
        let totalW = innerW + ear * 2
        let totalH = topH + rowH * CGFloat(options.count) + footH
        let topBandY = totalH - topH

        let logo = HarnessLogoView(harnessId: request.identity.harnessId, tint: request.identity.color, size: 18)
        logo.frame = NSRect(x: ear + 16, y: topBandY + (topH - 18) / 2, width: 18, height: 18)
        host.addSubview(logo)
        let leftAvail = geo.hasNotch ? max(64, (totalW - geo.notchWidth) / 2 - ear - 44) : 160
        let left = makeLabel(title, size: 12, weight: .semibold, color: NSColor(white: 1.0, alpha: 0.92))
        left.lineBreakMode = .byTruncatingTail
        left.frame = NSRect(x: ear + 40, y: topBandY + (topH - 16) / 2, width: leftAvail, height: 16)
        host.addSubview(left)
        let rightStart = geo.hasNotch ? (totalW / 2.0 + geo.notchWidth / 2.0 + 10) : (ear + 200)
        let right = makeLabel(badge, size: 12, weight: .medium, color: NSColor(white: 1.0, alpha: 0.72))
        right.alignment = .right
        right.lineBreakMode = .byTruncatingHead
        right.frame = NSRect(x: rightStart, y: topBandY + (topH - 16) / 2, width: totalW - ear - 16 - rightStart, height: 16)
        host.addSubview(right)

        let buttonW: CGFloat = 58
        for (index, option) in options.enumerated() {
            let y = topBandY - rowH * CGFloat(index + 1)
            if index > 0 { addDivider(to: host, x: ear + 16, y: y + rowH, width: totalW - ear * 2 - 32) }
            let glyph = NSImageView(frame: NSRect(x: ear + 16, y: y + (rowH - 16) / 2, width: 16, height: 16))
            if let image = NSImage(systemSymbolName: option.icon, accessibilityDescription: option.detail) {
                glyph.image = image.withSymbolConfiguration(.init(pointSize: 13, weight: .semibold))
                glyph.contentTintColor = NSColor(white: 1.0, alpha: 0.78)
            }
            host.addSubview(glyph)
            let textW = totalW - ear * 2 - 40 - 16 - buttonW - 10
            let name = makeLabel(option.label, size: 12, weight: .semibold, color: NSColor(white: 1.0, alpha: 0.95))
            name.lineBreakMode = .byTruncatingMiddle
            name.toolTip = option.label
            name.frame = NSRect(x: ear + 40, y: y + 20, width: textW, height: 16)
            host.addSubview(name)
            let detail = makeLabel(option.detail, size: 10.5, weight: .regular, color: NSColor(white: 1.0, alpha: 0.52))
            detail.lineBreakMode = .byTruncatingTail
            detail.frame = NSRect(x: ear + 40, y: y + 5, width: textW, height: 14)
            host.addSubview(detail)
            let use = PillButton(title: "Use", fill: .white, hover: NSColor(white: 0.90, alpha: 1.0), text: .black,
                                 target: self, action: #selector(onChoiceClicked(_:)))
            use.tag = index
            use.layer?.cornerRadius = 11
            use.frame = NSRect(x: totalW - ear - 16 - buttonW, y: y + (rowH - 22) / 2, width: buttonW, height: 22)
            host.addSubview(use)
        }

        addDivider(to: host, x: ear + 16, y: footH, width: totalW - ear * 2 - 32)
        let noneW: CGFloat = 24
        let foot = makeLabel(note, size: 10.5, weight: .regular, color: NSColor(white: 1.0, alpha: 0.52))
        foot.lineBreakMode = .byTruncatingTail
        foot.toolTip = note
        foot.frame = NSRect(x: ear + 16, y: (footH - 14) / 2, width: totalW - ear * 2 - 32 - noneW - 10, height: 14)
        host.addSubview(foot)
        let none = PillButton(title: "", symbol: "xmark", fill: NSColor(white: 1.0, alpha: 0.12),
                              hover: NSColor(srgbRed: 0.85, green: 0.22, blue: 0.22, alpha: 0.85),
                              text: NSColor(white: 1.0, alpha: 0.88), target: self, action: #selector(onDenyClicked))
        none.toolTip = "None of these"
        none.layer?.cornerRadius = 12
        none.frame = NSRect(x: totalW - ear - 16 - noneW, y: (footH - 24) / 2, width: noneW, height: 24)
        host.addSubview(none)
        return CGSize(width: innerW, height: totalH)
    }

    @objc private func onChoiceClicked(_ sender: NSButton) {
        chooseOption(sender.tag)
    }

    /// The user's answer to the question that is up: the row they clicked. A click that comes after the question
    /// went, or names no row of it, answers nothing.
    func chooseOption(_ index: Int) {
        guard let active, case let .choose(_, _, _, options) = active.kind, options.indices.contains(index) else { return }
        finishActive(.chose(index: index))
    }

    // 3. Ultra-Minimal Quick Approval Pill (like Touch ID!).
    //    Collapsed: [G] provider logo on left  |  notch  |  [✓ Allow] [✕] on right (Allow is for this once)
    //    Hovered on middle: drops a compact 38pt drawer below with [∞ Always] toggle, [👁 View], and site/harness context.
    private func renderApproval(_ request: InteractiveRequest, expanded: Bool = false) {
        let geo = NotchGeometry.detect()
        let (_, _, host) = ensurePanel()
        guard case let .approve(title, _, _, canShow, canRemember, _, canRememberGlobal, _, requireTouchID, _) = request.kind else { return }
        let provider = request.logoProvider(title: title)
        let size = populateApproval(in: host, request: request, queueExtra: queue.count, geo: geo, expanded: expanded)
        if !expanded && provider != nil && geo.hasNotch {
            let hasExtra = canRememberGlobal || canRemember || canShow
            let approveW: CGFloat = requireTouchID ? 86 : 68
            let rightExtra = approveW + 6 + 24 + (hasExtra ? 27 : 0) + 22
            presentAsymmetric(leftExtra: 54, rightExtra: rightExtra, height: size.height, geometry: geo,
                              glowColor: request.identity.color)
        } else {
            present(width: size.width, height: size.height, geometry: geo, allowKey: false,
                    glowColor: expanded ? nil : request.identity.color)
        }
    }

    private func compactActionTitle(_ raw: String) -> String {
        var s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if s.lowercased().hasPrefix("click ") {
            s = String(s.dropFirst(6)).trimmingCharacters(in: CharacterSet(charactersIn: "\"'“” "))
        }
        return s
    }

    @objc private func onApprovalScopeToggled(_ sender: NSButton) {
        approvalAlwaysOn = (sender.state == .on)
    }

    @objc private func onToggleApprovalMoreClicked() {
        guard let active, case .approve = active.kind else { return }
        approvalExpanded.toggle()
        renderApproval(active, expanded: approvalExpanded)
    }

    @objc private func onExpandCredentialClicked() {
        guard let active, case .credential = active.kind else { return }
        pinCredential()
        credentialExpanded = true
        renderCredential(active, expanded: true)
    }

    @objc private func onQuickAuthClicked(_ sender: QuickAuthPill) {
        if sender.authMethod == "passwords" {
            onPasswordsAutoFillClicked()
            return
        }
        let remember = rememberCheck?.state != .off
        finishActive(.chooseAuth(method: sender.authMethod, provider: sender.authProvider, remember: remember))
    }

    @discardableResult
    func populateApproval(in host: NSView, request: InteractiveRequest, queueExtra: Int,
                          geo: NotchGeometry, expanded: Bool = false) -> CGSize {
        guard case let .approve(title, _, badge, canShow, canRemember, rememberLabel,
                                canRememberGlobal, globalLabel, requireTouchID, icon) = request.kind else {
            return .zero
        }
        host.subviews.forEach { $0.removeFromSuperview() }

        let ear: CGFloat = geo.hasNotch ? 12 : 0
        let topH = max(geo.notchHeight, 36) + 4
        let provider = request.logoProvider(title: title)
        let hasExtraOptions = canRememberGlobal || canRemember || canShow
        let drawerH: CGFloat = expanded && (hasExtraOptions || request.namesSecret) ? 40 : 0
        let totalH = topH + drawerH
        let topBandY = totalH - topH

        let approveW: CGFloat = requireTouchID ? 86 : 68
        let chevronW: CGFloat = hasExtraOptions ? 22 : 0
        let rightWingNeed: CGFloat = approveW + 6 + 24 + (hasExtraOptions ? 5 + chevronW : 0) + 22
        let leftWingW: CGFloat = (provider != nil && !expanded) ? 54 : (provider != nil ? 122 : 168)
        let rightWingW = max(rightWingNeed, expanded ? leftWingW : rightWingNeed)
        if !expanded && provider != nil && geo.hasNotch {
            // Compact hugging wings: [G] hugs left edge tightly (never overlaps menu bar Help), buttons hug right!
            let totalW = ear + leftWingW + geo.notchWidth + rightWingW + ear
            let pLogo = ProviderLogoView(provider: provider!, size: 22)
            pLogo.toolTip = "\(title) · \(badge)"
            pLogo.frame = NSRect(x: ear + 16, y: topBandY + round((topH - 22) / 2), width: 22, height: 22)
            host.addSubview(pLogo)

            let btnH: CGFloat = 24
            let btnY = topBandY + round((topH - btnH) / 2)
            let rightWingStart = ear + leftWingW + geo.notchWidth + 8
            let approveBtn = PillButton(
                title: requireTouchID ? "Touch ID" : "Allow",
                symbol: requireTouchID ? "touchid" : "checkmark",
                fill: .white, hover: NSColor(white: 0.90, alpha: 1.0), text: .black,
                target: self, action: #selector(onApproveClicked)
            )
            approveBtn.toolTip = "Allow (⌃⌥↵)"
            approveBtn.layer?.cornerRadius = 12
            approveBtn.frame = NSRect(x: rightWingStart, y: btnY, width: approveW, height: btnH)
            host.addSubview(approveBtn)

            let denyX = rightWingStart + approveW + 6
            let denyBtn = PillButton(
                title: "", symbol: "xmark",
                fill: NSColor(white: 1.0, alpha: 0.12),
                hover: NSColor(srgbRed: 0.85, green: 0.22, blue: 0.22, alpha: 0.85),
                text: NSColor(white: 1.0, alpha: 0.88),
                target: self, action: #selector(onDenyClicked)
            )
            denyBtn.toolTip = "Deny (⌃⌥⎋)"
            denyBtn.layer?.cornerRadius = 12
            denyBtn.frame = NSRect(x: denyX, y: btnY, width: 24, height: btnH)
            host.addSubview(denyBtn)

            if hasExtraOptions {
                let moreBtn = PillButton(
                    title: "", symbol: "chevron.down",
                    fill: NSColor(white: 1.0, alpha: 0.08), hover: NSColor(white: 1.0, alpha: 0.22),
                    text: NSColor(white: 1.0, alpha: 0.78),
                    target: self, action: #selector(onToggleApprovalMoreClicked)
                )
                moreBtn.toolTip = "More options (Always allow, View tab)"
                moreBtn.layer?.cornerRadius = 11
                moreBtn.frame = NSRect(x: denyX + 24 + 5, y: btnY, width: chevronW, height: btnH)
                host.addSubview(moreBtn)
            }
            return CGSize(width: totalW - ear * 2, height: topH)
        }
        let wingW = max(rightWingNeed, leftWingW)
        let innerW: CGFloat = geo.hasNotch ? max(geo.notchWidth + wingW * 2, 474) : 370
        let totalW = innerW + ear * 2

        // Left wing (left of notch):
        // For Google/Apple/Microsoft/GitHub -> ONLY the clean provider logo (no harness/agent clutter!).
        let leftWingEnd = geo.hasNotch ? (totalW / 2.0 - geo.notchWidth / 2.0 - 8) : (ear + 130)
        if let provider {
            let pLogo = ProviderLogoView(provider: provider, size: 22)
            pLogo.toolTip = "\(title) · \(badge)"
            pLogo.frame = NSRect(x: ear + 18, y: topBandY + round((topH - 22) / 2), width: 22, height: 22)
            host.addSubview(pLogo)
            if queueExtra > 0 {
                let qPill = makeLabel("+\(queueExtra)", size: 10, weight: .semibold, color: NSColor(white: 1.0, alpha: 0.78))
                qPill.alignment = .center
                qPill.wantsLayer = true
                qPill.layer?.backgroundColor = NSColor(white: 1.0, alpha: 0.14).cgColor
                qPill.layer?.cornerRadius = 7
                qPill.frame = NSRect(x: ear + 48, y: topBandY + round((topH - 15) / 2), width: 24, height: 15)
                host.addSubview(qPill)
            }
        } else {
            let glyph = NSImageView(frame: NSRect(x: ear + 14, y: topBandY + round((topH - 16) / 2), width: 16, height: 16))
            if let sym = NSImage(systemSymbolName: icon, accessibilityDescription: title) {
                glyph.image = sym.withSymbolConfiguration(.init(pointSize: 13, weight: .semibold))
                glyph.contentTintColor = request.identity.color
            }
            host.addSubview(glyph)
            let shortTitle = compactActionTitle(title)
            let titleLabel = makeLabel(shortTitle, size: 12, weight: .semibold, color: .white)
            titleLabel.lineBreakMode = .byTruncatingTail
            titleLabel.frame = NSRect(x: ear + 35, y: topBandY + round((topH - 16) / 2),
                                      width: max(60, leftWingEnd - (ear + 35)), height: 16)
            host.addSubview(titleLabel)
        }

        // Right wing (right of notch): FIRST [✓ Allow], NEXT [✕], NEXT small [⌄] toggle for extra options
        let btnH: CGFloat = 24
        let btnY = topBandY + round((topH - btnH) / 2)
        let rightWingStart = geo.hasNotch ? (totalW / 2.0 + geo.notchWidth / 2.0 + 10) : (totalW - ear - 140)

        let approveBtn = PillButton(
            title: requireTouchID ? "Touch ID" : "Allow",
            symbol: requireTouchID ? "touchid" : "checkmark",
            fill: .white,
            hover: NSColor(white: 0.90, alpha: 1.0),
            text: .black,
            target: self,
            action: #selector(onApproveClicked)
        )
        approveBtn.toolTip = "Allow (⌃⌥↵)"
        approveBtn.layer?.cornerRadius = 12
        approveBtn.frame = NSRect(x: rightWingStart, y: btnY, width: approveW, height: btnH)
        host.addSubview(approveBtn)

        let denyX = rightWingStart + approveW + 6
        let denyBtn = PillButton(
            title: "",
            symbol: "xmark",
            fill: NSColor(white: 1.0, alpha: 0.12),
            hover: NSColor(srgbRed: 0.85, green: 0.22, blue: 0.22, alpha: 0.85),
            text: NSColor(white: 1.0, alpha: 0.88),
            target: self,
            action: #selector(onDenyClicked)
        )
        denyBtn.toolTip = "Deny (⌃⌥⎋)"
        denyBtn.layer?.cornerRadius = 12
        denyBtn.frame = NSRect(x: denyX, y: btnY, width: 24, height: btnH)
        host.addSubview(denyBtn)

        if hasExtraOptions {
            let moreBtn = PillButton(
                title: "",
                symbol: expanded ? "chevron.up" : "chevron.down",
                fill: NSColor(white: 1.0, alpha: expanded ? 0.18 : 0.08),
                hover: NSColor(white: 1.0, alpha: 0.22),
                text: NSColor(white: 1.0, alpha: 0.78),
                target: self,
                action: #selector(onToggleApprovalMoreClicked)
            )
            moreBtn.toolTip = expanded ? "Hide options" : "More options (Always allow, View tab)"
            moreBtn.layer?.cornerRadius = 11
            moreBtn.frame = NSRect(x: denyX + 24 + 5, y: btnY, width: chevronW, height: btnH)
            host.addSubview(moreBtn)
        }

        // Expanded hover drawer right below the notch: [Harness Logo] domain   [∞ Always]  [👁 View]
        if drawerH > 0 {
            addDivider(to: host, x: ear + 16, y: drawerH - 1, width: innerW - 32)
            let midY = round((drawerH - 24) / 2)

            let hLogo = HarnessLogoView(harnessId: request.identity.harnessId, tint: request.identity.color, size: 16)
            hLogo.frame = NSRect(x: ear + 18, y: round((drawerH - 16) / 2), width: 16, height: 16)
            host.addSubview(hLogo)

            var rightX = totalW - ear - 14
            if canShow {
                let showW: CGFloat = 68
                rightX -= showW
                let showBtn = PillButton(
                    title: "View",
                    symbol: "eye",
                    fill: NSColor(white: 1.0, alpha: 0.14),
                    hover: NSColor(white: 1.0, alpha: 0.24),
                    text: .white,
                    target: self,
                    action: #selector(onShowClicked)
                )
                showBtn.layer?.cornerRadius = 12
                showBtn.frame = NSRect(x: rightX, y: midY, width: showW, height: 24)
                host.addSubview(showBtn)
                rightX -= 6
            }

            if canRememberGlobal || canRemember {
                let onLbl = canRememberGlobal ? "Always everywhere" : "Always allow"  // a site, an app or a file
                let pillW: CGFloat = canRememberGlobal ? 136 : 114
                rightX -= pillW
                let toggle = ScopeTogglePill(onLabel: onLbl, offLabel: "Allow once", on: approvalAlwaysOn)
                toggle.toolTip = canRememberGlobal ? globalLabel : rememberLabel
                toggle.target = self
                toggle.action = #selector(onApprovalScopeToggled(_:))
                toggle.frame = NSRect(x: rightX, y: midY, width: pillW, height: 24)
                host.addSubview(toggle)
                if canRememberGlobal { globalRememberCheck = toggle } else { rememberCheck = toggle }
                rightX -= 8
            }

            var ctxX = ear + 40
            let ctxEnd = max(ctxX + 60, rightX)
            if let name = request.secretName {
                // The secret's name comes first, in up to three fifths of the line and cut at its end past that,
                // then where it goes.
                let nameLabel = makeLabel(name, size: 11.5, weight: .semibold, color: NSColor(white: 1.0, alpha: 0.92))
                nameLabel.lineBreakMode = .byTruncatingTail
                let nameW = min(ceil(nameLabel.intrinsicContentSize.width) + 4, floor((ctxEnd - ctxX) * 0.6))
                nameLabel.frame = NSRect(x: ctxX, y: round((drawerH - 15) / 2), width: nameW, height: 15)
                host.addSubview(nameLabel)
                let arrow = makeLabel("→", size: 11.5, weight: .medium, color: NSColor(white: 1.0, alpha: 0.5))
                arrow.frame = NSRect(x: ctxX + nameW + 1, y: round((drawerH - 15) / 2), width: 16, height: 15)
                host.addSubview(arrow)
                ctxX += nameW + 19
            }
            let ctxText = badge.isEmpty ? request.identity.harness : badge
            let ctxLabel = makeLabel(ctxText, size: 11.5, weight: .medium, color: NSColor(white: 1.0, alpha: 0.68))
            // A file's path is cut at its start when it is long: its folder and name are what tell it apart.
            ctxLabel.lineBreakMode = request.namesSecret ? .byTruncatingHead : .byTruncatingTail
            ctxLabel.frame = NSRect(x: ctxX, y: round((drawerH - 15) / 2), width: ctxEnd - ctxX, height: 15)
            host.addSubview(ctxLabel)
        }

        return CGSize(width: innerW, height: totalH)
    }

    // 4. Inline Credential / Secret Entry Island:
    //    Collapsed (compact default): [Harness Logo] on left  |  notch  |  [Site Logo] Sign in ⌄ on right
    //    Hover or click -> expands smoothly into the full dark login form (with Apple Passwords AutoFill + Remember).
    private func renderCredential(_ request: InteractiveRequest, expanded: Bool = false) {
        let geo = NotchGeometry.detect()
        let (_, _, host) = ensurePanel()
        let size = populateCredential(in: host, request: request, queueExtra: queue.count, geo: geo, expanded: expanded)
        if !expanded && geo.hasNotch {
            presentAsymmetric(leftExtra: 52, rightExtra: 118, height: size.height, geometry: geo,
                              glowColor: request.identity.color)
        } else {
            present(width: size.width, height: size.height, geometry: geo, allowKey: expanded,
                    glowColor: expanded ? nil : request.identity.color)
        }
    }

    @discardableResult
    func populateCredential(in host: NSView, request: InteractiveRequest, queueExtra: Int,
                            geo: NotchGeometry, expanded: Bool = true) -> CGSize {
        guard case let .credential(kind, title, subtitle, badge, usernameHint, canShow, defaultRemember,
                                   rememberLabel, availableOAuth, hasPasskey, appIcon) = request.kind else {
            return .zero
        }
        host.subviews.forEach { $0.removeFromSuperview() }

        func addLogo(in rect: NSRect) {
            if let appIcon {
                let view = NSImageView(image: appIcon)
                view.imageScaling = .scaleProportionallyUpOrDown
                view.frame = rect.insetBy(dx: -rect.width / 8, dy: -rect.height / 8)
                host.addSubview(view)
            } else {
                let view = SiteLogoView(domain: badge, size: rect.width)
                view.frame = rect
                host.addSubview(view)
            }
        }

        let ear: CGFloat = geo.hasNotch ? 12 : 0
        let topH = max(geo.notchHeight, 36) + 4
        let isLogin = (kind == "login")

        // Compact single-line collapsed login pill until hovered or clicked!
        if !expanded {
            let leftExtra: CGFloat = 52
            let rightExtra: CGFloat = 118
            let innerW: CGFloat = geo.hasNotch ? (leftExtra + geo.notchWidth + rightExtra) : 300
            let totalW = innerW + ear * 2

            let clickCover = NSButton(frame: NSRect(x: ear, y: 0, width: innerW, height: topH))
            clickCover.title = ""
            clickCover.isBordered = false
            clickCover.isTransparent = true
            clickCover.target = self
            clickCover.action = #selector(onExpandCredentialClicked)
            host.addSubview(clickCover)

            let hLogo = HarnessLogoView(harnessId: request.identity.harnessId, tint: request.identity.color, size: 21)
            hLogo.frame = NSRect(x: ear + 15, y: round((topH - 21) / 2), width: 21, height: 21)
            host.addSubview(hLogo)

            let rightStart = geo.hasNotch ? (ear + leftExtra + geo.notchWidth + 8) : (totalW / 2.0)
            addLogo(in: NSRect(x: rightStart, y: round((topH - 19) / 2), width: 19, height: 19))

            let actionWord = isLogin ? "Sign in" : (kind == "otp" ? "Code" : "Secret")
            let lbl = makeLabel(actionWord, size: 12.5, weight: .semibold, color: .white)
            lbl.frame = NSRect(x: rightStart + 25, y: round((topH - 16) / 2), width: 54, height: 16)
            host.addSubview(lbl)

            let chev = NSImageView(frame: NSRect(x: totalW - ear - 22, y: round((topH - 11) / 2), width: 11, height: 11))
            if let sym = NSImage(systemSymbolName: "chevron.down", accessibilityDescription: "Expand") {
                chev.image = sym.withSymbolConfiguration(.init(pointSize: 9.5, weight: .semibold))
                chev.contentTintColor = NSColor(white: 1.0, alpha: 0.55)
            }
            host.addSubview(chev)

            return CGSize(width: innerW, height: topH)
        }

        // Build one-tap sign-in methods row (Google / Apple / Passkey + Apple Passwords AutoFill) —
        // whichever you pick is remembered by default so UCU does it automatically next time!
        var quickOptions: [(method: String, provider: String?, title: String)] = []
        if isLogin {
            for prov in availableOAuth.prefix(2) {
                quickOptions.append(("oauth", prov.lowercased(), prov))
            }
            if hasPasskey {
                quickOptions.append(("passkey", nil, "Passkey"))
            }
            quickOptions.append(("passwords", nil, "Passwords"))
        }

        let expTopH = max(geo.notchHeight, 34)
        let innerW: CGFloat = max(geo.notchWidth + 335, 520)
        let quickRowH: CGFloat = quickOptions.isEmpty ? 0 : 38
        let fieldsH: CGFloat = isLogin ? 80 : 40
        let totalH = expTopH + 56 + quickRowH + fieldsH + 28 + 44 + 8
        let totalW = innerW + ear * 2

        addIdentityWings(to: host, totalW: totalW, topH: expTopH, totalH: totalH, ear: ear, geo: geo,
                         identity: request.identity, queueExtra: queueExtra)
        addDivider(to: host, x: ear + 18, y: totalH - expTopH - 2, width: innerW - 36)

        let headerTopY = totalH - expTopH - 14
        addLogo(in: NSRect(x: ear + 18, y: headerTopY - 33, width: 32, height: 32))

        let textX = ear + 62
        let textW = innerW - 80
        let titleLabel = makeLabel(title, size: 13.5, weight: .semibold, color: .white)
        titleLabel.frame = NSRect(x: textX, y: headerTopY - 18, width: textW, height: 18)
        host.addSubview(titleLabel)

        let subLabel = makeLabel(subtitle, size: 11, weight: .regular, color: NSColor(white: 1.0, alpha: 0.58))
        subLabel.lineBreakMode = .byTruncatingTail
        subLabel.frame = NSRect(x: textX, y: headerTopY - 35, width: textW, height: 15)
        host.addSubview(subLabel)

        var y = headerTopY - 46

        if !quickOptions.isEmpty {
            y -= 28
            let gap: CGFloat = 8
            let totalAvail = innerW - 36
            let pillW = floor((totalAvail - gap * CGFloat(quickOptions.count - 1)) / CGFloat(quickOptions.count))
            for (idx, opt) in quickOptions.enumerated() {
                let btn = QuickAuthPill(method: opt.method, provider: opt.provider, title: opt.title,
                                        target: self, action: #selector(onQuickAuthClicked(_:)))
                btn.frame = NSRect(x: ear + 18 + CGFloat(idx) * (pillW + gap), y: y, width: pillW, height: 28)
                host.addSubview(btn)
            }
            y -= 10
        }
        if isLogin {
            y -= 30
            let uField = makeDarkTextField(placeholder: "Email or username", value: usernameHint)
            uField.contentType = .username
            uField.frame = NSRect(x: ear + 18, y: y, width: innerW - 36, height: 30)
            uField.delegate = self
            host.addSubview(uField)
            usernameField = uField
            y -= 10
        }

        y -= 30
        let placeholder = isLogin ? "Password" : (kind == "otp" ? "One-time code" : "Paste API key or secret")
        let sField = makeDarkSecureField(placeholder: placeholder)
        if isLogin {
            sField.contentType = .password
            if let uField = usernameField {
                uField.nextKeyView = sField
            }
        }
        let paste = PillButton(
            title: "", symbol: "doc.on.clipboard", fill: NSColor(white: 1, alpha: 0.15),
            hover: NSColor(white: 1, alpha: 0.25), text: .white,
            target: self, action: #selector(onPasteSecret(_:))
        )
        paste.toolTip = "Paste and clear clipboard"
        paste.setAccessibilityLabel(paste.toolTip)
        paste.layer?.cornerRadius = 8
        paste.frame = NSRect(x: ear + 18, y: y, width: 36, height: 30)
        host.addSubview(paste)
        let fieldX = paste.frame.maxX + 6
        sField.frame = NSRect(x: fieldX, y: y, width: totalW - ear - 18 - fieldX, height: 30)
        sField.delegate = self
        host.addSubview(sField)
        secretField = sField

        y -= 28
        let check = makeDarkCheckbox(title: rememberLabel, checked: defaultRemember)
        check.frame = NSRect(x: ear + 18, y: y, width: innerW - 36, height: 18)
        host.addSubview(check)
        rememberCheck = check

        // Bottom actions: Cancel / Show tab / Fill & Sign In
        let btnY: CGFloat = 12
        let btnH: CGFloat = 28
        var rightX = totalW - ear - 16

        let submitW: CGFloat = 124
        rightX -= submitW
        let submitBtn = PillButton(
            title: isLogin ? "Fill & Sign In" : "Save & Use",
            symbol: "lock.fill",
            fill: .white,
            hover: NSColor(white: 0.90, alpha: 1.0),
            text: .black,
            target: self,
            action: #selector(onCredentialSubmit)
        )
        submitBtn.frame = NSRect(x: rightX, y: btnY, width: submitW, height: btnH)
        host.addSubview(submitBtn)

        if canShow {
            let showW: CGFloat = 86
            rightX -= showW + 8
            let showBtn = PillButton(
                title: "Show tab",
                symbol: "eye",
                fill: NSColor(white: 1.0, alpha: 0.14),
                hover: NSColor(white: 1.0, alpha: 0.22),
                text: .white,
                target: self,
                action: #selector(onShowClicked)
            )
            showBtn.frame = NSRect(x: rightX, y: btnY, width: showW, height: btnH)
            host.addSubview(showBtn)
        }

        let cancelW: CGFloat = 72
        rightX -= cancelW + 8
        let cancelBtn = PillButton(
            title: "Cancel",
            symbol: nil,
            fill: NSColor(white: 1.0, alpha: 0.12),
            hover: NSColor(srgbRed: 0.85, green: 0.22, blue: 0.22, alpha: 0.85),
            text: NSColor(white: 1.0, alpha: 0.88),
            target: self,
            action: #selector(onDenyClicked)
        )
        cancelBtn.frame = NSRect(x: rightX, y: btnY, width: cancelW, height: btnH)
        host.addSubview(cancelBtn)

        let status = makeLabel("", size: 11.5, weight: .medium, color: .white)
        status.frame = NSRect(x: ear + 18, y: btnY + 6, width: rightX - ear - 26, height: 16)
        host.addSubview(status)
        pasteStatus = status

        return CGSize(width: innerW, height: totalH)
    }

    // Top wings flanking the hardware notch:
    //   Left wing:  [Harness Logo] Harness Name
    //   Right wing: UCU logo (+N queue pill if waiting)
    private func addIdentityWings(to host: NSView, totalW: CGFloat, topH: CGFloat, totalH: CGFloat,
                                  ear: CGFloat, geo: NotchGeometry, identity: AgentIdentity, queueExtra: Int) {
        let topBandY = totalH - topH
        let logo = HarnessLogoView(harnessId: identity.harnessId, tint: identity.color, size: 18)
        logo.frame = NSRect(x: ear + 16, y: topBandY + (topH - 18) / 2, width: 18, height: 18)
        host.addSubview(logo)

        let leftAvail = geo.hasNotch ? max(64, (totalW - geo.notchWidth) / 2 - ear - 44) : 160
        let left = makeLabel(identity.harness, size: 12, weight: .semibold, color: NSColor(white: 1.0, alpha: 0.92))
        left.lineBreakMode = .byTruncatingTail
        left.frame = NSRect(x: ear + 40, y: topBandY + (topH - 16) / 2, width: leftAvail, height: 16)
        host.addSubview(left)

        var rightLimit = totalW - ear - 16

        if queueExtra > 0 {
            let qText = "+\(queueExtra)"
            let qPill = makeLabel(qText, size: 10.5, weight: .semibold, color: .white)
            qPill.alignment = .center
            qPill.wantsLayer = true
            qPill.layer?.backgroundColor = NSColor(white: 1.0, alpha: 0.16).cgColor
            qPill.layer?.cornerRadius = 7
            let qW: CGFloat = 26
            rightLimit -= qW
            qPill.frame = NSRect(x: rightLimit, y: topBandY + (topH - 15) / 2, width: qW, height: 15)
            host.addSubview(qPill)
            rightLimit -= 6
        }

        let brand = UCUWordmark(frame: NSRect(x: rightLimit - 41, y: topBandY + (topH - 16) / 2, width: 41, height: 16))
        brand.setAccessibilityElement(true)
        brand.setAccessibilityRole(.image)
        brand.setAccessibilityLabel("UCU")
        host.addSubview(brand)
    }

    private func addDivider(to host: NSView, x: CGFloat, y: CGFloat, width: CGFloat) {
        let line = NSView(frame: NSRect(x: x, y: y, width: width, height: 1))
        line.wantsLayer = true
        line.layer?.backgroundColor = NSColor(white: 1.0, alpha: 0.08).cgColor
        host.addSubview(line)
    }

    private func makeLabel(_ text: String, size: CGFloat, weight: NSFont.Weight, color: NSColor) -> NSTextField {
        let label = NSTextField(labelWithString: text)
        label.font = .systemFont(ofSize: size, weight: weight)
        label.textColor = color
        label.backgroundColor = .clear
        label.isBezeled = false
        label.isEditable = false
        label.isSelectable = false
        return label
    }

    private func styleDarkInput(_ field: NSTextField, placeholder: String) {
        field.isBordered = false
        field.drawsBackground = false
        field.appearance = NSAppearance(named: .darkAqua)
        field.focusRingType = .exterior
        field.textColor = .white
        field.font = .systemFont(ofSize: 12.5)
        field.wantsLayer = true
        field.layer?.backgroundColor = NSColor(white: 1.0, alpha: 0.11).cgColor
        field.layer?.cornerRadius = 8
        field.layer?.borderWidth = 1
        field.layer?.borderColor = NSColor(white: 1.0, alpha: 0.16).cgColor
        field.placeholderAttributedString = NSAttributedString(
            string: placeholder,
            attributes: [.foregroundColor: NSColor(white: 1.0, alpha: 0.42), .font: NSFont.systemFont(ofSize: 12.5)]
        )
        if let cell = field.cell as? NSTextFieldCell {
            cell.usesSingleLineMode = true
            cell.isScrollable = true
        }
    }

    private func makeDarkTextField(placeholder: String, value: String) -> PaddedTextField {
        let field = PaddedTextField(string: value)
        styleDarkInput(field, placeholder: placeholder)
        return field
    }

    private func makeDarkSecureField(placeholder: String) -> PaddedSecureField {
        let field = PaddedSecureField(string: "")
        styleDarkInput(field, placeholder: placeholder)
        return field
    }

    private func makeDarkCheckbox(title: String, checked: Bool) -> NSButton {
        DarkCheckButton(title: title, checked: checked)
    }

    // MARK: Button & Keyboard Actions

    @objc private func onApproveClicked() {
        guard let active, case let .approve(title, _, _, _, canRemember, _, canRememberGlobal, _, requireTouchID, _) = active.kind else { return }
        let global = canRememberGlobal && approvalAlwaysOn
        let remember = (canRemember || canRememberGlobal) && approvalAlwaysOn
        if !requireTouchID {
            finishActive(.approved(remembered: remember, global: global))
            return
        }
        guard !authenticatingTouchID else { return }
        authenticatingTouchID = true
        renderPasskey(PasskeyBanner(identity: active.identity, prompt: "Please touch the key", detail: title))
        authenticateTouchID(reason: title) { [weak self] ok in
            DispatchQueue.main.async {
                guard let self, self.active?.id == active.id else { return }
                self.authenticatingTouchID = false
                if ok {
                    self.finishActive(.approved(remembered: remember, global: global))
                } else {
                    self.renderApproval(active, expanded: self.approvalExpanded)
                }
            }
        }
    }

    @objc private func onDenyClicked() {
        finishActive(.denied)
    }

    @objc private func onShowClicked() {
        finishActive(.show)
    }

    @objc private func onPasswordsAutoFillClicked() {
        guard let targetField: NSView = secretField ?? usernameField else { return }
        panel?.makeKeyAndOrderFront(nil)
        panel?.makeFirstResponder(targetField)
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { [weak self] in
            guard let self, let field: NSView = self.secretField ?? self.usernameField else { return }
            if let cls = NSClassFromString("NSAutoFillHeuristicController") as? NSObject.Type {
                let sharedSel = NSSelectorFromString("sharedInstance")
                let showSel = NSSelectorFromString("showAutoFillPasswordsForView:")
                if cls.responds(to: sharedSel),
                   let inst = cls.perform(sharedSel)?.takeUnretainedValue() as? NSObject,
                   inst.responds(to: showSel) {
                    _ = inst.perform(showSel, with: field)
                    return
                }
            }
            NSApp.sendAction(NSSelectorFromString("_handleInsertFromPasswordsCommand:"), to: nil, from: field)
        }
    }

    @objc private func onPasteSecret(_ sender: NSButton) {
        guard let panel, sender.window === panel else { return }
        pasteSecret(from: .general)
    }

    private func pasteSecret(from board: NSPasteboard) {
        guard let request = active, isActiveCredential, let panel, let field = secretField,
              field.window === panel, field.isEnabled, field.isEditable else { return }
        autoSubmitWork?.cancel()
        autoSubmitWork = nil
        pinCredential()
        let result = SecretPaste.perform(from: board) { text in
            guard active === request, field === secretField, field.window === panel else { return false }
            pastingSecret = true
            defer { pastingSecret = false }
            let expected: String
            if let editor = field.currentEditor() as? NSTextView {
                let range = editor.selectedRange()
                guard Range(range, in: editor.string) != nil else { return false }
                expected = (editor.string as NSString).replacingCharacters(in: range, with: text)
                editor.insertText(text, replacementRange: range)
            } else {
                expected = text
                field.stringValue = text
            }
            guard active === request, field.stringValue.utf8.elementsEqual(expected.utf8) else { return false }
            lastSecretLen = expected.count
            return true
        }
        guard active === request, field === secretField else { return }
        pasteStatus?.textColor = result == .cleared
            ? NSColor(srgbRed: 0.43, green: 0.88, blue: 0.68, alpha: 1) : .systemOrange
        pasteStatus?.stringValue = result.rawValue
    }

    @objc private func onCredentialSubmit() {
        guard active != nil else { return }
        autoSubmitWork?.cancel()
        autoSubmitWork = nil
        let secret = secretField?.stringValue ?? ""
        let username = usernameField?.stringValue.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !secret.isEmpty || !username.isEmpty else {
            NSSound.beep()
            return
        }
        let remember = rememberCheck?.state == .on
        finishActive(.filled(username: username, secret: secret, remember: remember))
    }

    // Detect Apple Passwords AutoFill populating both username and password at once and auto-save/submit cleanly.
    func controlTextDidChange(_ obj: Notification) {
        guard let field = obj.object as? NSTextField else { return }
        if field === usernameField {
            if field.stringValue.count >= 3 {
                lastUsernameAutoAt = Date()
            }
            return
        }
        if field === secretField {
            pasteStatus?.stringValue = ""
            let newLen = field.stringValue.count
            let jumped = newLen - lastSecretLen
            lastSecretLen = newLen
            guard !pastingSecret else { return }
            let hasUser = (usernameField == nil) || !(usernameField?.stringValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true)
            // Apple Passwords AutoFill inserts the full password in one atomic jump alongside or right after username.
            if jumped >= 6 && hasUser && (usernameField == nil || -lastUsernameAutoAt.timeIntervalSinceNow < 2.0) {
                autoSubmitWork?.cancel()
                let work = DispatchWorkItem { [weak self] in self?.onCredentialSubmit() }
                autoSubmitWork = work
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.35, execute: work)
            }
        }
    }

    func control(_ control: NSControl, textView: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
        if commandSelector == #selector(NSResponder.insertNewline(_:)) {
            if control === usernameField, let secretField {
                panel?.makeFirstResponder(secretField)
            } else {
                onCredentialSubmit()
            }
            return true
        }
        if commandSelector == #selector(NSResponder.cancelOperation(_:)) {
            onDenyClicked()
            return true
        }
        return false
    }

    private func authenticateTouchID(reason: String, completion: @escaping (Bool) -> Void) {
        let context = LAContext()
        var error: NSError?
        let policy: LAPolicy = context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &error)
            ? .deviceOwnerAuthenticationWithBiometrics
            : .deviceOwnerAuthentication
        context.evaluatePolicy(policy, localizedReason: reason) { success, _ in
            completion(success)
        }
    }
}

// MARK: - Unix Domain Socket Daemon

final class IslandDaemon {
    let vault = VaultStore()
    let island = NotchIslandController()
    private var lastActivity = Date()
    private let activityLock = NSLock()
    private var lockFd: Int32 = -1
    private var waitingForUser = 0  // prompts that are waiting for the user's answer
    private var promptsHeld = Date.distantPast  // until when a step with the real pointer keeps new ones back
    private let waitingLock = NSLock()

    private func touch() {
        activityLock.lock()
        lastActivity = Date()
        activityLock.unlock()
    }

    private func idleSeconds() -> TimeInterval {
        activityLock.lock(); defer { activityLock.unlock() }
        return -lastActivity.timeIntervalSinceNow
    }

    func run() -> Never {
        signal(SIGPIPE, SIG_IGN)
        try? FileManager.default.createDirectory(atPath: APP_SUPPORT, withIntermediateDirectories: true)

        // Single-instance lock so concurrent chats never race to bind island.sock.
        lockFd = Darwin.open(LOCK_PATH, O_CREAT | O_RDWR, 0o600)
        guard lockFd >= 0, flock(lockFd, LOCK_EX | LOCK_NB) == 0 else {
            exit(0)  // another daemon is already serving
        }

        _ = unlink(SOCKET_PATH)
        let oldMask = umask(0o177)
        let serverFd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard serverFd >= 0 else { fail("socket() failed") }

        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array(SOCKET_PATH.utf8)
        guard bytes.count < MemoryLayout.size(ofValue: addr.sun_path) else {
            fail("socket path too long: \(SOCKET_PATH)")
        }
        withUnsafeMutableBytes(of: &addr.sun_path) { raw in
            for (i, b) in bytes.enumerated() { raw[i] = b }
            raw[bytes.count] = 0
        }
        let bindLen = socklen_t(MemoryLayout<sa_family_t>.size + MemoryLayout<UInt8>.size + bytes.count + 1)
        let bound = withUnsafePointer(to: &addr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(serverFd, $0, bindLen) }
        }
        umask(oldMask)
        guard bound == 0, listen(serverFd, 32) == 0 else {
            fail("could not listen on \(SOCKET_PATH)")
        }
        _ = chmod(SOCKET_PATH, 0o600)

        var ownStat = stat()
        _ = stat(SOCKET_PATH, &ownStat)
        let ownInode = ownStat.st_ino

        Thread.detachNewThread { [self] in
            while true {
                let client = accept(serverFd, nil, nil)
                if client < 0 { continue }
                Thread.detachNewThread { [self] in self.serve(client) }
            }
        }

        // Auto-exit once idle and no active UCU chat sessions remain; sweep crashed/idle agents every 5s.
        Timer.scheduledTimer(withTimeInterval: 5, repeats: true) { [self] _ in
            island.sweepStaleAgents()
        }
        Timer.scheduledTimer(withTimeInterval: 30, repeats: true) { [self] _ in
            guard !island.isBusy, idleSeconds() > IDLE_EXIT_SECONDS, !Self.hasLiveSessions() else { return }
            var current = stat()
            if stat(SOCKET_PATH, &current) == 0, current.st_ino == ownInode {
                _ = unlink(SOCKET_PATH)
            }
            exit(0)
        }

        #if UCU_TESTING
        RunLoop.main.run()
        #else
        // macOS makes an app that has windows the active one as it starts, when the app in front started it: a chat's
        // server does, while the user is in that chat. Started that way this app took their keyboard 0.2 s later, in
        // 5 of 6 starts, and kept it. So it starts as a process without windows, which isn't activated, and becomes
        // one with windows when it first shows the island. If it is made the active app all the same, the user's app
        // has the front back at once.
        NSApplication.shared.setActivationPolicy(.prohibited)
        island.giveStrayFrontBack()
        NSApplication.shared.run()
        #endif
        exit(0)
    }

    private static func hasLiveSessions() -> Bool {
        guard let names = try? FileManager.default.contentsOfDirectory(atPath: SESSIONS_DIR) else { return false }
        for name in names where name.hasSuffix(".json") {
            let stem = String(name.dropLast(5))
            if let pid = Int32(stem), kill(pid, 0) == 0 { return true }
        }
        return false
    }

    private func serve(_ fd: Int32) {
        defer { close(fd) }
        // Only this user is served. The socket file's mode says the same; this holds where that mode doesn't. It
        // tells users apart and nothing more: every program this user runs is this user, so it is no proof that the
        // caller is ucu's server.
        var uid: uid_t = 0, gid: gid_t = 0
        guard getpeereid(fd, &uid, &gid) == 0, uid == getuid() else { return }
        guard let line = readLine(from: fd),
              let data = line.data(using: .utf8),
              let request = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else {
            return
        }
        touch()
        let reply = handle(request)
        touch()
        writeJSON(reply, to: fd)
    }

    private func readLine(from fd: Int32) -> String? {
        var buffer = Data()
        var chunk = [UInt8](repeating: 0, count: 4096)
        while true {
            let n = read(fd, &chunk, chunk.count)
            if n <= 0 { break }
            buffer.append(chunk, count: n)
            if let nl = buffer.firstIndex(of: 10) {
                return String(data: buffer[..<nl], encoding: .utf8)
            }
            if buffer.count > 2_000_000 { return nil }
        }
        return buffer.isEmpty ? nil : String(data: buffer, encoding: .utf8)
    }

    private func writeJSON(_ dict: [String: Any], to fd: Int32) {
        guard var data = try? JSONSerialization.data(withJSONObject: dict) else { return }
        data.append(10)
        data.withUnsafeBytes { ptr in
            var sent = 0
            while sent < data.count {
                let n = write(fd, ptr.baseAddress!.advanced(by: sent), data.count - sent)
                if n <= 0 { break }
                sent += n
            }
        }
    }

    private func awaitUI(_ timeout: TimeInterval, enqueue: @escaping (@escaping (IslandDecision) -> Void) -> UUID) -> IslandDecision {
        waitingLock.lock()
        while promptsHeld > Date() {
            waitingLock.unlock()
            usleep(20_000)
            waitingLock.lock()
        }
        waitingForUser += 1
        waitingLock.unlock()
        defer { waitingLock.lock(); waitingForUser -= 1; waitingLock.unlock() }
        let sem = DispatchSemaphore(value: 0)
        var result: IslandDecision = .timeout
        var reqId: UUID?
        DispatchQueue.main.async {
            reqId = enqueue { decision in
                result = decision
                sem.signal()
            }
        }
        if sem.wait(timeout: .now() + max(1, min(timeout, 300))) == .timedOut {
            if let id = reqId {
                DispatchQueue.main.async { self.island.cancel(id: id) }
            }
            return .timeout
        }
        return result
    }

    // MARK: Request Router

    private func handle(_ req: [String: Any]) -> [String: Any] {
        guard let op = req["op"] as? String else {
            return ["ok": false, "error": "missing op"]
        }
        let identity = AgentIdentity.from(req)
        let timeout = (req["timeout_seconds"] as? Double) ?? 120.0

        do {
            switch op {
            case "ping":
                let ctx = LAContext()
                var err: NSError?
                let bio = ctx.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &err)
                // A vault that can't be read doesn't stop the daemon: the caller is told, and so is every call
                // that needs the vault.
                var alive: [String: Any] = ["ok": true, "version": VERSION, "biometrics": bio]
                do {
                    alive["has_secrets"] = try vault.hasSecrets()
                } catch {
                    alive["vault_error"] = error.localizedDescription
                }
                return alive

            case "asking":
                // Whether a prompt is waiting for the user. The notch lies over every window, so a click with the
                // real pointer would land on it: the server makes none meanwhile. With `hold` it says how many
                // seconds its step may take, and no chat's prompt opens until it says 0 or they are over.
                waitingLock.lock(); defer { waitingLock.unlock() }
                if waitingForUser == 0, let hold = req["hold"] as? Double {
                    promptsHeld = Date() + max(0, min(hold, 30))
                }
                return ["ok": true, "asking": waitingForUser > 0]

            case "passkey":
                let active = (req["active"] as? Bool) ?? true
                let prompt = req["prompt"] as? String
                let detail = req["detail"] as? String
                let phase = TouchPhase(rawValue: req["state"] as? String ?? "") ?? .ready
                let mark = req["mark"] as? String ?? "touch", label = req["label"] as? String ?? ""
                DispatchQueue.main.async {
                    self.island.setPasskey(active: active, identity: identity, prompt: prompt,
                                           detail: detail, timeout: timeout, phase: phase, mark: mark, label: label)
                }
                return ["ok": true, "active": active]

            case "toast":
                let text = req["text"] as? String ?? ""
                let icon = req["icon"] as? String ?? "key.fill"
                let duration = (req["duration"] as? Double) ?? 2.6
                DispatchQueue.main.async {
                    self.island.showToast(identity: identity, icon: icon, text: text, duration: duration)
                }
                return ["ok": true]

            case "permissions":
                let card = PermissionCard(
                    sessionId: req["session_id"] as? String ?? "default", identity: identity,
                    host: req["host"] as? String ?? "",
                    rows: (req["rows"] as? [[String: Any]] ?? []).map(PermissionRow.init))
                let update = (req["update"] as? Bool) ?? false
                var showing = false, closed = false
                DispatchQueue.main.sync {
                    showing = self.island.setPermissions(card, update: update)
                    closed = self.island.closedPermissions(card.sessionId)
                }
                return ["ok": true, "showing": showing, "closed": closed]

            case "agent_state":
                let sessionId = req["session_id"] as? String ?? (req["who"] as? String ?? "default")
                let pid = (req["pid"] as? Int).map(pid_t.init)
                let isActive = (req["active"] as? Bool) ?? true
                let app = req["app"] as? String
                let windowTitle = req["window_title"] as? String
                let wid = (req["window_id"] as? Int).map(CGWindowID.init)
                var page = PageHint(pictured: req["picture"] as? Bool, note: req["note"] as? String)
                if let at = req["window_place"] as? [NSNumber], at.count == 2 {
                    page.place = CGPoint(x: at[0].doubleValue, y: at[1].doubleValue)
                }
                let action = req["action"] as? String
                var norm: CGPoint? = nil
                if let pair = req["cursor_norm"] as? [Double], pair.count == 2 {
                    norm = CGPoint(x: pair[0], y: pair[1])
                }
                DispatchQueue.main.async {
                    self.island.updateAgent(
                        sessionId: sessionId, pid: pid, identity: identity, active: isActive,
                        app: app, windowTitle: windowTitle, cgWindowId: wid, action: action, cursorNorm: norm,
                        page: page
                    )
                }
                return ["ok": true]

            case "approve":
                let title = req["title"] as? String ?? "Agent asks to proceed"
                let detail = req["detail"] as? String ?? ""
                let badge = req["badge"] as? String ?? (req["domain"] as? String ?? (req["app"] as? String ?? "UCU"))
                let canShow = (req["can_show"] as? Bool) ?? false
                let touchID = (req["touch_id"] as? Bool) ?? false
                let icon = req["icon"] as? String ?? "hand.raised.fill"
                // What is remembered is kept under two kinds of name. One a caller asks for is the caller's own
                // ("ask:..."), and never one the vault or sign-in reads. A lasting approval of a sign-in is offered
                // only by a prompt whose own title asks for that sign-in, under a name made here from that title, so
                // that what the user reads is what they allow.
                let domain = normalizeHost(req["domain"] as? String)
                let provider = oauthProvider(inTitle: title)
                let signIn = provider.map { ["google": "Google", "apple": "Apple", "github": "GitHub",
                                             "microsoft": "Microsoft"][$0] ?? $0 }.map { "Continue with \($0)" }
                let askedSite = (req["remember_key"] as? String).flatMap { $0.isEmpty ? nil : "ask:" + $0 }
                let askedGlobal = (req["global_key"] as? String).flatMap { $0.isEmpty ? nil : "ask:" + $0 }
                var rememberKey = askedSite, globalKey = askedGlobal
                var rememberLabel = req["remember_label"] as? String ?? "Always allow on \(badge)"
                var globalLabel = req["global_label"] as? String ?? "Always allow everywhere"
                if let provider, let signIn {
                    globalKey = "oauth:\(provider)"
                    globalLabel = "Always allow \(signIn), on every site"
                    if let domain {
                        rememberKey = "oauth:\(provider):\(domain)"
                        rememberLabel = "Always allow \(signIn) on \(domain)"
                    }
                }
                if let globalKey, vault.isRemembered(globalKey) {
                    DispatchQueue.main.async {
                        self.island.showToast(identity: identity, icon: "checkmark.circle.fill",
                                              text: title, duration: 2.2)
                    }
                    return ["ok": true, "decision": "approved", "remembered": true, "scope": "everywhere"]
                }
                if let rememberKey, vault.isRemembered(rememberKey) {
                    DispatchQueue.main.async {
                        self.island.showToast(identity: identity, icon: "checkmark.circle.fill",
                                              text: title, duration: 2.2)
                    }
                    return ["ok": true, "decision": "approved", "remembered": true, "scope": "site"]
                }
                let decision = awaitUI(timeout) { done in
                    let item = InteractiveRequest(
                        identity: identity,
                        kind: .approve(
                            title: title,
                            detail: detail,
                            badge: badge,
                            canShow: canShow,
                            canRemember: rememberKey != nil,
                            rememberLabel: rememberLabel,
                            canRememberGlobal: globalKey != nil,
                            globalLabel: globalLabel,
                            requireTouchID: touchID,
                            icon: icon
                        ),
                        completion: done
                    )
                    self.island.enqueue(item)
                    return item.id
                }
                switch decision {
                case .approved(let remembered, let global):
                    if global, let globalKey {
                        vault.rememberApproval(globalKey, persist: true)
                    } else if remembered, let rememberKey {
                        vault.rememberApproval(rememberKey, persist: true)
                    }
                    // A site's way to sign in is learned from an approval the user made lasting (e.g. github.com ->
                    // oauth:google), not from one Allow: from then on it is used there without asking.
                    if remembered, let provider, let domain {
                        vault.setAuthPref(domain: domain, method: "oauth", provider: provider,
                                          account: req["account"] as? String)
                    }
                    return ["ok": true, "decision": "approved", "remembered": remembered,
                            "scope": global ? "everywhere" : (remembered ? "site" : "once")]
                case .denied:
                    return ["ok": true, "decision": "denied"]
                case .show:
                    return ["ok": true, "decision": "show"]
                case .timeout, .filled, .chooseAuth, .chose:
                    return ["ok": true, "decision": "timeout"]
                }

            case "choose":
                // Which of several, asked of the user: the reply holds the row they clicked and nothing else.
                let options = (req["options"] as? [[String: Any]] ?? []).map(ChoiceOption.init)
                guard (2...NotchIslandController.choiceRows).contains(options.count),
                      !options.contains(where: { $0.label.isEmpty }) else {
                    return ["ok": false, "error": "choose takes 2 to \(NotchIslandController.choiceRows) options, each with a label"]
                }
                let title = req["title"] as? String ?? "Which one?"
                let badge = req["badge"] as? String ?? (req["domain"] as? String ?? "")
                let note = req["note"] as? String ?? ""
                let decision = awaitUI(timeout) { done in
                    let item = InteractiveRequest(
                        identity: identity,
                        kind: .choose(title: title, badge: badge, note: note, options: options),
                        completion: done)
                    self.island.enqueue(item)
                    return item.id
                }
                switch decision {
                case .chose(let index):
                    return ["ok": true, "decision": "chosen", "index": index]
                case .denied:
                    return ["ok": true, "decision": "denied"]
                default:
                    return ["ok": true, "decision": "timeout"]
                }

            case "auth_plan":
                // Decide automatically how to sign into `domain` based on per-site memory, saved vault logins,
                // on-screen saved sessions, global OAuth rules, and optional requested `account`.
                guard let domain = normalizeHost(req["domain"] as? String) else {
                    return ["ok": true, "action": "ask"]
                }
                let domain_norm = domain
                let contextDomain = normalizeHost(req["context_domain"] as? String)
                let account = (req["account"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                let availOAuth = (req["oauth"] as? [String]) ?? []
                let hasPasskey = (req["passkey"] as? Bool) ?? false
                let quickLogins = (req["quick_login"] as? [String]) ?? []
                let hasPasswordField = (req["password"] as? Bool) ?? false

                func matchOAuth(_ wanted: String) -> String? {
                    availOAuth.first { $0.lowercased() == wanted.lowercased() }
                }

                // 1) Remembered per-site preference (e.g. github.com -> always Sign in with Google, or Passkey)
                if let pref = vault.authPref(for: domain_norm) {
                    let learnedAcct = vault.bestAccount(domain: domain_norm, contextDomain: contextDomain,
                                                        provider: pref.provider, hint: account ?? pref.account)?.email
                    let chosenAccount = (account?.isEmpty == false ? account : (pref.account ?? learnedAcct))
                    if pref.method == "oauth", let prov = pref.provider, let liveProv = matchOAuth(prov) {
                        var out: [String: Any] = ["ok": true, "action": "oauth", "provider": liveProv,
                                                  "auto": true, "source": "site_pref"]
                        if let chosenAccount { out["account"] = chosenAccount }
                        return out
                    }
                    if pref.method == "passkey", hasPasskey {
                        return ["ok": true, "action": "passkey", "auto": true, "source": "site_pref"]
                    }
                    // The account the browser has saved itself, which the user signed in with here before: a
                    // caller that can look for it in the browser's own list says so, and asks again without
                    // when it isn't there.
                    if pref.method == "saved_account", (req["saved_accounts"] as? Bool) ?? false,
                       account?.isEmpty != false, let saved = pref.account, !saved.isEmpty {
                        var out: [String: Any] = ["ok": true, "action": "saved_account", "account": saved,
                                                  "auto": true, "source": "site_pref"]
                        if let kind = pref.kind { out["kind"] = kind }
                        return out
                    }
                    if pref.method == "password",
                       let entry = try vault.find(id: nil, domain: domain_norm, app: nil, kind: "login", account: chosenAccount) {
                        return ["ok": true, "action": "password", "entry": entry.metadata(), "auto": true, "source": "site_pref"]
                    }
                }

                // 2) Saved login in UCU Vault matching domain (and optional account)
                if let entry = try vault.find(id: nil, domain: domain_norm, app: nil, kind: "login", account: account) {
                    return ["ok": true, "action": "password", "entry": entry.metadata(), "auto": true, "source": "vault"]
                }

                // 3) On-screen remembered browser account ("Continue as Fernanda", matching requested account if any)
                if !quickLogins.isEmpty {
                    let picked: String = {
                        if let account, !account.isEmpty,
                           let match = quickLogins.first(where: { $0.localizedCaseInsensitiveContains(account) }) {
                            return match
                        }
                        return quickLogins[0]
                    }()
                    return ["ok": true, "action": "quick_login", "label": picked, "auto": true, "source": "page_session"]
                }

                // 4) Passkey available on the page -> auto-trigger immediately so the user only taps Touch ID!
                if hasPasskey {
                    return ["ok": true, "action": "passkey", "auto": true, "source": "passkey_auto"]
                }

                // 5) Globally approved OAuth provider (e.g. user enabled "Always allow everywhere" for Google)
                for prov in availOAuth {
                    if vault.isRemembered("oauth:\(prov.lowercased())") {
                        let chosen = vault.bestAccount(domain: domain_norm, contextDomain: contextDomain,
                                                       provider: prov, hint: account)?.email ?? account
                        var out: [String: Any] = ["ok": true, "action": "oauth", "provider": prov,
                                                  "auto": true, "source": "global_oauth"]
                        if let chosen, !chosen.isEmpty { out["account"] = chosen }
                        return out
                    }
                }

                // 5) 2-step identity page (e.g. accounts.google.com email step before Passkey/Touch ID)
                if !hasPasswordField,
                   let acct = vault.bestAccount(domain: domain_norm, contextDomain: contextDomain,
                                                provider: nil, hint: account, requireMatch: true) {
                    return ["ok": true, "action": "account", "email": acct.email, "label": acct.label,
                            "auto": true, "source": "learned_account"]
                }

                return ["ok": true, "action": "ask"]

            case "set_auth_pref":
                guard let domain = normalizeHost(req["domain"] as? String),
                      let method = req["method"] as? String, !method.isEmpty else {
                    return ["ok": false, "error": "missing domain or method"]
                }
                let kept = vault.setAuthPref(domain: domain, method: method, provider: req["provider"] as? String,
                                             account: req["account"] as? String, kind: req["kind"] as? String,
                                             onlyIf: req["only_if"] as? String)
                return ["ok": true, "kept": kept]

            case "vault_list":
                let items = try vault.list(
                    domain: req["domain"] as? String,
                    app: req["app"] as? String,
                    kind: req["kind"] as? String
                )
                return ["ok": true, "items": items, "has_secrets": try vault.hasSecrets()]

            case "vault_store":
                guard let secret = req["secret"] as? String, !secret.isEmpty else {
                    return ["ok": false, "error": "empty secret"]
                }
                let kind = req["kind"] as? String ?? "api_key"
                let label = req["label"] as? String ?? (req["id"] as? String ?? kind)
                let domains = (req["domains"] as? [String]) ?? ((req["domain"] as? String).map { [$0] } ?? [])
                // Persist in the Keychain-backed encrypted vault by default unless caller explicitly passes remember=false.
                let ephemeral = !((req["remember"] as? Bool) ?? true)
                let entry = try vault.store(
                    id: req["id"] as? String,
                    kind: kind,
                    label: label,
                    domains: domains,
                    app: req["app"] as? String,
                    username: req["username"] as? String,
                    secret: secret,
                    autoApprove: (req["auto_approve"] as? Bool) ?? true,
                    ephemeral: ephemeral,
                    replacing: (req["replace"] as? Bool) == true ? .sameThing : .nothing,
                    allowedDestinations: (req["allowed_destinations"] as? [String]) ?? []
                )
                if (req["toast"] as? Bool) ?? true {
                    let msg = kind == "login" ? "Saved \(entry.label)" : "Captured \(entry.id)"
                    DispatchQueue.main.async {
                        self.island.showToast(identity: identity, icon: "key.fill", text: msg)
                    }
                }
                return ["ok": true, "entry": entry.metadata()]

            case "vault_request":
                _ = try vault.hasSecrets()  // a vault that can't be read couldn't keep what the user would type
                let kind = req["kind"] as? String ?? "login"
                let domain = normalizeHost(req["domain"] as? String)
                // The form names one place, and what is typed is saved for that one: an app that comes with a site
                // isn't on it, so it counts for nothing.
                let app = domain == nil ? req["app"] as? String : nil
                let targetName = domain ?? app ?? (req["label"] as? String ?? "secret")
                let label = req["label"] as? String ?? targetName
                let title = req["title"] as? String ?? (kind == "login" ? "Sign in to \(targetName)" : "Enter \(label)")
                // The label of a key is the agent's wording, so the form says under it where the key can go.
                let place = kind == "login" ? nil : domain ?? app
                let subtitle = place.map { "For \($0) · stored in UCU Vault, hidden from agent" }
                    ?? "Stored encrypted in UCU Vault · hidden from agent"
                let defaultRemember = (req["remember"] as? Bool) ?? (kind != "otp")
                let rememberLabel = "Remember for \(targetName)"
                let availOAuth = (req["available_oauth"] as? [String]) ?? []
                let hasPasskey = (req["has_passkey"] as? Bool) ?? false
                let decision = awaitUI(timeout) { done in
                    let item = InteractiveRequest(
                        identity: identity,
                        kind: .credential(
                            kind: kind,
                            title: title,
                            subtitle: subtitle,
                            badge: targetName,
                            usernameHint: req["username_hint"] as? String ?? "",
                            canShow: (req["can_show"] as? Bool) ?? false,
                            defaultRemember: defaultRemember,
                            rememberLabel: rememberLabel,
                            availableOAuth: availOAuth,
                            hasPasskey: hasPasskey,
                            appIcon: domain == nil ? SiteLogoView.appIcon(named: app) : nil
                        ),
                        completion: done
                    )
                    self.island.enqueue(item)
                    return item.id
                }
                switch decision {
                case .chooseAuth(let method, let provider, let remember):
                    if remember, let domain {
                        vault.setAuthPref(domain: domain, method: method, provider: provider,
                                          account: req["account"] as? String)
                    }
                    var out: [String: Any] = [
                        "ok": true,
                        "decision": "choose_auth",
                        "method": method,
                        "remembered": remember,
                    ]
                    if let provider { out["provider"] = provider }
                    return out
                case .filled(let username, let secret, let remember):
                    let entry = try vault.store(
                        id: req["id"] as? String ?? slugify(label),
                        kind: kind == "otp" ? "secret" : kind,
                        label: label,
                        domains: domain.map { [$0] } ?? [],
                        app: app,
                        username: username.isEmpty ? nil : username,
                        secret: secret,
                        autoApprove: true,
                        ephemeral: !remember || kind == "otp",
                        // A key nobody gave a name could be any other one.
                        replacing: ["login", "otp"].contains(kind) || (req["named"] as? Bool) != false ? .sameThing : .nothing
                    )
                if remember, kind == "login", let domain {
                    vault.setAuthPref(domain: domain, method: "password", provider: nil,
                                      account: username.isEmpty ? nil : username)
                    if !username.isEmpty && username.contains("@") {
                        let prov = domain.contains("google") ? "google" : (domain.contains("apple") ? "apple" : "email")
                        _ = vault.saveAccount(email: username, provider: prov, domains: [domain])
                    }
                }
                    var out: [String: Any] = [
                        "ok": true,
                        "decision": "filled",
                        "entry": entry.metadata(),
                        "remembered": !entry.ephemeral,
                        "secret": secret,
                    ]
                    if !username.isEmpty { out["username"] = username }
                    return out
                case .show:
                    return ["ok": true, "decision": "show"]
                case .denied:
                    return ["ok": true, "decision": "denied"]
                case .timeout, .approved, .chose:
                    return ["ok": true, "decision": "timeout"]
                }

            case "account_list":
                return ["ok": true, "accounts": vault.listAccounts()]

            case "account_save":
                guard let email = req["email"] as? String, !email.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                    return ["ok": false, "error": "missing email"]
                }
                let saved = vault.saveAccount(
                    email: email,
                    provider: req["provider"] as? String ?? "google",
                    label: req["label"] as? String ?? "",
                    purpose: req["purpose"] as? String ?? "",
                    domains: (req["domains"] as? [String]) ?? [],
                    isDefault: (req["is_default"] as? Bool) ?? false
                )
                return ["ok": true, "account": saved.toDict()]

            case "vault_resolve":
                let entryId = req["id"] as? String
                // A file is named by its whole path, as the file it leads to. Where one is the destination it is the
                // only one: a site or an app named with it says nothing about where the secret goes.
                var targetFile = (req["target_file"] as? String).flatMap { $0.isEmpty ? nil : $0 }
                if let path = targetFile {
                    guard path.hasPrefix("/") else {
                        return ["ok": false, "error": "target_file must be a whole path, starting with /."]
                    }
                    targetFile = ((path as NSString).standardizingPath as NSString).resolvingSymlinksInPath
                }
                let targetDomain = targetFile == nil ? normalizeHost(req["target_domain"] as? String) : nil
                let contextDomain = normalizeHost(req["context_domain"] as? String)
                let targetApp = targetFile == nil ? req["target_app"] as? String : nil
                let kind = req["kind"] as? String
                let account = req["account"] as? String
                let hasPasswordField = (req["has_password"] as? Bool) ?? false
                guard let entry = try vault.find(id: entryId, domain: targetDomain, app: targetApp, kind: kind, account: account) else {
                    // For 2-step / Passkey identity pages (like accounts.google.com without a password field yet),
                    // resolve an explicitly matched learned account email so the agent doesn't prompt unnecessarily.
                    if (kind == nil || kind == "login"), targetDomain != nil, !hasPasswordField,
                       let acct = vault.bestAccount(domain: targetDomain, contextDomain: contextDomain,
                                                    provider: req["provider"] as? String, hint: account,
                                                    requireMatch: true) {
                        vault.recordAccountUse(email: acct.email, domain: targetDomain, contextDomain: contextDomain)
                        DispatchQueue.main.async {
                            self.island.showToast(identity: identity, icon: "person.fill",
                                                  text: "Using \(acct.email)")
                        }
                        return [
                            "ok": true,
                            "found": true,
                            "decision": "approved",
                            "kind": "account",
                            "username": acct.email,
                            "secret": "",
                            "entry": ["id": acct.id, "kind": "account", "label": acct.label, "username": acct.email],
                        ]
                    }
                    return ["ok": true, "found": false]
                }

                // Anti-phishing boundary: logins can NEVER be released to a different domain.
                if entry.kind == "login" {
                    if let targetDomain {
                        guard entry.domains.contains(where: { hostMatches(targetDomain, allowed: $0) }) else {
                            return [
                                "ok": false,
                                "error": "Domain mismatch: login \(entry.id) belongs to \(entry.domains.joined(separator: ", ")), not \(targetDomain).",
                            ]
                        }
                    } else if let targetApp, let entryApp = entry.app, !entryApp.isEmpty {
                        guard targetApp.lowercased() == entryApp.lowercased() else {
                            return ["ok": false, "error": "App mismatch: login \(entry.id) belongs to \(entryApp), not \(targetApp)."]
                        }
                    } else if !entry.domains.isEmpty {
                        return ["ok": false, "error": "Login \(entry.id) is bound to \(entry.domains.joined(separator: ", "))."]
                    }
                }

                let destinationKey = targetDomain.map { "domain:\($0)" }
                    ?? targetFile.map { "file:\($0)" }
                    ?? targetApp.map { "app:\($0.lowercased())" }
                    ?? "unknown"
                // The prompt names a file by its folder and name, and shows its whole path under it.
                let destinationLabel = targetDomain
                    ?? targetFile.map { ($0 as NSString).abbreviatingWithTildeInPath }
                    ?? targetApp
                    ?? "destination"
                let destinationName = targetFile.map { ($0 as NSString).pathComponents.suffix(2).joined(separator: "/") }
                    ?? destinationLabel

                let domainAlreadyBound = targetDomain.map { host in
                    entry.domains.contains { hostMatches(host, allowed: $0) }
                } ?? false
                let appAlreadyBound = targetApp.map { app in
                    entry.app?.lowercased() == app.lowercased()
                } ?? false
                let destinationRemembered = entry.allowedDestinations.contains(destinationKey)

                let forceConfirm = (req["confirm"] as? Bool) ?? false
                // Released without asking: a login on the site or app it was saved for, and any other secret where
                // it is bound or where the user answered "always". Whoever sends this request names the destination,
                // so a file, which a secret is never bound to, is asked about like any new destination.
                let autonomous = !forceConfirm && entry.autoApprove && (
                    (entry.kind == "login" && (domainAlreadyBound || appAlreadyBound))
                    || (entry.kind != "login" && (domainAlreadyBound || appAlreadyBound || destinationRemembered))
                )

                if !autonomous {
                    let actionTitle = entry.kind == "login" && targetFile == nil
                        ? "Fill \(entry.label) login"
                        : "Paste \(entry.label) → \(destinationName)"
                    let actionDetail = req["reason"] as? String
                        ?? (targetFile ?? (targetDomain ?? (targetApp ?? "")))
                    let decision = awaitUI(timeout) { done in
                        let item = InteractiveRequest(
                            identity: identity,
                            kind: .approve(
                                title: actionTitle,
                                detail: actionDetail,
                                badge: destinationLabel,
                                canShow: (req["can_show"] as? Bool) ?? false,
                                canRemember: entry.kind != "login" && entry.autoApprove,  // others are asked each time
                                rememberLabel: "Always allow for \(destinationLabel)",
                                canRememberGlobal: false,
                                globalLabel: "",
                                requireTouchID: (req["touch_id"] as? Bool) ?? false,
                                icon: "key.fill"
                            ),
                            secretName: entry.label.isEmpty ? entry.id : entry.label,
                            completion: done
                        )
                        self.island.enqueue(item)
                        return item.id
                    }
                    switch decision {
                    case .approved(let remembered, _):
                        vault.recordUse(id: entry.id, addDestination: remembered ? destinationKey : nil)
                    case .show:
                        return ["ok": true, "found": true, "decision": "show", "entry": entry.metadata()]
                    case .denied:
                        return ["ok": true, "found": true, "decision": "denied", "entry": entry.metadata()]
                    case .timeout, .filled, .chooseAuth, .chose:
                        return ["ok": true, "found": true, "decision": "timeout", "entry": entry.metadata()]
                    }
                } else {
                    vault.recordUse(id: entry.id)
                    let toastMsg = entry.kind == "login"
                        ? "Filled \(destinationLabel)"
                        : "Pasted \(entry.id) → \(destinationName)"
                    DispatchQueue.main.async {
                        self.island.showToast(identity: identity, icon: "key.fill", text: toastMsg)
                    }
                }

                var out: [String: Any] = [
                    "ok": true,
                    "found": true,
                    "decision": "approved",
                    "entry": entry.metadata(),
                    "secret": entry.secret,
                ]
                if let username = entry.username { out["username"] = username }
                return out

            case "vault_delete":
                guard let id = req["id"] as? String, !id.isEmpty else {
                    return ["ok": false, "error": "missing id"]
                }
                guard let entry = try vault.find(id: id, domain: nil, app: nil, kind: nil) else {
                    return ["ok": true, "deleted": false, "decision": "not_found"]
                }
                if (req["confirm"] as? Bool) ?? true {
                    let decision = awaitUI(timeout) { done in
                        let item = InteractiveRequest(
                            identity: identity,
                            kind: .approve(
                                title: "Delete a secret",
                                detail: "This removes the saved secret from UCU Vault.",
                                badge: "removed from the vault",
                                canShow: false,
                                canRemember: false,
                                rememberLabel: "",
                                canRememberGlobal: false,
                                globalLabel: "",
                                requireTouchID: false,
                                icon: "trash.fill"
                            ),
                            secretName: slugify(entry.label) == entry.id ? entry.label : "\(entry.label) (\(entry.id))",
                            completion: done
                        )
                        self.island.enqueue(item)
                        return item.id
                    }
                    guard case .approved = decision else {
                        return ["ok": true, "deleted": false, "decision": "denied"]
                    }
                }
                let removed = try vault.delete(id: entry.id)
                return ["ok": true, "deleted": removed]

            case "redact":
                let text = req["text"] as? String ?? ""
                return ["ok": true, "text": vault.redact(text)]

            default:
                return ["ok": false, "error": "unknown op: \(op)"]
            }
        } catch {
            return ["ok": false, "error": error.localizedDescription]
        }
    }
}

// MARK: - Direct CLI Helpers (for `./ucu vault` and `./ucu island demo`)

func cliVault(_ args: [String]) -> Never {
    let store = VaultStore()
    guard let sub = args.first else {
        fail("usage: ucu-island vault list | add <id> [--kind ...] [--label ...] [--domain ...] [--app ...] [--username ...] | remove <id>")
    }
    do {
        switch sub {
        case "list":
            let items = try store.list()
            let data = try JSONSerialization.data(withJSONObject: items, options: [.prettyPrinted, .sortedKeys])
            print(String(data: data, encoding: .utf8) ?? "[]")
            exit(0)
        case "add":
            guard args.count >= 2 else { fail("usage: ucu-island vault add <id> [options] (reads secret from stdin)") }
            let id = args[1]
            var kind = "login", label = id, domains: [String] = [], app: String? = nil, username: String? = nil
            var autoApprove = true
            var i = 2
            while i < args.count {
                let flag = args[i]
                func nextVal() -> String {
                    i += 1
                    guard i < args.count else { fail("missing value for \(flag)") }
                    return args[i]
                }
                switch flag {
                case "--kind": kind = nextVal()
                case "--label": label = nextVal()
                case "--domain": domains.append(nextVal())
                case "--app": app = nextVal()
                case "--username": username = nextVal()
                case "--ask": autoApprove = false
                default: fail("unknown option \(flag)")
                }
                i += 1
            }
            let raw = FileHandle.standardInput.readDataToEndOfFile()
            let secret = (String(data: raw, encoding: .utf8) ?? "").trimmingCharacters(in: .newlines)
            guard !secret.isEmpty else { fail("no secret provided on stdin") }
            let entry = try store.store(
                id: id, kind: kind, label: label, domains: domains, app: app,
                username: username, secret: secret, autoApprove: autoApprove, ephemeral: false, replacing: .any
            )
            let data = try JSONSerialization.data(withJSONObject: entry.metadata(), options: [.sortedKeys])
            print(String(data: data, encoding: .utf8) ?? "{}")
            exit(0)
        case "remove":
            guard args.count >= 2 else { fail("usage: ucu-island vault remove <id>") }
            let removed = try store.delete(id: args[1])
            print(removed ? "removed \(args[1])" : "not found: \(args[1])")
            exit(removed ? 0 : 2)
        default:
            fail("unknown vault command \(sub)")
        }
    } catch {
        fail(error.localizedDescription)
    }
}

func runDemo(_ kind: String) -> Never {
    let controller = NotchIslandController()
    NSApplication.shared.setActivationPolicy(.accessory)
    DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) {
        switch kind {
        case "passkey":
            let id = AgentIdentity(harness: "Claude Code", harnessId: "claude", agent: "auth-agent",
                                   color: colorFromHex("#E8590C"))
            controller.setPasskey(active: true, identity: id, prompt: "Pause, then touch",
                                  detail: "Passkey · github.com", timeout: 12, phase: .waiting)
            DispatchQueue.main.asyncAfter(deadline: .now() + 2.2) {
                controller.setPasskey(active: true, identity: id, prompt: "Sign in to github.com",
                                      detail: "Passkey · github.com", timeout: 12, phase: .ready)
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + 6.0) {
                controller.setPasskey(active: true, identity: id, prompt: nil, detail: nil, timeout: 5, phase: .done)
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + 8.4) { exit(0) }
        case "pile":
            let a1 = AgentIdentity(harness: "Claude Code", harnessId: "claude", agent: "deploy-agent",
                                   color: colorFromHex("#E8590C"))
            let a2 = AgentIdentity(harness: "Cursor", harnessId: "cursor", agent: "backend-agent",
                                   color: colorFromHex("#3358D4"))
            let a3 = AgentIdentity(harness: "Codex", harnessId: "codex", agent: "api-setup",
                                   color: colorFromHex("#2B9A66"))
            controller.updateAgent(sessionId: "demo-1", pid: nil, identity: a1, active: true,
                                   app: "Google Chrome", windowTitle: "Vercel", cgWindowId: nil,
                                   action: "Clicking \"Deploy\" on vercel.com", cursorNorm: CGPoint(x: 0.72, y: 0.34))
            controller.updateAgent(sessionId: "demo-2", pid: nil, identity: a2, active: true,
                                   app: "Safari", windowTitle: "GitHub", cgWindowId: nil,
                                   action: "Creating API token on github.com", cursorNorm: CGPoint(x: 0.54, y: 0.62))
            controller.updateAgent(sessionId: "demo-3", pid: nil, identity: a3, active: true,
                                   app: "Terminal", windowTitle: "env", cgWindowId: nil,
                                   action: "Reading Stripe webhooks", cursorNorm: CGPoint(x: 0.38, y: 0.45))
            // An agent at work says so several times a second: the pile has to stay still through that.
            var step = 0
            Timer.scheduledTimer(withTimeInterval: 0.35, repeats: true) { _ in
                step += 1
                controller.updateAgent(sessionId: "demo-1", pid: nil, identity: a1, active: true,
                                       app: "Google Chrome", windowTitle: "Vercel", cgWindowId: nil,
                                       action: "Step \(step) on vercel.com", cursorNorm: nil)
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + 40.0) { exit(0) }
        case "permissions":
            let id = AgentIdentity(harness: "Claude Code", harnessId: "claude", agent: "demo",
                                   color: colorFromHex("#D97757"))
            let rows: [[String: Any]] = [
                ["key": "accessibility", "name": "Accessibility", "state": "granted",
                 "for": "reading apps and pressing in them", "grant": ""],
                ["key": "screen_recording", "name": "Screen Recording", "state": "missing", "for": "screenshots",
                 "grant": "System Settings > Privacy & Security > Screen & System Audio Recording",
                 "pane": "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"],
            ]
            controller.setPermissions(PermissionCard(sessionId: "demo", identity: id, host: "Terminal",
                                                     rows: rows.map(PermissionRow.init)), update: false)
            DispatchQueue.main.asyncAfter(deadline: .now() + PERMISSIONS_STAY_SECONDS + 1) { exit(0) }
        case "toast":
            let id = AgentIdentity(harness: "Codex", harnessId: "codex", agent: "api-bot",
                                   color: colorFromHex("#2B9A66"))
            controller.showToast(identity: id, icon: "key.fill", text: "Filled github.com", duration: 3.0)
            DispatchQueue.main.asyncAfter(deadline: .now() + 3.5) { exit(0) }
        case "login":
            let id = AgentIdentity(harness: "Cursor", harnessId: "cursor", agent: "backend-agent",
                                   color: colorFromHex("#3358D4"))
            let req = InteractiveRequest(
                identity: id,
                kind: .credential(
                    kind: "login",
                    title: "Sign in to github.com",
                    subtitle: "Stored encrypted in UCU Vault · hidden from agent",
                    badge: "github.com",
                    usernameHint: "",
                    canShow: true,
                    defaultRemember: true,
                    rememberLabel: "Remember for github.com",
                    availableOAuth: ["Google", "Apple"],
                    hasPasskey: true
                )
            ) { _ in
                print("demo login finished")
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { exit(0) }
            }
            controller.enqueue(req)
        case "showcase":
            let a1 = AgentIdentity(harness: "Claude Code", harnessId: "claude", agent: "deploy-agent",
                                   color: colorFromHex("#E8590C"))
            let a2 = AgentIdentity(harness: "Cursor", harnessId: "cursor", agent: "backend-agent",
                                   color: colorFromHex("#3358D4"))
            let a3 = AgentIdentity(harness: "Codex", harnessId: "codex", agent: "api-setup",
                                   color: colorFromHex("#2B9A66"))
            // 1) Left-side tight cursor pile springs out of notch
            controller.updateAgent(sessionId: "s1", pid: nil, identity: a1, active: true,
                                   app: "Google Chrome", windowTitle: "Vercel", cgWindowId: nil,
                                   action: "Clicking \"Deploy\" on vercel.com", cursorNorm: CGPoint(x: 0.72, y: 0.34))
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) {
                controller.updateAgent(sessionId: "s2", pid: nil, identity: a2, active: true,
                                       app: "Safari", windowTitle: "GitHub", cgWindowId: nil,
                                       action: "Saving OPENAI_API_KEY on vercel.com", cursorNorm: CGPoint(x: 0.80, y: 0.76))
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + 1.0) {
                controller.updateAgent(sessionId: "s3", pid: nil, identity: a3, active: true,
                                       app: "Terminal", windowTitle: "env", cgWindowId: nil,
                                       action: "Reading webhooks on stripe.com", cursorNorm: CGPoint(x: 0.42, y: 0.50))
            }
            // 2) Touch ID biometric split with radar pulse & rose rim sweep
            DispatchQueue.main.asyncAfter(deadline: .now() + 3.0) {
                controller.setPasskey(active: true, identity: a1, prompt: "Please touch the key", detail: "", timeout: 4)
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + 5.6) {
                controller.setPasskey(active: false, identity: a1, prompt: nil, detail: nil, timeout: 0)
            }
            // 3) Autonomous toast sweep
            DispatchQueue.main.asyncAfter(deadline: .now() + 6.4) {
                controller.showToast(identity: a3, icon: "key.fill", text: "Filled github.com", duration: 2.2)
            }
            // 4) Clear agents → futuristic staged close back into the notch
            DispatchQueue.main.asyncAfter(deadline: .now() + 9.4) {
                for sid in ["s1", "s2", "s3"] {
                    controller.updateAgent(sessionId: sid, pid: nil, identity: a1, active: false,
                                           app: nil, windowTitle: nil, cgWindowId: nil, action: nil, cursorNorm: nil)
                }
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + 10.2) { exit(0) }
        default:
            let id = AgentIdentity(harness: "Claude Code", harnessId: "claude", agent: "deploy-agent",
                                   color: colorFromHex("#E8590C"))
            let req = InteractiveRequest(
                identity: id,
                kind: .approve(
                    title: "Click \"Continue with Google\"",
                    detail: "Sign in to vercel.com with your Google account",
                    badge: "vercel.com",
                    canShow: true,
                    canRemember: true,
                    rememberLabel: "Always allow on vercel.com",
                    canRememberGlobal: true,
                    globalLabel: "Always allow everywhere",
                    requireTouchID: false,
                    icon: "person.badge.key.fill"
                )
            ) { decision in
                print("demo result: \(decision)")
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { exit(0) }
            }
            controller.enqueue(req)
        }
    }
    NSApplication.shared.run()
    exit(0)
}

private extension NotchIslandController {
    func checkCredentialInput(_ identity: AgentIdentity, check: (String, Bool, String) -> Void) {
        let icon = NSImage(size: NSSize(width: 32, height: 32))
        let request = InteractiveRequest(identity: identity, kind: .credential(
            kind: "api_key", title: "Enter a test key", subtitle: "", badge: "Example", usernameHint: "",
            canShow: false, defaultRemember: true, rememberLabel: "Remember for Example",
            availableOAuth: [], hasPasskey: false, appIcon: icon)) { _ in }
        enqueue(request)
        guard let panel, let host = contentHost else { return check("credential panel", false, "missing") }
        defer {
            cancel(id: request.id)
            check("closing the credential prompt releases the editor",
                  !panel.canBecomeKey && !credentialPinned && !(panel.firstResponder is NSTextView),
                  "can become key \(panel.canBecomeKey), pinned \(credentialPinned)")
        }
        func hasIcon() -> Bool { host.subviews.contains { ($0 as? NSImageView)?.image === icon } }
        check("the compact prompt shows the app icon and leaves the keyboard alone",
              hasIcon() && !panel.canBecomeKey, "icon \(hasIcon()), can become key \(panel.canBecomeKey)")
        renderCredential(request, expanded: true)
        let labels = host.subviews.compactMap { ($0 as? NSTextField)?.stringValue }
        let brand = host.subviews.compactMap { $0 as? UCUWordmark }.first
        check("the expanded prompt shows the app icon and UCU logo without the session",
              hasIcon() && brand?.accessibilityLabel() == "UCU" && !labels.contains(identity.agent),
              labels.filter { !$0.isEmpty }.joined(separator: ", "))
        guard let field = secretField, let remember = rememberCheck, panel.makeFirstResponder(field),
              let editor = field.currentEditor() as? NSTextView else {
            return check("secure field editor", false, "missing")
        }
        check("only the field and its editor can take the keyboard on click",
              panel.canBecomeKey && panel.becomesKeyOnlyIfNeeded && field.needsPanelToBecomeKey
                && editor.needsPanelToBecomeKey && !remember.needsPanelToBecomeKey && !credentialPinned,
              "can become key \(panel.canBecomeKey), only if needed \(panel.becomesKeyOnlyIfNeeded)")
        NotificationCenter.default.post(name: NSWindow.didBecomeKeyNotification, object: panel)
        editor.insertText("abc", replacementRange: NSRange(location: NSNotFound, length: 0))
        check("editing pins the prompt even when the editor already owns the click",
              credentialPinned && field.stringValue.count == 3, "pinned \(credentialPinned), length \(field.stringValue.count)")

        let paste = host.subviews.compactMap { $0 as? NSButton }.first { $0.action == #selector(onPasteSecret(_:)) }
        check("the paste button is left of the secure field", (paste?.frame.maxX ?? .infinity) < field.frame.minX,
              paste?.accessibilityLabel() ?? "missing")
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        let sample = "sample-123456"
        board.setString(sample, forType: .string)
        editor.setSelectedRange(NSRange(location: 0, length: 3))
        pasteSecret(from: board)
        check("one paste replaces the selection, clears the clipboard and waits for Save",
              field.stringValue == sample && board.pasteboardItems?.isEmpty == true
                && pasteStatus?.stringValue == SecretPaste.cleared.rawValue && autoSubmitWork == nil
                && active === request && !panel.isKeyWindow, pasteStatus?.stringValue ?? "missing")
        pasteSecret(from: board)
        check("an empty paste leaves the field alone",
              field.stringValue == sample && pasteStatus?.stringValue == SecretPaste.noText.rawValue,
              pasteStatus?.stringValue ?? "missing")
        let file = NSPasteboardItem()
        file.setString("file:///example", forType: .fileURL)
        file.setString("example", forType: .string)
        board.writeObjects([file])
        pasteSecret(from: board)
        check("a copied file with a text name stays on the clipboard",
              field.stringValue == sample && board.pasteboardItems?.first?.types.contains(.fileURL) == true,
              pasteStatus?.stringValue ?? "missing")
        board.clearContents()
        board.setString(sample, forType: .string)
        let failed = SecretPaste.perform(from: board) { _ in false }
        check("a failed paste keeps the clipboard",
              failed == .failed && board.string(forType: .string) == sample, failed.rawValue)
        let replaced = SecretPaste.perform(from: board) { _ in
            board.setString("new text", forType: .string)
        }
        check("a change by the same clipboard owner keeps the newer text",
              replaced == .kept && board.string(forType: .string) == "new text", replaced.rawValue)
        let recopied = SecretPaste.perform(from: board) { text in
            board.clearContents()
            return board.setString(text, forType: .string)
        }
        check("copying even identical text again keeps that new copy",
              recopied == .kept && board.string(forType: .string) == "new text", recopied.rawValue)
    }
}

/// Checks, with nothing put on a screen, what a picture can't show: how the island answers a run of events. It
/// prints one line for each check and exits with 1 when one fails.
func selfTest() -> Never {
    _ = NSApplication.shared
    NSApplication.shared.setActivationPolicy(.prohibited)
    var failed = false
    func check(_ name: String, _ passed: Bool, _ found: String) {
        print("\(passed ? "ok  " : "FAIL") \(name): \(found)")
        if !passed { failed = true }
    }
    func agent(_ controller: NotchIslandController, _ session: String, _ action: String, active: Bool = true,
               app: String = "", window: CGWindowID? = nil, page: PageHint = PageHint()) {
        let identity = AgentIdentity(harness: "Claude Code", harnessId: "claude", agent: session,
                                     color: colorFromHex("#D97757"))
        controller.updateAgent(sessionId: session, pid: nil, identity: identity, active: active, app: app,
                               windowTitle: "", cgWindowId: window, action: action, cursorNorm: nil, page: page)
    }

    let controller = NotchIslandController()
    controller.offscreen = true
    agent(controller, "one", "step 0")
    controller.hoverAgent("one")
    let drawn = controller.hoverDraws
    for step in 1...40 { agent(controller, "one", "step \(step)") }
    check("an agent's steps don't draw the hover preview anew", controller.hoverDraws == drawn,
          "\(controller.hoverDraws - drawn) draws for 40 steps")
    check("the preview's line says the latest step", controller.hoverActionText == "· step 40",
          controller.hoverActionText ?? "no line")
    check("the preview keeps the view its picture is shown in", controller.hoverKeepsPicture,
          controller.hoverKeepsPicture ? "kept" : "dropped")

    let withTitle = AgentIdentity.from(["op": "agent_state", "harness": "Claude Code", "agent": "one",
                                        "task_title": "Check the status"])
    controller.updateAgent(sessionId: "one", pid: nil, identity: withTitle, active: true, app: nil,
                           windowTitle: nil, cgWindowId: nil, action: nil, cursorNorm: nil)
    check("the preview redraws when the task gets a title",
          withTitle.taskTitle == "Check the status" && controller.hoverDraws == drawn + 1,
          "\(controller.hoverDraws - drawn) draws")
    agent(controller, "one", "step 41")
    check("a missing title clears the old one", controller.hoverDraws == drawn + 2, "\(controller.hoverDraws - drawn) draws")
    let beforeJoin = controller.hoverDraws
    agent(controller, "two", "step 0")
    check("another agent joining draws it anew once", controller.hoverDraws == beforeJoin + 1,
          "\(controller.hoverDraws - beforeJoin) draws")
    agent(controller, "one", "", active: false)
    check("when the hovered agent leaves, the preview and its picturing go on to the next",
          controller.hoveredSession == "two" && controller.hoverRefreshSession == "two",
          "hovered \(controller.hoveredSession ?? "none"), pictured \(controller.hoverRefreshSession ?? "none")")
    agent(controller, "two", "", active: false)
    check("when the last agent leaves, nothing is hovered or pictured",
          controller.hoveredSession == nil && controller.hoverRefreshSession == nil,
          "hovered \(controller.hoveredSession ?? "none"), pictured \(controller.hoverRefreshSession ?? "none")")

    // A preview with no picture says why. Each way of having none is told apart, and the picture replaces the line.
    func record(_ session: String) -> ActiveAgent { controller.activeAgents.first { $0.sessionId == session }! }
    let said = { controller.hoverReasonText ?? "no line" }
    agent(controller, "tab", "Reading a.test", app: "Safari",
          page: PageHint(pictured: false, note: "In a tab of your Safari window"))
    controller.hoverAgent("tab")
    check("a page in no window of its own says where it is and that it can't be pictured",
          said() == "In a tab of your Safari window, where it can't be pictured", said())
    agent(controller, "tab", "", active: false)

    agent(controller, "app", "Click \u{201C}Save\u{201D}", app: "Notes", window: 41)
    controller.hoverAgent("app")
    check("before the first try the preview says a picture is on its way", said() == "Getting a picture…", said())
    var draws = controller.hoverDraws
    controller.tookPicture(of: record("app"), image: nil, miss: .noWindow)
    check("a window that isn't found is named as the reason", said() == "No window of Notes was found to picture",
          said())
    controller.tookPicture(of: record("app"), image: nil, miss: .noWindow)
    check("the same reason again draws nothing anew", controller.hoverDraws == draws + 1,
          "\(controller.hoverDraws - draws) draws")
    controller.tookPicture(of: record("app"), image: nil, miss: .refused)
    check("a picture macOS doesn't give is named as the reason", said() == "macOS gave no picture of this window",
          said())

    let before = record("app"), asked = controller.captureRequests
    agent(controller, "app", "Click \u{201C}Done\u{201D}", app: "Notes", window: 42)
    check("a new window is pictured at once, with the reason for the old one gone",
          controller.captureRequests == asked + 1 && said() == "Getting a picture…",
          "\(controller.captureRequests - asked) asked, \(said())")
    let picture = NSImage(size: NSSize(width: 40, height: 30))
    controller.tookPicture(of: before, image: picture, miss: nil)
    check("a picture of the window the agent left isn't shown, and its new one is asked for",
          !controller.hoverShowsPicture && controller.captureRequests == asked + 2,
          "shown \(controller.hoverShowsPicture), \(controller.captureRequests - asked) asked")
    controller.tookPicture(of: record("app"), image: picture, miss: nil)
    check("the first picture takes the reason's place",
          controller.hoverShowsPicture && controller.hoverReasonText == nil,
          "shown \(controller.hoverShowsPicture), line \(controller.hoverReasonText ?? "none")")
    draws = controller.hoverDraws
    controller.tookPicture(of: record("app"), image: nil, miss: .refused)
    check("a try that fails later keeps the picture there is",
          controller.hoverShowsPicture && controller.hoverDraws == draws,
          "shown \(controller.hoverShowsPicture), \(controller.hoverDraws - draws) draws")

    agent(controller, "idle", "step 0", app: "Notes", window: 51)
    let unwatched = controller.captureRequests
    agent(controller, "idle", "step 1", app: "Notes", window: 52)
    check("an agent nobody hovers isn't pictured again for each window it goes to",
          controller.captureRequests == unwatched, "\(controller.captureRequests - unwatched) asked")
    agent(controller, "app", "", active: false)
    agent(controller, "idle", "", active: false)

    // The banner is one place for two things: a touch that is asked for, and the notice of a dialog of macOS's.
    let who = AgentIdentity(harness: "Claude Code", harnessId: "claude", agent: "one", color: colorFromHex("#D97757"))
    func banner(_ on: Bool, _ mark: String) {
        controller.setPasskey(active: on, identity: who, prompt: nil, detail: nil, timeout: 60, mark: mark)
    }
    let lit = { controller.bannerMark ?? "none" }
    banner(true, "dialog")
    check("the notice of a dialog lights the banner", lit() == "dialog", lit())
    banner(false, "touch")
    check("a sheet that closed leaves the notice of a dialog", lit() == "dialog", lit())
    banner(false, "dialog")
    check("the notice goes when its dialog went", lit() == "none", lit())
    banner(true, "touch")
    banner(true, "dialog")
    check("a touch that is asked for isn't replaced by a notice", lit() == "touch", lit())
    banner(false, "dialog")
    check("a dialog that went leaves the touch that is asked for", lit() == "touch", lit())
    banner(false, "touch")
    check("the touch banner goes as before", lit() == "none", lit())

    // Which of several accounts: the row that is clicked is the answer, once.
    var answers: [String] = []
    func ask(_ count: Int) {
        let options = (0..<count).map { ChoiceOption(["label": "name \($0)", "detail": "Password", "icon": "key.fill"]) }
        controller.enqueue(InteractiveRequest(
            identity: who, kind: .choose(title: "Which account?", badge: "a.test", note: "", options: options)
        ) { decision in
            switch decision {
            case .chose(let index): answers.append("chose \(index)")
            case .denied: answers.append("denied")
            case .timeout: answers.append("timeout")
            default: answers.append("other")
            }
        })
    }
    ask(3)
    controller.chooseOption(7)
    check("a row the question doesn't have answers nothing", answers.isEmpty, answers.joined(separator: ", "))
    controller.chooseOption(1)
    controller.chooseOption(2)
    check("the row that is clicked is the answer, once", answers == ["chose 1"], answers.joined(separator: ", "))
    ask(2)
    ask(2)
    controller.chooseOption(0)
    controller.chooseOption(1)
    check("a second question waits for the first, and each gets its own answer",
          answers == ["chose 1", "chose 0", "chose 1"], answers.joined(separator: ", "))
    let stand = NSView(frame: .zero)
    let drawn4 = controller.populateChoice(in: stand, request: InteractiveRequest(
        identity: who, kind: .choose(title: "Which account?", badge: "a.test", note: "",
                                     options: (0..<4).map { ChoiceOption(["label": "name \($0)"]) })) { _ in },
        geo: NotchGeometry(screen: NSScreen.screens.first ?? NSScreen(), hasNotch: true, notchWidth: 185,
                           notchHeight: 32, centerX: 460, topY: 300))
    let uses = stand.subviews.compactMap { $0 as? PillButton }.filter { $0.toolTip == nil }.map(\.tag).sorted()
    check("each account has its own button", uses == [0, 1, 2, 3] && drawn4.height > 200,
          "\(uses), \(Int(drawn4.height)) high")

    controller.checkCredentialInput(who, check: check)

    func card(_ recording: String) -> PermissionCard {
        PermissionCard(sessionId: "s", identity: who, host: "Terminal", rows: [
            PermissionRow(["key": "accessibility", "state": "missing"]),
            PermissionRow(["key": "screen_recording", "state": recording]),
        ])
    }
    check("while Screen Recording is missing, the list says not to quit the app",
          card("missing").footnote.contains("choose Later") && card("missing").footnote.contains("Terminal"),
          card("missing").footnote)
    check("once it is granted, the list says whose the grants are",
          card("granted").footnote.hasPrefix("These belong to Terminal"), card("granted").footnote)
    exit(failed ? 1 : 0)
}

func renderPreview(to outputPath: String) -> Never {
    _ = NSApplication.shared
    NSApplication.shared.setActivationPolicy(.prohibited)
    let controller = NotchIslandController()
    let screen = NSScreen.screens.first!
    let fakeGeo = NotchGeometry(screen: screen, hasNotch: true, notchWidth: 185, notchHeight: 32,
                                centerX: 460, topY: 300)

    final class StageView: NSView {
        override func draw(_ dirtyRect: NSRect) {
            guard let ctx = NSGraphicsContext.current?.cgContext else { return }
            let bg = CGGradient(colorsSpace: CGColorSpaceCreateDeviceRGB(),
                                colors: [NSColor(srgbRed: 0.08, green: 0.09, blue: 0.13, alpha: 1).cgColor,
                                         NSColor(srgbRed: 0.04, green: 0.05, blue: 0.07, alpha: 1).cgColor] as CFArray,
                                locations: [0, 1])!
            ctx.drawLinearGradient(bg, start: CGPoint(x: 0, y: bounds.maxY), end: CGPoint(x: 0, y: 0), options: [])
        }
    }

    final class MacBarCard: NSView {
        let caption: String
        let subcaption: String
        let islandSize: CGSize
        let islandBackdrop: IslandBackdropView
        let notchW: CGFloat = 185
        let notchH: CGFloat = 32

        init(frame: NSRect, caption: String, subcaption: String, islandRect: NSRect, islandBackdrop: IslandBackdropView) {
            self.caption = caption
            self.subcaption = subcaption
            self.islandSize = islandRect.size
            self.islandBackdrop = islandBackdrop
            super.init(frame: frame)
            wantsLayer = true
            layer?.cornerRadius = 16
            layer?.masksToBounds = true
            layer?.borderWidth = 1
            layer?.borderColor = NSColor(white: 1.0, alpha: 0.10).cgColor

            islandBackdrop.frame = islandRect
            addSubview(islandBackdrop)
        }
        required init?(coder: NSCoder) { fatalError() }

        override func draw(_ dirtyRect: NSRect) {
            guard let ctx = NSGraphicsContext.current?.cgContext else { return }
            let w = bounds.width, h = bounds.height
            let screenTop = h - 46
            // Header strip above simulated MacBook bezel
            ctx.setFillColor(NSColor(srgbRed: 0.10, green: 0.11, blue: 0.14, alpha: 1).cgColor)
            ctx.fill(CGRect(x: 0, y: screenTop, width: w, height: 46))

            // Simulated macOS wallpaper area
            let wp = CGGradient(colorsSpace: CGColorSpaceCreateDeviceRGB(),
                                colors: [NSColor(srgbRed: 0.16, green: 0.24, blue: 0.42, alpha: 1).cgColor,
                                         NSColor(srgbRed: 0.28, green: 0.20, blue: 0.38, alpha: 1).cgColor,
                                         NSColor(srgbRed: 0.14, green: 0.20, blue: 0.30, alpha: 1).cgColor] as CFArray,
                                locations: [0, 0.55, 1])!
            ctx.drawLinearGradient(wp, start: CGPoint(x: 0, y: screenTop), end: CGPoint(x: w, y: 0), options: [])

            // Translucent macOS menu bar
            ctx.setFillColor(NSColor(white: 0.08, alpha: 0.38).cgColor)
            ctx.fill(CGRect(x: 0, y: screenTop - notchH, width: w, height: notchH))

            // Subtle menu bar text left & right so the notch sits in real context
            let barAttrs: [NSAttributedString.Key: Any] = [
                .font: NSFont.systemFont(ofSize: 12, weight: .semibold),
                .foregroundColor: NSColor(white: 1.0, alpha: 0.78),
            ]
            ("   Cursor   File   Edit" as NSString).draw(at: CGPoint(x: 16, y: screenTop - 22), withAttributes: barAttrs)
            let rightBar = "Wi-Fi   100%   11:48 AM" as NSString
            let rw = rightBar.size(withAttributes: barAttrs).width
            rightBar.draw(at: CGPoint(x: w - rw - 16, y: screenTop - 22), withAttributes: barAttrs)

            // Physical MacBook Pro center camera notch outline (flush at exact notchH = 32pt)
            let nx = (w - notchW) / 2
            let notchRect = CGRect(x: nx, y: screenTop - notchH, width: notchW, height: notchH + 12)
            ctx.setFillColor(NSColor.black.cgColor)
            let np = CGPath(roundedRect: notchRect, cornerWidth: 10, cornerHeight: 10, transform: nil)
            ctx.saveGState()
            ctx.clip(to: CGRect(x: 0, y: 0, width: w, height: screenTop))
            ctx.addPath(np); ctx.fillPath()
            ctx.restoreGState()
            // Subtle webcam lens indicator inside the hardware notch
            ctx.setFillColor(NSColor(srgbRed: 0.14, green: 0.18, blue: 0.26, alpha: 0.9).cgColor)
            ctx.fillEllipse(in: CGRect(x: w / 2 - 4, y: screenTop - 20, width: 8, height: 8))
            ctx.setFillColor(NSColor(srgbRed: 0.25, green: 0.42, blue: 0.65, alpha: 0.5).cgColor)
            ctx.fillEllipse(in: CGRect(x: w / 2 - 1.5, y: screenTop - 17.5, width: 3, height: 3))

            // Caption strip
            let capAttrs: [NSAttributedString.Key: Any] = [
                .font: NSFont.systemFont(ofSize: 13.5, weight: .semibold),
                .foregroundColor: NSColor.white,
            ]
            let subAttrs: [NSAttributedString.Key: Any] = [
                .font: NSFont.systemFont(ofSize: 11.5, weight: .regular),
                .foregroundColor: NSColor(white: 1.0, alpha: 0.58),
            ]
            (caption as NSString).draw(at: CGPoint(x: 18, y: screenTop + 21), withAttributes: capAttrs)
            (subcaption as NSString).draw(at: CGPoint(x: 18, y: screenTop + 5), withAttributes: subAttrs)
        }
    }

    func makeCentered(_ build: (NSView) -> CGSize) -> (CGFloat, CGFloat, IslandBackdropView) {
        let backdrop = IslandBackdropView(frame: .zero)
        backdrop.hasNotch = true
        backdrop.leftEar = true
        backdrop.rightEar = true
        backdrop.useShadowPadding = false
        let host = NSView(frame: .zero)
        host.autoresizingMask = [.width, .height]
        backdrop.contentContainer.addSubview(host)
        let inner = build(host)
        let fullW = inner.width + 24
        let full = NSRect(x: 0, y: 0, width: fullW, height: inner.height)
        backdrop.frame = full
        backdrop.contentContainer.frame = full
        host.frame = full
        backdrop.layoutSubtreeIfNeeded()
        return (fullW, inner.height, backdrop)
    }

    func makeLeftOnly(_ build: (NSView) -> (leftExtra: CGFloat, height: CGFloat)) -> (CGFloat, CGFloat, CGFloat, IslandBackdropView) {
        let backdrop = IslandBackdropView(frame: .zero)
        backdrop.hasNotch = true
        backdrop.leftEar = true
        backdrop.rightEar = false
        backdrop.useShadowPadding = false
        let host = NSView(frame: .zero)
        host.autoresizingMask = [.width, .height]
        backdrop.contentContainer.addSubview(host)
        let res = build(host)
        let fullW = 12 + res.leftExtra + fakeGeo.notchWidth
        let full = NSRect(x: 0, y: 0, width: fullW, height: res.height)
        backdrop.frame = full
        backdrop.contentContainer.frame = full
        host.frame = full
        backdrop.layoutSubtreeIfNeeded()
        return (res.leftExtra, fullW, res.height, backdrop)
    }

    // Crisp mock browser thumbnail for the preview card showing what an agent is seeing in its background tab.
    func makeSampleThumbnail() -> NSImage {
        let size = NSSize(width: 530, height: 372)
        return NSImage(size: size, flipped: false) { rect in
            guard let ctx = NSGraphicsContext.current?.cgContext else { return true }
            ctx.setFillColor(NSColor(srgbRed: 0.06, green: 0.07, blue: 0.09, alpha: 1).cgColor)
            ctx.fill(rect)
            // Browser chrome bar
            ctx.setFillColor(NSColor(srgbRed: 0.11, green: 0.12, blue: 0.15, alpha: 1).cgColor)
            ctx.fill(CGRect(x: 0, y: rect.height - 34, width: rect.width, height: 34))
            for (i, c) in [NSColor.systemRed, NSColor.systemYellow, NSColor.systemGreen].enumerated() {
                ctx.setFillColor(c.withAlphaComponent(0.75).cgColor)
                ctx.fillEllipse(in: CGRect(x: 14 + CGFloat(i) * 14, y: rect.height - 21, width: 8, height: 8))
            }
            ctx.setFillColor(NSColor(white: 1.0, alpha: 0.08).cgColor)
            ctx.addPath(CGPath(roundedRect: CGRect(x: 100, y: rect.height - 26, width: 330, height: 18), cornerWidth: 6, cornerHeight: 6, transform: nil))
            ctx.fillPath()
            ("vercel.com / universal-computer-use / settings" as NSString).draw(
                at: CGPoint(x: 116, y: rect.height - 24),
                withAttributes: [.font: NSFont.systemFont(ofSize: 11), .foregroundColor: NSColor(white: 1.0, alpha: 0.65)]
            )
            // Mini dashboard card inside page
            ctx.setFillColor(NSColor(srgbRed: 0.10, green: 0.11, blue: 0.14, alpha: 1).cgColor)
            ctx.addPath(CGPath(roundedRect: CGRect(x: 24, y: 26, width: rect.width - 48, height: rect.height - 84), cornerWidth: 14, cornerHeight: 14, transform: nil))
            ctx.fillPath()
            ctx.setStrokeColor(NSColor(white: 1.0, alpha: 0.10).cgColor)
            ctx.setLineWidth(1)
            ctx.addPath(CGPath(roundedRect: CGRect(x: 24, y: 26, width: rect.width - 48, height: rect.height - 84), cornerWidth: 14, cornerHeight: 14, transform: nil))
            ctx.strokePath()
            ("Environment Variables" as NSString).draw(
                at: CGPoint(x: 42, y: rect.height - 96),
                withAttributes: [.font: NSFont.systemFont(ofSize: 17, weight: .semibold), .foregroundColor: NSColor.white]
            )
            ("Add or update keys synced across deployments" as NSString).draw(
                at: CGPoint(x: 42, y: rect.height - 120),
                withAttributes: [.font: NSFont.systemFont(ofSize: 12), .foregroundColor: NSColor(white: 1.0, alpha: 0.50)]
            )
            // Fake key/value inputs
            ctx.setFillColor(NSColor(white: 1.0, alpha: 0.06).cgColor)
            ctx.addPath(CGPath(roundedRect: CGRect(x: 42, y: 172, width: 190, height: 36), cornerWidth: 7, cornerHeight: 7, transform: nil))
            ctx.addPath(CGPath(roundedRect: CGRect(x: 242, y: 172, width: 246, height: 36), cornerWidth: 7, cornerHeight: 7, transform: nil))
            ctx.fillPath()
            ("OPENAI_API_KEY" as NSString).draw(
                at: CGPoint(x: 54, y: 183),
                withAttributes: [.font: NSFont.monospacedSystemFont(ofSize: 12.5, weight: .medium), .foregroundColor: NSColor(white: 1.0, alpha: 0.85)]
            )
            ("••••••••••••••••••••••••" as NSString).draw(
                at: CGPoint(x: 256, y: 183),
                withAttributes: [.font: NSFont.systemFont(ofSize: 13), .foregroundColor: NSColor(white: 1.0, alpha: 0.55)]
            )
            ctx.setFillColor(NSColor(white: 1.0, alpha: 0.04).cgColor)
            ctx.addPath(CGPath(roundedRect: CGRect(x: 42, y: 122, width: 446, height: 34), cornerWidth: 7, cornerHeight: 7, transform: nil))
            ctx.fillPath()
            ("Production · Preview · Development" as NSString).draw(
                at: CGPoint(x: 54, y: 132),
                withAttributes: [.font: NSFont.systemFont(ofSize: 12), .foregroundColor: NSColor(white: 1.0, alpha: 0.58)]
            )
            // Primary Save & Deploy button where the blue cursor points
            ctx.setFillColor(NSColor.white.cgColor)
            ctx.addPath(CGPath(roundedRect: CGRect(x: 368, y: 52, width: 120, height: 36), cornerWidth: 9, cornerHeight: 9, transform: nil))
            ctx.fillPath()
            ("Save & Deploy" as NSString).draw(
                at: CGPoint(x: 386, y: 62),
                withAttributes: [.font: NSFont.systemFont(ofSize: 12.5, weight: .semibold), .foregroundColor: NSColor.black]
            )
            return true
        }
    }

    let demoAgents: [ActiveAgent] = [
        ActiveAgent(sessionId: "a1", pid: nil,
                    identity: AgentIdentity(harness: "Claude Code", harnessId: "claude", agent: "deploy-agent",
                                            color: colorFromHex("#E8590C")),
                    app: "Google Chrome", windowTitle: "Vercel", cgWindowId: nil,
                    action: "Clicking \"Deploy\" on vercel.com", cursorNorm: CGPoint(x: 0.72, y: 0.34), updatedAt: Date()),
        ActiveAgent(sessionId: "a2", pid: nil,
                    identity: AgentIdentity(harness: "Cursor", harnessId: "cursor", agent: "backend-agent",
                                            color: colorFromHex("#3358D4")),
                    app: "Google Chrome", windowTitle: "Vercel Settings", cgWindowId: nil,
                    action: "Saving OPENAI_API_KEY on vercel.com", cursorNorm: CGPoint(x: 0.80, y: 0.76), updatedAt: Date()),
        ActiveAgent(sessionId: "a3", pid: nil,
                    identity: AgentIdentity(harness: "Codex", harnessId: "codex", agent: "api-setup",
                                            color: colorFromHex("#2B9A66")),
                    app: "Safari", windowTitle: "Stripe", cgWindowId: nil,
                    action: "Reading webhooks on stripe.com", cursorNorm: CGPoint(x: 0.42, y: 0.50), updatedAt: Date()),
    ]

    let cardW: CGFloat = 900
    enum CardPlacement {
        case centered(CGFloat, CGFloat, IslandBackdropView)
        case leftOnly(CGFloat, CGFloat, CGFloat, IslandBackdropView)
        case asymmetric(CGFloat, CGFloat, CGFloat, IslandBackdropView)
    }

    let p0 = makeLeftOnly { host in
        controller.populateCursorPile(in: host, agents: demoAgents, geo: fakeGeo)
    }
    let p1 = makeCentered { host in
        controller.populateAgentHover(in: host, agents: demoAgents, selected: demoAgents[1],
                                      thumbnail: makeSampleThumbnail(), geo: fakeGeo)
    }
    let s1 = makeCentered { host in
        controller.populatePasskey(
            in: host,
            banner: PasskeyBanner(
                identity: demoAgents[0].identity,
                prompt: "Please touch the key",
                detail: ""
            ),
            geo: fakeGeo,
            animate: false
        )
    }
    func touchCard(_ phase: TouchPhase, _ prompt: String) -> (CGFloat, CGFloat, IslandBackdropView) {
        makeCentered { host in
            controller.populatePasskey(
                in: host,
                banner: PasskeyBanner(identity: demoAgents[0].identity, prompt: prompt, detail: "", phase: phase),
                geo: fakeGeo, animate: false)
        }
    }
    let t0 = touchCard(.waiting, "Pause, then touch")
    let t1 = touchCard(.ready, "Sign in to github.com")
    let t2 = touchCard(.reading, "Signing in…")
    let t3 = touchCard(.done, "Done")
    let d0 = makeCentered { host in
        controller.populatePasskey(in: host, banner: PasskeyBanner(identity: demoAgents[0].identity,
                                                                   prompt: "Needs your answer", detail: "",
                                                                   mark: "dialog", label: "macOS asks"),
                                   geo: fakeGeo, animate: false)
    }
    let s2 = makeCentered { host in
        let req = InteractiveRequest(
            identity: demoAgents[0].identity,
            kind: .approve(
                title: "Click \"Continue with Google\"",
                detail: "Sign in to vercel.com with your Google account",
                badge: "vercel.com",
                canShow: true,
                canRemember: true,
                rememberLabel: "Always allow on vercel.com",
                canRememberGlobal: true,
                globalLabel: "Always allow everywhere",
                requireTouchID: false,
                icon: "person.badge.key.fill"
            )
        ) { _ in }
        return controller.populateApproval(in: host, request: req, queueExtra: 0, geo: fakeGeo, expanded: false)
    }
    let s2Hover = makeCentered { host in
        let req = InteractiveRequest(
            identity: demoAgents[0].identity,
            kind: .approve(
                title: "Click \"Continue with Google\"",
                detail: "Sign in to vercel.com with your Google account",
                badge: "vercel.com",
                canShow: true,
                canRemember: true,
                rememberLabel: "Always allow on vercel.com",
                canRememberGlobal: true,
                globalLabel: "Always allow everywhere",
                requireTouchID: false,
                icon: "person.badge.key.fill"
            )
        ) { _ in }
        return controller.populateApproval(in: host, request: req, queueExtra: 0, geo: fakeGeo, expanded: true)
    }
    let s2Secret = makeCentered { host in
        let req = InteractiveRequest(
            identity: demoAgents[0].identity,
            kind: .approve(
                title: "Paste GitHub token of the deploy bot → my-app/.env",
                detail: "Write GITHUB_TOKEN to .env",
                badge: "~/Projects/Shared-Tools/Universal-Computer-Use/Code/my-app/.env",
                canShow: false,
                canRemember: true,
                rememberLabel: "Always allow for ~/Projects/Shared-Tools/Universal-Computer-Use/Code/my-app/.env",
                canRememberGlobal: false,
                globalLabel: "",
                requireTouchID: false,
                icon: "key.fill"
            ),
            secretName: "GitHub token of the deploy bot"
        ) { _ in }
        return controller.populateApproval(in: host, request: req, queueExtra: 0, geo: fakeGeo, expanded: true)
    }
    let s2Delete = makeCentered { host in
        let req = InteractiveRequest(
            identity: demoAgents[0].identity,
            kind: .approve(
                title: "Delete a secret", detail: "", badge: "removed from the vault", canShow: false,
                canRemember: false, rememberLabel: "", canRememberGlobal: false, globalLabel: "",
                requireTouchID: false, icon: "trash.fill"
            ),
            secretName: "github.com"
        ) { _ in }
        return controller.populateApproval(in: host, request: req, queueExtra: 0, geo: fakeGeo, expanded: true)
    }
    let s3Compact = makeCentered { host in
        let req = InteractiveRequest(
            identity: demoAgents[1].identity,
            kind: .credential(
                kind: "login",
                title: "Sign in to github.com",
                subtitle: "Stored encrypted in UCU Vault · hidden from agent",
                badge: "github.com",
                usernameHint: "beto@company.test",
                canShow: true,
                defaultRemember: true,
                rememberLabel: "Remember for github.com",
                availableOAuth: ["Google", "Apple"],
                hasPasskey: true
            )
        ) { _ in }
        return controller.populateCredential(in: host, request: req, queueExtra: 0, geo: fakeGeo, expanded: false)
    }
    let s3 = makeCentered { host in
        let req = InteractiveRequest(
            identity: demoAgents[1].identity,
            kind: .credential(
                kind: "login",
                title: "Sign in to github.com",
                subtitle: "Stored encrypted in UCU Vault · hidden from agent",
                badge: "github.com",
                usernameHint: "beto@company.test",
                canShow: true,
                defaultRemember: true,
                rememberLabel: "Remember for github.com",
                availableOAuth: ["Google", "Apple"],
                hasPasskey: true
            )
        ) { _ in }
        return controller.populateCredential(in: host, request: req, queueExtra: 0, geo: fakeGeo, expanded: true)
    }

    var tabAgent = demoAgents[2]
    tabAgent.identity = AgentIdentity.from(["op": "agent_state", "harness": "Codex", "agent": "a1b2c3 · api",
                                            "color": "#2B9A66", "task_title": "Check webhook deliveries for the billing service"])
    tabAgent.take(PageHint(pictured: false, note: "In a tab of your Safari window"), namesApp: true)
    let p2 = makeCentered { host in
        controller.populateAgentHover(in: host, agents: demoAgents, selected: tabAgent, thumbnail: nil, geo: fakeGeo)
    }
    let demoRows: [[String: Any]] = [
        ["key": "accessibility", "name": "Accessibility", "state": "granted",
         "for": "reading apps and pressing in them", "grant": "", "pane": "x-apple.systempreferences:a"],
        ["key": "screen_recording", "name": "Screen Recording", "state": "missing", "for": "screenshots",
         "grant": "System Settings > Privacy & Security > Screen & System Audio Recording: turn on Terminal",
         "pane": "x-apple.systempreferences:b"],
        ["key": "automation_safari", "name": "Control of Safari", "state": "missing", "for": "the safari tool",
         "grant": "System Settings > Privacy & Security > Automation: under Terminal, turn on Safari",
         "pane": "x-apple.systempreferences:c"],
        ["key": "javascript_safari", "name": "Safari: Allow JavaScript from Apple Events", "state": "unknown",
         "for": "everything the safari tool does in a page",
         "grant": "Safari > Develop > Allow JavaScript from Apple Events. ucu can't read this setting"],
    ]
    let perm = makeCentered { host in
        controller.populatePermissions(
            in: host, card: PermissionCard(sessionId: "demo", identity: demoAgents[0].identity, host: "Terminal",
                                           rows: demoRows.map(PermissionRow.init)), geo: fakeGeo)
    }
    let which = makeCentered { host in
        let options: [[String: Any]] = [
            ["label": "beto@company.test", "detail": "Passkey", "icon": "person.badge.key.fill"],
            ["label": "beto@company.test", "detail": "Password", "icon": "key.fill"],
            ["label": "team@company.test", "detail": "Password, saved for id.company.test", "icon": "key.fill"],
        ]
        let req = InteractiveRequest(
            identity: demoAgents[0].identity,
            kind: .choose(title: "Which account?", badge: "app.company.test",
                          note: "Safari fills it at your touch. The agent never sees the password.",
                          options: options.map(ChoiceOption.init))
        ) { _ in }
        return controller.populateChoice(in: host, request: req, geo: fakeGeo)
    }
    let marks = makeCentered { host in
        let big: CGFloat = 44, small: CGFloat = 18, gap: CGFloat = 22, top: CGFloat = fakeGeo.notchHeight + 14
        let width = CGFloat(HarnessLogoView.known.count) * (big + gap) - gap
        for (index, harness) in HarnessLogoView.known.enumerated() {
            let x = CGFloat(index) * (big + gap)
            let tint = colorFromHex("#7C5CFF")
            let large = HarnessLogoView(harnessId: harness, tint: tint, size: big)
            large.setFrameOrigin(NSPoint(x: x + 36, y: small + 26))
            let little = HarnessLogoView(harnessId: harness, tint: tint, size: small)
            little.setFrameOrigin(NSPoint(x: x + 36 + (big - small) / 2, y: 12))
            host.addSubview(large)
            host.addSubview(little)
        }
        return CGSize(width: width + 48, height: top + big + small + 38)
    }
    let cards: [(String, String, CardPlacement, CGFloat)] = [
        ("1. Active Agent Cursors Piled Tight on Left of Notch (occasional subtle alive wiggle)",
         "Tightly stacked colored dart cursors; move near or glide across to cycle screens",
         .leftOnly(p0.0, p0.1, p0.2, p0.3), 124),
        ("2. Hover / Glide Preview — Symmetrical Under Notch, Bigger & Instant Pre-Warmed Live Screen",
         "Resting pile stays left-only; hovering expands symmetrically centered below notch with 120Hz proximity glide",
         .centered(p1.0, p1.1, p1.2), 404),
        ("2a. Hover preview of a page that no window of its own shows",
         "The box holds the page's name and where it is, never a picture of the user's own window",
         .centered(p2.0, p2.1, p2.2), 424),
        ("3. Passkey / Touch ID Split — minimal with biometric radar pulse & rose rim sweep",
         "Only Touch ID on the left and \"Please touch the key\" on the right; auto-collapses on tap",
         .centered(s1.0, s1.1, s1.2), 126),
        ("3a. Touch ID, waiting: the user's hands are busy, so the finger isn't read", "The mark is dim and breathes slowly",
         .centered(t0.0, t0.1, t0.2), 126),
        ("3b. Touch ID, ready: the finger is read now", "The mark pulses and sends out a ring, centred on it",
         .centered(t1.0, t1.1, t1.2), 126),
        ("3c. Touch ID, signing in: the sheet took the touch", "An arc turns around the mark",
         .centered(t2.0, t2.1, t2.2), 126),
        ("3d. Touch ID, done", "A check mark pops in, then the island closes",
         .centered(t3.0, t3.1, t3.2), 126),
        ("3e. A dialog of macOS's that only the user can answer", "It stays until the dialog is gone, then closes",
         .centered(d0.0, d0.1, d0.2), 126),
        ("4a. Quick Approval (Resting) — ONLY Google G logo on left, [✓ Allow] [✕] [⌄] on right",
         "Ultra-minimal single-liner; Allow is for this once; click ⌄ for Always and View",
         .asymmetric(54, s2.0, s2.1, s2.2), 126),
        ("4b. Quick Approval (Clicked ⌄) — Opens ∞ Always Everywhere + 👁 View Drawer",
         "Explicit click toggle (no accidental hover drops); toggle Always/Once or click View for frontmost tab",
         .centered(s2Hover.0, s2Hover.1, s2Hover.2), 166),
        ("4c. Secret to a New Destination: Names the Secret, Shows Where It Goes",
         "Opens with its second line, the name and the path, and never as a logo alone",
         .centered(s2Secret.0, s2Secret.1, s2Secret.2), 166),
        ("4d. Deleting a Secret: Names It, Never as a Logo Alone",
         "The same second line; it is asked each time, so there is nothing to choose",
         .centered(s2Delete.0, s2Delete.1, s2Delete.2), 166),
        ("5a. Compact Login Pill (Default) — Harness Logo on left, [Site Logo] Sign in ⌄ on right",
         "Takes zero vertical space over your app until you hover or click to expand",
         .asymmetric(52, s3Compact.0, s3Compact.1, s3Compact.2), 126),
        ("5b. Inline Vault Login (Hovered / Clicked) — One-Tap Google / Passkey + Apple Passwords",
         "Pick Google, Passkey, Passwords, or enter once — UCU remembers your preferred method per site forever",
         .centered(s3.0, s3.1, s3.2), 350),
        ("6. What ucu needs, at a chat's first start while something is missing",
         "It says what is granted and opens the pane for what isn't. It grants nothing and asks macOS for nothing",
         .centered(perm.0, perm.1, perm.2), 340),
        ("6a. Which account, where the browser has several saved for a site",
         "A click on a row is the answer. The site remembers it, and the next sign-in asks only for the touch",
         .centered(which.0, which.1, which.2), 260),
        ("7. Whose agent it is: the mark of each harness, as large as it gets and as small",
         "Claude Code, Cursor, Codex, opencode, Windsurf, and a harness with no mark of its own",
         .centered(marks.0, marks.1, marks.2), 230),
    ]

    let pad: CGFloat = 24, gap: CGFloat = 18
    let totalH = pad * 2 + cards.reduce(0) { $0 + $1.3 } + gap * CGFloat(cards.count - 1)
    let stageW = cardW + pad * 2
    let stage = StageView(frame: NSRect(x: 0, y: 0, width: stageW, height: totalH))
    stage.wantsLayer = true

    var curY = totalH - pad
    for (cap, sub, placement, cardH) in cards {
        curY -= cardH
        let screenTop = cardH - 46
        let islandRect: NSRect
        let backdrop: IslandBackdropView
        switch placement {
        case let .centered(w, h, view):
            islandRect = NSRect(x: round((cardW - w) / 2), y: screenTop - h, width: w, height: h)
            backdrop = view
        case let .leftOnly(leftExtra, fullW, h, view):
            let notchLeft = (cardW - fakeGeo.notchWidth) / 2
            islandRect = NSRect(x: round(notchLeft - leftExtra - 12), y: screenTop - h, width: fullW, height: h)
            backdrop = view
        case let .asymmetric(leftExtra, fullW, h, view):
            let notchLeft = (cardW - fakeGeo.notchWidth) / 2
            islandRect = NSRect(x: round(notchLeft - leftExtra - 12), y: screenTop - h, width: fullW, height: h)
            backdrop = view
        }
        let card = MacBarCard(frame: NSRect(x: pad, y: curY, width: cardW, height: cardH),
                              caption: cap, subcaption: sub, islandRect: islandRect, islandBackdrop: backdrop)
        stage.addSubview(card)
        curY -= gap
    }

    // Attach to an offscreen window so CoreAnimation layers + AppKit controls render identically at 2x Retina.
    let win = NSWindow(contentRect: stage.frame, styleMask: [.borderless], backing: .buffered, defer: false)
    win.contentView = stage
    stage.layoutSubtreeIfNeeded()
    stage.displayIfNeeded()

    let scale = 2
    let pxW = Int(stageW) * scale, pxH = Int(totalH) * scale
    guard let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: pxW, pixelsHigh: pxH,
        bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
        colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
    ) else { fail("could not allocate bitmap") }
    rep.size = stage.frame.size
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    stage.cacheDisplay(in: stage.bounds, to: rep)
    NSGraphicsContext.restoreGraphicsState()

    guard let png = rep.representation(using: .png, properties: [:]) else { fail("png encoding failed") }
    do {
        try png.write(to: URL(fileURLWithPath: outputPath))
        print("rendered \(outputPath) (\(pxW)x\(pxH))")
        exit(0)
    } catch {
        fail("could not write \(outputPath): \(error.localizedDescription)")
    }
}

// MARK: - Entry Point

let args = Array(CommandLine.arguments.dropFirst())
guard let command = args.first else {
    fail("usage: ucu-island serve | version | vault <list|add|remove> | demo <passkey|approve|login|toast|permissions> | render-preview <out.png> | self-test")
}
switch command {
case "serve":
    IslandDaemon().run()
case "version":
    print(VERSION)
case "vault":
    cliVault(Array(args.dropFirst()))
case "demo":
    runDemo(args.dropFirst().first ?? "approve")
case "render-preview":
    guard args.count >= 2 else { fail("usage: ucu-island render-preview <output.png>") }
    renderPreview(to: args[1])
case "self-test":
    selfTest()
default:
    fail("unknown command \(command)")
}
