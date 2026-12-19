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
        let fm = FileManager.default
        var matches = Set<URL>()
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
                if let resources = bundle.resourceURL {
                    for language in bundle.localizations where language.lowercased().hasPrefix("zh") {
                        let file = resources.appendingPathComponent(language + ".lproj/InfoPlist.strings")
                        guard let data = try? Data(contentsOf: file),
                              let info = try? PropertyListSerialization.propertyList(from: data, format: nil)
                                as? [String: Any] else { continue }
                        names += keys.compactMap { info[$0] as? String }
                    }
                }
                if names.contains(where: { key($0) == query }) { matches.insert(url.resolvingSymlinksInPath()) }
            }
        }
        return Array(matches)
    }
}
