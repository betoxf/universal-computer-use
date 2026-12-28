// ucu-window: windows and quiet launches for ucu.
//
// This helper uses the Accessibility API to list an app's windows
// and to make one of them the main window (optionally leaving full screen first).
//
//   ucu-window list [app]
//   ucu-window focus <app> <title substring> [--unfullscreen] [--activate]
//   ucu-window unfullscreen <app> <title substring>
//   ucu-window press <app> <shortcut such as cmd+shift+t>
//   ucu-window menu <app> <path such as "File > New Window">
//   ucu-window watch
//
// <app> is a display name or bundle id of a running app; `list` without one covers every app.
// `focus` un-minimizes the window and makes it the app's main window; it shows the app and brings
// it to the front only with --activate, onto the user's screen if it was out of sight, and then it
// is no failure that another window stays the app's main one. `press` runs
// the menu command a shortcut stands for, and `menu` the one at a path, which work on an app in the
// background, even a hidden one. `watch` is what the server runs next to the engine: see Watcher.
// Needs Accessibility permission for the process that runs it (Claude Code).
// Build: `ucu install` (swiftc -O native/ucu-window.swift -o ~/.local/bin/ucu-window)
import AppKit
import ApplicationServices

func fail(_ message: String, _ code: Int32 = 1) -> Never {
    FileHandle.standardError.write((message + "\n").data(using: .utf8)!)
    exit(code)
}

func attribute<T>(_ element: AXUIElement, _ name: String) -> T? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success else { return nil }
    return value as? T
}

func frame(_ window: AXUIElement) -> String {
    var origin = CGPoint.zero, size = CGSize.zero
    if let value: AXValue = attribute(window, kAXPositionAttribute) { AXValueGetValue(value, .cgPoint, &origin) }
    if let value: AXValue = attribute(window, kAXSizeAttribute) { AXValueGetValue(value, .cgSize, &size) }
    return "\(Int(origin.x)),\(Int(origin.y)) \(Int(size.width))x\(Int(size.height))"
}

// The same as app_key in ucu-proxy.py: case and invisible marks (WhatsApp's name starts with one) don't count.
func key(_ name: String) -> String {
    let visible = name.unicodeScalars.filter { $0.properties.generalCategory != .format }
    return String(String.UnicodeScalarView(visible)).trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
}

func matching(_ query: String) -> NSRunningApplication? {
    let wanted = key(query)
    guard !wanted.isEmpty else { return nil }  // an app without a bundle id has an empty one too
    // No name means ucu's own notch app, where the user answers what agents ask them. The server refuses its name, and
    // this holds for one that the server reads differently.
    let all = NSWorkspace.shared.runningApplications.filter { $0.executableURL?.lastPathComponent != "ucu-island" }
    let apps = all.filter {
        key($0.bundleIdentifier ?? "") == wanted || key($0.localizedName ?? "") == wanted
            || key($0.bundleURL?.path ?? "") == wanted
    }
    if let app = apps.first(where: { $0.activationPolicy == .regular }) ?? apps.first { return app }
    // An app's file can have another name than the one it shows (DeviceHub.app is "Device Hub"), and look and act
    // know it by either. A program's name counts only when one running app has it, as many apps run the same one.
    let filed = all.filter { key($0.bundleURL?.deletingPathExtension().lastPathComponent ?? "") == wanted }
    if let app = filed.first(where: { $0.activationPolicy == .regular }) ?? filed.first { return app }
    let programs = all.filter { key($0.executableURL?.lastPathComponent ?? "") == wanted }
    return programs.count == 1 ? programs[0] : nil
}

func runningApp(_ query: String) -> NSRunningApplication {
    guard let app = matching(query) else { fail("No running app named or with bundle id \"\(query)\".") }
    return app
}

func requireTrust() {
    guard AXIsProcessTrusted() else {
        fail("Accessibility permission is missing for the process running this helper "
            + "(System Settings > Privacy & Security > Accessibility).", 3)
    }
}

func appElement(_ pid: pid_t) -> AXUIElement {
    let element = AXUIElementCreateApplication(pid)
    AXUIElementSetMessagingTimeout(element, 1)  // a busy app must not hold up the others
    return element
}

func windows(of app: NSRunningApplication) -> (AXUIElement, [AXUIElement]) {
    requireTrust()
    let element = appElement(app.processIdentifier)
    let list: [AXUIElement] = attribute(element, kAXWindowsAttribute) ?? []
    return (element, list)
}

func isMain(_ window: AXUIElement, of element: AXUIElement) -> Bool {
    (attribute(element, kAXMainWindowAttribute) as AXUIElement?).map { CFEqual($0, window) } ?? false
}

func title(_ window: AXUIElement) -> String { attribute(window, kAXTitleAttribute) ?? "" }
func flag(_ window: AXUIElement, _ name: String) -> Bool { (attribute(window, name) as Bool?) ?? false }

// A hidden app reports all its windows as dialogs, so that says nothing there.
func kind(of window: AXUIElement, in app: NSRunningApplication) -> String? {
    switch attribute(window, kAXSubroleAttribute) as String? {
    case _ where app.isHidden: return nil
    case kAXDialogSubrole, kAXSystemDialogSubrole: return "dialog"
    case kAXFloatingWindowSubrole, kAXSystemFloatingWindowSubrole: return "panel"
    default: return nil
    }
}

func printWindows(of app: NSRunningApplication, element: AXUIElement, list: [AXUIElement]) {
    let main: AXUIElement? = attribute(element, kAXMainWindowAttribute)
    let notes = (app.isActive ? ", active" : "") + (app.isHidden ? ", hidden" : "")
    print("\(app.localizedName ?? "?") (\(app.bundleIdentifier ?? "?"), pid \(app.processIdentifier)\(notes))")
    for (index, window) in list.enumerated() {
        let marks = [main.map { CFEqual($0, window) } ?? false ? "main" : nil, kind(of: window, in: app),
                     flag(window, kAXMinimizedAttribute) ? "minimized" : nil,
                     flag(window, "AXFullScreen") ? "fullscreen" : nil, frame(window)]
        print("[\(index)] \"\(title(window))\" " + marks.compactMap { $0 }.joined(separator: " "))
    }
}

// MARK: where the user is

// What the window server knows of Spaces. These calls aren't public, so each is looked up, and where one is missing
// nothing is said of Spaces.
enum Spaces {
    private static func found<T>(_ name: String, as type: T.Type) -> T? {
        dlsym(UnsafeMutableRawPointer(bitPattern: -2), name).map { unsafeBitCast($0, to: type) }
    }
    private static let connection = found("CGSMainConnectionID", as: (@convention(c) () -> Int32).self)
    private static let managed = found("CGSCopyManagedDisplaySpaces",
                                       as: (@convention(c) (Int32) -> Unmanaged<CFArray>?).self)
    private static let forWindows = found("CGSCopySpacesForWindows",
                                          as: (@convention(c) (Int32, Int32, CFArray) -> Unmanaged<CFArray>?).self)

    struct Layout {
        var desktops = 0
        var fullScreen = [Int]()  // the user's full-screen Spaces, in their order
        var showing = Set<Int>()  // the Space each of the user's displays shows
        var all = Set<Int>()
    }

    // The Spaces of the user's displays. An agent's desktop has Spaces of its own, which aren't theirs.
    static func layout() -> Layout? {
        guard let connection, let managed,
              let displays = managed(connection())?.takeRetainedValue() as? [[String: Any]] else { return nil }
        let agents = agentDisplays()
        var layout = Layout()
        for display in displays where !agents.contains(display["Display Identifier"] as? String ?? "") {
            if let now = (display["Current Space"] as? [String: Any])?["ManagedSpaceID"] as? Int {
                layout.showing.insert(now)
            }
            for space in display["Spaces"] as? [[String: Any]] ?? [] {
                guard let id = space["ManagedSpaceID"] as? Int else { continue }
                layout.all.insert(id)
                if space["type"] as? Int == 4 { layout.fullScreen.append(id) } else { layout.desktops += 1 }
            }
        }
        return layout
    }

    static func agentDisplays() -> Set<String> {
        var count: UInt32 = 0
        var displays = [CGDirectDisplayID](repeating: 0, count: 32)
        guard CGGetActiveDisplayList(32, &displays, &count) == .success else { return [] }
        let agents = displays.prefix(Int(count)).filter { CGDisplayVendorNumber($0) == AgentDesktop.vendor }
        return Set(agents.compactMap { display in
            CGDisplayCreateUUIDFromDisplayID(display).map { CFUUIDCreateString(nil, $0.takeRetainedValue()) as String }
        })
    }

    static func of(window number: Int) -> [Int] {
        guard let connection, let forWindows else { return [] }
        return forWindows(connection(), 7, [number] as CFArray)?.takeRetainedValue() as? [Int] ?? []
    }
}

// Every window the window server has. It takes 15 ms, so it is read only where there is more than one Space.
func allWindows() -> [[String: Any]] {
    CGWindowListCopyWindowInfo([.optionAll, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
}

// An app goes by several names, and the deny list may give any of them. One that can't be read denies every app, as
// it does everywhere else.
func isDenied(_ app: NSRunningApplication, by deny: Set<String>?) -> Bool {
    guard let deny else { return true }
    let info = app.bundleURL.flatMap { Bundle(url: $0) }?.infoDictionary
    let names = [app.localizedName, app.bundleIdentifier, app.bundleURL?.deletingPathExtension().lastPathComponent,
                 info?["CFBundleName"] as? String, info?["CFBundleDisplayName"] as? String]
    return !Set(names.compactMap { $0 }.map(key)).isDisjoint(with: deny)
}

// Whether the user is typing, doing something else, or how long they have done nothing.
func userActivity() -> String {
    let key = CGEventSource.secondsSinceLastEventType(.hidSystemState, eventType: .keyDown)
    let any = CGEventSource.secondsSinceLastEventType(.hidSystemState, eventType: CGEventType(rawValue: ~0)!)
    if key < 2 { return "typing" }
    if any < 2 { return "active" }
    return any < 90 ? "idle \(Int(any)) s" : "idle \(Int(any / 60)) min"
}

// The user's Spaces in a few words: how many desktops, which apps are in full screen, and what they are looking at.
func spacesLine(_ layout: Spaces.Layout, windows: [[String: Any]]) -> String {
    var apps = [Int: [String]]()
    if !layout.fullScreen.isEmpty {
        for window in windows where (window[kCGWindowLayer as String] as? Int) == 0 {
            guard let number = window[kCGWindowNumber as String] as? Int,
                  let owner = window[kCGWindowOwnerName as String] as? String,
                  let bounds = window[kCGWindowBounds as String] as? [String: CGFloat],
                  (bounds["Height"] ?? 0) > 100 else { continue }  // not the strip a full-screen app keeps for its toolbar
            for space in Spaces.of(window: number) where layout.fullScreen.contains(space) {
                if !(apps[space] ?? []).contains(owner) { apps[space, default: []].append(owner) }
            }
        }
    }
    func name(_ space: Int) -> String { apps[space].map { $0.joined(separator: " + ") } ?? "an app" }
    var said = "Spaces: \(layout.desktops) desktop\(layout.desktops == 1 ? "" : "s")"
    if !layout.fullScreen.isEmpty { said += ", full screen: " + layout.fullScreen.map(name).joined(separator: ", ") }
    let shown = layout.fullScreen.filter(layout.showing.contains)
    return said + (shown.isEmpty ? "; showing a desktop" : "; showing full screen (\(shown.map(name).joined(separator: ", ")))")
}

// What the user is doing, in a line: the app and window they are in, whether they type, and their Spaces. The title
// of a window is left out for an app on the deny list.
func userLine(deny: Set<String>?, layout: Spaces.Layout?, windows: [[String: Any]]) -> String? {
    guard let app = NSWorkspace.shared.frontmostApplication else { return nil }
    var said = "User: in \(app.localizedName ?? "an app")"
    if !isDenied(app, by: deny) {
        let element = AXUIElementCreateApplication(app.processIdentifier)
        AXUIElementSetMessagingTimeout(element, 0.3)  // a busy app must not hold up the list
        let window: AXUIElement? = attribute(element, kAXFocusedWindowAttribute)
            ?? attribute(element, kAXMainWindowAttribute)
        if let name = window.map(title), !name.isEmpty { said += ", window \"\(name.prefix(80))\"" }
    }
    return said + ", " + userActivity() + (layout.map { ". " + spacesLine($0, windows: windows) } ?? "") + "."
}

// The displays, as x, y, width, height and whether each is an agent's desktop: the server tells from them where a
// listed window is. `list` itself would have to connect to the display system for it, which took 27 ms.
func screens() -> [[Any]] {
    var count: UInt32 = 0
    var displays = [CGDirectDisplayID](repeating: 0, count: 32)
    guard CGGetActiveDisplayList(32, &displays, &count) == .success else { return [] }
    return displays.prefix(Int(count)).map { display in
        let bounds = CGDisplayBounds(display)
        return [Int(bounds.minX), Int(bounds.minY), Int(bounds.width), Int(bounds.height),
                CGDisplayVendorNumber(display) == AgentDesktop.vendor]
    }
}

// The windows of an app on a Space the user isn't looking at, such as one in full screen: the app's own list leaves
// them out. They are told by their titles, which the window server gives only with Screen Recording permission.
func windowsElsewhere(of app: NSRunningApplication, layout: Spaces.Layout, windows: [[String: Any]]) -> [String] {
    let listed: [AXUIElement] = attribute(appElement(app.processIdentifier), kAXWindowsAttribute) ?? []
    let known = Set(listed.map(title))
    var lines = [String]()
    for window in windows where (window[kCGWindowOwnerPID as String] as? pid_t) == app.processIdentifier {
        guard (window[kCGWindowLayer as String] as? Int) == 0,
              !((window[kCGWindowIsOnscreen as String] as? Bool) ?? false),
              let number = window[kCGWindowNumber as String] as? Int,
              let name = window[kCGWindowName as String] as? String, !name.isEmpty, !known.contains(name) else { continue }
        let spaces = Spaces.of(window: number)
        guard !spaces.isEmpty, layout.showing.isDisjoint(with: spaces), !layout.all.isDisjoint(with: spaces) else { continue }
        let full = layout.fullScreen.contains(where: spaces.contains) ? "fullscreen " : ""
        let line = "\(app.localizedName ?? "?"): \"\(name)\" \(full)other-space"
        if !lines.contains(line) { lines.append(line) }
    }
    return lines
}

func find(_ query: String, in list: [AXUIElement]) -> AXUIElement {
    let matches = list.filter { title($0).localizedCaseInsensitiveContains(query) }
    if matches.count == 1 { return matches[0] }
    if let exact = matches.first(where: { title($0).caseInsensitiveCompare(query) == .orderedSame }) { return exact }
    let titles = list.map { "\"\(title($0))\"" }.joined(separator: ", ")
    fail(matches.isEmpty ? "No window title contains \"\(query)\". Windows: \(titles)"
                         : "\(matches.count) windows match \"\(query)\"; be more specific. Windows: \(titles)", 2)
}

func leaveFullScreen(_ window: AXUIElement) {
    guard flag(window, "AXFullScreen") else { return }
    AXUIElementSetAttributeValue(window, "AXFullScreen" as CFString, kCFBooleanFalse)
    for _ in 0..<40 where flag(window, "AXFullScreen") { usleep(100_000) }  // the animation takes ~1 s
    usleep(300_000)
}

// What the window server knows about one window, without the cost of listing them all.
func windowInfo(_ id: CGWindowID) -> [String: Any]? {
    var pointer = UnsafeRawPointer(bitPattern: UInt(id))
    guard let list = CFArrayCreate(kCFAllocatorDefault, &pointer, 1, nil) else { return nil }
    return (CGWindowListCreateDescriptionFromArray(list) as? [[String: Any]])?.first
}

func bounds(of window: [String: Any]) -> CGRect {
    (window[kCGWindowBounds as String] as? NSDictionary).flatMap { CGRect(dictionaryRepresentation: $0) } ?? .null
}

func color(_ hex: String) -> NSColor? {
    guard let value = UInt32(hex.dropFirst(), radix: 16) else { return nil }
    return NSColor(srgbRed: CGFloat(value >> 16 & 255) / 255, green: CGFloat(value >> 8 & 255) / 255,
                   blue: CGFloat(value & 255) / 255, alpha: 1)
}

func emit(_ message: [String: Any]) {
    guard var line = try? JSONSerialization.data(withJSONObject: message) else { return }
    line.append(10)
    line.withUnsafeBytes { _ = fwrite($0.baseAddress, 1, $0.count, stdout) }
    fflush(stdout)
}

func applicationURL(_ query: String) -> URL? {
    if query.hasPrefix("/") {
        let url = URL(fileURLWithPath: query)
        return (try? url.resourceValues(forKeys: [.isApplicationKey]).isApplication) == true ? url : nil
    }
    if let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: query) { return url }
    return NSWorkspace.shared.fullPath(forApplication: query).map(URL.init(fileURLWithPath:))
}

// What a person would read first in a window: its text and its buttons, within a budget, because a web page
// can hold thousands of elements.
func contents(of window: AXUIElement) -> (text: String, buttons: [String]) {
    let controls: Set<String> = [kAXCloseButtonSubrole, kAXMinimizeButtonSubrole, kAXZoomButtonSubrole,
                                 kAXFullScreenButtonSubrole]
    var texts = [String](), buttons = [String](), queue = [window], visited = 0, length = 0
    while visited < queue.count, visited < 300, length < 300 {
        let element = queue[visited]
        visited += 1
        let role: String = attribute(element, kAXRoleAttribute) ?? ""
        if role == kAXStaticTextRole, let value: String = attribute(element, kAXValueAttribute), !value.isEmpty,
           !texts.contains(value) {
            texts.append(value)
            length += value.count
        } else if role == kAXButtonRole, let name: String = attribute(element, kAXTitleAttribute), !name.isEmpty,
                  !controls.contains(attribute(element, kAXSubroleAttribute) ?? ""), !buttons.contains(name) {
            buttons.append(name)  // those without a title are toolbar icons, not answers to a question
        }
        queue += attribute(element, kAXChildrenAttribute) as [AXUIElement]? ?? []
    }
    return (texts.joined(separator: " "), Array(buttons.prefix(6)))
}

// A display only an agent uses, placed so that it touches the user's screens at a corner at most. Windows on it are
// on screen for macOS, so they render and take clicks by position, but nobody sees them. When it goes away, macOS
// moves them back to where they were. The classes are private, so they are looked up at run time: without them
// `open()` returns false and a launch that needs a private display stops.
final class AgentDesktop {
    static let width: UInt = 1920, height: UInt = 1200, slots = 1...8, vendor: UInt32 = 0x55C1
    static let modeSelector = NSSelectorFromString("initWithWidth:height:refreshRate:")
    static let settle = 0.6

    var display: NSObject?  // the display lasts as long as this object
    var made = Date.distantFuture
    var slot: UInt32?

    // Screens are remembered by serial number, so reusing a few numbers keeps macOS's list of them short.
    // Whether a place is on an agent's desktop, or on no screen at all, where nobody would see it.
    static func isOutOfSight(_ point: CGPoint) -> Bool {
        var display: CGDirectDisplayID = 0
        var count: UInt32 = 0
        guard CGGetDisplaysWithPoint(point, 1, &display, &count) == .success, count > 0 else { return true }
        return CGDisplayVendorNumber(display) == vendor
    }

    // Whether a place is on an agent's desktop: on no screen, a window may be one the user is moving.
    static func holds(_ point: CGPoint) -> Bool {
        var display: CGDirectDisplayID = 0
        var count: UInt32 = 0
        return CGGetDisplaysWithPoint(point, 1, &display, &count) == .success && count > 0
            && CGDisplayVendorNumber(display) == vendor
    }

    func takeSlot() -> UInt32? {
        // Chats with different home directories have different locks but share WindowServer.
        var displays = [CGDirectDisplayID](repeating: 0, count: 32)
        var count: UInt32 = 0
        guard CGGetOnlineDisplayList(32, &displays, &count) == .success else { return nil }
        let used = displays.prefix(Int(count)).filter { CGDisplayVendorNumber($0) == Self.vendor }
            .map { CGDisplaySerialNumber($0) }
        let folder = NSHomeDirectory() + "/Library/Application Support/ucu"
        try? FileManager.default.createDirectory(atPath: folder, withIntermediateDirectories: true)
        for slot in Self.slots where !used.contains(UInt32(slot)) {
            let lock = Darwin.open("\(folder)/desktop-\(slot).lock", O_CREAT | O_RDWR, 0o600)
            if lock >= 0, flock(lock, LOCK_EX | LOCK_NB) == 0 {  // the file stays open: the lock goes with this process
                self.slot = UInt32(slot)
                return self.slot
            }
            close(lock)
        }
        return nil
    }

    func make() -> NSObject? {
        guard let descriptor = (NSClassFromString("CGVirtualDisplayDescriptor") as? NSObject.Type)?.init(),
              let settings = (NSClassFromString("CGVirtualDisplaySettings") as? NSObject.Type)?.init(),
              let displayClass = NSClassFromString("CGVirtualDisplay") as AnyObject?,
              let modeClass: AnyClass = NSClassFromString("CGVirtualDisplayMode"),
              let implementation = class_getMethodImplementation(modeClass, Self.modeSelector),
              let serial = slot ?? takeSlot() else { return nil }
        descriptor.setValue("UCU Agent Desktop", forKey: "name")
        descriptor.setValue(Self.width * 2, forKey: "maxPixelsWide")
        descriptor.setValue(Self.height * 2, forKey: "maxPixelsHigh")
        descriptor.setValue(NSValue(size: NSSize(width: 520, height: 325)), forKey: "sizeInMillimeters")
        descriptor.setValue(Self.vendor, forKey: "productID")
        descriptor.setValue(Self.vendor, forKey: "vendorID")
        descriptor.setValue(serial, forKey: "serialNum")
        descriptor.setValue(DispatchQueue.main, forKey: "queue")
        typealias ModeInit = @convention(c) (AnyObject, Selector, UInt, UInt, Double) -> Unmanaged<AnyObject>
        let allocated = (modeClass as AnyObject).perform(NSSelectorFromString("alloc")).takeUnretainedValue()
        let start = unsafeBitCast(implementation, to: ModeInit.self)
        let mode = start(allocated, Self.modeSelector, Self.width, Self.height, 30)
        settings.setValue(1, forKey: "hiDPI")  // screenshots and coordinates assume Retina
        settings.setValue([mode.takeUnretainedValue()], forKey: "modes")
        typealias Apply = @convention(c) (AnyObject, Selector, AnyObject) -> Bool
        let apply = NSSelectorFromString("applySettings:")
        let blank: AnyObject = displayClass.perform(NSSelectorFromString("alloc")).takeUnretainedValue()
        guard let made = blank.perform(NSSelectorFromString("initWithDescriptor:"), with: descriptor),
              let display = made.takeUnretainedValue() as? NSObject,
              let method = class_getMethodImplementation(type(of: display), apply),
              unsafeBitCast(method, to: Apply.self)(display, apply, settings) else { return nil }
        return display
    }

    func open() -> Bool {
        if display == nil {
            display = make()
            made = Date()
            guard let id = displayID else { return false }
            var configuration: CGDisplayConfigRef?
            CGBeginDisplayConfiguration(&configuration)
            CGConfigureDisplayOrigin(configuration, id, -6000, -6000)  // macOS moves it next to the others, at a corner
            CGCompleteDisplayConfiguration(configuration, .forSession)
        }
        return displayID != nil
    }

    // Where the desktop is, in the coordinates windows use.
    var bounds: CGRect? { displayID.map(CGDisplayBounds).flatMap { $0.width > 0 ? $0 : nil } }

    var displayID: CGDirectDisplayID? { (display?.value(forKey: "displayID") as? NSNumber)?.uint32Value }

    // Apps hear about a new display a moment after macOS shows it. Until then, one that gets a window moved there
    // brings it back to a screen it knows, in part onto the user's. A display that was just made also starts out on
    // top of the user's screen, so a window sent there before macOS moves it aside would land in front of them.
    var isReady: Bool {
        -made.timeIntervalSinceNow > Self.settle && isApart && NSScreen.screens.contains {
            ($0.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)?.uint32Value == displayID
        }
    }

    var isApart: Bool {
        guard let id = displayID, let area = bounds else { return false }
        var count: UInt32 = 0
        var displays = [CGDirectDisplayID](repeating: 0, count: 32)
        guard CGGetActiveDisplayList(32, &displays, &count) == .success else { return false }
        return displays.prefix(Int(count)).allSatisfy { $0 == id || !CGDisplayBounds($0).intersects(area) }
    }
}

// The agent's own cursor, one per chat in its color. The server says where each action lands. It stays just above the
// window it is working on, so the user's front windows cover it, and it takes no clicks.
final class AgentCursor {
    static let size: CGFloat = 126, tick = 1.0 / 120, linger = 20.0, fadeTime = 0.25
    static let bend: CGFloat = 0.16, tiltLimit: CGFloat = 0.42, tiltEase = 0.07, restHeading = 3 * CGFloat.pi / 4
    static let tabDepth = 10, tabSearch = 150, tabSearchPause = 2.0

    var color: NSColor?  // comes from the server
    var timer: Timer?
    var panel: NSPanel?
    let arrow = CAShapeLayer()
    var restAt = Date.distantFuture, lastStep = Date()
    var target: CGWindowID?  // the window under the cursor, which it stays just above
    var tab: AXUIElement?  // that window's selected tab as the cursor came, in a window that has tabs
    var searched = Date.distantPast
    var ticks = 0
    var position: CGPoint?, velocity = CGPoint.zero, tilt: CGFloat = 0
    var path: (start: CGPoint, control: CGPoint, end: CGPoint, began: Date, time: Double, moving: Bool)?

    func move(to point: CGPoint, over apps: [NSRunningApplication], busy: @escaping () -> Bool) {
        guard color != nil, !AgentDesktop.isOutOfSight(point), let window = topWindow(at: point, of: apps) else { return }
        restAt = Date() + Self.linger
        head(to: point, over: window, Date())
        guard timer == nil else { return }
        lastStep = Date()
        timer = Timer.scheduledTimer(withTimeInterval: Self.tick, repeats: true) { [self] _ in step(busy: busy()) }
    }

    func rest() { restAt = Date() }

    func step(busy: Bool) {
        let now = Date(), elapsed = now.timeIntervalSince(lastStep)
        lastStep = now
        ticks += 1
        if busy { restAt = now + Self.linger }
        glide(now, elapsed)
        if ticks % 30 == 0 { keepInPlace() }
        if let panel, position != nil, now >= restAt {
            panel.alphaValue -= elapsed / Self.fadeTime
            if panel.alphaValue <= 0 {
                panel.orderOut(nil)
                position = nil
                path = nil
                target = nil
                tab = nil
            }
        }
        if position == nil {
            timer?.invalidate()
            timer = nil
        }
    }

    // The frontmost window of the apps this chat drives at that point. A hidden app has none, so it shows no cursor.
    func topWindow(at point: CGPoint, of apps: [NSRunningApplication]) -> [String: Any]? {
        let pids = Set(apps.map { Int($0.processIdentifier) })
        let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
            as? [[String: Any]] ?? []
        return list.first {
            pids.contains($0[kCGWindowOwnerPID as String] as? Int ?? 0) && bounds(of: $0).contains(point)
        }
    }

    func head(to end: CGPoint, over window: [String: Any], _ now: Date) {
        let panel = panel ?? makePanel()
        let number = window[kCGWindowNumber as String] as? CGWindowID
        // A step lands in the tab that shows, so the tab is found as the cursor comes and never later, when the tab
        // that shows may be another. A window without tabs can get them, so it is searched again after a while.
        if number != target || (tab == nil ? now.timeIntervalSince(searched) > Self.tabSearchPause : !tabShows()) {
            tab = Self.selectedTab(of: window)
            searched = now
        }
        target = number
        panel.level = NSWindow.Level(rawValue: window[kCGWindowLayer as String] as? Int ?? 0)
        panel.alphaValue = 1
        guard let start = position else {
            position = end
            place(panel, at: end)
            keepInPlace()
            return
        }
        let dx = end.x - start.x, dy = end.y - start.y, distance = hypot(dx, dy)
        guard distance > 0.5 else { return }
        let time = min(0.55, 0.2 + Double(distance) / 1800)
        var control: CGPoint
        let moving = path != nil
        if moving {  // already on its way: it leaves at the speed it has, so the turn is a curve and not a corner
            let lead = CGFloat(time) / 4
            control = CGPoint(x: start.x + velocity.x * lead, y: start.y + velocity.y * lead)
        } else {  // a hand swings on an arc, so the path bows upward, or to the right when it goes straight up or down
            var side = CGPoint(x: dy / distance, y: -dx / distance)
            if side.y > 0.01 || (abs(side.y) <= 0.01 && side.x < 0) { side = CGPoint(x: -side.x, y: -side.y) }
            control = CGPoint(x: (start.x + end.x) / 2 + side.x * distance * Self.bend * 2,
                              y: (start.y + end.y) / 2 + side.y * distance * Self.bend * 2)
        }
        path = (start, control, end, now, time, moving)
    }

    func glide(_ now: Date, _ elapsed: Double) {
        guard let panel, let old = position else { return }
        var turn: CGFloat = 0
        if let path {
            let t = min(1, CGFloat(now.timeIntervalSince(path.began) / path.time))
            let u = path.moving ? t * (2 - t) : t * t * (3 - 2 * t)  // from rest it eases in as well as out
            let v = 1 - u
            let next = CGPoint(x: v * v * path.start.x + 2 * v * u * path.control.x + u * u * path.end.x,
                               y: v * v * path.start.y + 2 * v * u * path.control.y + u * u * path.end.y)
            if elapsed > 0 { velocity = CGPoint(x: (next.x - old.x) / elapsed, y: (next.y - old.y) / elapsed) }
            position = next
            place(panel, at: next)
            if t >= 1 {
                self.path = nil
                velocity = .zero
            }
            // It leans toward where it is going, more the faster it goes. Screen y grows downward, the layer's upward.
            let speed = hypot(velocity.x, velocity.y)
            if speed > 1 {
                var away = atan2(-velocity.y, velocity.x) - Self.restHeading
                away = atan2(sin(away), cos(away))
                turn = max(-Self.tiltLimit, min(Self.tiltLimit, away * 0.5)) * min(1, speed / 900)
            }
        }
        tilt += (turn - tilt) * CGFloat(1 - exp(-elapsed / Self.tiltEase))
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        arrow.setAffineTransform(CGAffineTransform(rotationAngle: tilt))
        CATransaction.commit()
    }

    func place(_ panel: NSPanel, at point: CGPoint) {
        let height = NSScreen.screens.first?.frame.height ?? 0  // window coordinates count from its top, these from its bottom
        panel.setFrameOrigin(NSPoint(x: point.x - Self.size / 2, y: height - point.y - Self.size / 2))
    }

    // The window under it may have come forward or gone to another Space since, or show another tab.
    func keepInPlace() {
        guard let panel, let target else { return }
        if let window = windowInfo(target), window[kCGWindowIsOnscreen as String] as? Bool == true, tabShows() {
            panel.order(.above, relativeTo: Int(target))
        } else {
            panel.orderOut(nil)
        }
    }

    // The agent works in one tab of a window, such as a page in the user's browser window. Once the user goes to
    // another tab the cursor would point at their page, so it shows only while its tab does, and again when they
    // come back. An app too busy to answer isn't asked again.
    func tabShows() -> Bool {
        guard let tab else { return true }
        var value: CFTypeRef?
        switch AXUIElementCopyAttributeValue(tab, kAXValueAttribute as CFString, &value) {
        case .success: return (value as? NSNumber)?.boolValue == true
        case .cannotComplete:
            self.tab = nil
            return true
        default: return false  // the tab was closed
        }
    }

    // The selected tab of a window that has tabs. The window's own tabs are near its top, so the search goes level by
    // level, stops at the first element that doesn't answer, and leaves web content out: a page can have tabs too.
    static func selectedTab(of window: [String: Any]) -> AXUIElement? {
        guard let pid = window[kCGWindowOwnerPID as String] as? Int else { return nil }
        let place = bounds(of: window).origin
        let all: [AXUIElement] = attribute(appElement(pid_t(pid)), kAXWindowsAttribute) ?? []
        guard let found = all.first(where: { window in
            Watcher.frame(of: window).map { abs($0.minX - place.x) < 2 && abs($0.minY - place.y) < 2 } ?? false
        }) else { return nil }
        var level = [found], seen = 0
        for _ in 0..<tabDepth {
            var next = [AXUIElement]()
            for element in level {
                seen += 1
                guard seen <= tabSearch, let role: String = attribute(element, kAXRoleAttribute) else { return nil }
                if role == "AXWebArea" { continue }
                if role == kAXRadioButtonRole, (attribute(element, kAXSubroleAttribute) as String?) == "AXTabButton" {
                    if (attribute(element, kAXValueAttribute) as NSNumber?)?.boolValue == true { return element }
                    continue
                }
                next += attribute(element, kAXChildrenAttribute) as [AXUIElement]? ?? []
            }
            level = next
        }
        return nil
    }

    func makePanel() -> NSPanel {
        NSApplication.shared.setActivationPolicy(.accessory)  // no Dock icon, and it never becomes the active app
        let size = Self.size, bounds = NSRect(x: 0, y: 0, width: size, height: size)
        let panel = NSPanel(contentRect: bounds, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered,
                            defer: false)
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = false
        panel.ignoresMouseEvents = true
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .transient, .ignoresCycle]
        let view = NSView(frame: bounds)
        view.wantsLayer = true
        panel.contentView = view
        let tint = color ?? .gray
        let shadow = CAGradientLayer()  // a soft shadow that fades out at about 33 points
        shadow.type = .radial
        shadow.frame = bounds
        shadow.startPoint = CGPoint(x: 0.5, y: 0.5)
        shadow.endPoint = CGPoint(x: 1, y: 1)
        shadow.colors = [0.8, 0.65, 0.44, 0.22, 0.08, 0.02, 0].map { tint.withAlphaComponent($0).cgColor }
        shadow.locations = [0, 0.14, 0.24, 0.33, 0.43, 0.52, 0.6]
        view.layer?.addSublayer(shadow)
        arrow.frame = bounds
        arrow.path = Self.arrowPath(center: size / 2)
        arrow.fillColor = (tint.blended(withFraction: 0.28, of: .black) ?? tint).cgColor  // darker than the shadow
        arrow.strokeColor = NSColor.white.cgColor
        arrow.lineWidth = 1.3
        arrow.lineJoin = .round
        view.layer?.addSublayer(arrow)
        self.panel = panel
        return panel
    }

    // A rounded dart around the click point, pointing up and to the left. Its corners are in screen directions.
    static func arrowPath(center: CGFloat) -> CGPath {
        let corners: [(x: CGFloat, y: CGFloat, radius: CGFloat)] = [
            (-6, -6, 1.6), (10.4, 0.4, 1.4), (3.4, 3.4, 2.5), (0.4, 10.4, 1.4)]
        let points = corners.map { CGPoint(x: center + $0.x, y: center - $0.y) }
        let path = CGMutablePath()
        path.move(to: CGPoint(x: (points[0].x + points[3].x) / 2, y: (points[0].y + points[3].y) / 2))
        for (index, corner) in corners.enumerated() {
            path.addArc(tangent1End: points[index], tangent2End: points[(index + 1) % 4], radius: corner.radius)
        }
        path.closeSubpath()
        return path
    }
}

