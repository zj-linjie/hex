// Run with InstalledApps.swift. The fixtures never launch a process.
import Foundation

@main
enum InstalledAppsTests {
    static func main() throws {
        let fm = FileManager.default
        // macOS 26 ships these names in InfoPlist.loctable, even on English systems.
        let notes = URL(fileURLWithPath: "/System/Applications/Notes.app", isDirectory: true)
        if fm.fileExists(atPath: notes.appendingPathComponent("Contents/Resources/InfoPlist.loctable").path) {
            let system = [notes.deletingLastPathComponent().path]
            for query in ["备忘录", "備忘錄", "Notes", "com.apple.Notes"] {
                precondition(InstalledApps.matches(query, in: system) == [notes], query)
            }
            let entry = InstalledApps.scan(system).first { $0.url == notes }
            precondition(entry?.display == "备忘录")
        }
        let root = fm.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? fm.removeItem(at: root) }
        func fixture(_ name: String) throws {
            let contents = root.appendingPathComponent(name + ".app/Contents")
            let bin = contents.appendingPathComponent("MacOS")
            let lang = contents.appendingPathComponent("Resources/zh-Hans.lproj")
            for directory in [bin, lang] {
                try fm.createDirectory(at: directory, withIntermediateDirectories: true)
            }
            let info = ["CFBundleName": name, "CFBundleIdentifier": "test.local." + name,
                        "CFBundleExecutable": name, "CFBundlePackageType": "APPL"]
            let plist = try PropertyListSerialization.data(fromPropertyList: info, format: .xml, options: 0)
            try plist.write(to: contents.appendingPathComponent("Info.plist"))
            let strings = ["CFBundleDisplayName": "示例音乐"]
            let localized = try PropertyListSerialization.data(fromPropertyList: strings, format: .binary, options: 0)
            try localized.write(to: lang.appendingPathComponent("InfoPlist.strings"))
            try Data().write(to: bin.appendingPathComponent(name))
        }
        func count(_ query: String) -> Int { InstalledApps.matches(query, in: [root.path]).count }
        try fixture("DemoMusic")
        for query in ["示例音乐", " demoMusic.app ", "test.local.DemoMusic"] {
            precondition(count(query) == 1, query)
        }
        for query in ["示例", "", "../DemoMusic", "不存在的应用"] {
            precondition(count(query) == 0, query)
        }
        func catalog() -> [[String: Any]] {
            InstalledApps.catalog(InstalledApps.scan([root.path]), running: ["test.local.DemoMusic"])
        }
        let apps = catalog()
        precondition(apps.count == 1)
        precondition(apps[0]["name"] as? String == "示例音乐")
        precondition(apps[0]["unique"] as? Bool == true && apps[0]["running"] as? Bool == true)
        precondition((apps[0]["aliases"] as? [String])?.contains("slyl") == true)
        try fm.createDirectory(at: root.appendingPathComponent("Folder"), withIntermediateDirectories: true)
        try fm.copyItem(at: root.appendingPathComponent("DemoMusic.app"), to: root.appendingPathComponent("Folder/Nested.app"))
        precondition(catalog().count == 1)
        try fixture("Second")
        precondition(catalog().count == 2 && catalog().allSatisfy { $0["unique"] as? Bool == false })
        let entries = InstalledApps.scan([root.path])
        let hidden = InstalledApps.Entry(url: entries[0].url, id: entries[0].id,
                                         names: entries[0].names, display: entries[0].display, visible: false)
        let filtered = InstalledApps.catalog([hidden, entries[1]], running: [])
        precondition(filtered.count == 1 && filtered[0]["unique"] as? Bool == false)
        precondition(count("示例音乐") == 2)
        precondition(count("test.local.Second") == 1)
    }
}
