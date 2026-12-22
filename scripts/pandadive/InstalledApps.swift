import Foundation

// Resolve only installed bundles. Never use a model-supplied path as a launch URL.
enum InstalledApps {
    static let roots = ["/Applications", NSHomeDirectory() + "/Applications",
                        "/System/Applications", "/System/Applications/Utilities",
                        "/System/Library/CoreServices"]

    static func key(_ value: String) -> String {
        let text = value.trimmingCharacters(in: .whitespacesAndNewlines)
            .folding(options: [.caseInsensitive, .widthInsensitive], locale: nil)
        return text.hasSuffix(".app") ? String(text.dropLast(4)) : text
    }

    static func matches(_ name: String, in directories: [String] = roots) -> [URL] {
        let query = key(name)
        guard !query.isEmpty, !query.contains("/") else { return [] }
        return Array(Set(scan(directories).filter { $0.names.contains { key($0) == query } }.map(\.url)))
    }

    struct Entry {
        let url: URL
        let id: String
        let names: [String]
        let display: String
        let visible: Bool
    }

    static func scan(_ directories: [String] = roots) -> [Entry] {
        let fm = FileManager.default
        var entries = [Entry]()
        let keys = ["CFBundleDisplayName", "CFBundleName"]
        for directory in directories {
            let root = URL(fileURLWithPath: directory, isDirectory: true).resolvingSymlinksInPath()
            guard let urls = try? fm.contentsOfDirectory(at: root, includingPropertiesForKeys: nil,
                                                        options: .skipsHiddenFiles) else { continue }
            for url in urls where url.pathExtension.lowercased() == "app" {
                guard url.resolvingSymlinksInPath().deletingLastPathComponent().path == root.path,
                      let bundle = Bundle(url: url), bundle.executableURL != nil else { continue }
                var names = [url.lastPathComponent, fm.displayName(atPath: url.path)]
                if let id = bundle.bundleIdentifier { names.append(id) }
                names += keys.compactMap { bundle.object(forInfoDictionaryKey: $0) as? String }
                // A Mac running in English still needs Chinese names for spoken requests.
                var chinese: String?
                // Bundle reads both InfoPlist.strings and system apps' InfoPlist.loctable.
                for language in bundle.localizations where language.lowercased().hasPrefix("zh") {
                    let locale = Locale.Language(identifier: language)
                    let localized = keys.compactMap { key -> String? in
                        let value = bundle.localizedString(forKey: key, value: nil, table: "InfoPlist",
                                                           localizations: [locale])
                        return value == key || value.isEmpty ? nil : value
                    }
                    names += localized
                    if let first = localized.first, chinese == nil || locale.script?.identifier == "Hans" {
                        chinese = first
                    }
                }
                let id = bundle.bundleIdentifier ?? ""
                let finder = id == "com.apple.finder" && url.lastPathComponent == "Finder.app"
                let visible = directory == roots.last ? finder :
                    (bundle.object(forInfoDictionaryKey: "LSBackgroundOnly") as? NSNumber)?.boolValue != true
                let display = chinese ?? names[1]
                entries.append(Entry(url: url.resolvingSymlinksInPath(), id: id, names: names,
                                     display: display.lowercased().hasSuffix(".app") ? String(display.dropLast(4)) : display,
                                     visible: visible))
            }
        }
        return entries
    }

    static func catalog(_ entries: [Entry], running: Set<String>) -> [[String: Any]] {
        // Hidden CoreServices aliases still participate in actual resolution.
        var index = [String: Set<URL>]()
        for entry in entries {
            for name in entry.names { index[key(name), default: []].insert(entry.url) }
        }
        var seen = Set<URL>()
        return entries.sorted { $0.display.localizedStandardCompare($1.display) == .orderedAscending }
            .compactMap { entry in
                guard entry.visible, !entry.id.isEmpty, seen.insert(entry.url).inserted,
                      !entry.display.contains("/"), !key(entry.display).isEmpty else { return nil }
                let syllables = entry.display.applyingTransform(.mandarinToLatin, reverse: false)?
                    .folding(options: .diacriticInsensitive, locale: nil).split(separator: " ") ?? []
                let aliases = entry.names + [syllables.joined(), String(syllables.compactMap(\.first))]
                return ["id": entry.id, "name": entry.display, "aliases": aliases, "path": entry.url.path,
                        "running": running.contains(entry.id), "unique": index[key(entry.display)] == [entry.url]]
            }
    }
}