// What an agent needs from the user, said on the window it brought to them: "Waiting for you: Sign in", with a Done
// button, in the chat's color. It sits at the top of the window the agent brought them, while that window is the one
// they are in, until the user clicks Done, the agent goes on working there, the window closes, or the chat ends. It
// stays between turns too, which is when an agent that has stopped to wait for the user needs it most. Over another
// window, even one of the same app, it would say nothing of where the user is needed.
final class AskLabel: NSObject {
    var panel: NSPanel?
    var app: NSRunningApplication?
    var window: AXUIElement?
    var timer: Timer?
    var done: ((Bool) -> Void)?  // true when the user clicked Done, false when the window is gone
    var isShowing: Bool { panel != nil }

    func show(_ text: String, on app: NSRunningApplication, window: AXUIElement, color: NSColor?,
              done: @escaping (Bool) -> Void) {
        hide()
        NSApplication.shared.setActivationPolicy(.accessory)  // no Dock icon, and it never becomes the active app
        let label = NSTextField(labelWithString: "Waiting for you: " + text)
        label.font = .systemFont(ofSize: 13, weight: .medium)
        label.textColor = .white
        label.lineBreakMode = .byTruncatingTail
        // It fits in the window it is on: in a narrow one the text is cut short, and reads whole in the chat.
        let room = (Watcher.frame(of: window)?.width ?? 600) - 120
        label.widthAnchor.constraint(lessThanOrEqualToConstant: min(460, max(120, room))).isActive = true
        let button = NSButton(title: "", target: self, action: #selector(clicked))
        button.isBordered = false  // a system button's dark title can't be read on the chat's color
        button.attributedTitle = NSAttributedString(string: "Done", attributes: [
            .foregroundColor: NSColor.white, .font: NSFont.systemFont(ofSize: 12, weight: .semibold)])
        button.wantsLayer = true
        button.layer?.backgroundColor = NSColor.white.withAlphaComponent(0.24).cgColor
        button.layer?.cornerRadius = 10
        button.widthAnchor.constraint(equalToConstant: 56).isActive = true
        button.heightAnchor.constraint(equalToConstant: 20).isActive = true
        let stack = NSStackView(views: [label, button])
        stack.spacing = 10
        stack.edgeInsets = NSEdgeInsets(top: 7, left: 14, bottom: 7, right: 10)
        let size = stack.fittingSize, bounds = NSRect(origin: .zero, size: size)
        let panel = NSPanel(contentRect: bounds, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered,
                            defer: false)
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.level = .floating
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        let back = NSView(frame: bounds)
        back.wantsLayer = true
        let tint = color ?? .darkGray
        back.layer?.backgroundColor = (tint.blended(withFraction: 0.45, of: .black) ?? tint).cgColor
        back.layer?.cornerRadius = size.height / 2
        stack.frame = bounds
        back.addSubview(stack)
        panel.contentView = back
        (self.panel, self.app, self.window, self.done) = (panel, app, window, done)
        place()
        timer = Timer.scheduledTimer(withTimeInterval: 0.25, repeats: true) { [self] _ in place() }
    }

    // Just under the window's title bar, and only while the user is in that window or in what is over it. A sheet or
    // a dialog there is often the very thing they must answer, and the label would cover it, so it goes above the
    // window when there is room. A window that has closed says so itself. One that doesn't answer is in a busy app,
    // a page loading for instance, and is still there.
    func place() {
        var role: CFTypeRef?
        guard let panel, let app, let window, !app.isTerminated,
              AXUIElementCopyAttributeValue(window, kAXRoleAttribute as CFString, &role) != .invalidUIElement else {
            let ended = done
            hide()
            ended?(false)
            return
        }
        let element = appElement(app.processIdentifier)
        let current: AXUIElement? = attribute(element, kAXFocusedWindowAttribute)
            ?? attribute(element, kAXMainWindowAttribute)
        guard app.isActive, Self.belongs(current, to: window), let frame = Watcher.frame(of: window),
              !Watcher.isOutOfSight(window), let screen = NSScreen.screens.first else { return panel.orderOut(nil) }
        let size = panel.frame.size, menuBar = screen.frame.height - screen.visibleFrame.maxY
        let inIt = current.map { CFEqual($0, window) } ?? true
        let above = frame.minY - size.height - 6
        let top = (!inIt || Self.hasSheet(window)) && above >= menuBar ? above : frame.minY + 36
        // Windows count from the top, screens up.
        panel.setFrameOrigin(NSPoint(x: frame.midX - size.width / 2, y: screen.frame.height - top - size.height))
        panel.orderFrontRegardless()
    }

    // Whether the user, in `current`, is still with the window: in it, in a sheet on it, or in a dialog of the app's,
    // which is over whatever window they were in. In another ordinary window the label would say of that one what it
    // says of this. An app that doesn't say where they are is a busy one.
    static func belongs(_ current: AXUIElement?, to window: AXUIElement) -> Bool {
        guard let current, !CFEqual(current, window) else { return true }
        if (attribute(current, kAXRoleAttribute) as String?) == kAXSheetRole as String {
            return isSheet(current, of: window)
        }
        return (attribute(current, kAXSubroleAttribute) as String?) != kAXStandardWindowSubrole as String
    }

    static func isSheet(_ element: AXUIElement, of window: AXUIElement) -> Bool {
        (attribute(element, kAXRoleAttribute) as String?) == kAXSheetRole as String
            && (attribute(element, kAXParentAttribute) as AXUIElement?).map { CFEqual($0, window) } ?? false
    }

    static func hasSheet(_ window: AXUIElement) -> Bool {
        let parts: [AXUIElement] = attribute(window, kAXChildrenAttribute) ?? []
        return parts.contains { (attribute($0, kAXRoleAttribute) as String?) == kAXSheetRole as String }
    }

    @objc func clicked() {
        let done = done
        hide()
        done?(true)
    }

    func hide() {
        timer?.invalidate()
        panel?.orderOut(nil)
        (panel, app, window, timer, done) = (nil, nil, nil, nil, nil)
    }
}

// Runs next to the server for as long as its stdin stays open, so it can't outlive the proxy. Commands come as one
// JSON object per line on stdin; replies and reports go out the same way on stdout.
//
//   {"id": 1, "open": "Blender", "deny": ["Terminal"]}  open a closed app hidden, unless it is denied
//   {"id": 1, "openFile": "Editor", "document": "/path/to/file", "deny": []}  send a file only to a private app
//   {"id": 2, "gesture": "Editor", "window": 14, "at": [50,90], "wheel": [0,-3]}   scroll or drag with "to"
//   {"id": 3, "desktop": true}                          make the agent's desktop and say where it is
//   {"id": 4, "park": ["Blender"]}                      move apps' windows to that desktop and show them there
//   {"id": 4, "park": ["Windows App"], "onlyFullScreen": true}   only if it is in full screen on another Space
//   {"watch": ["safari"]}                               report these apps' new windows from now on
//   {"watch": ["safari"], "own": true}                  and the agent works there in a window of its own
//   {"busy": true}                                      an agent's call began (false: it ended)
//   {"allow": "Blender"}                                bring this app back and let it come to the front just now
//   {"ours": "Google Chrome"}                           the agent is about to bring this app forward: always undo it
//   {"who": "claude-code:my-project"}                   the chat, for the focus log
//   {"rest": true}                                      the turn is over: go, unless this keeps apps ucu opened
//   {"cursor": "#E5484D"}                               draw the agent's cursor in this color
//   {"cursorTo": [640, 480]}                            move the cursor to this place on screen
//   {"turnEnded": true}                                 the turn ended, so the cursor can go
//   {"id": 5, "borrow": "Editor", "number": 14, "wait": 8}  bring a window forward on request once the
//                                                       user has done nothing for a moment
//   {"id": 6, "giveBack": true}                         those steps are done: the user's app comes back
//   {"id": 7, "front": true, "at": [640, 480], "for": 41}  say which app is in front, and whether a click at a
//                                                       place reaches that window
//   {"id": 8, "atWork": "Safari"}                       say whether the user is typing or clicking in this app now
//   {"ask": "Sign in", "app": "Safari", "window": "…"}  say on that window what the user must do ("": no more)
//
// Reports are {"event": "window", ...} for a new window, and {"event": "focus", ...} when an app that an agent's
// action started or drives came to the front by itself and the user's app was put back, or, with "window": true, when
// it gave one of its windows out of sight the keyboard, while the user was in that app, and their window got it back.
// {"event": "taken", ...} says the user came to an app ucu kept out of their sight, which is on their screen now.
// {"came": "dock", ...} says the user clicked the Dock icon of an app where the agent works in a window of its own,
// with "front" when the app was in front already and "inSight" when a window of it is before them. The server
// then brings them a window. "switch" says they came to it another way, and "notch" that they clicked the chat's
// preview at the notch, which asks for the chat's own whatever they can see. It carries no "event", so that a
// server from before it existed says nothing of it to its agent.
// {"event": "done", ...} says the user clicked Done on what the agent asked of them in an app.
final class Watcher {
    static let dialogOwners: Set<String> = ["SecurityAgent", "UserNotificationCenter", "CoreServicesUIAgent",
                                            "AuthenticationServicesAgent", "coreautha"]
    static let authDialogOwners: Set<String> = ["coreautha", "AuthenticationServicesAgent", "SecurityAgent"]
    static let quietTail = 1.5, windowSettle = 0.3, hideGuard = 3.0, noWindowLimit = 6.0, openLimit = 45.0
    static let inputWindow = 1.5, longestCall = 300.0, moveSettle = 0.3
    static let fullScreenExit = 4.0, fullScreenSettle = 0.3  // leaving full screen off the user's Space took 0.1 s
    static let secondLookWait = 3.0  // longer than a move to a desktop takes, which is up to 2.3 s
    // Apps come forward by themselves seconds after an action too, such as a browser once a page has loaded.
    static let guardTail = 10.0, allowGrace = 5.0, switchWindow = 1.0, modifierWindow = 0.5, focusTick = 0.1
    static let putBackCheck = 0.1, putBackTries = 3, oursGrace = 3.0, quitWait = 3.0, dockWindow = 5.0

    var watched = Set<String>()
    var own = Set<String>()  // the watched apps where the agent works in a window of its own, never in the user's
    var driven = [NSRunningApplication]()  // the watched apps that were running when the last call began
    var doubted = Set<String>()  // windows a sweep found on a desktop without showing there: see rescueStranded
    var seenWindows = [pid_t: [AXUIElement]]()
    var seenDialogs = Set<Int>()
    var activeAuthDialogs = Set<Int>()  // on-screen biometric/passkey system dialogs driving the notch indicator
    var openDialogs = [Int: String]()   // the system dialogs the agent was told of that are still up, and whose
    var dialogMisses = [Int: Int]()     // scans in a row that didn't find one of them
    var known = [String: NSRunningApplication]()  // finding a running app takes ~15 ms, and agents get apps often
    var keptHidden = Set<pid_t>()
    let desktop = AgentDesktop()
    let cursor = AgentCursor()
    let ask = AskLabel()
    var parked = [pid_t: (app: NSRunningApplication, places: [(AXUIElement, CGPoint)], target: CGPoint)]()
    var singleWindow = Set<pid_t>()  // only one window was moved, the rest still belong to the user
    var leftFullScreen = Set<pid_t>()  // only the selected window returns to full screen
    var busySince = Date.distantFuture
    var busyUntil = Date.distantPast
    var guardUntil = Date.distantPast  // until then, the apps this chat drives can't take the user's focus
    var front = NSWorkspace.shared.frontmostApplication
    var userWindows = [pid_t: AXUIElement]()  // each driven app's window the user last had, which they can see
    var allowed: pid_t?
    var allowedUntil = Date.distantPast
    var oursUntil = [pid_t: Date]()  // until when an app comes forward because of the agent, whatever the user does
    // Apps ucu opened for the agent, which stay out of the user's sight, on the desktop or else hidden, until the user
    // takes one: they can't come forward at any time while the chat runs.
    var launchedHidden = Set<pid_t>()
    var opening = Set<URL>()  // the apps ucu is opening this moment: one can come forward before ucu has its process
    var launchedFresh = Set<pid_t>()  // those that weren't running before: they quit when the chat ends
    var resting = false  // between turns, this runs only to keep ucu's apps out of sight
    var observers = [pid_t: AXObserver]()  // new windows of parked apps, which join the others on the desktop
    var who = "?"
    var usersWindows = [Int: CGPoint]()  // the windows on the user's screens as the desktop was made, and where
    var dockClick: (at: Date, app: URL)?  // the user's last click, when it was on an app's icon in the Dock
    var windowClick: (at: Date, pid: pid_t)?
    var cameTo: (pid: pid_t, at: Date)?   // the app the user last came to themselves, and when
    var restoredFrom = [pid_t: Date]()  // avoid repeated interruptions from a background app while the user works
    static let cameGrace = 3.0

    func run() -> Never {
        signal(SIGPIPE, SIG_IGN)
        AXUIElementSetMessagingTimeout(AXUIElementCreateSystemWide(), 0.5)  // a stuck app must not hold up the run loop
        let center = NSWorkspace.shared.notificationCenter
        func on(_ name: Notification.Name, _ action: @escaping (NSRunningApplication) -> Void) {
            center.addObserver(forName: name, object: nil, queue: .main) { note in
                if let app = note.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication { action(app) }
            }
        }
        on(NSWorkspace.didActivateApplicationNotification) { [self] in activated($0) }
        on(NSWorkspace.didTerminateApplicationNotification) { [self] in
            seenWindows[$0.processIdentifier] = nil
            restoredFrom[$0.processIdentifier] = nil
            oursUntil[$0.processIdentifier] = nil
            parked[$0.processIdentifier] = nil
            singleWindow.remove($0.processIdentifier)
            leftFullScreen.remove($0.processIdentifier)
            stopWatchingWindows(of: $0.processIdentifier)
            launchedHidden.remove($0.processIdentifier)
            launchedFresh.remove($0.processIdentifier)
            if resting { restIfDone() }
        }
        // The notch app says which chat's preview the user clicked, as "<the chat's process> <the app in it>".
        DistributedNotificationCenter.default().addObserver(forName: Self.askedAtNotch, object: nil,
                                                            queue: .main) { [self] note in
            let said = (note.object as? String ?? "").split(separator: " ", maxSplits: 1).map(String.init)
            guard said.count == 2, said[0] == String(getppid()), let app = running(said[1]), !app.isTerminated
            else { return }
            clickedDock(app, front: app.isActive, inSight: isOwn(app) && seesWindow(of: app), how: "notch")
        }
        // Another chat's desktop coming or going has macOS arrange the displays again, and move windows with them.
        NotificationCenter.default.addObserver(forName: NSApplication.didChangeScreenParametersNotification,
                                               object: nil, queue: .main) { [self] _ in
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) {
                self.returnStrays(known: false)
                self.rescueStranded()
            }
        }
        rescueStranded()  // what an earlier chat's desktop left behind
        scanDialogs(reporting: false)
        Timer.scheduledTimer(withTimeInterval: 0.25, repeats: true) { [self] _ in
            if Date() < busyUntil { scan() }
            else if Date() < guardUntil || !activeAuthDialogs.isEmpty || !openDialogs.isEmpty {
                scanDialogs(reporting: Date() < guardUntil)
            }
        }
        Timer.scheduledTimer(withTimeInterval: Self.focusTick, repeats: true) { [self] _ in
            if Date() < guardUntil { guardWindow() }
        }
        NSEvent.addGlobalMonitorForEvents(matching: [.leftMouseDown]) { [self] in noteClick($0) }
        Thread.detachNewThread { [self] in
            while let line = readLine() {
                guard let data = line.data(using: .utf8),
                      let command = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else { continue }
                DispatchQueue.main.async { self.handle(command) }
            }
            DispatchQueue.main.async { self.finish() }
        }
        // macOS moves an agent's desktop when another chat's goes away. A process sees where its displays are now only
        // while it takes the window server's events, which the application's own loop does and a bare run loop doesn't.
        NSApplication.shared.run()
        exit(0)
    }

