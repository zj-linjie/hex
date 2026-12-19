import AppKit
import ApplicationServices
import ScreenCaptureKit
import Vision

private typealias Check = @convention(c) (UInt64) -> Bool

// Called on Hex's companion pipe thread. Keep window images and OCR local to this operation.
@_cdecl("hex_netease")
func controlNetEase(_ action: UnsafePointer<CChar>, _ title: UnsafePointer<CChar>,
                    _ artist: UnsafePointer<CChar>, _ generation: UInt64,
                    _ valid: @escaping @convention(c) (UInt64) -> Bool) -> Int32 {
    guard valid(generation) else { return 10 }
    guard let app = NSRunningApplication.runningApplications(withBundleIdentifier: "com.netease.163music").first
    else { return 1 }
    guard AXIsProcessTrusted() else { return 2 }
    let player = Player(app: app, generation: generation, valid: valid)
    let command = String(cString: action)
    if command != "song" { return player.control(command) }
    guard CGPreflightScreenCaptureAccess() else { return 3 }
    let song = String(cString: title), singer = String(cString: artist)
    let done = DispatchSemaphore(value: 0)
    let work = Task.detached {
        defer { done.signal() }
        do { player.status = try await player.select(song, singer) }
        catch { player.status = 8 }
    }
    guard done.wait(timeout: .now() + 25) == .success else { work.cancel(); return 10 }
    return player.status
}

private func attribute<T>(_ item: AXUIElement, _ key: String) -> T? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(item, key as CFString, &value) == .success else { return nil }
    return value as? T
}

private func children(_ item: AXUIElement) -> [AXUIElement] {
    attribute(item, kAXChildrenAttribute) ?? []
}

private func label(_ item: AXUIElement) -> String {
    attribute(item, kAXTitleAttribute) ?? ""
}

private func normalized(_ text: String) -> String {
    text.folding(options: [.caseInsensitive, .widthInsensitive], locale: nil)
        .filter { !$0.isWhitespace && !"《》「」（）()【】[]".contains($0) }
}

private struct Line {
    let text: String
    let box: CGRect
}

private final class Player: @unchecked Sendable {
    let app: NSRunningApplication
    let generation: UInt64
    let valid: Check
    // Only the detached task writes this, before signalling its caller.
    var status: Int32 = 10

    init(app: NSRunningApplication, generation: UInt64, valid: @escaping Check) {
        self.app = app
        self.generation = generation
        self.valid = valid
    }

    private func controls() -> [AXUIElement] {
        let root = AXUIElementCreateApplication(app.processIdentifier)
        AXUIElementSetMessagingTimeout(root, 1)
        guard let bar: AXUIElement = attribute(root, kAXMenuBarAttribute),
              let item = children(bar).first(where: { ["控制", "Controls", "Control"].contains(label($0)) }),
              let menu = children(item).first else { return [] }
        return children(menu)
    }

    private func playing() -> Bool? {
        for item in controls() {
            switch label(item) {
            case "暂停", "Pause": return true
            case "播放", "Play": return false
            default: continue
            }
        }
        return nil
    }

    func control(_ command: String) -> Int32 {
        let names = ["play": ["播放", "Play"], "pause": ["暂停", "Pause"],
                     "next": ["下一个", "Next"], "previous": ["上一个", "Previous"]]
        guard let allowed = names[command] else { return 4 }
        let toggle = command == "play" || command == "pause"
        if toggle && playing() == (command == "play") { return 0 }
        guard let item = controls().first(where: { allowed.contains(label($0)) }),
              valid(generation), AXUIElementPerformAction(item, kAXPressAction as CFString) == .success
        else { return 4 }
        if !toggle { return 0 }
        for _ in 0..<12 {
            Thread.sleep(forTimeInterval: 0.15)
            if playing() == (command == "play") { return 0 }
        }
        return 7
    }

    private func check() throws {
        guard valid(generation), !Task.isCancelled, !app.isTerminated
        else { throw CancellationError() }
    }

    private func activate() async throws {
        if let url = app.bundleURL {
            let configuration = NSWorkspace.OpenConfiguration()
            configuration.activates = true
            _ = try? await NSWorkspace.shared.openApplication(at: url, configuration: configuration)
        }
        for _ in 0..<8 {
            try check()
            if app.isActive { return }
            try await Task.sleep(for: .milliseconds(120))
        }
        if !app.isActive {
            _ = await MainActor.run { app.activate(options: [.activateAllWindows]) }
            for _ in 0..<8 {
                try check()
                if app.isActive { return }
                try await Task.sleep(for: .milliseconds(120))
            }
        }
        guard app.isActive else { throw CancellationError() }
    }

    private func ensureFrontmost() async throws {
        try check()
        if !app.isActive { try await activate() }
    }

    private func lines(_ window: SCWindow) async throws -> [Line] {
        try check()
        let filter = SCContentFilter(desktopIndependentWindow: window)
        let config = SCStreamConfiguration()
        config.width = Int(window.frame.width)
        config.height = Int(window.frame.height)
        config.showsCursor = false
        config.ignoreShadowsSingleWindow = true
        let image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
        let request = VNRecognizeTextRequest()
        request.recognitionLanguages = ["zh-Hans", "en-US"]
        request.usesLanguageCorrection = false
        try VNImageRequestHandler(cgImage: image).perform([request])
        return (request.results ?? []).compactMap {
            guard let text = $0.topCandidates(1).first?.string else { return nil }
            let r = $0.boundingBox, f = window.frame
            return Line(text: normalized(text), box: CGRect(x: r.minX*f.width, y: (1-r.maxY)*f.height,
                                                            width: r.width*f.width, height: r.height*f.height))
        }
    }

