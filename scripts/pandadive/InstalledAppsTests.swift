// Run with InstalledApps.swift. The fixtures never launch a process.
import Foundation

@main
enum InstalledAppsTests {
    static func main() throws {
        let fm = FileManager.default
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
        try fixture("Second")
        precondition(count("示例音乐") == 2)
        precondition(count("test.local.Second") == 1)
    }
}