    // Apps ucu opened for the chat, that weren't running before and that the user hasn't taken over.
    func keptApps() -> [NSRunningApplication] {
        launchedFresh.intersection(launchedHidden).compactMap(NSRunningApplication.init(processIdentifier:))
            .filter { !$0.isTerminated }
    }

    // Between turns this goes, and the agent's desktop with it, unless it keeps apps ucu opened: with nothing here to
    // put the user's app back, one of them could come forward over it at any time. Nor while it keeps a window of the
    // user's that was in full screen, which goes back to full screen only when they come to it.
    func restIfDone() {
        // A user who is asked something still sees it.
        if resting, keptApps().isEmpty, leftFullScreen.isEmpty, !ask.isShowing { finish() }
    }

    // When the chat ends, the apps ucu opened for it are quit, so that none can come forward later with nothing to put
    // the user's app back. One that won't quit yet, such as one asking about unsaved changes, stays hidden. Without the
    // desktop, macOS moves its windows back to the user's screens, so they are hidden first.
    func finish() {
        giveBack(id: nil)
        endTouch("ended")
        let leaving = keptApps(), started = Date()
        leaving.forEach { $0.terminate() }
        Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [self] timer in
            guard leaving.allSatisfy(\.isTerminated) || -started.timeIntervalSinceNow > Self.quitWait else { return }
            timer.invalidate()
            leaving.filter { !$0.isTerminated }.forEach {
                log("\($0.localizedName ?? "?"), which ucu opened, didn't quit when the chat ended: left hidden")
            }
            // An app the user had open, which the agent moved to its desktop, is theirs again where it was. One that
            // ucu opened has no place of the user's, so it hides. One that was in full screen comes back as a window:
            // full screen on their screen would take them to it, wherever they are. Full screen on the agent's desktop
            // doesn't, and macOS gives that Space to their screen once the desktop is gone, but it gives it back to
            // the desktop when the next one is made, with the app in it (measured on 2026-12-11).
            for place in Array(parked.values) where !place.app.isTerminated {
                if launchedHidden.contains(place.app.processIdentifier) {
                    place.app.hide()
                } else {
                    bringBack(place.app, toFullScreen: false)
                }
            }
            returnStrays()
            rescueStranded()
            let tucked = tuckAway()
            if parked.isEmpty && !tucked { exit(0) }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { exit(0) }
        }
    }

    // The user's windows are theirs wherever macOS puts them. When a display comes or goes it moves windows about, and
    // one of the user's can end up on the agent's desktop, where they can't see it and where it stays, on no screen at
    // all, once the desktop is gone: they click the app's Dock icon and nothing comes. So what is on the desktop without
    // ucu having put it there goes back. A window seen on the user's screen as the desktop was made goes where it was.
    // Any other is of an app the chat neither opened, nor moved, nor works in with a window of its own, and goes to
    // the same place on the user's main screen.
    func noteUsersWindows() {
        usersWindows = [:]
        let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
            as? [[String: Any]] ?? []
        for window in list where (window[kCGWindowLayer as String] as? Int) == 0 {
            let origin = bounds(of: window).origin
            if let number = window[kCGWindowNumber as String] as? Int, !AgentDesktop.isOutOfSight(origin) {
                usersWindows[number] = origin
            }
        }
    }

    // `known` says the windows noted as the desktop was made still tell the user's from the chat's: later a browser
    // window of the chat's own that the user had on their screen may be back on the desktop, where it belongs.
    func returnStrays(known: Bool = true) {
        guard let area = desktop.bounds else { return }
        let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
            as? [[String: Any]] ?? []
        for window in list where (window[kCGWindowLayer as String] as? Int) == 0 {
            let frame = bounds(of: window)
            guard area.contains(CGPoint(x: frame.midX, y: frame.minY + 10)), frame.height > 60,
                  let pid = (window[kCGWindowOwnerPID as String] as? Int).map(pid_t.init), pid != getpid(),
                  parked[pid] == nil, !launchedHidden.contains(pid),
                  let app = NSRunningApplication(processIdentifier: pid) else { continue }
            let was = (window[kCGWindowNumber as String] as? Int).flatMap { usersWindows[$0] }
            guard !isOwn(app) || (known && was != nil) else { continue }  // the chat's own, in a browser it works in
            let home = was ?? CGPoint(x: frame.minX - area.minX, y: max(frame.minY - area.minY, 30))
            let all: [AXUIElement] = attribute(appElement(pid), kAXWindowsAttribute) ?? []
            for stray in all where Self.frame(of: stray).map({ abs($0.minX - frame.minX) < 2 && abs($0.minY - frame.minY) < 2 })
                ?? false {
                move(stray, to: home)
                log("a window of \(app.localizedName ?? "?") was on the agent's desktop without ucu having put it "
                    + "there: back on the user's screen")
            }
        }
    }

    // A window can also be left where a desktop is or was without showing there: one that an earlier ucu sent to the
    // Dock from its desktop, which comes out of the Dock where nobody sees it, or one that is placed there but still
    // belongs to the user's screen. The user clicks the app's Dock icon and nothing comes. A window that an agent
    // keeps on a desktop shows there, so it isn't one of these. Such a window gets a place on the user's main screen,
    // as far from its corner as it was from the desktop's; one in the Dock stays there, and comes out in sight.
    //
    // Another chat's ucu may be putting a window on its desktop this very moment: it moves the window while the app is
    // hidden, and the window shows there a moment after the app is back. A sweep that finds it in between took it
    // for stranded and moved it away, and the other chat was told it had no desktop. So on a sweep, a window that
    // lies on a desktop without being in the Dock is only noted, and moved if a second look finds it there still.
    func rescueStranded(of only: NSRunningApplication? = nil, secondLook: Bool = false) {
        let noted = doubted
        if secondLook { doubted = [] }
        let shown = Set((CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
            as? [[String: Any]] ?? []).compactMap { window -> String? in
            guard let pid = window[kCGWindowOwnerPID as String] as? Int else { return nil }
            let frame = bounds(of: window)
            return "\(pid) \(Int(frame.minX)) \(Int(frame.minY))"
        })
        let apps = only.map { [$0] } ?? NSWorkspace.shared.runningApplications.filter { $0.activationPolicy == .regular }
        for app in apps where !app.isHidden && !app.isTerminated {
            let pid = app.processIdentifier
            guard pid != getpid(), parked[pid] == nil, !launchedHidden.contains(pid) else { continue }
            let windows: [AXUIElement] = attribute(appElement(pid), kAXWindowsAttribute) ?? []
            for window in windows where Self.isOutOfSight(window) {
                var movable = DarwinBoolean(false)  // Finder's desktop on a display is a window too, and stays
                AXUIElementIsAttributeSettable(window, kAXPositionAttribute as CFString, &movable)
                guard movable.boolValue, let frame = Self.frame(of: window), frame.height > 60 else { continue }
                let place = "\(pid) \(Int(frame.minX)) \(Int(frame.minY))"
                guard !shown.contains(place) else { continue }
                if only == nil, Self.isOnAgentDesktop(window), !flag(window, kAXMinimizedAttribute),
                   !(secondLook && noted.contains(place)) {
                    if !secondLook { doubted.insert(place) }
                    continue
                }
                var display: CGDirectDisplayID = 0, count: UInt32 = 0
                let on = CGGetDisplaysWithPoint(frame.origin, 1, &display, &count) == .success && count > 0
                let corner = on ? CGDisplayBounds(display).origin : CGPoint(x: frame.minX - 120, y: frame.minY - 120)
                move(window, to: CGPoint(x: max(frame.minX - corner.x, 0), y: max(frame.minY - corner.y, 30)))
                log("a window of \(app.localizedName ?? "?") was out of the user's sight, where an agent's desktop is "
                    + "or was: it has a place on their screen again")
            }
        }
        if !secondLook, !doubted.isEmpty {
            DispatchQueue.main.asyncAfter(deadline: .now() + Self.secondLookWait) {
                self.rescueStranded(secondLook: true)
            }
        }
    }

    // A window of the chat's own can still be on the desktop, in a browser it works in, when the server stopped before
    // hiding it. Hiding its app would hide the user's windows too, so it goes to the Dock. Only the chat's own: a
    // window of the user's that macOS moved here went back to their screen just before, and is never sent to the Dock.
    func tuckAway() -> Bool {
        guard let area = desktop.bounds else { return false }
        let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
            as? [[String: Any]] ?? []
        let owners = Set(list.compactMap { window -> pid_t? in
            guard let pid = (window[kCGWindowOwnerPID as String] as? Int).map(pid_t.init), parked[pid] == nil,
                  pid != getpid(), (window[kCGWindowLayer as String] as? Int) == 0,
                  area.intersects(bounds(of: window)),
                  NSRunningApplication(processIdentifier: pid).map(isOwn) ?? false else { return nil }  // never the user's
            return pid
        })
        var tucked = false
        for pid in owners {
            let list: [AXUIElement] = attribute(appElement(pid), kAXWindowsAttribute) ?? []
            for window in list where Self.frame(of: window).map(area.intersects) ?? false {  // not another chat's
                tucked = AXUIElementSetAttributeValue(window, kAXMinimizedAttribute as CFString, kCFBooleanTrue)
                    == .success || tucked
            }
        }
        return tucked
    }

    func handle(_ command: [String: Any]) {
        if let hex = command["cursor"] as? String { cursor.color = color(hex) }
        if let name = command["who"] as? String { who = name.split(separator: " ").joined(separator: "-") }
        if command["rest"] != nil {
            resting = true
            restIfDone()
        }
        if command["turnEnded"] != nil { cursor.rest() }
        if let point = command["cursorTo"] as? [Double], point.count == 2 {
            driven = watched.compactMap(running)
            cursor.move(to: CGPoint(x: point[0], y: point[1]), over: driven) { [self] in Date() < busyUntil }
        }
        if let names = command["watch"] as? [String] {
            watched.formUnion(names.map(key))
            if command["own"] as? Bool == true { own.formUnion(names.map(key)) }
            driven = watched.compactMap(running)
        }
        if let name = command["ours"] as? String, let app = running(name) {
            oursUntil[app.processIdentifier] = Date() + Self.oursGrace
        }
        if let name = command["allow"] as? String, let app = running(name) {
            allowed = app.processIdentifier
            restoredFrom[app.processIdentifier] = nil
            oursUntil[app.processIdentifier] = nil
            allowedUntil = Date() + Self.allowGrace  // only for the call that asked: later it can't come forward again
            keptHidden.remove(app.processIdentifier)
            bringBack(app, toFullScreen: command["windowed"] as? Bool != true)
            log("\(app.localizedName ?? "?") came to the user at the agent's request")
        }
        if let busy = command["busy"] as? Bool {
            busyUntil = Date() + (busy ? Self.longestCall : Self.quietTail)  // no end comes if the server crashes
            guardUntil = Date() + (busy ? Self.longestCall : Self.guardTail)
            if busy {
                resting = false
                busySince = Date()
                front = NSWorkspace.shared.frontmostApplication
                driven = watched.compactMap(running)
                scan()
            }
        }
        if let name = command["openFile"] as? String, let path = command["document"] as? String,
           let deny = command["deny"] as? [String], let id = command["id"] {
            open(name, deny: deny, id: id, document: path)
        } else if let name = command["open"] as? String {
            open(name, deny: command["deny"] as? [String] ?? [], id: command["id"] ?? NSNull(),
                 desktopFirst: command["desktopFirst"] as? Bool ?? false,
                 existingOnly: command["existingOnly"] as? Bool ?? false)
        }
        if command["situation"] != nil, let id = command["id"] {
            // Where the user is. After every call the server asks only for what tells it of a change, which no
            // app has to answer. For `list_windows` it asks for the line that goes with the list, `detail` being
            // the app listed or "*", and for that app's windows on Spaces the user isn't looking at. This helper
            // answers in half a millisecond, where the `list` command, started anew each time, took 55 ms more.
            let layout = Spaces.layout()
            var reply: [String: Any] = ["id": id, "doing": userActivity(), "fileRouting": true, "isolation": true]
            if let display = desktop.displayID, desktop.isReady { reply["privateDisplay"] = display }
            if let app = NSWorkspace.shared.frontmostApplication { reply["app"] = app.localizedName ?? "an app" }
            if let layout { reply["fullscreen"] = !layout.showing.isDisjoint(with: layout.fullScreen) }
            if let detail = command["detail"] as? String {
                let deny = (command["deny"] as? [String]).map { Set($0.map(key)) }
                let windows = (layout?.all.count ?? 0) > 1 ? allWindows() : []
                reply["line"] = userLine(deny: deny, layout: layout, windows: windows)
                reply["screens"] = screens()
                if let layout, !windows.isEmpty {
                    let apps = detail == "*" ? NSWorkspace.shared.runningApplications.filter { $0.activationPolicy == .regular }
                                             : [running(detail)].compactMap { $0 }
                    reply["elsewhere"] = apps.filter { !isDenied($0, by: deny) }
                        .flatMap { windowsElsewhere(of: $0, layout: layout, windows: windows) }
                }
            }
            emit(reply)
        }
        if let names = command["park"] as? [String] {
            park(names, onlyHidden: command["onlyHidden"] as? Bool ?? false,
                 onlyFullScreen: command["onlyFullScreen"] as? Bool ?? false,
                 target: command["target"] as? String, id: command["id"])
        }
        if let name = command["gesture"] as? String, let id = command["id"] {
            if let (app, events) = gesture(name, command) {
                // AppKit coalesces a burst of drag events into a single jump. Keep the main loop responsive
                // while spacing them out, and never change recipients in the middle of a drag.
                func send(_ index: Int) {
                    guard !app.isTerminated else { return emit(["id": id, "sent": false]) }
                    events[index].timestamp = DispatchTime.now().uptimeNanoseconds
                    events[index].postToPid(app.processIdentifier)
                    if index + 1 == events.count { return emit(["id": id, "sent": true]) }
                    DispatchQueue.main.asyncAfter(deadline: .now() + 0.012) { send(index + 1) }
                }
                send(0)
            } else {
                emit(["id": id, "sent": false])
            }
        }
        if let name = command["borrow"] as? String, let id = command["id"] {
            borrow(name, number: command["number"] as? Int ?? 0, wait: command["wait"] as? Double ?? 8, id: id)
        }
        if command["quiet"] != nil, let id = command["id"] {
            // Before a window is brought to the user: whether they have stopped typing, waited for as a step that
            // takes the keyboard waits. Six characters went to a window handed over two seconds into a pause.
            let until = Date() + (command["wait"] as? Double ?? 0)
            func check() {
                let typing = Self.secondsSince(.keyDown) < Self.lendQuiet
                if !typing && !Self.inputBusy() { return emit(["id": id, "quiet": true]) }
                if Date() >= until { return emit(["id": id, "quiet": false, "typing": typing]) }
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) { check() }
            }
            check()
        }
        if command["giveBack"] != nil { giveBack(id: command["id"]) }
        if command["front"] != nil, let id = command["id"] {
            if lent != nil { keepLending() }
            let front = NSWorkspace.shared.frontmostApplication
            var reply: [String: Any] = ["id": id, "front": front?.localizedName ?? "", "held": false]
            if let was = lent {
                let focused: AXUIElement? = attribute(appElement(was.app.processIdentifier), kAXFocusedWindowAttribute)
                reply["held"] = front == was.app && focused.map { CFEqual($0, was.window) } == true
                reply["typed"] = Self.secondsSince(.keyDown) < -was.started.timeIntervalSinceNow
            } else if let stopped {
                reply[stopped.typed ? "typed" : "interrupted"] = true
            }
            if let at = command["at"] as? [Double], at.count == 2 {  // and which window a click at this place reaches
                let reached = Self.windowReached(at: CGPoint(x: at[0], y: at[1]))
                reply["top"] = reached  // a server from before it named the step's window holds the number against it
                if let wanted = command["for"] as? Int { reply["reaches"] = reached == wanted }
            }
            emit(reply)
        }
        if let name = command["atWork"] as? String, let id = command["id"] {
            // Whether the user is at work in this app right now: in it, and typing, clicking or scrolling.
            if let front = NSWorkspace.shared.frontmostApplication, let target = running(name) {
                let active = Self.inputBusy() || Self.secondsSince(.keyDown) < Self.lendQuiet
                let pid = target.processIdentifier
                let recently = restoredFrom[pid].map { -$0.timeIntervalSinceNow < Self.guardTail } == true
                let interrupted = recently && (active || front == target)
                if let number = command["backgroundWindow"] as? Int {
                    guard let window = window(of: target, numbered: number),
                          !onAnotherDesktop(window), ownsTarget(window, in: target) else {
                        return emit(["id": id, "wrongWindow": true])
                    }
                    if command["appWide"] as? Bool == true, singleWindow.contains(pid),
                       !isMain(window, of: appElement(pid)) || hasWindowInSight(target) {
                        return emit(["id": id, "wrongWindow": true])
                    }
                    if !interrupted && front != target { oursUntil[pid] = Date() + Self.guardTail }
                }
                emit(["id": id, "atWork": active && front == target,
                      "interrupted": interrupted])
            } else {
                emit(["id": id])  // do not treat a missing target or frontmost app as proof of idleness
            }
        }
        if command["rest"] != nil {  // a turn never ends with the user's screen still lent, or their keyboard
            giveBack(id: nil)
            endTouch("ended")
        }
        if let name = command["touch"] as? String, let id = command["id"] {
            beginTouch(name, number: command["window"] as? Int ?? 0, wait: command["wait"] as? Double ?? 8, id: id,
                       choosing: command["list"] as? Bool ?? false)
        }
        if command["choices"] != nil, let id = command["id"] {
            readChoices(wait: command["wait"] as? Double ?? 1.5, unlike: command["unlike"] as? String,
                        after: command["after"] as? Int, id: id)
        }
        if command["fields"] != nil, let id = command["id"] {
            entryFields(command["app"] as? String ?? "", number: command["window"] as? Int ?? 0,
                        within: command["within"] as? [Double], id: id)
        }
        if let name = command["touchPick"] as? String, let touch {
            // The server presses a row now: the sheet that opens is the one it asked for, if it names that account.
            (touch.picked, touch.says, touch.judged) = (true, name.isEmpty ? nil : name, false)
            if touch.pressBy != nil { touch.pressBy = Date() + Self.touchPress }
        }
        if let name = command["dialog"] as? String, let id = command["id"] {
            answerDialog(name, number: command["window"] as? Int ?? 0, press: command["press"] as? String,
                         type: command["type"] as? String, inSight: command["inSight"] as? Bool ?? false, id: id)
        }
        if command["touchWatch"] != nil, let id = command["id"] {
            watchTouch(open: command["opens"] as? Double ?? 3, limit: command["limit"] as? Double ?? 90, id: id,
                       says: command["says"] as? String)
        }
        if command["touchEnd"] != nil { endTouch("ended") }
        if let text = command["ask"] as? String {
            // The window is the one named, or the one the agent has just brought to the user, which the app is in.
            let app = (command["app"] as? String).flatMap(running)
            let element = app.map { appElement($0.processIdentifier) }
            let named = key(command["window"] as? String ?? "")
            let windows: [AXUIElement] = element.flatMap { attribute($0, kAXWindowsAttribute) } ?? []
            let window = (named.isEmpty ? nil : windows.first { key(title($0)).contains(named) })
                ?? element.flatMap { attribute($0, kAXFocusedWindowAttribute) }
                ?? element.flatMap { attribute($0, kAXMainWindowAttribute) }
            if !text.isEmpty, let app, let window {
                let name = app.localizedName ?? "?"
                ask.show(text, on: app, window: window, color: cursor.color) { [self] clicked in
                    // A window that closed ends the ask too. That report has no "event", so that a server from
                    // before it reads nothing into it.
                    emit(clicked ? ["event": "done", "app": name] : ["gone": "ask", "app": name])
                    restIfDone()
                }
            } else {
                ask.hide()
                // Nothing shows what was asked, on a window that isn't there: the server needn't wait for a Done.
                if !text.isEmpty { emit(["gone": "ask", "app": command["app"] as? String ?? ""]) }
                restIfDone()
            }
        }
        if command["desktop"] != nil, let id = command["id"] {
            withDesktop { area in
                let bounds = area.map { [Int($0.minX), Int($0.minY), Int($0.width), Int($0.height)] }
                emit(["id": id, "bounds": bounds as Any])
            }
        }
    }

    // MARK: background gestures

    // Use the same window fields as the engine's background clicks. AppKit hit-tests the window-local
    // location. A screen point alone can reach the window under the user's pointer instead.
    static let setWindowLocation = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "CGEventSetWindowLocation").map {
        unsafeBitCast($0, to: (@convention(c) (CGEvent, CGPoint) -> Void).self)
    }

    func gesture(_ name: String, _ command: [String: Any]) -> (NSRunningApplication, [CGEvent])? {
        guard let app = running(name), !app.isHidden, !app.isTerminated,
              let number = command["window"] as? Int, number > 0,
              let target = window(of: app, numbered: number), !flag(target, kAXMinimizedAttribute),
              let windows = CGWindowListCopyWindowInfo(.optionOnScreenOnly, kCGNullWindowID) as? [[String: Any]],
              let info = windows.first(where: {
                  $0[kCGWindowNumber as String] as? Int == number
                      && $0[kCGWindowOwnerPID as String] as? Int == Int(app.processIdentifier)
              }), let setLocation = Self.setWindowLocation, let source = CGEventSource(stateID: .privateState)
        else { return nil }
        let frame = bounds(of: info)
        if Self.isOnAgentDesktop(target), desktop.bounds?.contains(CGPoint(x: frame.midX, y: frame.midY)) != true {
            return nil  // another chat's desktop
        }
        func point(_ field: String) -> CGPoint? {
            guard let xy = command[field] as? [Double], xy.count == 2 else { return nil }
            let point = CGPoint(x: frame.minX + xy[0], y: frame.minY + xy[1])
            return frame.contains(point) ? point : nil
        }
        guard let start = point("at") else { return nil }
        var events = [CGEvent]()
        if let lines = command["wheel"] as? [Int32], lines.count == 2 {
            guard let event = CGEvent(scrollWheelEvent2Source: source, units: .line, wheelCount: 2,
                                      wheel1: lines[1], wheel2: lines[0], wheel3: 0) else { return nil }
            event.location = start
            events.append(event)
        } else {
            guard let end = point("to") else { return nil }
            // Prepare the complete drag, including the release, before posting a mouse-down.
            for i in 0...9 {
                let t = min(1, Double(i) / 8)
                let p = CGPoint(x: start.x + (end.x - start.x) * t, y: start.y + (end.y - start.y) * t)
                let kind: CGEventType = i == 0 ? .leftMouseDown : i == 9 ? .leftMouseUp : .leftMouseDragged
                guard let event = CGEvent(mouseEventSource: source, mouseType: kind,
                                          mouseCursorPosition: p, mouseButton: .left) else { return nil }
                event.setIntegerValueField(.mouseEventClickState, value: 1)
                if kind == .leftMouseDragged, let previous = events.last?.location {
                    event.setDoubleValueField(.mouseEventDeltaX, value: p.x - previous.x)
                    event.setDoubleValueField(.mouseEventDeltaY, value: p.y - previous.y)
                }
                event.setDoubleValueField(.mouseEventPressure, value: kind == .leftMouseUp ? 0 : 1)
                events.append(event)
            }
        }
        guard !app.isTerminated, ownsTarget(target, in: app), !app.isActive || !Self.inputBusy() else { return nil }
        for event in events {
            event.flags = []
            event.setIntegerValueField(CGEventField(rawValue: 51)!, value: Int64(number))
            event.setIntegerValueField(.mouseEventWindowUnderMousePointer, value: Int64(number))
            event.setIntegerValueField(.mouseEventWindowUnderMousePointerThatCanHandleThisEvent, value: Int64(number))
            setLocation(event, CGPoint(x: event.location.x - frame.minX, y: event.location.y - frame.minY))
        }
        return (app, events)
    }

    // MARK: lending the front

    // Some apps, such as one that shows another computer's screen, take input only while they are in front. For
    // those the app comes to the front, but only once the user has done nothing for a moment, and when the steps are
    // done their app and the pointer are as they were. That also happens by itself when the server stops saying
    // it is at its steps, so one that crashed can't leave the user's screen taken.
    //
    // A window stays where it is. One on an agent's desktop takes the real pointer there, where the user sees none
    // of it: brought to their screen it slides across it, is made to fit there, and ends up under their own windows
    // of that app, which then get the agent's steps. One on their screen is raised over the others for the steps.
    // Only a window on no screen at all comes into sight, and goes back.
    //
    // A user who clicks a window of the app meanwhile has taken it over: it stays as they left it. One who goes to
    // another app stays there, and nothing comes to the front over them.
    struct Lent {
        let app: NSRunningApplication, previous: NSRunningApplication?, pointer: CGPoint?
        let window: AXUIElement
        let stray: AXUIElement?, strayFrame: CGRect?  // a window that was on no screen, and where it was
        let userWindow: AXUIElement?  // the window of the same app the user was in
        let knownWindow: AXUIElement?  // the window of the app that was known as the user's, for giveKeyboardBack
        let wasHidden: Bool, wasKept: Bool
        // "borrowed": the app came to the front. "front": the user was in that window already.
        let mode: String
        let started: Date
        var timer: Timer?, userTookIt = false, userActed = false
    }

    // The keyboard goes with the front, and the user types in bursts: two characters went to a window that came
    // forward two seconds into a pause of theirs. So an app takes the keyboard only after a longer pause in their
    // typing than in the rest of what they do. Four seconds is twice that one pause, and no more than that.
    static let lendIdle = 1.5, lendQuiet = 4.0, lendLimit = 20.0, lendSettle = 2.5, lendNudge = 0.3, lendStill = 0.15
    var lent: Lent?
    var userMonitor: Any?
    var stopped: (typed: Bool, taken: Bool)?

    // Movement alone matters when the next step would take the pointer. A motionless held drag or
    // shortcut can last much longer than the idle interval. Keep launch attribution separate.
    static func inputBusy() -> Bool {
        userIsActive(within: lendIdle)
            || [CGEventType.mouseMoved, .leftMouseDragged, .rightMouseDragged, .otherMouseDragged,
                .leftMouseUp, .rightMouseUp, .otherMouseUp].contains { secondsSince($0) < lendIdle }
            || [CGMouseButton.left, .right, .center].contains { CGEventSource.buttonState(.hidSystemState, button: $0) }
            || !CGEventSource.flagsState(.hidSystemState).intersection([.maskCommand, .maskControl, .maskAlternate,
                                                                        .maskShift]).isEmpty
    }

    func borrow(_ query: String, number: Int, wait: Double, id: Any) {
        guard number > 0, let app = running(query), let window = window(of: app, numbered: number),
              !onAnotherDesktop(window), ownsTarget(window, in: app)
        else { return emit(["id": id, "state": "unknown"]) }
        let pid = app.processIdentifier
        if let touch {  // its app has the front in every pause of the user's, until its sheet closes
            return emit(["id": id, "state": "lent", "front": touch.app.localizedName ?? "?"])
        }
        if let lent {  // one app at a time: a second would forget whose turn it is to come back
            return emit(["id": id, "state": "lent", "front": lent.app.localizedName ?? "?"])
        }
        let element = appElement(pid)
        // Whether the user is in that very window: the agent then works there with them, and nothing moves.
        func isTheirs() -> Bool {
            guard NSWorkspace.shared.frontmostApplication?.processIdentifier == pid,
                  let focused: AXUIElement = attribute(element, kAXFocusedWindowAttribute) else { return false }
            return CFEqual(window, focused) && !Self.isOutOfSight(window)
        }
        let until = Date() + wait
        func attempt() {
            if lent != nil { return emit(["id": id, "state": "lent", "front": lent?.app.localizedName ?? "?"]) }
            if !Self.inputBusy(), Self.secondsSince(.keyDown) >= Self.lendQuiet {
                guard !app.isTerminated, let current = self.window(of: app, numbered: number), CFEqual(current, window),
                      !flag(window, kAXMinimizedAttribute) else { return emit(["id": id, "state": "failed"]) }
                stopped = nil
                let mode = isTheirs() ? "front" : "borrowed"
                // A browser the chat works in with a window of its own has the user's windows too. Bringing it to
                // the front for a moment brings those over the user's app, and takes their keyboard to a window
                // they can't see, which ucu then gives back to theirs in the middle of the steps. So it isn't done.
                if mode == "borrowed", isOwn(app) { return emit(["id": id, "state": "own"]) }
                guard mode != "borrowed" else { return lend(app, window: window, id: id) }
                lent = Lent(app: app, previous: nil, pointer: CGEvent(source: nil)?.location, window: window, stray: nil,
                            strayFrame: nil, userWindow: nil, knownWindow: nil, wasHidden: false, wasKept: false,
                            mode: mode, started: Date())
                watchUser()
                keepLending()
                return emit(["id": id, "state": mode])
            }
            if Date() >= until {
                let front = NSWorkspace.shared.frontmostApplication?.localizedName ?? "another app"
                return emit(["id": id, "state": "busy", "front": front])
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) { attempt() }
        }
        attempt()
    }

    func lend(_ app: NSRunningApplication, window: AXUIElement, id: Any) {
        let pid = app.processIdentifier, name = app.localizedName ?? "?", element = appElement(pid)
        let previous = NSWorkspace.shared.frontmostApplication
        let sameApp = previous?.processIdentifier == pid
        // On no screen at all. A hidden app's windows keep their places, and one on an agent's desktop stays there.
        let stray = !app.isHidden && Self.isOutOfSight(window) && !Self.isOnAgentDesktop(window) ? window : nil
        lent = Lent(app: app, previous: previous, pointer: CGEvent(source: nil)?.location, window: window, stray: stray,
                    strayFrame: stray.flatMap(Self.frame(of:)),
                    userWindow: sameApp ? attribute(element, kAXFocusedWindowAttribute) : nil,
                    knownWindow: userWindows[pid], wasHidden: app.isHidden, wasKept: keptHidden.contains(pid),
                    mode: "borrowed", started: Date())
        allowed = pid
        allowedUntil = Date() + Self.lendLimit + 1  // it stays in front until it is given back
        keptHidden.remove(pid)
        if app.isHidden { app.unhide() }
        if let stray { bringIntoSight(stray) }
        func raise() {
            AXUIElementSetAttributeValue(window, kAXMainAttribute as CFString, kCFBooleanTrue)
            AXUIElementPerformAction(window, kAXRaiseAction as CFString)
        }
        raise()
        // Activating brings the app's main window forward and leaves its others behind the user's app. Asking the app
        // itself to be frontmost brings them all, so that is kept for an app that macOS doesn't activate.
        app.activate()
        watchUser()
        keepLending()
        log("\(name) is in front for steps of the agent's that can't be made behind: "
            + (sameApp ? "the window the user was in" : previous?.localizedName ?? "the user's app")
            + " comes back after them")
        final class Settling {
            var cameForward = false, nudged = false, frame: CGRect?, stillSince = Date()
        }
        let asked = Date(), settling = Settling()
        Timer.scheduledTimer(withTimeInterval: 0.02, repeats: true) { [self] timer in
            let waited = -asked.timeIntervalSinceNow
            guard let was = lent, was.started <= asked, was.app == app,
                  Self.secondsSince(.keyDown) >= -was.started.timeIntervalSinceNow else {
                timer.invalidate()
                if let was = lent, was.started <= asked { giveBack(id: nil) }
                return emit(["id": id, "state": "failed"])
            }
            guard NSWorkspace.shared.frontmostApplication?.processIdentifier == pid else {
                if waited > Self.lendNudge, !settling.nudged {
                    settling.nudged = true
                    AXUIElementSetAttributeValue(element, kAXFrontmostAttribute as CFString, kCFBooleanTrue)
                }
                guard waited > Self.lendSettle else { return }
                timer.invalidate()
                giveBack(id: nil)
                return emit(["id": id, "state": "failed"])
            }
            if !settling.cameForward {
                settling.cameForward = true
                raise()  // the app came forward with the window that was its main one, which may be another
            }
            // A window that has just come into sight, or to the front, may still be on its way.
            let frame = Self.frame(of: window)
            if frame != settling.frame {
                settling.frame = frame
                settling.stillSince = Date()
            }
            let still = -settling.stillSince.timeIntervalSinceNow >= Self.lendStill
            guard still || waited > Self.lendSettle else { return }
            timer.invalidate()
            emit(["id": id, "state": "borrowed"])
        }
    }

    // The server says it is still at its steps, each time it asks which app is in front. When it stops saying so,
    // the user's app comes back by itself.
    func keepLending() {
        lent?.timer?.invalidate()
        lent?.timer = Timer.scheduledTimer(withTimeInterval: Self.lendLimit, repeats: false) { [self] _ in
            let name = lent?.app.localizedName ?? "?"
            log("\(name) was not given back in \(Int(Self.lendLimit)) seconds, so ucu gives the user's app back itself")
            giveBack(id: nil)
        }
    }

    // The window that a click at a place reaches: the one a mouse-down there would hit, of any app and at any level,
    // as AppKit says it, or 0. The list of windows on screen can't tell. The Dock has a window over the whole screen
    // at alpha 1, Siri an invisible one over the work area, and the pointer is a window too, so a place is under some
    // window above the usual level all the time. And a panel with nothing drawn takes a click if its app says so.
    // Measured with panels over a test window at levels 3 to 1000 and clicks posted as the engine posts them: the
    // click landed where this says every time. It went to a panel wherever the panel was drawn or was told to take
    // clicks, and through one that ignores the mouse, as an agent's cursor does, or that shows nothing at that place.
    // Not settled: a system alert was read at one place only, near the edge of its window, and was not named there.
    static func windowReached(at point: CGPoint) -> Int {
        let height = NSScreen.screens.first?.frame.height ?? 0  // AppKit counts from the bottom of the main screen
        return NSWindow.windowNumber(at: NSPoint(x: point.x, y: height - point.y), belowWindowWithWindowNumber: 0)
    }

    // The window in front at a place, of those that apps show in the usual way: whose window a click of the user's
    // was on. An agent's cursor, this chat's or another's, is a window too, just above the one it works in: it takes
    // no clicks, so it doesn't count.
    static func topWindow(at point: CGPoint) -> (number: Int, pid: pid_t)? {
        let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
            as? [[String: Any]] ?? []
        let helper = ProcessInfo.processInfo.processName
        let top = list.first {
            ($0[kCGWindowLayer as String] as? Int) == 0 && ($0[kCGWindowOwnerName as String] as? String) != helper
                && bounds(of: $0).contains(point)
        }
        guard let number = top?[kCGWindowNumber as String] as? Int,
              let pid = top?[kCGWindowOwnerPID as String] as? Int else { return nil }
        return (number, pid_t(pid))
    }

    // What the user does with the mouse while an app is lent. An agent's events carry the process that sent them.
    // A click on a window of the app that the user can see is theirs to keep it.
    func watchUser() {
        guard userMonitor == nil else { return }
        let kinds: NSEvent.EventTypeMask = [.leftMouseDown, .rightMouseDown, .otherMouseDown, .mouseMoved,
                                           .leftMouseDragged, .rightMouseDragged, .otherMouseDragged,
                                           .scrollWheel, .keyDown, .flagsChanged]
        userMonitor = NSEvent.addGlobalMonitorForEvents(matching: kinds) { [self] event in
            guard let app = lent?.app, event.cgEvent?.getIntegerValueField(.eventSourceUnixProcessID) == 0
            else { return }
            lent?.userActed = event.type != .keyDown && event.type != .flagsChanged
            if [.leftMouseDown, .rightMouseDown, .otherMouseDown].contains(event.type),
               let pointer = CGEvent(source: nil)?.location, !AgentDesktop.holds(pointer),
               Self.topWindow(at: pointer)?.pid == app.processIdentifier {
                lent?.userTookIt = true
            }
            stopped = (event.type == .keyDown, lent?.userTookIt == true)
            giveBack(id: nil)  // the next agent step may be seconds away
        }
    }

    func giveBack(id: Any?) {
        guard let was = lent else {
            if let id { emit(["id": id, "state": "none", "taken": stopped?.taken ?? false]) }
            return
        }
        lent = nil
        was.timer?.invalidate()
        if let userMonitor {
            NSEvent.removeMonitor(userMonitor)
            self.userMonitor = nil
        }
        let app = was.app, pid = app.processIdentifier, name = app.localizedName ?? "?"
        let spent = "\(name) was in front for the agent's steps for "
            + String(format: "%.1f", -was.started.timeIntervalSinceNow) + " s: "
        // The pointer goes back where the user had it, unless they have moved it since. From an agent's desktop it
        // always goes back: there they can't see it.
        func pointerBack() {
            guard let pointer = was.pointer else { return }
            if !was.userActed || CGEvent(source: nil).map({ AgentDesktop.holds($0.location) }) == true {
                CGWarpMouseCursorPosition(pointer)
            }
        }
        if was.mode == "front" {  // nothing changed but where the pointer is
            pointerBack()
            if let id { emit(["id": id, "state": "returned", "taken": false]) }
            return
        }
        allowedUntil = .distantPast
        var settle = 0.0
        if was.userTookIt {
            if parked[pid] != nil || launchedHidden.contains(pid) {  // an app ucu kept out of sight is theirs now
                bringBack(app)
                rescueStranded(of: app)
            }
            log(spent + "the user took it over, so it stays as it is")
        } else {
            let stillFront = NSWorkspace.shared.frontmostApplication?.processIdentifier == pid
            if let stray = was.stray, let frame = was.strayFrame, !app.isTerminated {
                var size = frame.size
                move(stray, to: frame.origin)
                if let value = AXValueCreate(.cgSize, &size) {
                    AXUIElementSetAttributeValue(stray, kAXSizeAttribute as CFString, value)
                }
                settle = Self.moveSettle + 0.4
            }
            if was.wasHidden {
                app.hide()
                if was.wasKept { keptHidden.insert(pid) }
            }
            // While it was in front, the window the agent worked in counted as the one the user has in that app,
            // which their keyboard goes back to. It is the one from before again.
            userWindows[pid] = was.knownWindow
            if !stillFront {
                log(spent + "the user went elsewhere meanwhile, and stays there")
            } else if let theirWindow = was.userWindow {
                AXUIElementSetAttributeValue(theirWindow, kAXMainAttribute as CFString, kCFBooleanTrue)
                AXUIElementPerformAction(theirWindow, kAXRaiseAction as CFString)
                log(spent + "the window the user was in is back")
            } else if let previous = was.previous, !previous.isTerminated {
                front = previous
                AXUIElementSetAttributeValue(appElement(previous.processIdentifier), kAXFrontmostAttribute as CFString,
                                             kCFBooleanTrue)
                log(spent + "\(previous.localizedName ?? "the user's app") is back")
            }
            pointerBack()
        }
        guard let id else { return }
        // A window on its way back to where it was is read only once it is there.
        DispatchQueue.main.asyncAfter(deadline: .now() + settle) {
            emit(["id": id, "state": "returned", "taken": was.userTookIt])
        }
    }

    // MARK: a touch for a sheet the user can't see

    // A page opens a passkey sheet only for a press made while its app is the active one, and the sheet reads the
    // finger only while its app is the active one. Where the window is matters to neither. So it stays on the agent's
    // desktop and nothing on the user's screen moves: the app is activated with that window as its main one, which
    // leaves its other windows behind the user's app. Their keyboard goes with the front all the same, to a window
    // they can't see. So the app has the front only in a pause of theirs, and whatever they do gives it back at once.
    // Measured on Safari, 25 November 2026.
    final class Touch {
        let app: NSRunningApplication, window: AXUIElement, number: Int
        var known = Set<Int>()  // the app's windows from before the press, which the sheet isn't one of
        var previous: NSRunningApplication?, userWindow: AXUIElement?
        var previousWindow: Int?  // the window of their app that was in front, by the window server's number
        var armedAt: Date?, cameForward = false, nudged = false, since = Date(), how = ""
        var mistaken = 0, failed = 0, held = 0.0
        var asked: (id: Any, until: Date)?  // the server waits for the app to have the front, to press in it
        var pressBy: Date?  // and has it only this long to say that it pressed
        var watch: (id: Any, opensBy: Date, until: Date)?  // then it waits for the sheet to open, and to close
        var sheet = false, sheetNumber: Int?, timer: Timer?, ticks = 0
        // The sheet's buttons that could be pressed when it opened. Once one of them can't, the sheet has what it
        // asked for and is only finishing: Safari's stays for 1.4 s more, saying it is done, and needs no front for it.
        var buttons = [AXUIElement](), done = false
        var toldWaiting = false  // the user was told that a pause of theirs is waited for
        // A browser lists the accounts it has saved for a page under the field that was pressed, in a window of its
        // own, and asks for the touch in a sheet once one of them is pressed. So the list comes first here: it is
        // never the sheet, and a sheet that opens before the server pressed a row is one nobody asked for.
        var choosesFirst = false, picked = false, lists = Set<Int>()
        // The server waits for the list's rows: for a list that reads otherwise than one it has seen, after it
        // pressed a row of that one, or for another list than the one it has seen, after it pressed the field again.
        var choosing: (id: Any, until: Date, unlike: String?, after: Int?)?
        var says: String?  // what the sheet has to say to be the one asked for: the name on the row that was pressed
        var judged = false, cancelledAt = Date.distantPast, ending: String?, unfitSince: Date?
        var notBefore = Date.distantPast  // until the user has had a moment to see what the notch asks
        init(app: NSRunningApplication, window: AXUIElement, number: Int) {
            (self.app, self.window, self.number) = (app, window, number)
        }
    }

    // Nothing tells a process that a finger is on the sensor: macOS refuses the one call that would (BiometricKit's
    // presence detection, error 1), and reads the finger only for the app in front. So the app has the front
    // whenever the user's hands are still, and the pause is as short as the time a hand takes to reach the sensor,
    // which makes reaching for it the pause. The key that ends a pause they didn't mean goes to the sheet: nothing
    // here can catch a key or send it on to their app, which takes a permission to read the keyboard that ucu
    // doesn't ask for. So each such key doubles the pause that is waited for, up to four seconds. The rest of what
    // their hands do stops for less, as none of it is lost. A touch on the sensor is none of these.
    static let touchQuiet = 0.8, touchBackOff = 4.0, touchIdle = 0.5, touchSettle = 1.0
    // Before a list of accounts is put up nobody has been asked for anything yet, and a pause in a sentence is no
    // pause meant for this: on 1 December 2026 three letters of the user's went into the login field in one. So
    // the notch says first that a pause is waited for, and it has to be a longer one.
    static let listQuiet = 1.5, listIdle = 0.8
    // A user who was at work in the last few seconds sees the notch ask for a pause before any pause counts, so
    // that the one that does is theirs to give. One who has been away gets no notice, and nothing waits for it.
    static let listRecent = 5.0, listNotice = 1.2
    // What the user does is looked for a hundred times a second, so that a shortcut's key finds their app in front
    // again, and the sheet a third as often: it is the app that answers that.
    static let touchTick = 0.01, touchSheetTicks = 3
    static let touchTries = 3, touchPress = 5.0, touchNudge = 0.3, touchTell = 1.0
    static let touchInput: [CGEventType] = [.keyDown, .flagsChanged, .leftMouseDown, .rightMouseDown, .otherMouseDown,
                                            .mouseMoved, .leftMouseDragged, .scrollWheel]
    static let windowNumber = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "_AXUIElementGetWindow").map {
        unsafeBitCast($0, to: (@convention(c) (AXUIElement, UnsafeMutablePointer<CGWindowID>) -> AXError).self)
    }
    var touch: Touch?

    func onAnotherDesktop(_ window: AXUIElement) -> Bool {
        guard let point = Self.titleBar(of: window) else { return true }
        return AgentDesktop.holds(point) && desktop.bounds?.contains(point) != true
    }

    func ownsTarget(_ window: AXUIElement, in app: NSRunningApplication) -> Bool {
        let pid = app.processIdentifier
        guard let place = parked[pid] else { return true }
        guard place.app == app, !app.isHidden, let bar = Self.titleBar(of: window),
              desktop.isReady, desktop.bounds?.contains(bar) == true else { return false }
        return !singleWindow.contains(pid) || place.places.contains { CFEqual($0.0, window) }
    }

    // The app's window with that number at the window server, which is how the server knows a browser's window.
    func window(of app: NSRunningApplication, numbered number: Int) -> AXUIElement? {
        let windows: [AXUIElement] = attribute(appElement(app.processIdentifier), kAXWindowsAttribute) ?? []
        return windows.first { window in
            var found = CGWindowID(0)
            return Self.windowNumber?(window, &found) == .success && Int(found) == number
        }
    }

    // The window of an app that is in front of its others, where the user sees it.
    static func frontWindow(of pid: pid_t) -> Int? {
        let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
            as? [[String: Any]] ?? []
        let first = list.first {
            ($0[kCGWindowOwnerPID as String] as? Int) == Int(pid) && ($0[kCGWindowLayer as String] as? Int) == 0
                && !AgentDesktop.isOutOfSight(bounds(of: $0).origin)
        }
        return first?[kCGWindowNumber as String] as? Int
    }

    static func windowNumbers(of pid: pid_t) -> Set<Int> {
        let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
            as? [[String: Any]] ?? []
        return Set(list.filter { ($0[kCGWindowOwnerPID as String] as? Int) == Int(pid) }
            .compactMap { $0[kCGWindowNumber as String] as? Int })
    }

    // Whether the window has a sheet, and the sheet itself where the app says which element it is. It is told by what
    // it is, not by what it says, which is in the user's language: the window's child with a sheet's role, or else a
    // smaller window of the app's that came over it since the press. Nil when the app didn't answer.
    func sheet(on touch: Touch) -> (open: Bool, element: AXUIElement?)? {
        var value: CFTypeRef?
        let answer = AXUIElementCopyAttributeValue(touch.window, kAXChildrenAttribute as CFString, &value)
        guard answer == .success else { return answer == .invalidUIElement ? (false, nil) : nil }
        let children = value as? [AXUIElement] ?? []
        if let sheet = children.first(where: { (attribute($0, kAXRoleAttribute) as String?) == kAXSheetRole }) {
            return (true, sheet)
        }
        // Where accounts are chosen from a list first, only a sheet the app calls one counts: the list is a window
        // that came since the press too, and in the moment before the app lists it, nothing tells it from a sheet.
        guard !touch.choosesFirst, let frame = Self.frame(of: touch.window) else { return (false, nil) }
        let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
            as? [[String: Any]] ?? []
        let over = list.first { window in
            guard (window[kCGWindowOwnerPID as String] as? Int) == Int(touch.app.processIdentifier),
                  (window[kCGWindowLayer as String] as? Int) == 0,
                  let number = window[kCGWindowNumber as String] as? Int, number != touch.number,
                  !touch.known.contains(number) else { return false }
            let box = bounds(of: window)
            guard frame.insetBy(dx: -2, dy: -2).contains(box), box.width < frame.width || box.height < frame.height
            else { return false }
            return !isPopUpList(number, of: touch)
        }
        touch.sheetNumber = over?[kCGWindowNumber as String] as? Int
        return (over != nil, nil)
    }

    func beginTouch(_ query: String, number: Int, wait: Double, id: Any, choosing: Bool = false) {
        // The server opens a list of accounts more than once in a call, with another name in the field: the
        // browser keeps the front it has for that, so that the user's app isn't given the front and taken from it
        // again in between. If the user got in meanwhile, the next pause of theirs is waited for as before.
        if choosing, let touch, touch.choosesFirst, touch.number == number, !touch.sheet, !touch.picked,
           touch.ending == nil, running(query)?.processIdentifier == touch.app.processIdentifier {
            if let asked = touch.asked { emit(["id": asked.id, "state": "replaced"]) }
            if let waiting = touch.choosing { emit(["id": waiting.id, "state": "replaced"]) }
            touch.choosing = nil
            if touch.armedAt != nil, touch.cameForward {
                (touch.asked, touch.pressBy) = (nil, Date() + Self.touchPress)
                return emit(["id": id, "state": "armed"])
            }
            (touch.asked, touch.pressBy, touch.toldWaiting, touch.since) = ((id, Date() + wait), nil, false, Date())
            if Self.touchInput.contains(where: { Self.secondsSince($0) < Self.listRecent }) {
                touch.notBefore = Date() + Self.listNotice
            }
            return touchTick()
        }
        endTouch("replaced")
        if let lent { return emit(["id": id, "state": "lent", "front": lent.app.localizedName ?? "?"]) }
        guard let app = running(query), let window = window(of: app, numbered: number) else {
            return emit(["id": id, "state": "unknown"])
        }
        // Only where the user can't see it: on their screen the window would come over their app.
        guard !app.isHidden, Self.isOnAgentDesktop(window) else { return emit(["id": id, "state": "inSight"]) }
        AXUIElementSetMessagingTimeout(window, 0.3)  // an app that is busy mustn't hold up giving the front back
        let touch = Touch(app: app, window: window, number: number)
        touch.known = Self.windowNumbers(of: app.processIdentifier)
        touch.choosesFirst = choosing
        if choosing { _ = rowWords(for: app) }  // read now, while the user's app still has the front
        if choosing, Self.touchInput.contains(where: { Self.secondsSince($0) < Self.listRecent }) {
            touch.notBefore = Date() + Self.listNotice
        }
        self.touch = touch
        touch.timer = Timer.scheduledTimer(withTimeInterval: Self.touchTick, repeats: true) { [self] _ in touchTick() }
        if let left = sheet(on: touch), left.open {  // an earlier call's, which nobody touched
            if choosing {  // it asks for some account's touch, and which one is to be chosen again: it goes first
                let how = cancel(left.element, of: touch)
                self.touch = nil
                touch.timer?.invalidate()
                return emit(["id": id, "state": "left", "cancelled": how != nil])
            }
            touch.sheet = true  // a passkey's: no press is needed
            touch.pressBy = Date() + Self.touchPress
            return emit(["id": id, "state": "sheet"])
        }
        touch.asked = (id, Date() + wait)
        touchTick()
    }

    // The buttons of a sheet that can be pressed, among the first of its parts.
    static func liveButtons(in sheet: AXUIElement) -> [AXUIElement] {
        var found = [AXUIElement](), queue = [sheet], visited = 0
        while visited < queue.count, visited < 80 {
            let element = queue[visited]
            visited += 1
            if (attribute(element, kAXRoleAttribute) as String?) == kAXButtonRole {
                if flag(element, kAXEnabledAttribute) { found.append(element) }
            } else {
                queue += (attribute(element, kAXChildrenAttribute) as [AXUIElement]?) ?? []
            }
        }
        return found
    }

    func watchTouch(open: Double, limit: Double, id: Any, says: String? = nil) {
        guard let touch else { return emit(["id": id, "state": "none"]) }
        if let asked = touch.asked { emit(["id": asked.id, "state": "replaced"]) }
        if let choosing = touch.choosing { emit(["id": choosing.id, "state": "replaced"]) }
        (touch.asked, touch.pressBy, touch.choosing) = (nil, nil, nil)
        if let says, !says.isEmpty, says != touch.says { (touch.says, touch.judged) = (says, false) }
        touch.picked = true
        touch.watch = (id, Date() + open, Date() + limit)
        if touch.sheet { emit(["event": "touch", "sheet": true, "armed": touch.cameForward, "text": sheetText(touch)]) }
    }

    // MARK: the accounts a browser lists under a field

    // Whether a window of the app's that came since the press is a list put up under a field. The app says so
    // itself: to it such a list is no window. Safari's list of saved accounts is a scroll area that holds a table.
    func isPopUpList(_ number: Int, of touch: Touch) -> Bool {
        if touch.lists.contains(number) { return true }
        guard let element = window(of: touch.app, numbered: number),
              let role: String = attribute(element, kAXRoleAttribute), role != kAXWindowRole else { return false }
        touch.lists.insert(number)
        return true
    }

    static func firstTable(in element: AXUIElement) -> AXUIElement? {
        var queue = [element], visited = 0
        while visited < queue.count, visited < 30 {
            let item = queue[visited]
            visited += 1
            if [kAXTableRole, kAXOutlineRole, kAXListRole].contains(attribute(item, kAXRoleAttribute) ?? "") { return item }
            queue += (attribute(item, kAXChildrenAttribute) as [AXUIElement]?) ?? []
        }
        return nil
    }

    static func texts(in row: AXUIElement) -> [String] {
        var found = [String](), queue = [row], visited = 0
        while visited < queue.count, visited < 24 {
            let item = queue[visited]
            visited += 1
            if (attribute(item, kAXRoleAttribute) as String?) == kAXStaticTextRole {
                if let value: String = attribute(item, kAXValueAttribute), !value.isEmpty { found.append(value) }
            } else {
                queue += (attribute(item, kAXChildrenAttribute) as [AXUIElement]?) ?? []
            }
        }
        return found
    }

    // Under its accounts Safari's list has rows that lead on, and they look alike: one shows the rest of the accounts
    // saved for the site, in the same list, one opens every password the user has, and one asks another device for
    // a passkey. Nobody presses the last two here. Only their words differ, and those are in the user's language, or
    // in the one they chose for Safari. So the words are read from Safari's own tables, in every language it has:
    // the row for all passwords, the row for the rest of a site's, that row where it names the site, and the row
    // for a device nearby. The system's own AutoFill words its row for all passwords the same way, and is read too.
    // Where no table can be read, no row is known, and none is pressed. Measured on Safari 27.2, 1 December 2026.
    //
    // An account's own row has its name and, under it, the site it was saved for. Where the page asks for a passkey
    // too, Safari puts its own words there instead: that this is a passkey, or a password, for this website, or
    // for a site it names, without its port (measured on 7 December 2026). Those words are read from the same tables, so
    // that such a row is known as this website's whatever the language.
    struct RowWords {
        var all = Set<String>(), rest = Set<String>(), restAround = [(before: String, after: String)]()
        var device = Set<String>(), here = [String: String](), hereAround = [(parts: [String], kind: String)]()
        var named = [(parts: [String], kind: String)]()

        func leads(_ text: String) -> String? {
            if all.contains(text) { return "all" }
            if device.contains(text) { return "device" }
            if rest.contains(text) { return "rest" }
            let named = restAround.contains {
                text.count > $0.before.count + $0.after.count && text.hasPrefix($0.before) && text.hasSuffix($0.after)
            }
            return named ? "rest" : nil
        }

        // What an account's row says under its name, when that is Safari's own words and not a site: the kind of
        // account, whether it is this website's, and the site where the words name one.
        func told(_ text: String) -> (kind: String, here: Bool, site: String?)? {
            if let kind = here[text] { return (kind, true, nil) }
            for form in hereAround where Self.names(in: text, around: form.parts) != nil { return (form.kind, true, nil) }
            for form in named {
                if let site = Self.names(in: text, around: form.parts)?.first { return (form.kind, false, site) }
            }
            return nil
        }

        // The names a text holds where its words have gaps for them, or nil when it isn't worded that way.
        static func names(in text: String, around parts: [String]) -> [String]? {
            guard parts.count >= 2, parts.joined().count >= 3, text.hasPrefix(parts[0]) else { return nil }
            var left = text.dropFirst(parts[0].count), found = [String]()
            for (index, part) in parts.enumerated().dropFirst() {
                if index == parts.count - 1 {
                    guard left.hasSuffix(part) else { return nil }
                    found.append(String(left.dropLast(part.count)))
                } else {
                    guard !part.isEmpty, let gap = left.range(of: part) else { return nil }
                    found.append(String(left[..<gap.lowerBound]))
                    left = left[gap.upperBound...]
                }
            }
            return found.contains("") ? nil : found
        }
    }

    // Under a field that asks for the user name alone the rows are worded for user names (seen on Safari 27.2).
    static let allPasswordsKeys = ["Other Passwords…", "Passwords…", "Passwords & Verification Codes…", "Other Accounts…",
                                   "Other User Names…", "User Names…"]
    static let restOfSiteKeys = ["Other Passwords for This Website…", "Other Accounts for This Website…",
                                 "Other User Names for This Website…"]
    static let restOfNamedSiteKeys = ["Other Passwords for %@…", "Other Accounts for %@…", "Other User Names for %@…"]
    static let nearbyDeviceKeys = ["Passkey from Nearby Device…"]
    static let hereKeys = ["Passkey for this website": "passkey", "Password for this website": "password"]
    static let hereAroundKeys = ["Passkey for this website — %@": "passkey"]
    static let namedSiteKeys = [("Passkey for %@ — %@", "passkey"), ("Passkey for %@", "passkey"),
                                ("Password for %@", "password")]
    var rowWords = [pid_t: RowWords]()

    func rowWords(for app: NSRunningApplication) -> RowWords {
        if let known = rowWords[app.processIdentifier] { return known }
        var words = RowWords()
        var folders = ["/System/Library/PrivateFrameworks/Safari.framework/Versions/A/Resources",
                       "/System/Cryptexes/OS/System/Library/PrivateFrameworks/Safari.framework/Versions/A/Resources"]
        if let own = app.bundleURL?.appendingPathComponent("Contents/Frameworks/Safari.framework/Versions/A/Resources") {
            folders.insert(own.path, at: 0)  // a Safari that brings its own
        }
        for folder in folders where words.rest.isEmpty {
            let tables = (try? FileManager.default.contentsOfDirectory(atPath: folder)) ?? []
            for name in tables where name.hasSuffix(".lproj") {
                guard let table = NSDictionary(contentsOfFile: "\(folder)/\(name)/Localizable.strings") else { continue }
                for key in Self.allPasswordsKeys { if let text = table[key] as? String { words.all.insert(text) } }
                for key in Self.nearbyDeviceKeys { if let text = table[key] as? String { words.device.insert(text) } }
                for key in Self.restOfSiteKeys { if let text = table[key] as? String { words.rest.insert(text) } }
                for key in Self.restOfNamedSiteKeys {
                    if let text = table[key] as? String, let name = text.range(of: "%@") {
                        words.restAround.append((String(text[..<name.lowerBound]), String(text[name.upperBound...])))
                    }
                }
                for (key, kind) in Self.hereKeys { if let text = table[key] as? String { words.here[text] = kind } }
                for (key, kind) in Self.hereAroundKeys {
                    if let text = table[key] as? String { words.hereAround.append((text.components(separatedBy: "%@"), kind)) }
                }
                for (key, kind) in Self.namedSiteKeys {
                    if let text = table[key] as? String { words.named.append((text.components(separatedBy: "%@"), kind)) }
                }
            }
        }
        // A text that words two rows, in two languages, is the one nobody presses.
        words.rest.subtract(words.all.union(words.device))
        let system = "/System/Library/PrivateFrameworks/AutoFillUI.framework/Versions/A/Resources/Localizable.loctable"
        for (_, table) in NSDictionary(contentsOfFile: system) ?? [:] {
            guard let table = table as? [String: Any] else { continue }
            for key in Self.allPasswordsKeys { if let text = table[key] as? String { words.all.insert(text) } }
        }
        rowWords[app.processIdentifier] = words
        log("read how \(app.localizedName ?? "?") words the rows under its list of accounts: "
            + "\(words.all.count) for all passwords, \(words.rest.count + words.restAround.count) for the rest of a site's, "
            + "\(words.device.count) for a device nearby, \(words.here.count) for an account of this website")
        return words
    }

    // The list the app has up under a field of the window, as its rows read from the top: the texts of each, and
    // its middle, where a press chooses it. Safari's row for an account has two texts, the name and the site it was
    // saved for, and a line between rows has none. A row with one text leads on, and says where to if its words are
    // known: to the "rest" of the site's accounts, or to "all" the user's passwords. Nil when no such list is up.
    func popUpList(of touch: Touch) -> (number: Int, rows: [[String: Any]])? {
        guard let frame = Self.frame(of: touch.window) else { return nil }
        let windows: [AXUIElement] = attribute(appElement(touch.app.processIdentifier), kAXWindowsAttribute) ?? []
        for window in windows {
            guard let role: String = attribute(window, kAXRoleAttribute), role != kAXWindowRole,
                  let box = Self.frame(of: window), frame.insetBy(dx: -40, dy: -40).intersects(box) else { continue }
            var found = CGWindowID(0)
            guard Self.windowNumber?(window, &found) == .success, !touch.known.contains(Int(found)),
                  let table = Self.firstTable(in: window) else { continue }
            touch.lists.insert(Int(found))
            var rows: [AXUIElement] = attribute(table, kAXRowsAttribute) ?? []
            if rows.isEmpty {
                rows = ((attribute(table, kAXChildrenAttribute) as [AXUIElement]?) ?? []).filter {
                    (attribute($0, kAXRoleAttribute) as String?) == kAXRowRole
                }
            }
            let words = rowWords(for: touch.app)
            return (Int(found), rows.prefix(40).map { row in
                let place = Self.frame(of: row) ?? .zero, texts = Self.texts(in: row)
                var said: [String: Any] = ["texts": texts, "at": [Double(place.midX), Double(place.midY)],
                                           "selected": flag(row, kAXSelectedAttribute)]
                if texts.count == 1, let leads = words.leads(texts[0]) { said["to"] = leads }
                if texts.count >= 2, let told = words.told(texts[1]) {
                    said["kind"] = told.kind
                    if told.here { said["here"] = true }
                    if let site = told.site { said["site"] = site }
                }
                return said
            })
        }
        return nil
    }

    // The fields for typing in the page a window shows, as the app's own tree has them, from the top: where each
    // is on the screen, whether it is one for a password, and whether it holds something, never what. A page's
    // script can't read a form that sits in a frame of another site, and can't say where its fields are; the tree
    // has them all the same (measured on Safari 27.2, 7 December 2026). `within` keeps to the fields in one part of
    // the screen, which is how the server asks for those of one frame.
    func entryFields(_ query: String, number: Int, within: [Double]?, id: Any) {
        guard let app = running(query), let window = window(of: app, numbered: number) else {
            return emit(["id": id, "fields": NSNull(), "state": "unknown"])
        }
        let part = within.flatMap { $0.count == 4 ? CGRect(x: $0[0], y: $0[1], width: $0[2], height: $0[3]) : nil }
        var fields = [(box: CGRect, said: [String: Any])](), queue: [(AXUIElement, Bool)] = [(window, false)]
        var visited = 0, page = false
        let began = Date()
        while visited < queue.count, visited < 6000, -began.timeIntervalSinceNow < 1.5 {
            let (element, inPage) = queue[visited]
            visited += 1
            let role: String = attribute(element, kAXRoleAttribute) ?? ""
            let isPage = inPage || role == "AXWebArea"
            page = page || isPage
            if inPage, role == kAXTextFieldRole, let box = Self.frame(of: element), box.width > 8, box.height > 8,
               (attribute(element, kAXEnabledAttribute) as Bool?) != false,
               part?.contains(CGPoint(x: box.midX, y: box.midY)) != false {
                let subrole: String = attribute(element, kAXSubroleAttribute) ?? ""
                if subrole != kAXSearchFieldSubrole {
                    let secure = subrole == kAXSecureTextFieldSubrole
                    let value: String = attribute(element, kAXValueAttribute) ?? ""
                    // An empty password field gives its placeholder as its value, and a filled one a dot for each
                    // character; an empty name field gives nothing (measured on Safari 27.2, 7 December 2026).
                    let hint: String? = secure ? attribute(element, kAXPlaceholderValueAttribute) : nil
                    let holds = !value.isEmpty && value != hint
                    fields.append((box, ["at": [Double(box.midX), Double(box.midY)],
                                         "secure": secure, "holds": holds,
                                         "dom": (attribute(element, "AXDOMIdentifier") as String?) ?? "",
                                         "focused": flag(element, kAXFocusedAttribute)]))
                }
            } else if role != kAXTextFieldRole {
                queue += ((attribute(element, kAXChildrenAttribute) as [AXUIElement]?) ?? []).map { ($0, isPage) }
            }
        }
        fields.sort { ($0.box.minY, $0.box.minX) < ($1.box.minY, $1.box.minX) }
        emit(["id": id, "fields": fields.prefix(12).map(\.said), "page": page])
    }

    // How a list reads, as a number: the server sends it back to hear of the list once it reads otherwise.
    static func reading(of rows: [[String: Any]]) -> String {
        var sum: UInt64 = 5381
        for row in rows {
            for text in (row["texts"] as? [String] ?? []) + ["|"] {
                for unit in text.utf8 { sum = sum &* 33 &+ UInt64(unit) }
            }
        }
        return String(sum, radix: 16)
    }

    func readChoices(wait: Double, unlike: String?, after: Int?, id: Any) {
        guard let touch else { return emit(["id": id, "state": "none"]) }
        if let waiting = touch.choosing { emit(["id": waiting.id, "state": "replaced"]) }
        touch.choosing = (id, Date() + wait, unlike, after)
        if touch.pressBy != nil { touch.pressBy = Date() + Self.touchPress + wait }  // the server is at work on it
        answerChoices(touch)
    }

    // The rows go out once the list is up and, when the server has seen one, once it reads otherwise than that one
    // did: a row that was pressed, or a name in the field, changes it a moment later. A browser that lost the front
    // has taken its list down, so then the server hears that the user got in.
    func answerChoices(_ touch: Touch) {
        guard let asked = touch.choosing else { return }
        func reply(_ said: [String: Any]) {
            touch.choosing = nil
            emit(said.merging(["id": asked.id]) { first, _ in first })
        }
        guard touch.armedAt != nil, touch.cameForward else { return reply(["state": "interrupted"]) }
        let found = popUpList(of: touch), reads = found.map { Self.reading(of: $0.rows) }
        if let found, let reads, reads != asked.unlike, found.number != asked.after {
            return reply(["state": "list", "window": found.number, "rows": found.rows, "reads": reads])
        }
        guard Date() >= asked.until else { return }
        if let found, let reads, found.number != asked.after {  // the list the server pressed a row of, as it was
            return reply(["state": "list", "window": found.number, "rows": found.rows, "reads": reads, "same": true])
        }
        reply(["state": "none"])
    }

    // Whether the app's keyboard is in the touch's own window, or in a sheet or list of it.
    func keyboardIsIn(_ touch: Touch) -> Bool {
        var current: AXUIElement? = attribute(appElement(touch.app.processIdentifier), kAXFocusedUIElementAttribute)
        var steps = 0
        while let element = current, steps < 16 {
            if CFEqual(element, touch.window) { return true }
            current = attribute(element, kAXParentAttribute)
            steps += 1
        }
        return false
    }

    // A sheet nobody is coming for is cancelled: by the button its app says cancels it, or else by Escape, sent to
    // the app's own process and only while the app's keyboard is in that window: at any other time the key would go
    // to a page of the user's. Safari's sheet for filling a saved account names no such button and closes at
    // Escape; its passkey sheet takes no key at all (both measured). Says how it was done, or nil when it wasn't.
    @discardableResult
    func cancel(_ sheet: AXUIElement?, of touch: Touch) -> String? {
        guard -touch.cancelledAt.timeIntervalSinceNow > 0.4 else { return nil }
        touch.cancelledAt = Date()
        if let sheet, let button: AXUIElement = attribute(sheet, kAXCancelButtonAttribute) {
            return AXUIElementPerformAction(button, kAXPressAction as CFString) == .success ? "button" : nil
        }
        guard keyboardIsIn(touch) else { return nil }
        for down in [true, false] {
            CGEvent(keyboardEventSource: nil, virtualKey: 53, keyDown: down)?.postToPid(touch.app.processIdentifier)
        }
        return "escape"
    }

    static func hasSecureField(_ sheet: AXUIElement) -> Bool {
        var queue = [sheet], visited = 0
        while visited < queue.count, visited < 60 {
            let item = queue[visited]
            visited += 1
            if (attribute(item, kAXSubroleAttribute) as String?) == kAXSecureTextFieldSubrole { return true }
            queue += (attribute(item, kAXChildrenAttribute) as [AXUIElement]?) ?? []
        }
        return false
    }

    // Why a sheet isn't one to hold for the user's touch, if it isn't. A key of theirs that ended a pause went to the
    // browser, and Return at the sheet turns it into one that asks for the Mac's own password, in a field they
    // can't see (measured on Safari, 1 December 2026). So the sheet has to have no such field. It also has to name
    // the account whose row was pressed: nothing was seen to open one for another account, and Return with the
    // list up sends the form instead of choosing a row, but a sheet for the wrong account would fill the wrong one.
    func unfit(_ sheet: AXUIElement, for touch: Touch) -> String? {
        if Self.hasSecureField(sheet) { return "password" }
        guard let says = touch.says, !touch.judged else { return nil }
        let text = contents(of: sheet).text
        guard !text.isEmpty else { return nil }  // it is still drawing itself
        touch.judged = true
        return text.localizedCaseInsensitiveContains(says) ? nil : "wrong"
    }

    func sheetText(_ touch: Touch) -> String {
        guard let element = sheet(on: touch)?.element else { return "" }
        return contents(of: element).text
    }

    // Each time the front was taken in a pause that wasn't one, the next pause has to be twice as long, whatever
    // the user's hands did to end it: a hand that rests on the mouse between two moves pauses for half a second
    // again and again, and on 1 December 2026 the front went to the browser and back twelve times within two
    // seconds of the time before, which the user saw as their app losing its focus for a moment.
    func isPause(for touch: Touch) -> Bool {
        let choosing = touch.choosesFirst && !touch.sheet  // no sheet yet, so nobody is reaching for the sensor
        let base = choosing ? Self.listQuiet : Self.touchQuiet, idle = choosing ? Self.listIdle : Self.touchIdle
        let longer = pow(2, Double(touch.mistaken))
        let quiet = min(Self.touchBackOff, base * longer), still = min(Self.touchBackOff, idle * longer)
        return Self.secondsSince(.keyDown) >= quiet && !Self.touchInput.contains { Self.secondsSince($0) < still }
    }

    func raise(_ touch: Touch) {
        AXUIElementSetAttributeValue(touch.window, kAXMainAttribute as CFString, kCFBooleanTrue)
        AXUIElementPerformAction(touch.window, kAXRaiseAction as CFString)
    }

    func arm(_ touch: Touch) {
        let pid = touch.app.processIdentifier, current = NSWorkspace.shared.frontmostApplication
        if current?.processIdentifier == pid {  // the user is in another window of the same app
            let theirs: AXUIElement? = attribute(appElement(pid), kAXFocusedWindowAttribute)
            touch.userWindow = theirs.flatMap { CFEqual($0, touch.window) ? nil : $0 }
        } else {
            (touch.previous, touch.userWindow) = (current, nil)
            touch.previousWindow = current.flatMap { Self.frontWindow(of: $0.processIdentifier) }
        }
        (touch.armedAt, touch.cameForward, touch.nudged) = (Date(), false, false)
        allowed = pid
        allowedUntil = .distantFuture  // until it is given back
        oursUntil[pid] = Date() + Self.oursGrace  // it comes forward by this, not by the click the user just made
        raise(touch)
        // The app comes forward by that one window, as it does when the window is clicked: its others stay where they
        // are. macOS doesn't activate an app for a helper in the background, and an app that is asked itself brings
        // its main window along, which on a second arming, with the sheet open, was a window of the user's: it lay
        // over their app for half a second. So the app is asked itself only where this can't be done.
        if !Self.bringForward(touch.app, window: touch.number) { touch.app.activate() }
    }

    static let processOf = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "GetProcessForPID").map {
        unsafeBitCast($0, to: (@convention(c) (pid_t, UnsafeMutableRawPointer) -> Int32).self)
    }
    static let frontByWindow = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "_SLPSSetFrontProcessWithOptions").map {
        unsafeBitCast($0, to: (@convention(c) (UnsafeMutableRawPointer, UInt32, UInt32) -> Int32).self)
    }

    static let postRecord = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "SLPSPostEventRecordTo").map {
        unsafeBitCast($0, to: (@convention(c) (UnsafeMutableRawPointer, UnsafeMutablePointer<UInt8>) -> Int32).self)
    }

    // Make an app the active one with one of its windows only, by the window server's number for it, and give that
    // window the keyboard, which the app coming forward doesn't do by itself: a page in it still said it had no
    // focus. These calls aren't public, so each is looked up, and false says that one is missing or refused.
    static func bringForward(_ app: NSRunningApplication, window number: Int) -> Bool {
        guard let processOf, let frontByWindow, let postRecord else { return false }
        var process = [UInt32](repeating: 0, count: 2)
        let byUser: UInt32 = 0x200  // as if the user had chosen the window
        return process.withUnsafeMutableBytes { bytes -> Bool in
            guard let base = bytes.baseAddress, processOf(app.processIdentifier, base) == 0,
                  frontByWindow(base, UInt32(number), byUser) == 0 else { return false }
            // The window server's own record of a window becoming the key one, begun and ended.
            var record = [UInt8](repeating: 0, count: 0xf8)
            record[0x04] = 0xf8
            record[0x3a] = 0x10
            withUnsafeBytes(of: UInt32(number)) { record.replaceSubrange(0x3c..<0x40, with: $0) }
            record.replaceSubrange(0x20..<0x30, with: [UInt8](repeating: 0xff, count: 0x10))
            for phase: UInt8 in [0x01, 0x02] {
                record[0x08] = phase
                _ = postRecord(base, &record)
            }
            return true
        }
    }

    // Their app has the front again, or the window of that app they were in. If they went elsewhere themselves
    // meanwhile, nothing is done: they are where they want to be.
    func disarm(_ touch: Touch, why: String, telling: Bool = true) {
        guard let armed = touch.armedAt else { return }
        let pid = touch.app.processIdentifier, name = touch.app.localizedName ?? "?"
        let held = -armed.timeIntervalSinceNow
        touch.armedAt = nil
        touch.held += touch.cameForward ? held : 0
        allowedUntil = .distantPast
        oursUntil[pid] = nil
        if NSWorkspace.shared.frontmostApplication?.processIdentifier == pid {
            if let theirs = touch.userWindow {
                AXUIElementSetAttributeValue(theirs, kAXMainAttribute as CFString, kCFBooleanTrue)
                AXUIElementPerformAction(theirs, kAXRaiseAction as CFString)
            } else if let previous = touch.previous, !previous.isTerminated {
                front = previous
                // Their app comes back by the window they were in, at once and with nothing else of it moving.
                if !(touch.previousWindow.map { Self.bringForward(previous, window: $0) } ?? false) { previous.activate() }
                // An app that didn't come is asked itself, unless the browser has the front again for a new pause.
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) {
                    guard touch.armedAt == nil,
                          NSWorkspace.shared.frontmostApplication?.processIdentifier == pid else { return }
                    AXUIElementSetAttributeValue(appElement(previous.processIdentifier), kAXFrontmostAttribute as CFString,
                                                 kCFBooleanTrue)
                }
            }
        }
        log("\(name) had the front for \(String(format: "%.2f", held)) s with its window out of sight, "
            + "for the user's touch\(touch.how.isEmpty ? "" : ", brought " + touch.how): \(why)")
        if touch.cameForward, telling { emit(["event": "touch", "armed": false]) }
    }

    func touchTick() {
        guard let touch else { return }
        let pid = touch.app.processIdentifier
        if touch.app.isTerminated { return endTouch("gone") }
        touch.ticks += 1
        if touch.ticks % Self.touchSheetTicks == 0 { answerChoices(touch) }
        if touch.ticks % Self.touchSheetTicks == 0, let found = sheet(on: touch) {
            if found.open, !touch.sheet, touch.choosesFirst, !touch.picked {
                // No row was pressed yet, so nobody waits at this sheet, whatever opened it.
                if cancel(found.element, of: touch) != nil {
                    log("\(touch.app.localizedName ?? "?") asked for a touch before an account was chosen, in a "
                        + "window out of sight: cancelled")
                }
            } else if found.open, !touch.sheet {
                touch.sheet = true
                let text = found.element.map { contents(of: $0).text } ?? ""
                emit(["event": "touch", "sheet": true, "armed": touch.cameForward && touch.armedAt != nil, "text": text])
            } else if !found.open, touch.sheet {
                return endTouch(touch.ending ?? "closed")
            }
            if found.open, touch.sheet, let element = found.element, touch.ending == nil,
               let why = unfit(element, for: touch) {
                touch.ending = why
                touch.unfitSince = Date()
                disarm(touch, why: "its sheet isn't the one to touch (\(why)), and is cancelled", telling: false)
                emit(["event": "touch", "sheet": false, "state": why])
            }
            if let since = touch.unfitSince, found.open {
                cancel(found.element, of: touch)
                if -since.timeIntervalSinceNow > 2 { return endTouch(touch.ending ?? "failed") }  // it didn't go
            }
            if found.open, touch.sheet, touch.ending == nil, let element = found.element {
                let live: [Bool?] = touch.buttons.map { attribute($0, kAXEnabledAttribute) }
                if touch.buttons.isEmpty {
                    touch.buttons = Self.liveButtons(in: element)
                } else if !touch.done, live.contains(false) {
                    touch.done = true
                    disarm(touch, why: "the sheet has the touch, and their app is back while it closes", telling: false)
                    emit(["event": "touch", "done": true])
                } else if touch.done, live.allSatisfy({ $0 == true }) {
                    // Its buttons can be pressed again: it didn't take that finger, and waits for another.
                    touch.done = false
                    emit(["event": "touch", "sheet": true, "armed": false, "text": contents(of: element).text])
                }
            }
        }
        if let armed = touch.armedAt {
            let held = -armed.timeIntervalSinceNow
            let isFront = NSWorkspace.shared.frontmostApplication?.processIdentifier == pid
            if !touch.cameForward {
                if isFront {
                    touch.cameForward = true
                    touch.how = touch.nudged ? "asked itself" : "by its window"
                    raise(touch)  // the app came forward with the window that was its main one, which may be another
                    if let asked = touch.asked {
                        (touch.asked, touch.pressBy) = (nil, Date() + Self.touchPress)
                        emit(["id": asked.id, "state": "armed"])
                    }
                    emit(["event": "touch", "armed": true])
                } else if held > Self.touchNudge, !touch.nudged, !touch.sheet {
                    // Only before the sheet is open: with it open, an app asked itself brought a window of the user's
                    // over their app. Then this arming fails instead.
                    touch.nudged = true
                    raise(touch)
                    AXUIElementSetAttributeValue(appElement(pid), kAXFrontmostAttribute as CFString, kCFBooleanTrue)
                } else if held > Self.touchSettle {
                    touch.failed += 1
                    disarm(touch, why: "macOS didn't bring it forward")
                    if touch.failed >= Self.touchTries { return endTouch("failed") }
                }
            } else if Self.touchInput.contains(where: { Self.secondsSince($0) < held - 0.05 }) {
                touch.mistaken += 1
                disarm(touch, why: "the user did something, and has their app back")
            } else if !isFront {
                touch.mistaken += 1  // the user went to another app: that was no pause either
                disarm(touch, why: "another app came forward")
            }
        } else if !touch.done, touch.ending == nil, touch.asked != nil || (touch.watch != nil && touch.sheet),
                  lent == nil, Date() >= touch.notBefore, isPause(for: touch) {
            arm(touch)
        }
        if let asked = touch.asked, Date() >= asked.until, !(touch.armedAt != nil && !touch.cameForward) {
            return endTouch("busy")
        }
        // A user who is busy isn't interrupted, and hears why nothing happens: the notch asks them to pause.
        if touch.asked != nil, touch.armedAt == nil, !touch.toldWaiting,
           touch.choosesFirst || -touch.since.timeIntervalSinceNow > Self.touchTell {
            touch.toldWaiting = true
            emit(["event": "touch", "waiting": true])
        }
        if touch.watch == nil, let by = touch.pressBy, Date() >= by { return endTouch("abandoned") }
        if let watch = touch.watch {
            if !touch.sheet, Date() >= watch.opensBy { return endTouch("none") }
            if Date() >= watch.until { return endTouch("timeout") }
        }
    }

    // Every way out gives the front back. A sheet nobody is coming for is cancelled by its own Cancel button, which
    // the app names whatever its language, so that it isn't left waiting where nobody sees it.
    func endTouch(_ state: String) {
        guard let touch else { return }
        self.touch = nil
        touch.timer?.invalidate()
        var cancelled = false, escaped = false
        if touch.sheet, !["closed", "replaced", "gone"].contains(state), let found = sheet(on: touch), found.open {
            touch.cancelledAt = .distantPast
            let how = cancel(found.element, of: touch)
            (cancelled, escaped) = (how == "button", how == "escape")
        }
        if let choosing = touch.choosing {
            touch.choosing = nil
            emit(["id": choosing.id, "state": state == "ended" ? "none" : state])
        }
        disarm(touch, why: "it ended: \(state)", telling: false)  // the notch goes dark, with nothing more to say
        let front = NSWorkspace.shared.frontmostApplication?.localizedName ?? "another app"
        var said: [String: Any] = ["state": state, "sheet": touch.sheet, "cancelled": cancelled, "escaped": escaped,
                                   "front": front, "done": touch.done,
                                   "interrupted": touch.mistaken, "held": (touch.held * 100).rounded() / 100,
                                   "waited": (-touch.since.timeIntervalSinceNow * 100).rounded() / 100]
        if let asked = touch.asked {
            said["id"] = asked.id
            emit(said)
        }
        if let watch = touch.watch {
            said["id"] = watch.id
            emit(said)
        }
        emit(["event": "touch", "sheet": false, "state": state])
    }

    func running(_ query: String) -> NSRunningApplication? {
        if let app = known[key(query)], !app.isTerminated { return app }
        known[key(query)] = matching(query)
        return known[key(query)]
    }

    // MARK: a dialog over a window the user can't see

    // A page's dialog, or its browser's, that came up over a window. It is a sheet of the window, a part of the
    // window that says it is a dialog, outside the page itself, which can hold thousands of elements and things it
    // calls dialogs, or another window of the app that is a dialog and lies over this one. On the user's screen
    // (`inside`) only the part of the window that says it is a dialog is taken, as a page's alert, confirm or prompt
    // is in Safari: a sheet there can be the user's own, such as the file chooser of an upload field or Print, and a
    // dialog of another of the app's windows can lie over this one.
    func dialog(over window: AXUIElement, of app: NSRunningApplication, inside: Bool = false) -> AXUIElement? {
        // A browser that holds a dialog is slow to answer, and this runs where a click on the Dock is heard too.
        let until = Date() + 1.5
        AXUIElementSetMessagingTimeout(window, 0.5)
        if !inside, let sheets: [AXUIElement] = attribute(window, "AXSheets"), let sheet = sheets.first { return sheet }
        var queue = [window], visited = 0
        while visited < queue.count, visited < 400, Date() < until {
            let element = queue[visited]
            visited += 1
            let role: String = attribute(element, kAXRoleAttribute) ?? ""
            if role == "AXWebArea" || (inside && role == kAXSheetRole) { continue }
            if visited > 1, (attribute(element, kAXSubroleAttribute) as String?) == kAXDialogSubrole { return element }
            queue += attribute(element, kAXChildrenAttribute) as [AXUIElement]? ?? []
        }
        guard !inside, let frame = Self.frame(of: window) else { return nil }
        let others: [AXUIElement] = attribute(appElement(app.processIdentifier), kAXWindowsAttribute) ?? []
        return others.first { other in
            guard !CFEqual(other, window), let lies = Self.frame(of: other),
                  [kAXDialogSubrole, kAXSystemDialogSubrole].contains(attribute(other, kAXSubroleAttribute) ?? "")
            else { return false }
            return frame.contains(CGPoint(x: lies.midX, y: lies.midY))
        }
    }

    // What the dialog says, the buttons that answer it, and the field a prompt has for an answer.
    func parts(of dialog: AXUIElement) -> (text: String, buttons: [(name: String, element: AXUIElement)],
                                           field: AXUIElement?) {
        let controls: Set<String> = [kAXCloseButtonSubrole, kAXMinimizeButtonSubrole, kAXZoomButtonSubrole,
                                     kAXFullScreenButtonSubrole]
        var texts = [String](), buttons = [(name: String, element: AXUIElement)](), field: AXUIElement?
        var queue = [dialog], visited = 0
        while visited < queue.count, visited < 150 {
            let element = queue[visited]
            visited += 1
            let role: String = attribute(element, kAXRoleAttribute) ?? ""
            if role == kAXStaticTextRole || role == kAXTextAreaRole {
                if let value: String = attribute(element, kAXValueAttribute), !value.isEmpty, !texts.contains(value) {
                    texts.append(value)
                }
            } else if role == kAXTextFieldRole {
                field = field ?? element
            } else if role == kAXButtonRole, let name: String = attribute(element, kAXTitleAttribute), !name.isEmpty,
                      !controls.contains(attribute(element, kAXSubroleAttribute) ?? "") {
                buttons.append((name, element))
            }
            queue += attribute(element, kAXChildrenAttribute) as [AXUIElement]? ?? []
        }
        return (String(texts.joined(separator: " ").prefix(400)), Array(buttons.prefix(6)), field)
    }

    // Says what dialog is over the window, and presses one of its buttons when asked to, after typing into its field.
    // Over a window on the user's screen only when the server says it has made sure the dialog is its chat's
    // (`inSight`), as it does for a page it showed them, and then only a dialog inside that window. A press by
    // accessibility answers it without taking the front or the pointer.
    func answerDialog(_ query: String, number: Int, press: String?, type: String?, inSight: Bool, id: Any) {
        guard let app = running(query), let window = window(of: app, numbered: number) else {
            return emit(["id": id, "dialog": NSNull(), "state": "unknown"])
        }
        let away = Self.isOnAgentDesktop(window)
        guard away || inSight else { return emit(["id": id, "dialog": NSNull(), "state": "inSight"]) }
        guard let dialog = dialog(over: window, of: app, inside: !away) else {
            return emit(["id": id, "dialog": NSNull()])
        }
        let found = parts(of: dialog)
        var reply: [String: Any] = ["id": id, "dialog": ["text": found.text, "buttons": found.buttons.map(\.name),
                                                         "field": found.field != nil], "inSight": !away]
        if let press {
            if let type, let field = found.field {
                AXUIElementSetAttributeValue(field, kAXValueAttribute as CFString, type as CFString)
            }
            let button = found.buttons.first { $0.name == press }
            reply["pressed"] = button.map {
                AXUIElementPerformAction($0.element, kAXPressAction as CFString) == .success
            } ?? false
            if reply["pressed"] as? Bool == true {
                let place = away ? "a window on the agent's desktop" : "a window on the user's screen"
                log("pressed \"\(press)\" in a dialog of \(app.localizedName ?? "?") over \(place)")
            }
        }
        emit(reply)
    }

    // MARK: quiet launches

    // Opening or parking the system's folder viewer can change the user's desktop as well as their windows.
    static let folderViewer = NSWorkspace.shared.urlForApplication(toOpen: URL(fileURLWithPath: "/", isDirectory: true))

    static func viewsFolders(_ url: URL?) -> Bool {
        guard let url, let viewer = folderViewer else { return false }
        return url.standardizedFileURL == viewer.standardizedFileURL
            || Bundle(url: url)?.bundleIdentifier.map { $0 == Bundle(url: viewer)?.bundleIdentifier } == true
    }

    func open(_ query: String, deny: [String], id: Any, desktopFirst: Bool = false, document: String? = nil,
              existingOnly: Bool = false) {
        var app = running(query)
        guard let url = app?.bundleURL ?? applicationURL(query) else {
            emit(["id": id, "state": app == nil ? "unknown" : "running"])  // the engine may still find it
            return
        }
        let bundle = Bundle(url: url), info = bundle?.infoDictionary
        let names = [query, url.deletingPathExtension().lastPathComponent,
                     FileManager.default.displayName(atPath: url.path), bundle?.bundleIdentifier,
                     info?["CFBundleName"] as? String, info?["CFBundleDisplayName"] as? String]
        guard Set(names.compactMap { $0 }.map(key)).isDisjoint(with: deny.map(key)) else {
            emit(["id": id, "state": "denied"])
            return
        }
        if Self.viewsFolders(url) {
            emit(["id": id, "state": "viewer"])
            return
        }
        // The name asked for may not be the one it runs under: "Visual Studio Code" runs as "Code".
        if app == nil, let identifier = bundle?.bundleIdentifier {
            app = NSRunningApplication.runningApplications(withBundleIdentifier: identifier).first
            known[key(query)] = app
        }
        if let document {
            return openDocument(document, with: url, running: app, id: id)
        }
        if existingOnly {
            return emit(["id": id, "state": app == nil ? "unknown" : "running"])
        }
        // Some apps show a window in spite of a hidden launch, where they last had one. For an app an agent used
        // before, that is on the agent's desktop, where it shows the user nothing, if the desktop is there by then.
        // Made after the app was open, as it used to be, the desktop came too late: the window, nearly as large as
        // the screen, was on the user's screen for a quarter of a second, and again for a fifth.
        func start(_ state: String, limit: Double) {
            guard desktopFirst else { return launch(url, id: id, state: state, limit: limit) }
            withDesktop { [self] area in
                guard area != nil else { return emit(["id": id, "state": "no desktop"]) }
                // The user may have opened the app or taken it back while the display was being made.
                if let current = running(query), current.isActive || current != app || Self.hasWindows(current) {
                    return emit(["id": id, "state": current.isActive ? "active" : "running"])
                }
                launch(url, id: id, state: state, limit: limit)
            }
        }
        if let app {
            if app.activationPolicy == .regular, !Self.hasWindows(app) {
                if app.isActive { return emit(["id": id, "state": "active"]) }
                start("reopened", limit: 2)  // the engine needs a window to work on
                return
            }
            emit(["id": id, "state": "running", "active": app.isActive,
                  "otherFullScreen": desktopFirst && !Self.fullScreenElsewhere(app).isEmpty])
            return
        }
        start("opened", limit: Self.noWindowLimit)
    }

    func privateWindows(_ app: NSRunningApplication) -> Bool {
        guard parked[app.processIdentifier]?.app == app, let area = desktop.bounds, desktop.isReady,
              let list: [AXUIElement] = attribute(appElement(app.processIdentifier), kAXWindowsAttribute),
              !list.isEmpty, list.allSatisfy({ Self.titleBar(of: $0).map(area.contains) == true }),
              Self.fullScreenElsewhere(app).isEmpty, !seesWindow(of: app) else { return false }
        return !app.isTerminated && !app.isActive
    }

    // A document goes to exactly the named handler, never a default opener or an app with the user's windows.
    // An existing app must still be on this watcher's display at dispatch, even if it was private a moment ago.
    func openDocument(_ path: String, with url: URL, running app: NSRunningApplication?, id: Any) {
        func reply(_ state: String) { emit(["id": id, "state": state]) }
        let file = URL(fileURLWithPath: path)
        guard #available(macOS 12, *), path.hasPrefix("/"), let identifier = Bundle(url: url)?.bundleIdentifier,
              let facts = try? file.resourceValues(forKeys: [.isRegularFileKey, .isAliasFileKey, .isSymbolicLinkKey,
                                                              .isExecutableKey, .volumeIsLocalKey]),
              facts.isRegularFile == true, facts.isAliasFile == false, facts.isSymbolicLink == false,
              facts.isExecutable == false, facts.volumeIsLocal == true,
              !NSWorkspace.shared.urlsForApplications(toOpen: URL(string: "https://example.invalid/")!).contains(where: {
                  Bundle(url: $0)?.bundleIdentifier == identifier
              }),
              NSWorkspace.shared.urlsForApplications(toOpen: file).contains(where: {
                  $0.standardizedFileURL == url.standardizedFileURL
              }) else { return reply("unsupported") }
        if let app {
            let pid = app.processIdentifier
            guard app.bundleURL?.standardizedFileURL == url.standardizedFileURL,
                  NSRunningApplication.runningApplications(withBundleIdentifier: identifier).count == 1,
                  launchedFresh.contains(pid), launchedHidden.contains(pid),
                  privateWindows(app) else { return reply("shared") }
            oursUntil[pid] = Date() + Self.oursGrace
            launch(url, id: id, state: "sent", limit: 0, document: file, recipient: app)
        } else {
            withDesktop { [self] area in
                guard area != nil else { return reply("no desktop") }
                guard NSRunningApplication.runningApplications(withBundleIdentifier: identifier).isEmpty else {
                    return reply("shared")
                }
                launch(url, id: id, state: "openedFile", limit: Self.noWindowLimit, document: file)
            }
        }
    }

    func launch(_ url: URL, id: Any, state: String, limit: Double, document: URL? = nil,
                recipient: NSRunningApplication? = nil) {
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.activates = false
        configuration.hides = recipient == nil
        configuration.addsToRecentItems = false
        configuration.promptsUserIfNeeded = false
        if recipient == nil { opening.insert(url.standardizedFileURL) }
        let completed: (NSRunningApplication?, Error?) -> Void = { [self] app, error in
            DispatchQueue.main.async { [self] in
                if let recipient {
                    let sent = error == nil && app == recipient && privateWindows(recipient)
                    emit(["id": id, "state": sent ? "sent" : "unconfirmed"])
                    return
                }
                opening.remove(url.standardizedFileURL)
                if document != nil && (error != nil || app?.bundleURL?.standardizedFileURL != url.standardizedFileURL) {
                    emit(["id": id, "state": "unconfirmed"])
                    return
                }
                if let app {
                    launchedHidden.insert(app.processIdentifier)
                    if state == "opened" || state == "openedFile" { launchedFresh.insert(app.processIdentifier) }
                }
                keepHidden(app, id: id, state: state, limit: limit)
            }
        }
        if let document {
            NSWorkspace.shared.open([document], withApplicationAt: url, configuration: configuration, completionHandler: completed)
        } else {
            NSWorkspace.shared.openApplication(at: url, configuration: configuration, completionHandler: completed)
        }
    }

    // Some apps ignore `hides` or show themselves once their window is up (Blender), and the engine needs that
    // window, so this hides the app until it has one, and for a moment after in case it shows itself again.
    func keepHidden(_ launched: NSRunningApplication?, id: Any?, state: String = "opened",
                    limit: Double = noWindowLimit) {
        func reply(_ state: String) {
            guard let id else { return }
            if state == "openedFile" {
                // Keep the process we launched. Resolving a name again could park somebody else's app.
                guard let app = launched, app.isHidden, !app.isTerminated, !app.isActive,
                      launchedHidden.contains(app.processIdentifier), let area = desktop.bounds, desktop.isReady else {
                    return emit(["id": id, "state": "unconfirmed"])
                }
                return moveToDesktop([app], area: area, id: id, document: true)
            }
            emit(["id": id, "state": state])
        }
        guard let app = launched else {
            reply("failed")
            return
        }
        let pid = app.processIdentifier, started = Date(), element = appElement(pid), trusted = AXIsProcessTrusted()
        var finished: Date?, replied: Date?
        keptHidden.insert(pid)
        Timer.scheduledTimer(withTimeInterval: 0.05, repeats: true) { [self] timer in
            if app.isTerminated || !keptHidden.contains(pid) || (app.isActive && Self.userSwitched())
                || clickedDockIcon(of: app)
                || (replied.map { -$0.timeIntervalSinceNow > Self.hideGuard } ?? false) {
                if replied == nil { reply(state) }
                keptHidden.remove(pid)
                timer.invalidate()
                return
            }
            if !app.isHidden { app.hide() }
            if finished == nil, app.isFinishedLaunching { finished = Date() }
            guard replied == nil else { return }
            let list: [AXUIElement] = trusted ? attribute(element, kAXWindowsAttribute) ?? [] : []
            let waited = finished.map { -$0.timeIntervalSinceNow > limit } ?? false
            if (app.isHidden && !list.isEmpty) || (!trusted && finished != nil) || waited
                || -started.timeIntervalSinceNow > Self.openLimit {
                reply(state)
                replied = Date()
            }
        }
    }

    // macOS takes a moment to put a new display in place, and a window moved before that stays where it was.
    func withDesktop(_ action: @escaping (CGRect?) -> Void) {
        let new = desktop.display == nil
        if new { noteUsersWindows() }
        guard desktop.open() else { return action(nil) }
        let started = Date()
        if desktop.isReady { return action(desktop.bounds) }
        Timer.scheduledTimer(withTimeInterval: 0.02, repeats: true) { [self] timer in
            if desktop.isReady || -started.timeIntervalSinceNow > 3 {
                timer.invalidate()
                if new { returnStrays() }  // before anything of the agent's goes there
                action(desktop.isReady ? desktop.bounds : nil)
            }
        }
    }

    func park(_ names: [String], onlyHidden: Bool, onlyFullScreen: Bool, target: String?, id: Any?) {
        func reply(_ state: String) {
            if let id { emit(["id": id, "state": state]) }
        }
        let apps = names.compactMap(running)
        guard apps.count == names.count, !apps.isEmpty else { return reply("unknown") }
        guard !apps.contains(where: { Self.viewsFolders($0.bundleURL) }) else {
            return reply(onlyFullScreen ? "none" : "viewer")
        }
        let elsewhere = apps.flatMap { Self.fullScreenElsewhere($0) }
        if onlyFullScreen && elsewhere.isEmpty { return reply("none") }
        if apps.contains(where: \.isActive) { return reply("active") }
        if target != nil || !elsewhere.isEmpty {
            guard apps.count == 1, let app = apps.first, let id else { return reply("ambiguous") }
            let listed: [AXUIElement] = attribute(appElement(app.processIdentifier), kAXWindowsAttribute) ?? []
            let all = listed + elsewhere.filter { w in !listed.contains { CFEqual(w, $0) } }
            let matches = all.filter { w in target.map { title(w).localizedCaseInsensitiveContains($0) } ?? true }
            if onlyFullScreen && !matches.contains(where: { w in elsewhere.contains { CFEqual(w, $0) } }) {
                return reply("none")
            }
            guard matches.count == 1, let selected = matches.first else { return reply("ambiguous") }
            let full = elsewhere.contains { CFEqual(selected, $0) }
            guard full || !flag(selected, "AXFullScreen") else { return reply("active") }
            return parkWindow(selected, in: app, full: full, before: listed, id: id)
        }
        withDesktop { [self] area in
            guard let area else { return reply("no desktop") }
            for app in apps {
                let pid = app.processIdentifier
                guard !app.isTerminated, !app.isActive, !onlyHidden || app.isHidden || parked[pid] != nil
                else { return reply("active") }
                let list: [AXUIElement] = attribute(appElement(pid), kAXWindowsAttribute) ?? []
                guard !singleWindow.contains(pid), !list.contains(where: onAnotherDesktop),
                      !list.contains(where: { flag($0, "AXFullScreen") }) else { return reply("shared") }
            }
            moveToDesktop(apps, area: area, id: id)
        }
    }

    // Some apps omit a full-screen window from AXWindows. Others list it but macOS still draws no picture
    // until the window leaves the other Space. Confirm both the owner and Space before touching either kind.
    static func fullScreenElsewhere(_ app: NSRunningApplication) -> [AXUIElement] {
        guard let layout = Spaces.layout(), !layout.showing.isEmpty,
              layout.fullScreen.contains(where: { !layout.showing.contains($0) }) else { return [] }
        let element = appElement(app.processIdentifier)
        let listed: [AXUIElement] = attribute(element, kAXWindowsAttribute) ?? []
        let main: [AXUIElement] = [kAXMainWindowAttribute, kAXFocusedWindowAttribute].compactMap { attribute(element, $0) }
        var found = [AXUIElement]()
        for window in listed + main {
            var pid: pid_t = 0, number = CGWindowID(0)
            guard !found.contains(where: { CFEqual($0, window) }), flag(window, "AXFullScreen"),
                  AXUIElementGetPid(window, &pid) == .success, pid == app.processIdentifier,
                  windowNumber?(window, &number) == .success, number > 0 else { continue }
            let spaces = Spaces.of(window: Int(number))
            guard layout.showing.isDisjoint(with: spaces), layout.fullScreen.contains(where: spaces.contains)
            else { continue }
            found.append(window)
        }
        return found
    }

    // Do not hide the process, change its main window, or move any sibling. A remote desktop can replace
    // its AX element on exit. Accept only the original or a unique new window with the same nonempty title.
    func parkWindow(_ selected: AXUIElement, in app: NSRunningApplication, full: Bool,
                    before: [AXUIElement], id: Any) {
        let pid = app.processIdentifier, name = title(selected)
        func reply(_ state: String, moved: Bool = false) { emit(["id": id, "state": state, "moved": moved]) }
        guard !app.isHidden, !flag(selected, kAXMinimizedAttribute) else { return reply("shared") }
        if parked[pid] != nil {
            return reply(ownsTarget(selected, in: app) && !full ? "parked" : "shared")
        }
        if !full && onAnotherDesktop(selected) { return reply("shared") }
        withDesktop { [self] area in
            guard let area else { return reply("no desktop") }
            guard !app.isActive, !app.isTerminated, !app.isHidden, !chose(app), parked[pid] == nil
            else { return reply("active") }
            let target = CGPoint(x: area.minX + 30, y: area.minY + 30)
            func place(_ window: AXUIElement) {
                var number = CGWindowID(0), owner: pid_t = 0
                guard !app.isActive, !app.isHidden, !app.isTerminated, !self.chose(app),
                      self.parked[pid] == nil, self.desktop.isReady, self.desktop.bounds == area,
                      AXUIElementGetPid(window, &owner) == .success, owner == pid,
                      Self.windowNumber?(window, &number) == .success, number > 0,
                      !self.onAnotherDesktop(window), !flag(window, kAXMinimizedAttribute),
                      !flag(window, "AXFullScreen"), let frame = Self.frame(of: window)
                else { return reply("unconfirmed") }
                self.parked[pid] = (app, [(window, frame.origin)], target)
                self.singleWindow.insert(pid)
                if full { self.leftFullScreen.insert(pid) }
                self.move(window, to: target)
                DispatchQueue.main.asyncAfter(deadline: .now() + Self.moveSettle) { [self] in
                    guard !app.isTerminated, !app.isActive, self.singleWindow.contains(pid),
                          self.ownsTarget(window, in: app), Self.windowNumbers(of: pid).contains(Int(number)),
                          let info = windowInfo(number), area.contains(bounds(of: info)) else {
                        if self.singleWindow.contains(pid) { self.unpark(app) }
                        return reply("unconfirmed")
                    }
                    reply("parked", moved: true)
                }
            }
            if !full { return place(selected) }
            guard Self.fullScreenElsewhere(app).contains(where: { CFEqual($0, selected) }), !app.isActive else {
                return reply("unconfirmed")
            }
            oursUntil[pid] = Date() + Self.guardTail
            guard AXUIElementSetAttributeValue(selected, "AXFullScreen" as CFString, kCFBooleanFalse) == .success
            else { return reply("unconfirmed") }
            let started = Date()
            Timer.scheduledTimer(withTimeInterval: 0.05, repeats: true) { [self] timer in
                guard !app.isTerminated, !app.isActive, !self.chose(app),
                      -started.timeIntervalSinceNow < Self.fullScreenExit else {
                    timer.invalidate()
                    return reply("unconfirmed")
                }
                let list: [AXUIElement] = attribute(appElement(pid), kAXWindowsAttribute) ?? []
                let matches = list.filter { w in
                    CFEqual(w, selected) || (!name.isEmpty && title(w) == name && !before.contains { CFEqual(w, $0) })
                }
                guard matches.count == 1, let window = matches.first, !flag(window, "AXFullScreen") else { return }
                timer.invalidate()
                DispatchQueue.main.asyncAfter(deadline: .now() + Self.fullScreenSettle) { place(window) }
            }
        }
    }

    // A window moved while its app shows slides there, across the user's screen. Moved while hidden, it is just there.
    func moveToDesktop(_ apps: [NSRunningApplication], area: CGRect, id: Any?, document: Bool = false) {
        guard !apps.contains(where: \.isActive) else {
            if let id { emit(["id": id, "state": document ? "unconfirmed" : "active"]) }
            return
        }
        let hidden = apps.filter { launchedHidden.contains($0.processIdentifier) }
        let moved = apps.contains { parked[$0.processIdentifier] == nil }
        var targets = [(NSRunningApplication, CGPoint)]()
        for app in apps {
            if let place = parked[app.processIdentifier] {
                targets.append((app, place.target))
                continue
            }
            app.hide()
            keptHidden.remove(app.processIdentifier)
            let offset = CGFloat(parked.count * 40 + 30)
            let target = CGPoint(x: area.minX + offset, y: area.minY + offset)
            let list: [AXUIElement] = attribute(appElement(app.processIdentifier), kAXWindowsAttribute) ?? []
            var places = [(AXUIElement, CGPoint)]()
            for window in list {
                var origin = CGPoint.zero
                if let value: AXValue = attribute(window, kAXPositionAttribute) {
                    AXValueGetValue(value, .cgPoint, &origin)
                }
                places.append((window, origin))
                move(window, to: target)
            }
            parked[app.processIdentifier] = (app, places, target)
            watchNewWindows(of: app)
            targets.append((app, target))
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + (moved ? Self.moveSettle : 0)) {
            let started = Date()
            func placed() -> Bool {
                targets.allSatisfy { !$0.0.isHidden && Self.isOnScreen($0.0, at: $0.1) }
                    && hidden.allSatisfy(self.privateWindows)
            }
            func finish() {
                let done = placed()
                // An app whose window was moved away from there meanwhile is as it was before. Left as one that is on
                // the desktop, every later try would find it done and not there, and say again that there is no
                // desktop. One whose windows are there and only don't show yet is left: the next try finds them.
                if !done {
                    for (app, target) in targets {
                        if hidden.contains(app) {
                            // Leave an unverified launch hidden unless the user took it back.
                            if self.launchedHidden.contains(app.processIdentifier) { app.hide() }
                        } else if self.strayed(app, from: target) {
                            self.unpark(app)
                        }
                    }
                }
                let state = document ? (done ? "openedFile" : "unconfirmed") : (done ? "parked" : "no desktop")
                if let id { emit(["id": id, "state": state, "moved": moved]) }
            }
            // A window that's stuck or has no verifiable position stays hidden.
            if !hidden.allSatisfy(self.privateWindows) {
                if let id { emit(["id": id, "state": document ? "unconfirmed" : "no desktop"]) }
                return
            }
            apps.filter { $0.isHidden && self.parked[$0.processIdentifier]?.app == $0 }.forEach { $0.unhide() }
            if placed() { return finish() }
            Timer.scheduledTimer(withTimeInterval: 0.02, repeats: true) { timer in
                if placed() || -started.timeIntervalSinceNow > 2 {
                    timer.invalidate()
                    finish()
                }
            }
        }
    }

    // Whether a window that was moved to the desktop with its app is somewhere else now.
    func strayed(_ app: NSRunningApplication, from target: CGPoint) -> Bool {
        parked[app.processIdentifier]?.places.contains {
            Self.frame(of: $0.0).map { abs($0.minX - target.x) > 2 || abs($0.minY - target.y) > 2 } ?? false
        } ?? false
    }

    func move(_ window: AXUIElement, to point: CGPoint) {
        var point = point
        if let value = AXValueCreate(.cgPoint, &point) {
            AXUIElementSetAttributeValue(window, kAXPositionAttribute as CFString, value)
        }
    }

    // An app opens a new window where it likes, often on the user's screen, so a new window of a parked app joins the
    // others on the desktop as soon as it exists, and again once the app has placed it. Where the app put it is where
    // it goes when the user takes the app back.
    func watchNewWindows(of app: NSRunningApplication) {
        let pid = app.processIdentifier
        guard observers[pid] == nil else { return }
        var made: AXObserver?
        let callback: AXObserverCallback = { _, element, _, context in
            guard let context else { return }
            Unmanaged<Watcher>.fromOpaque(context).takeUnretainedValue().windowCreated(element)
        }
        guard AXObserverCreate(pid, callback, &made) == .success, let observer = made else { return }
        AXObserverAddNotification(observer, appElement(pid), kAXWindowCreatedNotification as CFString,
                                  Unmanaged.passUnretained(self).toOpaque())
        CFRunLoopAddSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(observer), .defaultMode)
        observers[pid] = observer
    }

    func stopWatchingWindows(of pid: pid_t) {
        guard let observer = observers.removeValue(forKey: pid) else { return }
        CFRunLoopRemoveSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(observer), .defaultMode)
    }

    func windowCreated(_ window: AXUIElement) {
        var pid: pid_t = 0
        guard AXUIElementGetPid(window, &pid) == .success, parked[pid] != nil else { return }
        keepOnDesktop(window, of: pid)
        for delay in [0.05, 0.3] {
            DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [self] in keepOnDesktop(window, of: pid) }
        }
    }

    // As in moveToDesktop, the app hides while its window moves, so the window goes at once instead of sliding across
    // the user's screen.
    func keepOnDesktop(_ window: AXUIElement, of pid: pid_t) {
        guard let place = parked[pid], !Self.isOutOfSight(window) else { return }
        var origin = CGPoint.zero
        if let value: AXValue = attribute(window, kAXPositionAttribute) { AXValueGetValue(value, .cgPoint, &origin) }
        if !place.places.contains(where: { CFEqual($0.0, window) }) { parked[pid]?.places.append((window, origin)) }
        place.app.hide()
        move(window, to: place.target)
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.moveSettle) { [self] in
            if place.app.isHidden, privateWindows(place.app) { place.app.unhide() }
        }
        log("a new window of \(place.app.localizedName ?? "?") joined it on the agent's desktop")
    }

    func bringBack(_ app: NSRunningApplication, toFullScreen: Bool = true) {
        launchedHidden.remove(app.processIdentifier)
        launchedFresh.remove(app.processIdentifier)
        unpark(app, toFullScreen: toFullScreen)
    }

    // An app's windows go back from the agent's desktop to where they were, and it is no longer kept there. Those that
    // were in full screen go back to it once they are on the user's screen, which takes the user to them: only where
    // they came to the app, or the agent brings it to them.
    func unpark(_ app: NSRunningApplication, toFullScreen: Bool = false) {
        let pid = app.processIdentifier, wasFull = leftFullScreen.remove(pid) != nil
        guard let place = parked.removeValue(forKey: pid) else { return }
        stopWatchingWindows(of: pid)
        place.places.forEach { move($0.0, to: $0.1) }
        let opened: [AXUIElement] = singleWindow.remove(pid) != nil ? []
            : attribute(appElement(pid), kAXWindowsAttribute) ?? []
        for window in opened where !place.places.contains(where: { CFEqual($0.0, window) }) {
            move(window, to: place.places.first?.1 ?? CGPoint(x: 100, y: 100))  // opened while it was on the desktop
        }
        guard wasFull, let selected = place.places.first?.0 else { return }
        guard toFullScreen else {
            return log("\(app.localizedName ?? "?") is back on the user's screen as a window: full screen again would "
                + "have taken them to it")
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.fullScreenSettle) { [self] in
            if app.isActive, self.parked[pid] == nil, isMain(selected, of: appElement(pid)) {
                AXUIElementSetAttributeValue(selected, "AXFullScreen" as CFString, kCFBooleanTrue)
            }
            restIfDone()  // between turns, it was all that kept this here
        }
    }

    // AX leaves out windows on other Spaces, but the window server knows them.
    static func hasWindows(_ app: NSRunningApplication) -> Bool {
        let seen: [AXUIElement]? = attribute(appElement(app.processIdentifier), kAXWindowsAttribute)
        guard seen?.isEmpty == true else { return true }
        let list = CGWindowListCopyWindowInfo([.optionAll, .excludeDesktopElements], kCGNullWindowID)
            as? [[String: Any]] ?? []
        return list.contains {
            ($0[kCGWindowOwnerPID as String] as? Int) == Int(app.processIdentifier)
                && ($0[kCGWindowLayer as String] as? Int) == 0 && ($0[kCGWindowAlpha as String] as? Double ?? 0) > 0
                && ($0[kCGWindowBounds as String] as? [String: CGFloat])?["Height"] ?? 0 > 60
        }
    }

    static func isOnScreen(_ app: NSRunningApplication, at point: CGPoint? = nil) -> Bool {
        let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
            as? [[String: Any]] ?? []
        return list.contains { window in
            guard (window[kCGWindowOwnerPID as String] as? Int) == Int(app.processIdentifier) else { return false }
            guard let point, let bounds = window[kCGWindowBounds as String] as? [String: CGFloat] else { return true }
            return abs((bounds["X"] ?? .infinity) - point.x) < 2 && abs((bounds["Y"] ?? .infinity) - point.y) < 2
        }
    }

    // The app whose window the user sees on top: the owner of the first ordinary window, front to back, that lies on
    // a screen of theirs. An agent's desktop is a screen for macOS too, and the windows of the app in front come first
    // wherever they are, so those are passed over. Only an app with a Dock icon is one to hand the keyboard to, and
    // not one whose place is the agent's desktop.
    func appInSight(besides skipped: [pid_t]) -> NSRunningApplication? {
        let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
            as? [[String: Any]] ?? []
        for window in list where (window[kCGWindowLayer as String] as? Int) == 0 {
            let frame = bounds(of: window), bar = CGPoint(x: frame.midX, y: frame.minY + min(frame.height / 2, 20))
            guard frame.height > 60, (window[kCGWindowAlpha as String] as? Double ?? 0) > 0,
                  !AgentDesktop.isOutOfSight(bar),
                  let pid = (window[kCGWindowOwnerPID as String] as? Int).map(pid_t.init), !skipped.contains(pid),
                  !isKept(pid), let app = NSRunningApplication(processIdentifier: pid), app.activationPolicy == .regular,
                  !app.isHidden, !app.isTerminated else { continue }
            return app
        }
        return nil
    }

    // MARK: new windows

    func scan() {
        scanDialogs(reporting: true)
        driven.forEach(scanWindows)
    }

    // Windows are compared because an app only announces one once it is on screen, which never happens while the
    // app is hidden. Those already open the first time an app is seen aren't new.
    func scanWindows(of app: NSRunningApplication) {
        let pid = app.processIdentifier
        guard let list: [AXUIElement] = attribute(appElement(pid), kAXWindowsAttribute) else { return }
        let current = list + list.flatMap { attribute($0, "AXSheets") as [AXUIElement]? ?? [] }
        defer { seenWindows[pid] = current }
        guard let before = seenWindows[pid] else { return }
        for window in current where !before.contains(where: { CFEqual($0, window) }) { appeared(window, in: app) }
    }

    // The window is read a moment later, once it has its content. Menus and tooltips have closed by then.
    func appeared(_ window: AXUIElement, in app: NSRunningApplication) {
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.windowSettle) { [self] in
            guard let role: String = attribute(window, kAXRoleAttribute) else { return }
            let subrole: String = attribute(window, kAXSubroleAttribute) ?? ""
            guard role == kAXSheetRole || (role == kAXWindowRole && subrole != kAXUnknownSubrole) else { return }
            let main: AXUIElement? = attribute(appElement(app.processIdentifier), kAXMainWindowAttribute)
            let name = role == kAXSheetRole ? "sheet" : kind(of: window, in: app) ?? "window"
            report(window, owner: app.localizedName ?? "?", kind: name, main: main.map { CFEqual($0, window) } ?? false)
        }
    }

    func report(_ window: AXUIElement?, owner: String, kind: String, main: Bool = false, more: [String: Any] = [:]) {
        var event: [String: Any] = ["event": "window", "app": owner, "kind": kind, "main": main]
        event.merge(more) { _, new in new }
        if let window {
            let found = contents(of: window)
            event["title"] = title(window)
            event["text"] = found.text == title(window) ? "" : found.text
            event["buttons"] = found.buttons
        }
        emit(event)
    }

    // Password and permission prompts come from system processes, not from the app that caused them, and those
    // processes can't be observed in advance. Their AX windows can still be read once they are on screen.
    // Biometric/passkey prompts also emit `auth_prompt` on appear and disappear so the notch Touch ID pill stays in sync.
    func scanDialogs(reporting: Bool) {
        let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
            as? [[String: Any]] ?? []
        var told = Set<String>()
        var visibleAuth = Set<Int>()
        var visible = Set<Int>()
        for window in list {
            guard let owner = window[kCGWindowOwnerName as String] as? String, Self.dialogOwners.contains(owner),
                  let id = window[kCGWindowNumber as String] as? Int else { continue }
            visible.insert(id)
            if Self.authDialogOwners.contains(owner) {
                visibleAuth.insert(id)
            }
            guard seenDialogs.insert(id).inserted, reporting, told.insert(owner).inserted,
                  let pid = window[kCGWindowOwnerPID as String] as? Int else { continue }
            let found: [AXUIElement] = attribute(appElement(pid_t(pid)), kAXWindowsAttribute) ?? []
            // The agent is told which dialog this is, so that it can ask the user to answer it and hear when it
            // went, and whether it lies on an agent's desktop, where the user can't see it to answer.
            var more: [String: Any] = ["dialog": id]
            if let frame = (window[kCGWindowBounds as String] as? NSDictionary)
                .flatMap({ CGRect(dictionaryRepresentation: $0) }),
               AgentDesktop.isOutOfSight(CGPoint(x: frame.midX, y: frame.minY + 10)) {
                more["outOfSight"] = true
            }
            openDialogs[id] = owner
            report(found.first, owner: owner, kind: "system dialog", more: more)
            if Self.authDialogOwners.contains(owner) {
                activeAuthDialogs.insert(id)
                var event: [String: Any] = ["event": "auth_prompt", "active": true, "app": owner]
                if let win = found.first {
                    let info = contents(of: win)
                    event["title"] = title(win)
                    event["text"] = info.text == title(win) ? "" : info.text
                }
                emit(event)
            }
        }
        if !activeAuthDialogs.isEmpty {
            activeAuthDialogs.formIntersection(visibleAuth)
            if activeAuthDialogs.isEmpty {
                emit(["event": "auth_prompt", "active": false])
            }
        }
        // A dialog the agent was told of went: it was answered or closed. One scan that misses it proves nothing,
        // since a window is off the list for a moment while its Space changes. The report carries no "event", so
        // that a server from before it existed says nothing of it to its agent.
        for (id, owner) in openDialogs {
            if visible.contains(id) {
                dialogMisses[id] = nil
                continue
            }
            dialogMisses[id, default: 0] += 1
            guard dialogMisses[id, default: 0] >= 2 else { continue }
            openDialogs[id] = nil
            dialogMisses[id] = nil
            emit(["gone": "dialog", "app": owner, "dialog": id])
        }
    }

    // MARK: focus

    // The HID state only counts real input, not the events the engine sends to an app.
    static func secondsSince(_ type: CGEventType) -> Double {
        CGEventSource.secondsSinceLastEventType(.hidSystemState, eventType: type)
    }

    static let gesture = CGEventType(rawValue: 29)!  // trackpad gestures, and on some Macs key presses too

    // Whether the user did anything at all lately. An app takes seconds to start, so this is how a new one counts as
    // theirs: they may have opened it from Spotlight or a link.
    static func userIsActive(within seconds: Double = inputWindow) -> Bool {
        [.leftMouseDown, .rightMouseDown, .otherMouseDown, .keyDown, .flagsChanged, .scrollWheel, gesture]
            .contains { secondsSince($0) < seconds }
    }

    // Whether the user may have just switched apps themselves: they clicked a window, a Dock icon or a link another app
    // opens, used a modifier key such as Command-Tab, or hold Return down in Spotlight or another launcher. Typing in
    // the app they are in switches nothing, so it doesn't count: that is when a stolen focus hurts most. Gesture events
    // can't tell a swipe to another Space, since key presses count as gestures too, and macOS's notice of a new Space
    // also comes when an agent's desktop is made, so a swipe is told by the user's app having gone out of sight.
    static func userSwitched() -> Bool {
        [.leftMouseDown, .rightMouseDown, .otherMouseDown].contains { secondsSince($0) < switchWindow }
            || secondsSince(.flagsChanged) < modifierWindow
            || [CGKeyCode(36), CGKeyCode(76)].contains { CGEventSource.keyState(.hidSystemState, key: $0) }
    }

    // Which Dock icon the user clicks is heard as they click. The seconds since the last click, which macOS counts,
    // only show a click half a second after it, so one made just before its app came forward looked like none at
    // all, and a busy app comes forward a second or more after the click. A click an agent sent names the process
    // that sent it, and isn't the user's. Only the Dock is asked, which always answers.
    func noteClick(_ event: NSEvent) {
        guard let click = event.cgEvent, click.getIntegerValueField(.eventSourceUnixProcessID) == 0,
              let dock = NSRunningApplication.runningApplications(withBundleIdentifier: "com.apple.dock").first
        else { return }
        // Record the window under the physical click before an activating app can cover it.
        let at = Date() - (ProcessInfo.processInfo.systemUptime - event.timestamp)
        windowClick = Self.topWindow(at: click.location).map { (at, $0.pid) }
        var item: AXUIElement?
        AXUIElementCopyElementAtPosition(appElement(dock.processIdentifier), Float(click.location.x),
                                         Float(click.location.y), &item)
        let url: URL? = item.flatMap { attribute($0, kAXURLAttribute) }
        dockClick = url.map { (at, $0.standardizedFileURL) }
        // What they could see of the app is read as they press. A press that is held is the Dock's menu, one that
        // moves is a drag, and one with a modifier key does something else: only a plain click asks for the app.
        guard let url, event.modifierFlags.intersection([.command, .option, .control, .shift]).isEmpty,
              let app = NSWorkspace.shared.runningApplications.first(where: {
                  $0.bundleURL?.standardizedFileURL == url.standardizedFileURL && !$0.isTerminated
              }), isOwn(app) || parked[app.processIdentifier] != nil || launchedHidden.contains(app.processIdentifier)
        else { return }
        let front = app.isActive, inSight = isOwn(app) && seesWindow(of: app)
        whenReleased(at: click.location) { [self] in clickedDock(app, front: front, inSight: inSight) }
    }

    static let dockRelease = 0.15, dockReleaseTries = 4

    func whenReleased(at place: CGPoint, tries: Int = dockReleaseTries, then act: @escaping () -> Void) {
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.dockRelease) { [self] in
            if !CGEventSource.buttonState(.hidSystemState, button: .left) { return act() }
            guard tries > 1, let now = CGEvent(source: nil)?.location, hypot(now.x - place.x, now.y - place.y) < 6
            else { return }  // still held: the Dock's menu, or a drag
            whenReleased(at: place, tries: tries - 1, then: act)
        }
    }

    // A click on an app's Dock icon is the user asking for the app, and must not get them nothing. It does when the
    // app is in front already with its windows on the agent's desktop, since nothing comes forward then, and when
    // the agent works there in a window of its own, since a browser opens no window while it has one. Windows that
    // ucu keeps on the agent's desktop come back to the user here. What a chat has in a window of its own only its
    // server can bring, so that hears of the click, with what the user could see of the app as they clicked.
    // A click on a chat's preview at the notch asks for the same, of that chat alone and whatever is in front. The
    // app isn't in front then, as it is after a click in the Dock, so it comes forward here.
    static let askedAtNotch = Notification.Name("com.ucu.asked-at-notch")

    func clickedDock(_ app: NSRunningApplication, front: Bool, inSight: Bool, how: String = "dock") {
        let pid = app.processIdentifier, name = app.localizedName ?? "?", atNotch = how == "notch"
        if isOwn(app) {
            let did = ["dock": "clicked the Dock icon of \(name)", "notch": "clicked the chat's preview of \(name) "
                + "at the notch"][how] ?? "switched to \(name)"
            log("the user \(did), where the chat works in a window of its own, with \(inSight ? "a" : "no") window "
                + "of it before them: the chat's server is told")
            return emit(["came": how, "app": name, "front": front, "inSight": inSight])
        }
        guard !app.isTerminated else { return }
        let kept = parked[pid] != nil || launchedHidden.contains(pid)
        guard kept ? front || atNotch : atNotch else { return }
        if atNotch {
            allowed = pid
            allowedUntil = Date() + Self.allowGrace
            if app.isHidden { app.unhide() }
        }
        if kept {
            let names = known.filter { $0.value.processIdentifier == pid }.map(\.key)
            keptHidden.remove(pid)
            bringBack(app)
            rescueStranded(of: app)
            emit(["event": "taken", "app": name, "names": names])
        }
        if atNotch {
            AXUIElementSetAttributeValue(appElement(pid), kAXFrontmostAttribute as CFString, kCFBooleanTrue)
        }
        log(atNotch ? "the user clicked the chat's preview of \(name) at the notch: it is in front of them"
                + (kept ? ", with the windows it had out of their sight" : "")
            : "the user clicked the Dock icon of \(name), which was in front with its windows out of their sight: "
                + "they are on the user's screen now")
    }

    // Whether the user's last click, seconds ago at most, was on this app's icon in the Dock. It says which app they
    // asked for, so it holds for longer than a click's time alone, and whatever the agent does meanwhile.
    func clickedDockIcon(of app: NSRunningApplication) -> Bool {
        guard let click = dockClick, -click.at.timeIntervalSinceNow < Self.dockWindow else { return false }
        return click.app == app.bundleURL?.standardizedFileURL
    }

    func chose(_ app: NSRunningApplication) -> Bool {
        if clickedDockIcon(of: app) { return true }
        guard let click = windowClick, click.pid == app.processIdentifier else { return false }
        return -click.at.timeIntervalSinceNow < Self.switchWindow
    }

    func activated(_ app: NSRunningApplication) {
        let name = app.localizedName ?? "?"
        // Never fight ucu's own Notch Island or macOS system Touch ID / passkey prompts.
        if app.executableURL?.lastPathComponent == "ucu-island" || Self.authDialogOwners.contains(name) { return }
        let previous = front, pid = app.processIdentifier, launched = app.launchDate ?? .distantPast
        let isNew = launched > busySince && Date() < busyUntil  // started during the call that is running
        let ours = Date() < oursUntil[pid] ?? .distantPast
        let owned = launchedHidden.contains(pid)
        // An app ucu itself is opening is not one the user opened, whatever they do meanwhile. Taken for theirs
        // because they were typing as it started, Windows App kept the front for 6.7 seconds, out of sight on the
        // agent's desktop, and got what they typed. Their click on its Dock icon is still theirs.
        let opened = isNew && (owned || app.bundleURL.map { opening.contains($0.standardizedFileURL) } ?? false)
        // Whether the user came to it is settled here, once, before the app is asked anything: a busy app answers
        // seconds later, and by then their click is no longer new, so it would be undone.
        let onDock = clickedDockIcon(of: app)
        let protected = ours || owned || parked[pid] != nil || opened
        let theirs = protected ? chose(app) : onDock || Self.userSwitched()
        // Once it has brought its app forward, the click holds for a moment more and no longer: if they leave the
        // app again, an agent's step that brings it forward seconds later isn't their doing.
        if onDock { dockClick?.at = Date() - Self.dockWindow + Self.switchWindow }
        front = app
        if theirs {
            restoredFrom[pid] = nil
            oursUntil[pid] = nil
        }
        if theirs && (onDock || !singleWindow.contains(pid)) {
            let kept = owned || parked[pid] != nil
            keptHidden.remove(pid)
            bringBack(app)
            rescueStranded(of: app)
            if kept {  // the agent hears that the app is on the user's screen now, and whose it is
                let names = known.filter { $0.value.processIdentifier == pid }.map(\.key)
                emit(["event": "taken", "app": name, "names": names])
            }
        }
        guard let previous, previous.processIdentifier != pid, !(pid == allowed && Date() < allowedUntil)
        else { return }
        // An app that has quit can't have the front back, so the one macOS brings forward then is left alone. Unless
        // that one has no window in the user's sight: the front goes on to the app whose window they see on top.
        if previous.isTerminated {
            if !theirs && (protected || isUnseen(app)) { passOn(from: app, past: previous) }
            return
        }
        let over = "\(name) came forward over \(previous.localizedName ?? "?")"
        // A new app is held back while a call runs, unless the user did anything since just before it started.
        if isNew {
            guard !theirs, opened || !Self.userIsActive(within: -launched.timeIntervalSinceNow + Self.inputWindow)
            else { return log("\(over) as it started: left in front, as the user may have opened it") }
            putBack(previous, over: app, why: opened ? "ucu was opening it" : "it started while the agent worked")
            if parked[pid] == nil { keepHidden(app, id: nil) }
            return
        }
        // Coming to an app where the chat works in a window of its own asks for it as much as a click on its Dock icon,
        // and gets the user as little while the chat's window, out of their sight, is all it has. They come at any
        // time, also long after the chat's last step, when nothing below is watched: so the chat's server hears here.
        if theirs, !onDock, isOwn(app), !seesWindow(of: app) {
            cameTo = (pid, Date())
            clickedDock(app, front: false, inSight: false, how: "switch")
        }
        // An app this chat drives can't come forward by itself while the chat works and for a while after, nor one ucu
        // opened, whose place is out of sight, while the chat runs. When the agent is bringing it forward, the user's
        // clicks elsewhere have nothing to do with it. The user's window can briefly disappear during a Space change.
        // Nor can one whose windows the agent keeps on its desktop, while none of them is in the user's sight: in front,
        // it has their keyboard in a window they can't see.
        let unseen = parked[pid] != nil && !hasWindowInSight(app)
        guard (Date() < guardUntil && driven.contains(app)) || owned || ours || unseen else { return }
        // A click on the app's own window is the user's, even as the agent's step brings the app forward.
        if ours, theirs {
            giveKeyboardBack(in: app)
            return log("\(over): left in front, as the user clicked it")
        }
        // Where the agent works in a window of its own, ucu hears of each step of the agent's that brings the app
        // forward. At any other time it is the user who comes to it, to a window of theirs, and input doesn't tell
        // that well: a link they click opens its page seconds later, and a launcher takes only keys.
        if !ours, isOwn(app), hasWindowInSight(app) {
            giveKeyboardBack(in: app)
            return log("\(over): left in front, as no step of the agent's was bringing it forward")
        }
        if theirs {
            cameTo = (app.processIdentifier, Date())
            giveKeyboardBack(in: app)
            return log("\(over): left in front, as the user clicked \(onDock ? "its Dock icon" : "or switched apps")")
        }
        if isGone(previous) {
            // That holds for an app with a window on a Space of theirs. One with no window in their sight is on no
            // Space they could have gone to: macOS brought it because it was next in line, as when ucu hides the app in
            // front to move it to the agent's desktop. So the front goes to the app whose window they see on top.
            guard protected || unseen else { return log("\(over): left in front, as the user's app was out of sight") }
            return passOn(from: app, past: previous)
        }
        putBack(previous, over: app, ours: ours, why: ours ? "the agent's step brought it" : "it came by itself")
        if owned, parked[pid] == nil { app.hide() }  // without a desktop, ucu's app goes back into hiding
    }

    func isOwn(_ app: NSRunningApplication) -> Bool {
        [app.localizedName, app.bundleIdentifier].contains { $0.map { own.contains(key($0)) } ?? false }
    }

    // Whether the user has a window of an app before them: an ordinary one on a screen of theirs, in the Space they
    // are in. The window server says so also while the app is too busy to answer, as a browser is during a step.
    func seesWindow(of app: NSRunningApplication) -> Bool {
        let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
            as? [[String: Any]] ?? []
        return list.contains { window in
            guard (window[kCGWindowOwnerPID as String] as? Int) == Int(app.processIdentifier),
                  (window[kCGWindowLayer as String] as? Int) == 0 else { return false }
            let frame = bounds(of: window)
            return frame.height > 60 && !AgentDesktop.isOutOfSight(CGPoint(x: frame.midX, y: frame.minY + 10))
        }
    }

    func hasWindowInSight(_ app: NSRunningApplication) -> Bool {
        let windows: [AXUIElement] = attribute(appElement(app.processIdentifier), kAXWindowsAttribute) ?? []
        return windows.contains { !Self.isOutOfSight($0) && !flag($0, kAXMinimizedAttribute) }
    }

    // Whether an app's windows are all where the agent keeps them, on its desktop, with none in the user's sight.
    func isUnseen(_ app: NSRunningApplication) -> Bool {
        parked[app.processIdentifier] != nil && !hasWindowInSight(app)
    }

    // Whether ucu keeps an app's windows on the agent's desktop while no request of the agent's has it in front.
    func isKept(_ pid: pid_t) -> Bool {
        parked[pid] != nil && !singleWindow.contains(pid) && !(pid == allowed && Date() < allowedUntil)
    }

    // Whether an app can't have the front back: it has quit, is hidden or shows no window, or its place is the
    // agent's desktop. One that ucu is moving there is hidden for the move, and says so itself a moment late.
    func isGone(_ app: NSRunningApplication) -> Bool {
        app.isTerminated || app.isHidden || !Self.isOnScreen(app) || isKept(app.processIdentifier)
    }

    // The user's app may vanish briefly during a display change. Only return focus to a visible window.
    func passOn(from app: NSRunningApplication, past lost: NSRunningApplication, tries: Int = putBackTries) {
        let pid = app.processIdentifier
        guard app.isActive, !chose(app), !(pid == allowed && Date() < allowedUntil) else { return }
        restoredFrom[pid] = Date()
        if !isGone(lost), seesWindow(of: lost) {
            return putBack(lost, over: app, ours: true, why: "the user's window is visible again")
        }
        if tries == 1 || lost.isTerminated || lost.isHidden {
            if let seen = appInSight(besides: [pid, lost.processIdentifier]) {
                return putBack(seen, over: app, past: lost, ours: true, why: "the previous app left the screen")
            }
        }
        guard tries > 1 else {
            let over = "\(app.localizedName ?? "?") came forward over \(lost.localizedName ?? "?")"
            if (launchedHidden.contains(pid) || (isKept(pid) && !seesWindow(of: app))), app.hide() {
                return log("\(over): hid the private app, no visible window could take focus")
            }
            return log("\(over): left in front, no visible window could safely take focus")
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.putBackCheck) { [self] in
            passOn(from: app, past: lost, tries: tries - 1)
        }
    }

    // The user's app comes back to the front. Asking it can fail while it is busy, so it is asked again. `lost` is the
    // app that was in front, when that one can't have the front back and another app of the user's gets it.
    func putBack(_ previous: NSRunningApplication, over app: NSRunningApplication, past lost: NSRunningApplication? = nil,
                 ours: Bool = false, why: String, tries: Int = putBackTries) {
        front = previous
        AXUIElementSetAttributeValue(appElement(previous.processIdentifier), kAXFrontmostAttribute as CFString,
                                     kCFBooleanTrue)
        if tries == Self.putBackTries {
            restoredFrom[app.processIdentifier] = Date()
            let over = (lost ?? previous).localizedName ?? "?"
            emit(["event": "focus", "app": app.localizedName ?? "?", "back": previous.localizedName ?? "?"])
            log("\(app.localizedName ?? "?") came forward over \(over), as \(why): put back")
        }
        guard tries > 1 else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.putBackCheck) { [self] in
            let stays = NSWorkspace.shared.frontmostApplication?.processIdentifier == app.processIdentifier
            guard stays, !(app.processIdentifier == allowed && Date() < allowedUntil),
                  ours ? !chose(app) : !Self.userSwitched() else { return }
            // The app that was asked may have gone since: it was on its way out as this one came forward.
            if isGone(previous) {
                if lost == nil && (ours || isUnseen(app)) { passOn(from: app, past: previous) }
                return
            }
            if tries == 2 { log("\(app.localizedName ?? "?") stayed in front after ucu asked twice: asking once more") }
            putBack(previous, over: app, past: lost, ours: ours, why: why, tries: tries - 1)
        }
    }

    // A line in ~/Library/Logs/ucu/focus.log, so that "an app took my focus" can be checked. It names apps, never
    // window titles, and only those this chat drives.
    func log(_ text: String) {
        let path = NSHomeDirectory() + "/Library/Logs/ucu/focus.log", files = FileManager.default
        try? files.createDirectory(atPath: (path as NSString).deletingLastPathComponent,
                                   withIntermediateDirectories: true)
        if let size = (try? files.attributesOfItem(atPath: path))?[.size] as? Int, size > Self.logLimit {
            try? files.removeItem(atPath: path + ".1")
            try? files.moveItem(atPath: path, toPath: path + ".1")
        }
        let line = Data("\(Self.stamp.string(from: Date())) \(who) \(text)\n".utf8)
        if let handle = FileHandle(forWritingAtPath: path) {
            handle.seekToEndOfFile()
            handle.write(line)
            try? handle.close()
        } else {
            files.createFile(atPath: path, contents: line)
        }
    }

    static let logLimit = 1_000_000
    static let stamp: DateFormatter = {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd HH:mm:ss"
        return formatter
    }()

    // In the app the user is in, a window out of their sight can get the keyboard, such as the agent's browser
    // window on its desktop when it shows or opens a popup, and their typing would go there. So their window gets it
    // back. Behind another app there is no keyboard to take, and the user's window gets it as they come to the app.
    func guardWindow() {
        // The app that waits for the user's touch has the keyboard in a window out of sight on purpose.
        for app in driven where app.isActive && !app.isTerminated && !app.isHidden
            && (parked[app.processIdentifier] == nil || singleWindow.contains(app.processIdentifier))
            && !(touch?.armedAt != nil && touch?.app == app) {
            giveKeyboardBack(in: app)
        }
    }

    func giveKeyboardBack(in app: NSRunningApplication) {
        let pid = app.processIdentifier, element = appElement(pid)
        guard let current: AXUIElement = attribute(element, kAXFocusedWindowAttribute) else { return }
        guard Self.isOutOfSight(current) else {
            userWindows[pid] = current
            return
        }
        // On no screen, it may be a window the user is moving. On an agent's desktop it is never theirs.
        if !Self.isOnAgentDesktop(current), Self.userSwitched() { return }
        let windows: [AXUIElement] = attribute(element, kAXWindowsAttribute) ?? []
        // A window the user put in the Dock stays there: the keyboard would bring it out again.
        let before = windows.filter { !Self.isOutOfSight($0) && !flag($0, kAXMinimizedAttribute) }
        let known = userWindows[pid].flatMap { mine in before.first { CFEqual($0, mine) } }
        guard let theirs = known ?? before.first else {
            // They put their last window of the app away, so they left it, and their typing belongs to the app
            // whose window they see now, not to the agent's page. Not when they have just come to the app: then
            // they asked for it, and a window is on its way to them.
            if let came = cameTo, came.pid == pid, -came.at.timeIntervalSinceNow < Self.cameGrace { return }
            // Nor while ucu itself has the app in front, as for a touch, and only when the window server too says
            // that nothing of the app is before them: an app too busy to list its windows has not lost them.
            guard !(pid == allowed && Date() < allowedUntil), !seesWindow(of: app), !clickedDockIcon(of: app),
                  let next = appInSight(besides: [pid]) else { return }
            front = next
            AXUIElementSetAttributeValue(appElement(next.processIdentifier), kAXFrontmostAttribute as CFString,
                                         kCFBooleanTrue)
            return log("\(app.localizedName ?? "?") has no window before the user any more, and gave one out of "
                + "sight the keyboard: \(next.localizedName ?? "?"), whose window they see, has it now")
        }
        AXUIElementSetAttributeValue(theirs, kAXMainAttribute as CFString, kCFBooleanTrue)
        AXUIElementPerformAction(theirs, kAXRaiseAction as CFString)
        log("\(app.localizedName ?? "?") gave a window out of sight the keyboard: the user's window got it back")
        emit(["event": "focus", "app": app.localizedName ?? "?", "back": title(theirs), "window": true])
    }

    static func frame(of window: AXUIElement) -> CGRect? {
        var origin = CGPoint.zero, size = CGSize.zero
        guard let place: AXValue = attribute(window, kAXPositionAttribute), AXValueGetValue(place, .cgPoint, &origin)
        else { return nil }
        if let value: AXValue = attribute(window, kAXSizeAttribute) { AXValueGetValue(value, .cgSize, &size) }
        return CGRect(origin: origin, size: size)
    }

    // The middle of a window's title bar, which says what screen it is on.
    static func titleBar(of window: AXUIElement) -> CGPoint? {
        frame(of: window).map { CGPoint(x: $0.midX, y: $0.minY + min($0.height / 2, 20)) }
    }

    // Whether a window is where the user can't see it: on an agent's desktop, or on no screen.
    static func isOutOfSight(_ window: AXUIElement) -> Bool {
        titleBar(of: window).map(AgentDesktop.isOutOfSight) ?? false
    }

    static func isOnAgentDesktop(_ window: AXUIElement) -> Bool {
        titleBar(of: window).map(AgentDesktop.holds) ?? false
    }
}

