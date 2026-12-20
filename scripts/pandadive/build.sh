#!/bin/bash
# Build the optional Apple silicon companion from an unmodified pinned commit.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
source_repo=${1:?Pass a PandaDive checkout}
destination=${2:?Pass a new output directory}
revision=7a39d66f0b0f0e6cddd211b7c4668aa96d4f321c
mkdir -m 700 "$destination"
destination=$(cd "$destination" && pwd)
work=$(mktemp -d)
git -C "$source_repo" archive "$revision" native LICENSE | tar -x -C "$work"
cd "$work"
git apply "$here/bridge.patch"
cat "$here/HexTask.swift" >> native/PandaDive.swift
app="$destination/PandaDive.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
# Older builds open the GUI for unknown arguments. Advertise safe probe support.
printf '2' > "$app/Contents/Resources/HexCatalogVersion"
cp LICENSE "$app/Contents/Resources/"
cp -R native/Logos "$app/Contents/Resources/"
cp native/Info.plist "$app/Contents/"
plutil -replace CFBundleIdentifier -string app.pandadive.hex-reader "$app/Contents/Info.plist"
sources=(
    "$here/InstalledApps.swift"
    native/PandaDive.swift native/Panel.swift native/DiveOrb.swift native/PandaAvatar.swift native/ActivityOverlay.swift native/Voice.swift native/SpeechModels.swift native/VisionTypes.swift
    native/VisionClient.swift native/HarnessClient.swift native/StepTrace.swift native/ScreenDriver.swift native/ScreenInput.swift native/VisionLoop.swift
    native/ToolTypes.swift native/SystemTools.swift native/ConversationStore.swift native/AppleTools.swift native/MCPServer.swift native/HarnessAssistant.swift
    native/MarkdownView.swift native/ToolCards.swift native/HarnessPicker.swift native/AssistantSession.swift native/LocalModelManager.swift native/Updater.swift native/ShortcutRecorder.swift
)
swiftc -target arm64-apple-macosx26.0 -warnings-as-errors -parse-as-library "${sources[@]}" -o "$app/Contents/MacOS/PandaDive"
codesign --force --sign "${PANDADIVE_SIGN_IDENTITY:--}" "$app"
say -v Tingting -r 245 -o "$destination/reader.wav" --file-format=WAVE --data-format=LEI16@16000 '请调用朗读测试工具，逐字照读返回的原文。'
afinfo "$destination/reader.wav"