    private func click(_ point: CGPoint, in window: SCWindow) async throws {
        try await ensureFrontmost()
        let current = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true)
        guard current.windows.contains(where: { $0.windowID == window.windowID && $0.frame == window.frame &&
            $0.owningApplication?.processID == app.processIdentifier }) else { throw CancellationError() }
        let position = CGPoint(x: window.frame.minX + point.x, y: window.frame.minY + point.y)
        for kind in [CGEventType.mouseMoved, .leftMouseDown, .leftMouseUp] {
            guard let event = CGEvent(mouseEventSource: nil, mouseType: kind, mouseCursorPosition: position,
                                      mouseButton: .left) else { throw CancellationError() }
            if kind != .leftMouseUp { try check() }
            event.setIntegerValueField(.mouseEventClickState, value: 1)
            event.post(tap: .cghidEventTap)
            try await Task.sleep(for: .milliseconds(55))
        }
    }

    private func key(_ key: CGKeyCode, text: String = "", flags: CGEventFlags = []) async throws {
        try await ensureFrontmost()
        let units = Array(text.utf16)
        for down in [true, false] {
            guard let event = CGEvent(keyboardEventSource: nil, virtualKey: key, keyDown: down) else {
                throw CancellationError()
            }
            event.flags = flags
            if !units.isEmpty { event.keyboardSetUnicodeString(stringLength: units.count, unicodeString: units) }
            event.post(tap: .cghidEventTap)
            try await Task.sleep(for: .milliseconds(15))
        }
    }

    func select(_ title: String, _ artist: String) async throws -> Int32 {
        try await ensureFrontmost()
        try await Task.sleep(for: .milliseconds(300))
        let content = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true)
        guard let window = content.windows.first(where: {
            $0.owningApplication?.processID == app.processIdentifier && $0.windowLayer == 0 &&
            $0.frame.width >= 900 && $0.frame.height >= 580
        }) else { return 4 }
        let initial = try await lines(window)
        guard initial.contains(where: { $0.box.minX < 190 && $0.box.midY < 210 &&
            ["推荐", "精选", "网易云音乐"].contains($0.text) }) else { return 5 }
        try await click(CGPoint(x: 368, y: 50), in: window)
        try await Task.sleep(for: .milliseconds(220))
        try await key(0, flags: .maskCommand)
        try await Task.sleep(for: .milliseconds(160))
        let query = [artist, title].filter { !$0.isEmpty }.joined(separator: " ")
        for part in query { try await key(0, text: String(part)) }
        try await Task.sleep(for: .milliseconds(220))
        try await key(36)
        let song = normalized(title), singer = normalized(artist)
        var foundSearch = false
        for _ in 0..<6 {
            try await Task.sleep(for: .milliseconds(450))
            let all = try await lines(window)
            guard all.contains(where: { $0.box.minX > 200 && $0.box.midY < 130 && $0.text == normalized(query) })
            else { continue }
            foundSearch = true
            guard let section = all.first(where: { $0.text.hasPrefix("单曲") && $0.box.minX > 215 && $0.box.minX < 300 && $0.box.midY > 180 }) else { continue }
            let titles = all.filter { $0.text == song && $0.box.minX > 290 &&
                $0.box.midY > section.box.midY + 18 && $0.box.midY < min(section.box.midY + 250, window.frame.height - 95) }
            var candidates: [(Line, String)] = []
            for item in titles {
                let labels = all.filter { abs($0.box.minX - item.box.minX) < 105 && $0.box.midY > item.box.midY + 8 && $0.box.midY < item.box.midY + 34 }
                for line in labels {
                    guard !["翻唱", "翻自", "cover", "伴奏"].contains(where: { line.text.localizedCaseInsensitiveContains($0) }) else { continue }
                    if singer.isEmpty || line.text.contains(singer) {
                        candidates.append((item, line.text))
                    }
                }
            }
            if singer.isEmpty && Set(candidates.map(\.1)).count > 1 { return 9 }
            guard let chosen = candidates.first else { continue }
            if playing() == true {
                let current = try await lines(window).filter { $0.box.minX < 255 && $0.box.midY > window.frame.height - 80 }
                if current.contains(where: { $0.text.hasPrefix(song) }) && (singer.isEmpty || current.contains(where: { $0.text.contains(singer) })) {
                    return 0
                }
            }
            let point = CGPoint(x: chosen.0.box.minX - 42, y: chosen.0.box.midY + 20)
            try await click(point, in: window)
            for _ in 0..<10 {
                try await Task.sleep(for: .milliseconds(500))
                let bar = try await lines(window).filter { $0.box.minX < 255 && $0.box.midY > window.frame.height - 80 }
                if bar.contains(where: { $0.text.hasPrefix(song) }) && (singer.isEmpty || bar.contains(where: { $0.text.contains(singer) })) && playing() == true { return 0 }
            }
            return 7
        }
        return foundSearch ? 6 : 5
    }
}