// Where a window goes when the user asked to see it and it was on an agent's desktop: the screen with the menu bar.
func bringIntoSight(_ window: AXUIElement) {
    guard let screen = NSScreen.screens.first else { return }
    let area = screen.visibleFrame, top = screen.frame.height - area.maxY  // windows count from the top, screens up
    var point = CGPoint(x: area.minX + 40, y: top + 40)
    if let value = AXValueCreate(.cgPoint, &point) {
        AXUIElementSetAttributeValue(window, kAXPositionAttribute as CFString, value)
    }
}

// The menu item a shortcut such as "cmd+shift+t" stands for, and its menu path. Menus give their shortcut's key as a
// character, or as a key code for keys such as Return, and their modifiers as bits: 1 Shift, 2 Option, 4 Control, and
// 8 when Command isn't one of them.
func menuItem(for shortcut: String, in element: AXUIElement) -> (AXUIElement, String)? {
    let parts = shortcut.lowercased().split(separator: "+").map(String.init)
    guard let key = parts.last, !key.isEmpty, let bar: AXUIElement = attribute(element, kAXMenuBarAttribute) else {
        return nil
    }
    let held = Set(parts.dropLast())
    let bits = (held.contains("shift") ? 1 : 0) | (held.isDisjoint(with: ["alt", "option", "opt"]) ? 0 : 2)
        | (held.isDisjoint(with: ["ctrl", "control"]) ? 0 : 4)
        | (held.isDisjoint(with: ["cmd", "command", "meta"]) ? 8 : 0)
    let codes = ["return": 36, "enter": 76, "tab": 48, "space": 49, "delete": 51, "backspace": 51, "escape": 53,
                 "esc": 53, "left": 123, "right": 124, "down": 125, "up": 126, "home": 115, "end": 119, "pageup": 116,
                 "pagedown": 121, "forwarddelete": 117, "f1": 122, "f2": 120, "f3": 99, "f4": 118, "f5": 96, "f6": 97,
                 "f7": 98, "f8": 100, "f9": 101, "f10": 109, "f11": 103, "f12": 111]
    var queue: [(AXUIElement, String)] = [(bar, "")], visited = 0
    while visited < queue.count, visited < 4000 {
        let (node, path) = queue[visited]
        visited += 1
        let name: String = attribute(node, kAXTitleAttribute) ?? ""
        let here = name.isEmpty ? path : (path.isEmpty ? name : "\(path) > \(name)")
        if (attribute(node, kAXRoleAttribute) as String?) == kAXMenuItemRole,
           (attribute(node, kAXMenuItemCmdModifiersAttribute) as Int?) ?? 0 == bits,
           (attribute(node, kAXEnabledAttribute) as Bool?) ?? false {
            let char: String? = attribute(node, kAXMenuItemCmdCharAttribute)
            let code: Int? = attribute(node, kAXMenuItemCmdVirtualKeyAttribute)
            if char.map({ $0.lowercased() == key }) ?? false || (codes[key] != nil && code == codes[key]) {
                return (node, here)
            }
        }
        queue += (attribute(node, kAXChildrenAttribute) as [AXUIElement]? ?? []).map { ($0, here) }
    }
    return nil
}

