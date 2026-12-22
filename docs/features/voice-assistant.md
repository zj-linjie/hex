# Voice assistant (Labs, macOS)

With PandaDive off, the personal fork's optional assistant uses the existing Xiaozhi official
backend and its configured MCP bridge. Local dictation continues to use Hex's
local speech model. The assistant does not paste into another app or change
Paste Last, and contains no independent model/tool execution loop.

```ts
Labs > Voice Assistant [off by default]                  // assistant.opt-in
└── On -> Voice Assistant joins the sidebar (macOS only)
    ├── Import identity -> existing activated assistant state.json
    │   └── owner-only Application Support/hex/voice-assistant-identity.json
    ├── Hold to talk [Right Option; editable]            // assistant.capture
    │   │   also in General's shortcut rows while the feature is on
    │   ├── double-tap lock and Toggle mode follow dictation's shortcut
    │   │   settings: locked hold records hands-free until the next press,
    │   │   which finishes and submits (captures over 60 s discard)
    │   ├── microphone already owned -> report busy; never steal it
    │   ├── hold -> shared start cue + visible Dot scope from the native microphone
    │   │   └── sound theme/volume and HUD placement/Reduce Motion follow dictation
    │   ├── valid release -> shared stop cue after restoring recording audio,
    │   │   then waiting animation; no pre-roll or release-tail audio is submitted
    │   ├── extra chord / short tap / silent / audio gap / cancel -> discard locally
    │   └── valid release -> paced 16 kHz mono Opus, manual listen
    ├── Start speaking / End and send -> accessible capture controls
    ├── transcription and reply -> bounded memory-only conversation
    ├── Play replies [on] -> official returned Opus audio // assistant.reply
    │   └── independent of recording cues; Sound volume = 0 mutes cues only
    │   └── off -> stop local playback; keep receiving text
    └── Cancel / next hold -> stop local playback, request backend abort
        └── isolate old connection; no guarantee of undoing a tool action

Left Option -> local dictation -> existing processing -> focused input
Right Option -> Xiaozhi -> configured MCP bridge -> existing Mac tools
```

The owner's migration changes the saved dictation binding from either Option
to left Option and the assistant to right Option, and enables this feature
explicitly. General installations retain the existing dictation setting and
leave the new feature off. Both shortcut recorders share side-aware conflict
checks with dictation, Paste Last, raw/second dictation and Annotate.

A microphone interruption, including one before the hold threshold, discards
the whole assistant capture. A detected timeline gap over the audio owner's
50 ms tolerance also discards it, so an incomplete instruction is never
submitted. Local dictation retains its existing recovery behavior.

The start cue uses dictation's retractable 40 ms chord grace when the microphone
stays ready. With Release microphone while idle, it waits for an intentional
hold and an open device. Short taps, extra-key chords and explicit cancellation retract that cue;
they never play the stop cue. A silent full-length hold can play the release
cue before its samples are rejected locally. An accepted release restores recording audio
before its stop cue, and does not reset an older dictation job's completion-tone
clock. The assistant start event opens and repositions a hidden HUD just as a
local dictation does, and clears any HUD Lab demo voice before real metering.
A cold start still owed at release plays before stop in one sequential source.
Delayed cues are invalidated by the next capture, including Annotate. The
official-reply switch controls returned speech independently of these cues.

The pane reports the voice connection separately from the bridge: a connected
voice session does not prove a bridge is running or an action succeeded. It
shows only the official transcription/reply events, not invented per-tool
progress. Tool effects still require observation of the bridge and target app.

The official protocol has no turn IDs. Completed turns can keep their
connection and context; interrupting replaces it to fence late audio/text.
Cloud context after replacement is not guaranteed. A failure never replays an
operation. Clearing a local display is not a cloud-memory reset.

## PandaDive (macOS, off by default)

