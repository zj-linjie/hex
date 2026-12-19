# Hex companion for [PandaDive by AICodeKing](https://github.com/aicodeking/PandaDive)

Build on Apple silicon with the macOS 26 SDK and the Tingting system voice.
The script exports only the pinned commit from a local PandaDive checkout.
It leaves that checkout and any installed PandaDive untouched.

```sh
git clone https://github.com/aicodeking/PandaDive.git /tmp/pandadive-source
scripts/pandadive/build.sh /tmp/pandadive-source /tmp/hex-pandadive-build
```

The destination must be new. The output contains a companion app and
`reader.wav`. Place these two items directly under
`~/Library/Application Support/hex/pandadive/` for a normal installation.
Keep any existing reader identity there. The app has a separate bundle ID.
The default ad hoc signature may require renewed macOS permissions on rebuild.
Set `PANDADIVE_SIGN_IDENTITY` to use an existing signing identity.

Hex starts the companion with `--hex-task` and submits one UTF-8 JSON object
with `model`, `text` and optional `recent` (up to five `{"user","assistant"}`
turns kept in Hex memory for five minutes) on stdin, terminated by a newline.
Each subsequent `{"prompt":"…"}` line on stdout gets a `{"text":"…"}` line
back on stdin. For the scoped NetEase tool the companion writes
`{"netease":{…}}` and waits for `{"ok":bool,"result":"…"}` on stdin; Hex
validates the action and title/artist and runs the local NetEase bridge.
Hex pins the selected model for all calls to the registered OpenCode service.
The companion never needs the service password or provider key.
Success returns `{"reply":"…","remember":true|false}` on stdout; `remember` is
false when any tool failed or was cancelled so Hex does not use the turn as
context. Exit failure has no usable reply.
The adapter uses PandaDive's AppleToolbox and approval UI. It allows up to
six tool calls. Only system_info, open_app and correctly matched NetEase
playback controls run without approval. It does not use CLI harnesses, shell
commands as model tools or the vision control loop. NetEase point-order search
uses Accessibility plus ScreenCaptureKit/Vision OCR locally and is never sent
to the model. The companion is a local development build and does not
auto-update.
The upstream license is included in Contents/Resources. See the
[feature map](../../docs/features/voice-assistant.md) for setup and privacy.

### Local app name checks

Run from the repository root. The fixtures cover Chinese names, bundle IDs,
case, duplicate names, missing apps, and path rejection without launching apps.

```sh
swiftc scripts/pandadive/InstalledApps{,Tests}.swift -o target/pandadive-app-tests
target/pandadive-app-tests
```

### Live NetEase pipe check

The companion pipe was also checked with real Go model turns and a signed
Hex test build against NetEase 3.1.15: open by Chinese name, context-backed
song request and pause. The progression check observed the player bar and the
playing/paused menu state without sending window images to a model. The
temporary acceptance harness was removed after recording the evidence in the
[feature map](../../docs/features/voice-assistant.md). Physical shortcut,
microphone and speaker checks remain separate.

### Opt-in live check

Use a synthetic mono 16 kHz PCM16 WAV saying “请计算二十三加十九，用中文告诉我答案。”
This check uses the local transcription model and real cloud accounts. It
decodes the returned audio without playing it. To keep the synthetic result,
set `HEX_TEST_ANSWER_WAV` to a new file path.

```sh
HEX_TEST_GO_MODEL="opencode-go/<id>" HEX_TEST_QUESTION_WAV=/path/to/fixture.wav \
  NEXTEST_PROFILE=ci scripts/check --run-ignored only --no-capture live_reader_roundtrip
```