// Choose the menu command at a path such as "File > New Window". A path that ends at a menu, or goes wrong, fails
// with what that menu holds, which is how an agent finds a command it doesn't know the name of.
func chooseMenuItem(at path: String, in element: AXUIElement) -> Never {
    func plain(_ name: String) -> String {
        name.lowercased().replacingOccurrences(of: "…", with: "").replacingOccurrences(of: "...", with: "")
            .trimmingCharacters(in: .whitespaces)
    }
    func items(of node: AXUIElement) -> [AXUIElement] {
        let children: [AXUIElement] = attribute(node, kAXChildrenAttribute) ?? []
        let menu = children.first { (attribute($0, kAXRoleAttribute) as String?) == kAXMenuRole }
        return menu.map { attribute($0, kAXChildrenAttribute) ?? [] } ?? children
    }
    func names(_ list: [AXUIElement]) -> String {
        let all = list.compactMap { attribute($0, kAXTitleAttribute) as String? }.filter { !$0.isEmpty }
        return all.prefix(40).joined(separator: ", ") + (all.count > 40 ? ", and \(all.count - 40) more" : "")
    }
    guard let bar: AXUIElement = attribute(element, kAXMenuBarAttribute) else { fail("The app has no menu bar.") }
    var level = Array(items(of: bar).dropFirst()), here = "The menu bar", found: AXUIElement?  // without the Apple menu
    for part in path.split(separator: ">").map({ plain(String($0)) }) where !part.isEmpty {
        guard let next = level.first(where: { plain(attribute($0, kAXTitleAttribute) ?? "") == part }) else {
            fail("\(here) has no \"\(part)\". It has: \(names(level)).", 2)
        }
        found = next
        here = attribute(next, kAXTitleAttribute) ?? part
        level = items(of: next)
    }
    guard let item = found else { fail("The menu bar has: \(names(level)).", 2) }
    guard level.isEmpty else { fail("\(here) is a menu. It has: \(names(level)).", 2) }
    guard (attribute(item, kAXEnabledAttribute) as Bool?) ?? false else { fail("\(here) is disabled right now.", 5) }
    let pressed = AXUIElementPerformAction(item, kAXPressAction as CFString)
    guard pressed == .success else { fail("\(here) didn't take the press (\(pressed.rawValue)).", 5) }
    print("chose \(here)")
    exit(0)
}