See the [PRD](../plans/pandadive-assistant-prd.md). The separate
[PandaDive by AICodeKing](https://github.com/aicodeking/PandaDive) companion
requires Apple silicon, macOS 26 or later, and a compatible configured
OpenCode Go account. Hex reads the registered OpenCode service catalog.
Hex calls the same registered service for each model response and keeps
credentials out of the companion. Listing a model does not establish access.
PandaDive uses AppleToolbox and its approval UI for up to six calls. Only
`system_info`, `open_app` and a verified NetEase playback target run without
confirmation. System information includes the foreground app, appearance,
time, battery and volume. The bridge excludes shell tools and
vision-driven mouse and keyboard control.

When OpenCode reports `ECONNRESET:` for a Go generation, Hex retries that
same prompt and model once after 1.5 seconds within the original deadline.
Cancellation interrupts the wait. This shares the startup retry budget and
never restarts the companion turn or repeats a tool action. The reset log
records only the error category and retry flag. The `go_reset` tests cover
recovery and a second reset. They do not exercise a physical shortcut.

Hex starts one companion process with `--hex-session` on the first PandaDive
turn and keeps it alive while PandaDive is enabled. The newline-delimited
JSON protocol is versioned (protocol 2): it defines `hello`, `turn`,
`popup`, `cancel`, `clear`, `shutdown`, prompt/NetEase results, and `ready`,
`prompt`, `netease`, plus one final `reply` or `turn_error` per turn id. An
outdated companion fails the handshake with a message to rebuild it instead
of silently falling back to a one-shot process. The companion panel is a
read-only voice result card in this mode (composer, provider picker, settings
and microphone controls are hidden; reply text, copy, tool cards and
approvals remain). Whether a right-Option task reveals the panel
automatically is the Labs › PandaDive auto-show switch
(`labs.pandadive_window`, off by default). On, the turn start and reply show
and reuse the same panel, which stays on the desktop as a non-activating
floating panel on every Space. Off, normal tasks run hidden and only a tool
that needs approval reveals and focuses the panel; turning the switch off
hides a panel already on screen. Right-clicking the panel opens a context
menu with 隐藏窗口, which only hides the window: the running task and context
continue, and the next turn while auto-show is on shows the same window
again. Esc stops the active turn when one is running and otherwise hides the
panel.
The active turn and ids abort cleanly on cancellation; a 180-second timeout,
companion crash or protocol error terminates and rebuilds the session on the
next turn without replaying the task. Disabling PandaDive or Voice Assistant,
changing the model, or quitting Hex clears the panel/context and stops the
companion process, with stdin EOF as a fallback if Hex exits unexpectedly.

Hex keeps a short-lived, memory-only context for the selected Go model: up to
five completed user/assistant turns (`user` and `assistant` excerpts of at
most 384 characters each, serialized cap 20 KiB), expiring after five minutes.
Changing the model, disabling the assistant or PandaDive, or quitting clears
it. Cancelled or failed turns and failed tool calls are not remembered; a
repeated tool call inside a task returns the earlier result instead of running
again. The companion receives recent turns only inside the current model
prompt as untrusted reference context; it never replays old actions. Xiaozhi
receives only this turn's final reply. The history is never written to
dictation history, logs, or PandaDive's conversation archive.

For NetEase Cloud Music, the companion exposes `netease_music` with actions
`song`, `play`, `pause`, `next` and `previous`. Hex validates the bounded
arguments and owns the macOS bridge; the model cannot pass coordinates, URLs
or other apps. Playback controls use the running NetEase app's accessibility
menu. Song search activates the NetEase window, drives its search box, reads
the window locally with ScreenCaptureKit and Vision OCR, requires an exact
normalized title match plus the requested artist (excluding cover/karaoke and
live versions unless named), clicks the matching row, and verifies both the
player bar and the playing state before reporting success. OCR text stays on
the Mac and is not sent to the model. Song search needs Accessibility and
Screen Recording permission; play, pause and next/previous need Accessibility.
Missing app, missing permissions, missing match, ambiguous title, a changed
window or unconfirmed playback return a Chinese explanation that Hex shows
and can read aloud. Playback actions are never retried automatically, and volume and
purchases are never changed. Other agency tools keep the existing approval
policy.

For each app launch, PandaDive matches the filename, bundle ID, display name
and Chinese bundle names in the top level of /Applications, ~/Applications,
the system Applications and Utilities directories, and CoreServices.
Bundle localization reads both traditional `InfoPlist.strings` files and
`InfoPlist.loctable` resources. The local `InstalledAppsTests` check resolves
Notes by its English, simplified Chinese and traditional Chinese names on
systems with that resource, without opening the app.
The list stays on the Mac. A missing or ambiguous name stops the launch.
Hex displays the failure as a reply and can read it aloud when playback is on.
A live Go request opened a previously stopped app by its Chinese name without
a click. A missing-app fixture returned a Chinese explanation. This check
used the companion pipe directly and did not exercise the physical shortcut.

1. Build the [companion](../../scripts/pandadive/README.md). The stock DMG
   lacks the `--hex-session` desktop-window entry point. Keep the original
   assistant identity.
2. Enable both Voice Assistant and PandaDive in Labs. Select a model in
   Voice Assistant, or set `voice_assistant.pandadive_model` to the exact
   `opencode-go/<id>` from the catalog. Opening the picker refreshes it.
   The selection is independent of dictation and meetings. Neither an empty
   selection nor an unavailable model falls back to another provider.
   PandaDive auto-show (`labs.pandadive_window`) is a separate Labs switch,
   off by default; turn it on to show the PandaDive panel during right-Option
   tasks (off, tasks still run and approvals still appear when needed).
3. Hold the assistant shortcut or use Start speaking. Hex passes the 16 kHz
   clip to the shared transcription engine. It sends the resulting text and
   bounded recent turns to the resident companion over stdin; the companion
   shows the turn in its persistent panel. OpenCode Go may receive task text,
   recent turns, tool results and screen text from approved OCR. The
   companion uses a fresh conversation and skips its usual turn archive.
   External services can have separate retention. The companion times out
   after 180 seconds. Cancellation aborts the turn and discards late results
   (killing the session only if it cannot acknowledge in time), and cannot
   reverse completed actions. Right-click hides the panel; right-Option on
   the next turn reveals the same process and window.
4. The pane displays the original answer. With Play replies off, the task
   ends here. For speech, provision a **different device** on a dedicated
   Xiaozhi agent without external tools, select the desired voice and import
   its activated identity with Import reader identity. The device check
   cannot verify the cloud agent's configuration. The identity is stored in
   `pandadive/reader-identity.json` under Hex's support directory. Leave
   playback off for sensitive answers.
5. Only a fixed Mandarin trigger recording is uploaded to Xiaozhi. The
   device MCP tool returns this turn's answer once. The cloud model can
   paraphrase or change pronunciations. It cannot overwrite the displayed
   answer. Missing reader credentials or replies over 1,200 characters keep
   the text available without playback. A voice error never repeats a task.
   Tasks and answers are limited to 16 KiB each. Disable PandaDive to
   restore the original assistant. Disabling Voice Assistant stops both.

Fixtures: `mac-pandadive`, `mac-labs-pandadive`. Tests cover the two gates,
catalog filtering, single-use text delivery, local process I/O and a mock
WebSocket. The opt-in `live_reader_roundtrip` test took a synthetic Mandarin
WAV through the local engine, Go, PandaDive and a dedicated reader. The
returned subtitles matched the answer and Opus decoded to non-silent PCM.
Offline tests also cover the five-turn/300-second context boundary, the
`remember` gate for failed turns, bounded task input, validated music
commands and their outcome messages, and stale-generation cancellation before
the bridge is called. Persistent-session fixture tests cover reusing one
companion process across consecutive turns and prompt relays, cancellation
that keeps the process alive for the next turn, a timed-out turn that kills
and rebuilds the session, and an outdated companion failing the version
handshake. The companion's `--hex-session` protocol was also checked directly
with a scripted driver (hello, two turns, cancel while waiting, shutdown).

Live acceptance on 2026-12-19 used a separately signed test build of Hex
(same designated requirement and team as the installed app, with a separate
support directory, so the installed `/Applications/Hex.app` was not replaced).
Three synthesized 16 kHz Mandarin WAVs went through local Qwen3 ASR, the real
DeepSeek V4.1 Flash Fast Go model, the companion pipe, real NetEase Cloud
Music 3.1.15 and the dedicated Xiaozhi reader with playback enabled:

| Spoken input | Local ASR | Displayed reply | Playback state observed |
| --- | --- | --- | --- |
| 打开网易云音乐。 | exact match | 已打开「网易云音乐」。 | NetEase running |
| 用刚才那个播放器播放朴树的《平凡之路》。 | exact match | 网易云音乐正在播放朴树的《平凡之路》。 | bar shows 平凡之路 / 朴树; progress line advanced from 216 px to 226 px across 2.2 s; menu showed playing |
| 暂停网易云音乐。 | exact match | 网易云音乐已暂停。 | menu showed paused; bar remained 平凡之路 / 朴树 |

All three turns reached Speaking and finished with no reader or audio error.
The generated companion run also verified that a request without a player in
scope asks which player to use, while context-backed requests call
`netease_music`. A previous live attempt hit a transient provider HTTP 502
and was retried manually; the code itself never retries. Physical shortcut
delivery, microphone capture, audible speaker output, approval clicks and
installing this test build remain separately unverified.

### PandaDive catalog

With both Voice Assistant and PandaDive enabled and allowed on macOS, the
sidebar shows PandaDive after Voice Assistant. Turning either lab off leaves
the catalog. Quick picks covers opening apps, NetEase Music and Mac status.
The other categories and search include registered approval-required actions.
Apple Music commands must explicitly name Apple Music. Search accepts Chinese,
initials, aliases, bundle IDs and tool names. Multiple terms must all match.
Unavailable rows are folded until expanded or matched by a search. Only a
copy button writes the example to the clipboard. No command runs from this page.

The catalog uses the model list already in memory. A missing list is unknown.
A missing selection or a known unavailable model links back to Voice Assistant.
A listed model never implies that Go is reachable. The page makes no model or
network request. Hex checks its own Accessibility and Screen Recording status
for NetEase Music. Other processes' grants are unverified. A stopped NetEase
Music app can still be opened by name, but playback requires a running app.

Rebuild the [companion](../../scripts/pandadive/README.md) for catalog support.
Hex checks the marker before invoking either short-lived probe. Tool names
are cached by executable path, size and modification time. On entry and focus
the app list is refreshed asynchronously from the same top-level bundle scan
as app opening. CoreServices contributes only Finder to the list. Aliases of
hidden bundles still count toward ambiguity. Search, status and results stay
in memory. These checks do not start a voice session or request permissions.

The scenes `mac-pandadive-catalog`, `mac-pandadive-catalog-filtered` and
`mac-pandadive-catalog-unavailable` use fixtures. Run `scripts/check pandadive`
for sidebar, search, copy-request, prerequisites and probe tests. They do
not prove physical shortcut handling, OS clipboard delivery or live approvals.

## Sources and verification limits

- Settings and gates: `app_settings`, `labs`, `control/settings`.
- Input and timeline: `recognition`, `suppression`, `dictation/audio`.
- Protocol and playback: `voice_assistant`; pane: `rune_ui/voice_assistant`.
- Acceptance scenarios: [PRD VA-01–VA-14](../plans/voice-assistant-prd.md).
- Actual checks and installation evidence:
  [implementation record](../plans/voice-assistant-implementation.md).

Tests and fixture scenes are implementation checks. They do not establish
physical shortcut delivery, microphone capture, speaker output, official
service availability or actual MCP action completion. Those results must be
recorded separately after they are observed.

Observed on 2026-11-03: strict Clippy and 564 native selected tests passed;
official Xiaozhi probes returned STT, reply text and decodable Opus, and an
instruction was followed by an actual Calculator launch while the existing
bridge stayed running. The installed owner build `3.2.0-local.37c9524` showed
Connected and completed native Start recording/Cancel, retained settings and
permissions across restart, and passed the synthetic Qwen API regression.
See the implementation record for scope and evidence. Physical-key speech and
audible-speaker acceptance remain unobserved. Linux rendering/goldens were
explicitly waived by the owner for this delivery.

Follow-up on the same date: `3.2.0-local.16a1606` is installed from
[PR #5](https://github.com/zj-linjie/hex/pull/5). Its feedback fix passed strict
Clippy, 501 selected checks and independent release review. The owner then
reported that physical right-Option start/stop sounds, live spoken metering,
waiting and dismissal were normal, with left-Option dictation normal too.
This is human-reported native acceptance, separate from the integrator's
observed Start/Cancel pane check and synthetic local-API check. Physical
short/chord/mouse discards, cold-device timing, other sound themes/zero volume,
Reduce Motion, fullscreen and multiple displays were not separately accepted.

## Migration and recovery

Import only the existing activated **assistant** identity, not the old cloud
dictation identity. Do not commit identity files or put tokens in logs. Quit
the old `xiaozhi-voice` client before enabling Hex's connection with the same
identity; retain the independent MCP bridge. A missing identity or disconnected
session is visible in the pane; reconnect explicitly, then submit a new
instruction. Do not automatically repeat an action whose result is unknown.

Turning Labs off stops accepting assistant captures and local reply playback.
It retains the identity/settings for a later opt-in. Rollback restores the
verified previous application and saved configuration, then may restart the
old voice client; avoid two clients connecting with the same identity.
