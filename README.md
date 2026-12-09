# WING CONTROLLER

![WING CONTROLLER — macros, meters, and more for Behringer WING](assets/product/hero.png)

**Macros, meters, and more for Behringer WING.** An independent community project
for Apple Silicon Macs, with a classic desktop interface.

Turn audio levels and console state into conditional, timed action sequences.
Watch Sources as well as channels, use their meters as triggers or IF conditions,
and combine console actions with MIDI/OSC messages and operator HUDs. Incoming
MIDI/OSC bindings and LTC/MTC cues provide additional ways to launch sequences.
Keep mixing with your console or preferred control app.

[![Download for Apple Silicon — v0.3.3 beta](assets/product/download-mac.svg)](https://github.com/marmoles-supply/wing-controller/releases/download/v0.3.3/WING_CONTROLLER_v0.3.3_AppleSilicon.dmg)

[Installation guide](docs/INSTALLATION.md) · [Release notes and checksums](https://github.com/marmoles-supply/wing-controller/releases/tag/v0.3.3) · [Operator guide](docs/guide/README.md) · [Feedback](https://github.com/marmoles-supply/wing-controller/issues/new/choose) · [Español](README.es.md)

**Apple Silicon / M-series Macs only.** The application is self-signed and **not notarised by Apple**; the installation guide
explains first-launch approval.

**Community beta.** Many hardware and inter-application workflows still need
real-world testing. Read the [disclaimer](DISCLAIMER.md#community-beta-and-incomplete-validation)
and help with [community testing](docs/COMMUNITY_TESTING.md).

> **Unofficial software. Use at your own risk.** This is not a Behringer or Music
> Tribe product and is not affiliated with, approved, certified, supported or
> endorsed by either company. It comes without warranties. You are responsible
> for testing your setup, keeping backups and maintaining a manual recovery plan.
> Read the [full disclaimer](DISCLAIMER.md) before using it, especially at a show.

## Install

1. **[Download the Mac DMG](https://github.com/marmoles-supply/wing-controller/releases/download/v0.3.3/WING_CONTROLLER_v0.3.3_AppleSilicon.dmg)** from this repository's Releases. Check it against `SHA256SUMS.txt` from the same release.
2. Open the DMG and **drag WING CONTROLLER.app to Applications**.
3. **Eject the DMG**, then open the copy in Applications. If macOS blocks it, follow the [first-launch instructions](docs/INSTALLATION.md#first-launch-on-macos).

No developer tools are needed. GitHub's **Source code** downloads contain the
project's source, rather than an installable app.

## What WING CONTROLLER adds

| Capability | What it lets you do |
| --- | --- |
| **Programmable macros** | Combine WHEN / IF / THEN: up to 16 conditions with AND or OR and 32 ordered action steps, including waits, fades, toggles, HUDs and MIDI/OSC sends. Apply supported actions to several channel IDs or ranges. |
| **Metering beyond channels** | Build mixed views of channels, buses, mains, matrices, Sources and outputs. Source families include local inputs, AES50, StageConnect, USB and Card/Dante, according to the console and fitted hardware. |
| **Source levels as automation inputs** | Use Source meters as WHEN triggers or IF conditions, including meters that neither window displays. A macro subscribes to its own meter targets independently of the visible bank. |
| **A customisable Meter Bridge** | Choose mixed named banks, aliases, ordering, size and zoom; use LED bars, analogue-style needles or history graphs, with peak hold and clip indication. The workstation and separate bridge can show different banks, including on a second display. |
| **Parameter-aware fades** | Start at a chosen value or read the console's current value; move to an absolute value or by a relative amount, with linear or smooth curves and the supported parameter's units and limits. |
| **Inter-application automation** | Learn incoming MIDI/OSC bindings, add binding conditions, and mix console operations with outgoing MIDI/OSC in one sequence. MIDI conditions can watch another MIDI message; OSC conditions filter an argument of the incoming message. |
| **Timecode and cue tools** | Follow LTC or MTC, analyse LTC WAV files, edit cue lists and frame offsets, open a separate clock and forward the followed position as MTC. Cue history records execution outcomes. Physical LTC and external-receiver timing still need independent testing. |
| **Trigger response and operator feedback** | Tune audio-trigger response and cooldown, choose Drop / Queue one / Restart on retrigger, add custom HUDs and notices, check syntax and targets, inspect action outcomes, and cancel pending work with PANIC STOP. |

**Condition scope:** the macro's IF list is evaluated on meter and console-state
triggers. MIDI/OSC bindings use their own conditions; bindings, timecode cues
and manual firing run the action sequence without evaluating that IF list.
IF is a flat AND or OR list. Rearm and dwell tune rising transients.
MIDI/OSC sends report sending, not confirmation by the receiving application;
PANIC STOP cancels pending work and cannot undo actions already applied.

## Macros

A macro combines a **WHEN**, optional **IF** conditions, and an ordered **THEN**
sequence. The example below has a meter trigger, two console-state conditions,
a HUD message, a relative smooth fade, a wait, a multi-channel action and a second
HUD message.

[![Actual WHEN / IF / THEN summary of an inactive five-step example](assets/product/macro-detail.png)](assets/product/macro-recipe-light.png)

| Part | What you can configure |
| --- | --- |
| WHEN | Meter thresholds or typed console-state comparisons. MIDI/OSC bindings and timecode cues provide additional firing routes. |
| IF | Up to 16 gates, joined with AND or OR, using supported meter values (including Sources) or console state. These are checked when the meter or console-state trigger arrives. |
| THEN | Up to 32 ordered steps: Set, Toggle, Wait, Wait then Set, Fade, Smooth Fade, HUD, Send MIDI or Send OSC. Available modes depend on the target. |
| Fade | Start at a chosen value or the console's current value; aim at a value or a relative change, with the parameter's units and range. |
| Retrigger | Drop another trigger, queue one follow-up run, or restart the sequence. |

<details>
<summary>See the trigger tuning, IF gates and action editor</summary>

### Trigger tuning

[![Meter trigger with custom transient, cooldown, rearm, dwell and stale-data settings](assets/product/macro-trigger-light.png)](assets/product/macro-trigger-light.png)

Meter triggers provide response presets and custom tuning. Rearm and dwell apply
to rising transients; other paths use their crossing and cooldown rules.

### IF conditions

[![Two enabled console-state gates combined with AND, plus the selected gate's editor](assets/product/macro-if-light.png)](assets/product/macro-if-light.png)

The gates form one AND or OR list, rather than nested branches. They are checked
when the meter or console-state trigger arrives, rather than continuously
supervising later actions.

### Action settings and timeline

[![Relative smooth fade settings and a five-step timeline containing messages, a fade, a wait and an unmute](assets/product/steps-detail.png)](assets/product/steps-detail.png)

The selected fade reads the current playback fader, then reduces it by 12 dB over
1,500 ms. A separate wait and later actions follow sequentially. Channel roles
and values are illustrative; this is an inactive interface example, not a tested
show preset.

[Trigger guide](docs/guide/02-triggers.md) · [Actions and timing](docs/guide/03-actions-and-timing.md) · [Macros and limits](docs/guide/04-macros-and-limits.md).

</details>

### Channel selection

Choose supported channels and groups from a visual grid. Bank buttons and
selection tools help build target lists and meter views. This is a channel
selector; audio routing is a separate function.

[![Channel-selection grid with bank tools, a selected set and generated ID ranges](assets/product/channel-selection-light.png)](assets/product/channel-selection-light.png)

The trigger grid selects one channel; typed trigger lists/ranges are also
supported. Action targets and meter lists can select several, where supported. The meter picker can **add** to the view or **replace** it.
[Meter and bank guide](docs/guide/05-meters-and-banks.md).

## Meter Bridge

Open meters in a separate window, mix channel, Source and output meters in named
banks, add aliases and arrange their order. Choose a layout, size and visual
style. Each window can show a different bank; keep the bridge alongside the
workstation or on another display. Macro meter subscriptions continue
independently of the bank you are viewing.

[![Meter Bridge with 40 example channels and no signal](assets/product/meters-detail.png)](assets/product/meter-bridge-light.png)

Meter availability depends on the connected console and source. The analogue VU
option is a visual style, rather than a claim of calibrated VU ballistics.
[Meter Bridge guide](docs/guide/05-meters-and-banks.md).

## Notices and HUD messages

An optional **courtesy notice** shows which macro fired, its action summary and
the time. A **HUD message** is a separate action you can add to a macro: a centred
card, corner notice or full-screen message, with optional sound.

[![Courtesy notice and centred HUD message, rendered as local examples](assets/product/messages-detail.png)](assets/product/messages-detail.png)

These messages report app activity; they do not prove a console accepted a
command or replace a safety system. [Macro notices](docs/guide/04-macros-and-limits.md)
· [HUD actions](docs/guide/03-actions-and-timing.md).

All images above use the real interface with example configurations, rendered
offline. No console is connected, no macro is executed and no meter signal is
simulated. [Media sources and regeneration](assets/product/README.md).

<details>
<summary>Full workstation, light and dark themes, and meter selection</summary>

### Classic light

[![Full workstation in the classic light theme](assets/product/workstation-light.png)](assets/product/workstation-light.png)

### Dark

[![Full workstation in the dark theme](assets/product/workstation-dark.png)](assets/product/workstation-dark.png)

### Meter selection

[![Meter picker with Add to Meters and Replace & View controls](assets/product/meter-selection-light.png)](assets/product/meter-selection-light.png)

</details>

## Themes

Choose **Light (Classic Slate)** or **Dark (FOH Low Glare)** in Properties → General.
The controls and configuration stay the same.

[![The same offline configuration in the light and dark themes](assets/product/themes.png)](assets/product/themes.png)

<details>
<summary>HUD settings</summary>

[![HUD defaults: display, size, colours, sound and duration](assets/product/hud-preferences-light.png)](assets/product/hud-preferences-light.png)

HUD defaults seed new steps. Existing steps keep their own settings.

</details>

## Inter-app MIDI, OSC and timecode

Use incoming MIDI notes/controller messages or OSC to trigger macros between
applications, with Learn and optional binding conditions. A MIDI binding can
check a tracked MIDI value with an expiry time; an OSC binding can compare an
argument of the message that arrived. Include outgoing MIDI/OSC messages in the
same action sequence as console operations and HUD messages.
[Inter-app configuration guide](docs/guide/12-midi-and-other-applications.md).

LTC (audio timecode), MTC (MIDI timecode) and cue tools are included in the beta:
inspect LTC WAV files, follow timecode inputs and associate cue positions with
macros. [Timecode guide](docs/guide/13-timecode.md).

The beta receives native LTC from a configured AES67 stream. It offers optional
cue rearming after a short cut and a separate verified mute-state recovery mode.
The validation record distinguishes the continuous physical rehearsal from the
release's outstanding cut-to-OSC measurement.
[AES67 LTC validation](docs/guide/aes67-ltc-validation.md).

Hardware and third-party
workflows need community testing; see the [testing priorities](docs/COMMUNITY_TESTING.md#what-needs-testing).

## Help improve it

The source is here so people can study it, fix things and contribute. You do not
need to write code to help: report a bug, suggest a change, share a test result or
describe what worked and what did not.

**[Report a bug](https://github.com/marmoles-supply/wing-controller/issues/new?template=01-bug-report.yml)** · **[Suggest an improvement](https://github.com/marmoles-supply/wing-controller/issues/new?template=02-improvement.yml)** · **[Report a test](https://github.com/marmoles-supply/wing-controller/issues/new?template=03-test-report.yml)** · **[Share an experience](https://github.com/marmoles-supply/wing-controller/issues/new?template=04-experience.yml)**

[Community testing and how reports are handled](docs/COMMUNITY_TESTING.md). English
and Spanish reports are welcome. A GitHub account is needed to submit a report.

- **[Roadmap and to-do](docs/ROADMAP.md):** storage and recovery, physical LTC/MTC
  tests, hardware coverage, accessibility and maintenance.
- **[Report a bug or suggest a change](https://github.com/marmoles-supply/wing-controller/issues/new/choose):** include the version, steps and expected result; remove private show/console details.
- **[Contributing](CONTRIBUTING.md):** how to choose a task, verify a change and submit a pull request.
- **[Tests and CI](docs/TESTING.md):** what runs, where the tests live and what they do not establish. [Latest runs](https://github.com/marmoles-supply/wing-controller/actions/workflows/tests.yml).
- **[Audit](docs/AUDIT_2026-11-09.md) · [Architecture](docs/ARCHITECTURE.md) · [Validation](docs/VALIDATION.md):** evidence, structure and checks.
- **[Security reporting](SECURITY.md):** report vulnerabilities privately.

## Compatibility

| Item | Current status |
| --- | --- |
| Mac | Apple Silicon / arm64 (M-series) |
| Checked environment | macOS 26.6.2 on arm64; a wider runtime range remains unverified |
| Intel / Windows / Linux | No supported desktop installer |
| WING consoles | WING-family protocols; model, firmware and feature availability vary |
| Mobile | Original Expo source retained; mobile work is parked |
| Release | [v0.3.3 community beta](https://github.com/marmoles-supply/wing-controller/releases/tag/v0.3.3) |

Read [known limitations](docs/KNOWN_LIMITATIONS.md) before relying on a feature.
The [package validation](docs/RELEASE_VALIDATION_0.3.2.md) records checks of the
installer separately from hardware/show acceptance.

## Licence

© 2026 **MÁRMOLES SUPPLY CO.** and contributors.

Free to use, study, modify and share under the
[WING CONTROLLER Source-Available Licence 1.0](LICENSE). **Professional use,
including paid shows, is allowed. Selling copies or derivatives is prohibited.**
Redistributions must include corresponding source under the same licence.

Because of the sale restriction, these are **source-available terms, rather than
an OSI open-source licence or GPL**. They do not become permissive later.
[Third-party components](THIRD_PARTY.md) keep their own licences. Trademarks
identify compatibility and grant no affiliation or endorsement.

## Development

<details>
<summary>Set up the source, run checks and find your way around the repository</summary>

Use an Apple Silicon Mac with Xcode Command Line Tools, Node.js **26.8.2** with
npm, Rust/Cargo **1.98.1** and Poppler (`pdftotext`). Chrome is needed for the
complete verification gate. These are the measured development/CI versions;
compatibility with earlier versions has not been established.

```sh
git clone https://github.com/marmoles-supply/wing-controller.git
cd wing-controller
npm ci
node scripts/setup-protocol-reference.mjs
./scripts/verify-all.sh --quick
cargo run --locked -p wing-controller-desktop
```

Protocol setup downloads and verifies Maillot's pinned manual locally, then
extracts an ignored reference file. The complete manual is not redistributed.
See [reference acquisition/checksums](docs/PROTOCOL_REFERENCE.md).

`cargo run` compiles and launches a development app, not a release installer.
Node generates the UI vault during Cargo compilation. No maintainer signing key,
activation key, customer data or generated Android directory is needed to verify
this source checkout.

For installer packaging, the measured Tauri CLI is **2.11.5**. Cache that exact
version with `npm exec --yes --package=@tauri-apps/cli@2.11.5 -- tauri --version`,
and create your own stable signing identity with
`./scripts/create-signing-identity.sh`. Save your work and quit the installed app
before release verification: the installed-copy checks launch and close it.
Run the full gate, then `./scripts/release.sh VERSION --install`, replacing
`VERSION` with the version in `version.json`. A previously issued local DMG is
never overwritten; new versions need synchronised metadata and release notes.

## Verification

See the [dated verification record](docs/VALIDATION.md) for measured results,
environment, dependency-cache use and what was not established.
The [0.3.2 package validation](docs/RELEASE_VALIDATION_0.3.2.md) records installer,
signature, architecture and checksum checks separately.

```sh
./scripts/verify-all.sh --quick   # Everyday checks; omits named browser suites
./scripts/verify-all.sh           # Complete source gate, including browser suites
```

Quick mode also runs the design screenshot check when Chrome is available.
Run only one gate/browser suite at a time. Scripts manage their Chrome instances;
do not drive the shared test browser concurrently. Pixel baselines depend on the
rendering environment: review differences rather than accepting them blindly.

Ordinary checks are console-free. Hardware tests need explicit `LIVE_WING_*`
opt-ins; inspect them before enabling anything against a console. A source gate
does not certify a live show, packaged app or installed system. Historical
provenance is retained; 15 archival notes lack surviving build evidence and are
explicitly labelled unverified.

## Source layout

| Path | Purpose |
| --- | --- |
| `desktop/src-tauri/` | Tauri app and native integrations |
| `desktop/ui/` | Workstation, meters, timecode, cue editor and guide |
| `crates/` | Protocol, runtime, transport and probe crates |
| `design/` | Tokens, components, reviewed renders and conformance tools |
| `scripts/` | Verification, reference setup, generation and release tools |
| `docs/guide/` | Operator guide sources |
| `src/`, `native/`, `plugins/` | Parked mobile source/integrations |

This repository starts a new public history. Private backups, operator exports,
machine diagnostics, credentials and downloaded manuals are excluded.
`SOURCE_MANIFEST.json` records the source revision and exported hashes.


</details>