/// The app macOS holds answerable for this process: the one whose name stands in System Settings for what ucu is
/// granted, such as the terminal or the agent's own app. Empty when it can't be told.
func hostApp() -> String {
    typealias Responsible = @convention(c) (pid_t) -> pid_t
    guard let symbol = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "responsibility_get_pid_responsible_for_pid")
    else { return "" }
    let pid = unsafeBitCast(symbol, to: Responsible.self)(getpid())
    guard pid > 0 else { return "" }
    if let app = NSRunningApplication(processIdentifier: pid), let name = app.localizedName { return name }
    // A command-line tool inside an app's bundle is listed under that app; one outside any is listed by its own name.
    var buffer = [CChar](repeating: 0, count: 4096)
    guard proc_pidpath(pid, &buffer, UInt32(buffer.count)) > 0 else { return "" }
    let parts = String(cString: buffer).split(separator: "/")
    if let bundle = parts.first(where: { $0.hasSuffix(".app") }) { return String(bundle.dropLast(4)) }
    return parts.last.map(String.init) ?? ""
}

/// Whether this process may send Apple Events to an app, asked without bringing up macOS's prompt.
func automationState(_ bundle: String) -> String {
    guard !NSRunningApplication.runningApplications(withBundleIdentifier: bundle).isEmpty else {
        return NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundle) == nil ? "not installed" : "not running"
    }
    var target = AEAddressDesc()
    guard bundle.withCString({ AECreateDesc(typeApplicationBundleID, $0, strlen($0), &target) }) == noErr else {
        return "unknown"
    }
    defer { AEDisposeDesc(&target) }
    switch AEDeterminePermissionToAutomateTarget(&target, typeWildCard, typeWildCard, false) {
    case noErr: return "granted"
    case OSStatus(errAEEventNotPermitted): return "denied"
    case -1744: return "not asked"  // errAEEventWouldRequireUserConsent
    case OSStatus(procNotFound): return "not running"
    default: return "unknown"
    }
}

