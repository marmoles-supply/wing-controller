# Native AES67 LTC validation

WING CONTROLLER receives LTC from one configured IPv4 multicast stream
on macOS and feeds the same cue engine used by the other timecode inputs.
[Timecode operator guide](13-timecode.md#ltc-from-aes67).

## Stream requirements

- Use mono L24 PCM at 48 kHz. From the media description, enter the destination
  group, RTP port and dynamic payload type for `L24/48000/1`. Enter the sender's
  unicast IPv4 address and select the interface by name or local IPv4 address.
  Select the LTC frame rate separately. The payload type alone does not identify
  the encoding. [RTP L24 §4](https://www.rfc-editor.org/rfc/rfc3190.html#section-4)
  · [SDP §6.6](https://www.rfc-editor.org/rfc/rfc8866.html#section-6.6).
- This receiver decodes the waveform in RTP sample order. It uses sequence
  numbers, sample timestamps and SSRC to check continuity. The sending device
  still needs a working media clock. PTP synchronisation, SAP discovery and
  shared-clock audio playout are outside this receiver's scope.
  [RTP §5.1](https://www.rfc-editor.org/rfc/rfc3550.html#section-5.1)
  · [Dante clock status](https://dev.audinate.com/GA/dante-controller/userguide/webhelp/content/clock_config_tab.htm).
- Allow Local Network access for the app. A successful receive from Terminal
  does not establish access for a signed app. When the packet count stays at
  zero, check the selected interface and stream and confirm the app's permission.
  [Apple TN3179](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy).

## Recovery contract

Initial arming is always manual. To permit automatic recovery, select
**Resume cues automatically after a short cut on the same timeline** before
starting the listener. Loss of continuity clears the followed position and
pauses cue crossings. During recovery the input retains clock ownership.

Automatic rearming requires the same sender and SSRC, valid consecutive LTC
frames at the selected format, and agreement between the RTP timestamp at the
decoded sync sample and the preceding LTC timeline. It also checks that the
cue context has stayed the same. The two-second deadline runs from the last
followed frame and includes time to reacquire. A seek, changed source, changed
cue context or a return outside that deadline requires manual arming. Press **Cancel
automatic recovery** during the wait to leave the receiver listening without
permission to rearm. Stopping the receiver or disabling inter-app features
also cancels recovery.

An explicit transient network error on the UDP socket starts a separate
reconnection. The listener reopens on the selected interface with a retry delay
from 250 ms up to two seconds. An interface name is resolved again and must
match one address. A configured IPv4 address must match exactly. When using
only short-cut recovery, a new socket requires **Arm AES67 cues** after LTC
locks. A previously locked input can reacquire LTC from fresh bit timing before
the cue gate opens.
**Stop AES67** cancels the retries. A terminal error reports the cause and asks
the operator to stop the input before listening again. Silence and ordinary
packet timeouts use the existing continuity check on the current socket.

The separate **Restore verified ON/OFF states after a network interruption**
option can retain recovery eligibility across a socket or control-link outage.
It requires a continuous timeline, the same cue and macro context, and a
confirmed console transaction for supported absolute channel, bus and main
mute states. The recovery applies the final safe values once. It leaves pulse,
toggle, MIDI, and other timed actions in the interruption retired. A failed
proof or readback leaves the cue gate closed. See the [operator guide](13-timecode.md#ltc-from-aes67).

The first accepted position after arming becomes the new crossing anchor.
Cues in the gap are not caught up. Spent cues retain their state and the next
eligible crossing can run. Sequential mode clears its previous countdown and
requires a new **Go**. A cue already handed to the dispatcher before the break
can still complete. A WebView reload can read the pending queue again. The
backend reserves each receipt before dispatch, resolves the saved macro, and
settles it from the execution result. Timed receipts waiting for admission
expire after two seconds, including while an earlier macro is still running.
Manual Go is exempt from that deadline. A process restart restores history and
requires a new arm. OSC readback evidence is necessary to claim confirmed writes.
[Receiver and Rust tests](../../desktop/src-tauri/src/ltc_aes67.rs)
· [Cue engine](../../desktop/src-tauri/src/timecode.rs).

## Evidence

| Check | Result | Boundary |
| --- | --- | --- |
| Native receiver on the bench | A receive-only probe acquired hardware RTP and decoded 30 NDF LTC. It lost lock when LTC went silent. | Earlier receiver, without application OSC dispatch. |
| Cold lock on captured PCM | Approximately 0.83 s in offline replay at 30 NDF. | Recorded waveform with synthetic RTP headers and arrival times. |
| Short cuts on the same timeline | Tested cuts from 60 ms to 1.5 s recovered lock and armed in **201–228 ms** from the first returning RTP packet. A separate one-packet loss replay omitted just the cue in the gap and delivered each later eligible cue once. | Offline replay at 30 NDF. Receipt timing ends at the cue engine. |
| Safety controls | The tested 2 s and 15 s gaps, a restarted SSRC, seeks and automatic recovery switched off required manual arming. Tests also cover a one-frame seek with variable packet sizes and a cue-context edit during loss. | Offline replay and receiver tests. |
| Signed application on hardware | An earlier rehearsal build followed live LTC. A continuous pass delivered all three expected cues once with confirmed OSC readback. Decision to first SET took **5.1–8.1 ms**. Decision to readback took **22.5–26.2 ms**. | Three cues on the bench without an intentional cut. |
| Cable cut before the cues | A **6.857 s** RTP interruption returned with a new SSRC. The first 2.479 s of returning RTP carried silence. Lock came **0.852 s** after non-zero PCM returned. All three cues passed while disarmed, with no OSC SET observed. | Earlier rehearsal build, same open socket. No post-cut Arm was attempted in this pass. The socket-reopen change still needs hardware timing. |
| Integrated application on hardware | In a continuous 47-minute rehearsal, **43 of 43** cues ran once and **69 of 69** writes were confirmed. In a separate opening replay the last START SHOW readback preceded programme audio by **1.478–1.558 s**. | Signed rehearsal of product revision `009a402a`. The inputs and programme timeline were specific to that rehearsal. |
| Rapid lock after returning PCM | Generated 30 NDF verifies a warm lock within **300 ms** after returning PCM, with the cue gate closed until a fresh valid Arm. | Receiver regression for this release. Physical interruption, effective rearm and first OSC on this release remain to be measured. |

Run the deterministic receiver tests and the normal verification gate from the
repository root after setting up the dependencies and protocol reference.
[Development test setup](../TESTING.md).

```sh
cargo test --locked -p wing-controller-desktop ltc_aes67::tests
./scripts/verify-all.sh
```

The measured replay used private bench PCM. The in-tree receiver tests use
generated LTC and cover RTP validation and continuity, quiet/timeout
detection, opt-in recovery and rejection of a persistent seek.
[Browser control contract](../../scripts/test-desktop-ltc-rate-browser.mjs).

## Hardware acceptance

1. Use a separate rehearsal profile and an isolated cue list. Confirm live RTP
   and advancing LTC in the app before arming. Set one cue before the cut, one
   within the cut and one after a stable return, using a test action and a
   destination outside the programme.
2. Run a short RTP interruption within the recovery deadline with the source
   timeline still progressing. Repeat with recovery disabled. Run a separate
   cable disconnect and reconnect. Record link state and use the explicit Arm
   control if the original timeline is no longer eligible for automatic rearm.
3. Record arrival of the first accepted RTP, LTC lock, effective rearm and cue
   decision on one timebase. Capture the first outgoing OSC write and its
   readback. Report the intervals from RTP return to lock and rearm, and from
   the eligible cue crossing to the OSC write and readback. Record the scheduled
   delay to the cue separately from dispatch latency.
4. Decode enough captured LTC to establish that the middle cue fell inside the
   gap. Match the as-run cue IDs against the wire. Require one pre-cut action,
   no gap action, and exactly one action for the later eligible crossing once
   armed. Record any capture loss and the actual interruption lengths.
