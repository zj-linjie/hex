# Hotword corrections

On macOS, turn on **Labs › History › Hotword corrections** to show the pane
after History. The lab and its schedule start off. The shared Vocabulary
continues to work through Output and `hex vocabulary`.

## Local correction review

With **Learn from corrections** also enabled, a successful regular or raw paste
with a retained History ID can suggest up to five local spelling pairs.
The menu-bar runtime accepts these even with the window closed and no
model configured. It does not send them, advance a schedule, grant
permission or write Vocabulary. Both labs are off by default.

The owner-only queue keeps the original AI evidence IDs and an optional
list of local IDs. Earlier queues load with no local IDs. The original
spelling must still occur in the retained pasted transcript for local
support. AI evidence separately requires the recorded raw/final change.
A case-only suggestion has no alias. The field itself is never stored.
Raw dictation is eligible only for local learning. A pending pair can
have both sources. Its count covers distinct IDs
across both, up to 64. At 250 rows the pane warns that the queue is full.
Existing pairs can still gain evidence. Rows for the same term appear
together, with each spelling independently selectable. New rows start
unchecked. Removing a suggestion does not blacklist future suggestions.

Only **Add to vocabulary** saves the selected review rows. Direct edits
in Vocabulary and explicit CLI commands remain independent. See
[Vocabulary](vocabulary.md) for the capture and extraction limits.
Automated checks cover local approval, restart, disabled switches, old
queue loading, source deduplication and deletion. These do not verify
a live Accessibility edit in a third-party field.

## Analyze and review

- **Analyze now…** starts with the last seven days. Start and end accept
  local dates (`YYYY-MM-DD`), relative dates such as `7d`, and `now`.
  The confirmation shows the selected range, the retained records and sample
  coverage, and the active analysis destination and model. Each run needs its own confirmation.
- Review each suggestion's intended term, optional misheard spelling,
  and number of distinct supporting dictations. Open its evidence to see
  small before-and-after excerpts read from History. Edit or remove
  suggestions and select the ones to add. Ambiguous aliases need an edit
  or removal before saving.
- **Add to vocabulary** applies the selected changes to the latest shared
  `settings.json` vocabulary. Hex checks capacity and deduplicates terms
  and spellings the same way as `hex vocabulary add`, then reads the
  saved list back. The pane reports additions, new spellings, existing
  entries, and errors. A failed item remains available for retry.
- A retained dictation can reinforce a pending suggestion without adding
  a second row. Removing or expiring the last supporting dictation
  removes that suggestion. The original `hex-hotfix` Skill can still
  analyze History on request and use `hex vocabulary` independently.

## Schedule and authorization

The schedule starts at three days and accepts 1–365 days. The authorization
step displays the next time, frequency, destination, model, and data
categories. Authorizing starts the countdown in 24-hour periods. Changing
the interval requires confirmation and restarts the countdown. Manual
analysis leaves the schedule and its History cursor alone.

The macOS menu-bar process checks for due work while the window is closed.
On wake or restart it combines elapsed periods into one analysis and
continues on the original cadence. The first scheduled range starts at
authorization. After a successful saved result, that run's snapshot
becomes the next range's starting point. On failure, the range stays
available for retry and the next occurrence stays on the cadence.

Revoking the schedule stops its sends. Turning the lab off or changing the
active service, model, or credential path invalidates the grant. Switching
to or from OpenCode Go requires fresh schedule authorization. An
authentication failure pauses the schedule. Reauthorize the schedule to
resume. In-flight responses from invalidated runs are discarded.
The pending queue is shared by manual and scheduled runs.

## Data sent and stored

Analysis runs independently of dictation. Choosing OpenCode Go or the direct
API in Output › Text rewrite also turns Labs › OpenCode Go on or off respectively.
Off and ordinary OpenCode leave the analysis service unchanged.
With Labs › OpenCode Go on,
each authorized batch uses the registered local OpenCode service and
`opencode-go/deepseek-v4.1-flash-fast`. A connection reset reported by the
Go provider is retried once within the same deadline. Hex checks authorization
before each attempt and discards stale results. With Go off it uses the global
compatible service even with the dictation rewrite lab off. Direct requests
accept HTTPS and loopback HTTP and follow no redirects. Each batch request
has a 30–120 second deadline so background analysis does not inherit a short
dictation-rewrite timeout. Hex sends changed spans from
ordinary, uncanceled dictations with temporary sample numbers. Local
filtering skips unrelated rewrites and final texts containing quoted spans
that might have been inserted from the clipboard. Each side
of a span is at most 64 characters, with up to 16 paired samples per
request and up to 64 per run. The request omits unchanged text, audio,
History IDs, application and window details, and the vocabulary. Samples
are taken newest first when they exceed the limit.

The model returns data for review. Hex checks returned terms and aliases
against the actual sample text as whole Unicode words or phrases: a term must
appear in the sample's after span and an alias in its before span, even when
that span also contains particles or filler around the name. Counts distinct
History IDs. Changing or deleting supporting History prevents a stale preview
from sending it.
Analysis results can carry clues introduced by Output processing, so a
person reviews the proposed spelling before it reaches the vocabulary.
The effect in dictation depends on the selected [speech path](vocabulary.md).

An owner-only `hotword-corrections.json` in the application's data directory
stores the schedule, progress, reports, and pending terms with History IDs.
A separate owner-only grant file allows revocation even when replacing the
review state fails. Neither file contains transcript excerpts or credentials. Diagnostics record
the status and sample count.

## Verification

- `scripts/check hotfix` covers the schedule with a controlled wall clock,
  the real OpenAI-compatible HTTP wire format against a loopback service,
  response and evidence validation, authorization, and the vocabulary
  read-back with a concurrent CLI-style addition.
- The macOS Rune scenes `hotfix-initial`, `hotfix-running`, `hotfix-review`,
  `hotfix-empty`, and `hotfix-failed` render these states in both themes.
  Actual execution and physical-device evidence are recorded separately.

Observed on macOS on November 30, 2026, using an isolated data directory
and an OpenAI-compatible service on loopback:

- The native Chinese window hid the pane until its Labs switch was enabled.
  A two-day manual preview showed the endpoint, model, coverage, and
  disclosure. Cancel sent zero requests. Confirm sent one numbered
  before-and-after pair. Space toggled the focused candidate checkbox.
- An intervening `hex vocabulary add` appeared as an existing entry when
  confirmed in the pane. A second term and its spelling saved through the
  pane and appeared in `hex vocabulary list --json`. The three-day
  schedule showed its first deadline and could be revoked in the pane.
- A windowless launch caught up once and kept its original cadence.
  The pending suggestion survived quitting and restarting. Suspending
  only the isolated Hex process across a due time and resuming it also
  produced one request. A fixture WAV passed through native dictation
  while the simulated hotword response was held.
- Metal rendered the five named scenes in both light and dark.
  Scheduled and manual HTTP checks used synthetic data. Whole-machine sleep
  and a hosted model response remain unverified.

The local check run passed Clippy, the 19 focused hotfix, Playground, and
locale tests, all 98 Labs and control-settings tests, and all 682 Rune UI
tests. The full run had
4,029 passes and four failures in the existing shortcut-repair, translation
key uniqueness, menu label, and Paste Last target checks. The Paste Last
failure also reproduced in isolation without a verifiable paste target.