/// What macOS has granted the app that runs ucu, read without asking for anything: no prompt comes up for it.
func printPermissions() -> Never {
    let report: [String: Any] = [
        "host": hostApp(), "accessibility": AXIsProcessTrusted(), "screen_recording": CGPreflightScreenCaptureAccess(),
        "automation": ["Safari": automationState("com.apple.Safari"),
                       "Google Chrome": automationState("com.google.Chrome")]]
    guard let line = try? JSONSerialization.data(withJSONObject: report, options: [.sortedKeys]) else { fail("no report") }
    print(String(decoding: line, as: UTF8.self))
    exit(0)
}

let watcher = Watcher()
let args = Array(CommandLine.arguments.dropFirst())
guard let command = args.first else {
    fail("usage: ucu-window list [app] | focus <app> <title> [--unfullscreen] [--activate] | "
        + "unfullscreen <app> <title> | press <app> <shortcut> | menu <app> <path> | permissions | watch")
}
if command == "watch" { watcher.run() }
if command == "permissions" { printPermissions() }
if command == "list", args.count == 1 {
    requireTrust()
    for app in NSWorkspace.shared.runningApplications where app.activationPolicy == .regular {
        let (element, list) = windows(of: app)
        if !list.isEmpty { printWindows(of: app, element: element, list: list) }
    }
    exit(0)
}
guard args.count >= 2 else { fail("usage: ucu-window \(command) <app>") }
let app = runningApp(args[1])
let (element, list) = windows(of: app)

