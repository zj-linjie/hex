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

The read-only catalog requires the bundled `Resources/HexCatalogVersion`
marker (currently 2). Legacy builds can open their GUI for unrecognized
arguments, so Hex checks this marker first. With the marker present,
`--hex-capabilities` returns the session tool names including the conditional
Apple Music tools, and `--hex-apps` returns the filtered local application
inventory, running flags, unique-name resolution and Shortcuts availability.
Each writes one JSON object to stdout and exits before AppKit starts the GUI.
Do not log or share inventory output, which includes local bundle paths for
icon loading. Neither flag starts the assistant.

Hex starts the companion once with `--hex-session` and keeps the process and
its floating panel alive while PandaDive is enabled. The pipe carries
newline-delimited JSON frames with a protocol version and per-turn `id`:
Hex sends `hello` (`protocol: 2`, expecting `ready`), then `turn` with
`model`, `text` and optional `recent` (up to five `{"user","assistant"}` turns
kept in Hex memory for five minutes). The companion answers with
`prompt` frames (`id`, `seq`, `prompt`) and receives `prompt_result`
(`text` or `error`); for the scoped NetEase tool it sends `netease`
(`id`, `seq`, `arguments`) and receives `netease_result` (`ok`, `result`),
while Hex validates the action and title/artist and runs the local NetEase
bridge. A completed turn ends with `reply` (`reply`, `remember`) or
`turn_error` (`cancelled`, `message`). Hex sends `popup` (`auto`: bool),
`cancel` and `shutdown`; the companion also accepts `clear`; an outdated
companion fails the version handshake with a message to rebuild it instead
of falling back to one-shot mode.
Hex pins the selected model for all calls to the registered OpenCode service.
The companion never needs the service password or provider key.
`remember` is false when any tool failed or was cancelled so Hex does not use
the turn as context.
The adapter uses PandaDive's AppleToolbox and approval UI. It allows up to
six tool calls and seven prompt rounds per turn. Only system_info, open_app
and correctly matched NetEase playback controls run without approval. It
does not use CLI harnesses, shell commands as model tools or the vision
control loop. NetEase point-order search uses Accessibility plus
ScreenCaptureKit/Vision OCR locally and is never sent to the model.

In `--hex-session` mode the panel is a read-only voice result card: the
normal composer, provider picker, settings and microphone controls are hidden,
while reply text, copy, tool cards and approvals stay available. After a turn
finishes the companion does not exit and the panel remains on the desktop.
Right-clicking the panel opens a context menu with 隐藏窗口, which only hides
the window; the next turn (or the next needed approval) shows the same window
again. Esc stops the running turn when one is active and otherwise hides the
panel. The Hex runtime keeps the conversation archive, logs and settings
untouched (its temporary defaults suite is discarded per process), and a
turn timeout or protocol error terminates and rebuilds the companion on the
next request without replaying the task. Whether a right-Option task reveals
the panel automatically is controlled by the Labs card `PandaDive auto-show`
(`labs.pandadive_window`, off by default): on, the turn start and reply show
and reuse the panel; off, normal tasks stay hidden and only a needed approval
reveals and focuses it. Turning the lab off hides a visible panel. The
companion is a local development build and does not auto-update.
To check the persistent panel's show, hide, suppressed reveal, auto-show and
approval reveal behavior without driving the desktop, build the companion and
run:

```sh
/private/tmp/hex-pandadive-build/PandaDive.app/Contents/MacOS/PandaDive \
  --hex-session --hex-check-ui
```

It prints `PASS hex session panel show, hide, suppressed reveal, auto-show, approval reveal`
and exits 0.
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