switch command {
case "list":
    printWindows(of: app, element: element, list: list)
case "focus", "unfullscreen":
    guard args.count >= 3 else { fail("usage: ucu-window \(command) <app> <title substring>") }
    let options = args.dropFirst(3), activate = options.contains("--activate")
    if Watcher.viewsFolders(app.bundleURL) && !activate {
        fail("The system file browser belongs to the user. Use filesystem tools to inspect folders.")
    }
    let window = find(args[2], in: list)
    if !activate && command == "focus" {
        if isMain(window, of: element) && !flag(window, kAXMinimizedAttribute) && !options.contains("--unfullscreen") {
            print("Already the main window.")
            exit(0)
        }
        guard !app.isActive, !flag(window, kAXMinimizedAttribute), !flag(window, "AXFullScreen"),
              !options.contains("--unfullscreen"), let option = options.first(where: { $0.hasPrefix("--display=") }),
              let display = UInt32(option.dropFirst("--display=".count)), CGDisplayVendorNumber(display) == AgentDesktop.vendor,
              let bar = Watcher.titleBar(of: window), CGDisplayBounds(display).contains(bar) else {
            fail("Use look or act with the window title. Keep the user's window in place.")
        }
    }
    if command == "unfullscreen" || options.contains("--unfullscreen") { leaveFullScreen(window) }
    if command == "focus" {
        if flag(window, kAXMinimizedAttribute) {
            AXUIElementSetAttributeValue(window, kAXMinimizedAttribute as CFString, kCFBooleanFalse)
        }
        AXUIElementSetAttributeValue(window, kAXMainAttribute as CFString, kCFBooleanTrue)
        if activate {
            if Watcher.isOutOfSight(window) { bringIntoSight(window) }  // the user asked to see it
            AXUIElementPerformAction(window, kAXRaiseAction as CFString)
            app.unhide()
            // macOS doesn't activate every app it is asked to, and says nothing of it: a program run from a terminal
            // stayed behind while its window was reported as main. The app itself, asked to be in front, comes.
            AXUIElementSetAttributeValue(element, kAXFrontmostAttribute as CFString, kCFBooleanTrue)
            app.activate()
            for _ in 0..<50 where NSWorkspace.shared.frontmostApplication?.processIdentifier != app.processIdentifier {
                usleep(10_000)
            }
        }
        for _ in 0..<20 where !isMain(window, of: element) { usleep(10_000) }
    }
    var main = isMain(window, of: element)
    // Brought to the user, a window is in front of them once its app is in front and it is in their sight, whether
    // or not it is the app's main window, so that alone is no failure. The app is asked itself whether it is in
    // front, and given a moment: the server moves its windows to the user's screen meanwhile. It can come forward
    // with another of its windows as the one the user is in, over the one asked for, so that one is raised again
    // once the app is there. If they still aren't in it, the result says so: a label shows only once they are.
    var shown = false, elsewhere = false
    if command == "focus", !main, activate {
        func arrived() -> Bool { flag(element, kAXFrontmostAttribute) && !Watcher.isOutOfSight(window) }
        func userIsInIt() -> Bool {
            guard let current: AXUIElement = attribute(element, kAXFocusedWindowAttribute) else { return false }
            return CFEqual(current, window) || AskLabel.isSheet(current, of: window)
        }
        for _ in 0..<250 where !arrived() { usleep(10_000) }
        shown = arrived()
        if shown, !userIsInIt() {
            AXUIElementSetAttributeValue(window, kAXMainAttribute as CFString, kCFBooleanTrue)
            AXUIElementPerformAction(window, kAXRaiseAction as CFString)
            for _ in 0..<15 where !userIsInIt() { usleep(10_000) }
            if !userIsInIt() {  // raised, and another window still has the keyboard
                AXUIElementSetAttributeValue(window, kAXFocusedAttribute as CFString, kCFBooleanTrue)
                for _ in 0..<15 where !userIsInIt() { usleep(10_000) }
            }
            main = isMain(window, of: element)
        }
        let current = (attribute(element, kAXFocusedWindowAttribute) as AXUIElement?)
            ?? attribute(element, kAXMainWindowAttribute)
        elsewhere = shown && !AskLabel.belongs(current, to: window)
    }
    let sheet = activate && AskLabel.hasSheet(window)  // which the user must answer first
    print("\"\(title(window))\" main=\(main) fullscreen=\(flag(window, "AXFullScreen")) frame=\(frame(window))"
          + (sheet ? " under=sheet" : "") + (elsewhere ? " user=elsewhere" : ""))
    exit(command == "focus" && !main && !shown ? 4 : 0)
case "press":
    guard args.count >= 3 else { fail("usage: ucu-window press <app> <shortcut>") }
    guard let (item, path) = menuItem(for: args[2], in: element) else {
        fail("No menu item of \(app.localizedName ?? "the app") has the shortcut \(args[2]).", 2)
    }
    let pressed = AXUIElementPerformAction(item, kAXPressAction as CFString)
    guard pressed == .success else { fail("\(path) didn't take the press (\(pressed.rawValue)).", 5) }
    print("pressed \(path)")
case "menu":
    guard args.count >= 3 else { fail("usage: ucu-window menu <app> <path>") }
    chooseMenuItem(at: args[2], in: element)
default:
    fail("unknown command \(command)")
}
