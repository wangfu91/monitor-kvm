# LG DualUp 28MQ780 single-picture USB switching

Investigation dated 2026-12-14. **Do not enable automatic menu navigation.**
We could transfer the keyboard and mouse to Windows without disturbing the
picture. Neither return method met both requirements of continuous video
and reliable unattended operation. This investigation leaves the shipped
profile and handoff behavior unchanged.

## Setup and symptom

The Mac mini supplied the only video signal and one USB upstream over USB-C.
The Windows PC had only USB-B connected to the LG. The monitor's downstream
ports held the keyboard and mouse receivers. Both the disconnected HDMI 1
cable and the remaining USB-C cable originally ran to the Mac.

After removing HDMI 1 and leaving Picture-by-Picture (PBP), crossing the
configured edge appeared to hand off and immediately return. The joystick's
KVM Switch shortcut was disabled. The separate **General → USB Selection →
USB-C** row still worked. Changing its upstream manually transferred the
receivers while the Mac picture remained visible.

The owner subsequently reconnected HDMI 1 to the Mac and restored PBP.
No new round trip was verified after that change. The [earlier PBP acceptance
record](hardware-validation.md) used different wiring for its CLI tests.

## What the hardware did

The active upstream, the saved mapping for an input and the video source
are three different states. A cursor preview, successful host write or
remote desktop session alone cannot establish physical ownership. We used
HID reads, USB device enumeration, Windows observations over RDP and an
external camera in OBS to distinguish them. The camera could see the LG's
own menu and video interruptions. Durations are approximate.

| Starting owner | Action | Observation |
| --- | --- | --- |
| Mac | Mac HID Set VCP `0xD5 = 3` | Windows acquired the receivers. No visible blackout or menu. The USB-C input remained mapped to USB-C. |
| Windows | Windows Switch USB, then separate direct HID tests of `0x55 = 1`, `0x55 = 3` and `0xD5 = 3` | No return. Get `0x55` still reported 0 after about three seconds and the receivers remained absent on the Mac. |
| Windows | Mac video DDC tests of `0x55 = 3` and `0xD5 = 3` | No return over the independent video control path either. |
| Windows | Reselect the current USB-C video input via Mac DDC, source `0x50`, `0xF4 = 0xD2` twice about 320 ms apart | The original mapping took effect and the receivers returned. The screen went black for about one second. No menu appeared. This was a recovery experiment, not a minimum write count. |
| Windows | Temporarily map the USB-C input to USB-B, then restore USB-C via the on-screen display (OSD) | Receivers returned with no observed blackout. The menu was visible and the procedure depended on focus. |

The last single-picture check found LG Monitor Controls, USB Receiver and
Microsoft 2.4 GHz Transceiver on the Mac. The USB-C row was restored to
USB-C. For manual recovery, use the physical joystick to inspect that row
and restore the intended upstream. If focus is uncertain, exit the menu
before making changes.

The failure of the same control outside the edge gesture localizes the
problem to hardware switching in this configuration. It does not prove
that the original edge gesture physically switched twice or identify the
first failed firmware check.

## Why menu automation was dropped

In this test, ordinary Set VCP `0xF0` with high byte `0x04` delivered
remote-key events. The low bytes below describe observations on this unit.
They are unsafe to replay as an unattended macro.

| Low byte | Observed effect |
| --- | --- |
| `06` | Volume overlay |
| `0B` | Input List, initially mistaken for the full settings menu |
| `43` | Settings |
| `44` | Enter the highlighted item or confirm a choice |
| `40` / `41` | Up / down |
| `5B` | Exit |

With General remembered, exit and reopen settings, enter the list, move
down from Language and enter USB Selection. The active USB-C row was
already highlighted. Another press opened its choices. We exited without
committing a change in this navigation check.

Moving down once from General wrapped to Quick Settings. After exit and
reopen, Quick Settings was still selected. Moving up restored General.
Consequently, repeated Down presses cannot establish a known starting
point. A lost key or different starting category could change an unrelated
setting. Repeating a failed sequence could compound that error.

Across 72 VCP codes sampled at seven stages from closed through the USB-C
choice and back to closed, only `0x10`, `0xAF` and `0xC1` varied.
None established a reliable focus indicator. In particular, `0xAF` continued
changing after exit. In a separate mapping test, changing and restoring
the HDMI 1 row left 39 comparable readings unchanged, including `0x50`.
This does not rule out an untested status command.

Accepting a visible menu solves only the cosmetic issue. We stopped this
route because the app cannot verify the highlighted item before pressing
Confirm. No camera, key sequence, video reselect fallback or network input
forwarding was added to the product.

## Control and firmware evidence

The following are offline interpretations of a reference image. Internal
addresses, event numbers and VCP codes have separate meanings. No firmware
was flashed or patched. We did not write unknown commands to probe them.

### Device and reference material

- LG Monitor Controls HID `043e:9a39`, usage page `ff00`, usage 1.
  Private source `0x50` replies began with `82 03 30` for C9 and ASCII
  `28MQ780` for CA. These are consistent with the reference package.
  We did not hash the installed firmware.
- [LG update package](https://lmu.lge.com/ExternalService/onscreencontrol/fw/28MQ780/MODEL_28MQ780_SV3.03_PV0.12.16_NV4.18_20221219.zip),
  MStar scaler V3.3.0. Raw DEFLATE at scaler offset `0x34880` produced
  3,359,040 bytes. Main image SHA-256
  `bcc940d00253c9ea95740a0081713243add94b9c148cc6f4dfeb2b09cc3d2313`.
  Addresses below use base `0x203800`, little-endian table pointers and
  variable-length AEON instructions. See also
  [lg_display_manager](https://github.com/shinyquagsire23/lg_display_manager).
- NXP LPC11U68 HID V418 rev7640, 57,344 bytes, Thumb base `0x8000`,
  SHA-256 `6662e3ff569c057d36470bb9303194186bff73a601784f6271cb4b066275de0c`.

Representative checksum-verified DDC replies inside HID reports from the
Mac with single-picture USB-C video, ordinary source `0x51`:

```text
55  6e880200550100010001e0
60  6e88020060000012000fc9
A1  6e880200a100ffff00091c
D7  6e880200d70100ff00019c
EB  6e880200eb00000100005e
```

### Four identified paths to the upstream selector

Get `0x55` reads board selector `0x32` via `29F047 → 2DFDA6`.
Value 0 means USB-B and 1 means USB-C. The corresponding output routine
`2DFCF2` passes the requested value to `2A3357`. Three calls and one
tail jump reached it in the reference image.

| Site | Interpretation |
| --- | --- |
| `29E826` | Standard Set `0x55` accepts 0 or 1 after the checks below. |
| `2EE0E6` | The `0xD5 = 3` event loads a fixed zero at `2EE0E4`. Sending it again selects USB-B again. |
| `2ABEF6` | `2ABEB4` writes the input mapping before checking whether to apply it to the active input. |
| `2AF5D6` | `2AF578` processes an input record, then reads the saved mapping through `2ABB56` and applies it without rewriting it. |

The table entry at `42C608` routes selector `0x32` through `2A429D`
to logical line 6 and board index 38, mask `0x20`. The read path agrees.
Of 127 candidate calls or tail jumps to `2A3357`, only `2DFCFA` had a
recognized immediate selector of `0x32` in the preceding 20 bytes.
This heuristic cannot exclude computed arguments or dynamic callbacks.

### Why a readable 0x55 does not guarantee a working write

Get and Set use separate tables at `3A3D88` and `3A399C`. The Set
handler can exit at `29E721` before reaching the selector.

| Check | Evidence |
| --- | --- |
| `295745` | Configuration byte `AC44`, bit 6 |
| `2E08C3` | Layout field at settings offset `02CD` |
| `2E12F2(0)` and `2E12F2(1)` | Slot status via `285BD6`. These are more complex than cable presence. |
| `2E24C2` | Global byte `7B14`. Get EB reads `02C5`, so EB cannot establish this check's result. |

A transient write of 8 to `02CD` at `2E1B8D` surrounds a call to
`2A18A6` and clears at `2E1BA1`. No independent USB action or supported
way to hold that state was identified. Get D7 returned 1, corresponding
to a **different** field, `02CE = 0`. That explains the disabled shortcut
in the reference menu logic. It does not identify which Set check failed.

### Mapping, menu events and video initialization

The menu reads and writes a byte at settings offset `033E` plus an input
index resolved by `2AE442`. The menu row number is insufficient to derive
the index. The shortcut at `2B912A` queues internal event `C2` and handler
`2EDCFD` flips the saved mapping. Ordinary and private Set `C2` both
resolve to default handlers. The flash commit policy and write endurance
were not established.

The NXP interrupt path `C92C → CFAC → D028` dispatches six report
operations. Operations 3 and 4 carry DDC transactions. The HID envelope's
third byte `55` is independent of the VCP code. No normal report handler
examined exposed the scaler's internal event queue.

Tracing 251 ordinary Set entries, 237 private entries and 196 internal
events included a second pass over indirect jump tables. Private opcode
`45` places 45 in the payload of event `60`. It does not send event `45`.
No reviewed external sender directly queued `C2`. Static reachability
includes untaken branches and may miss computed dispatch.

Private `F4` reaches `2AC9D2 → 2AFBF0` via event `60`. All three
mapping applications there follow `2AFA2B` input processing. The other
identified callers of `2AF578` also involve slot, mode or initialization
work. No independent reapply command was established. The observed
blackout cannot be attributed to a single instruction.

The OSD Hide string belongs to a four-way policy read by `295203`
from the upper bits of `AC3D`. Some paths disable a graphics window,
but menu processing can enable it again. No persistent, independently
controllable menu suppression was verified.

### Official software and remaining evidence gap

Static inspection of [OnScreen Control 7.30](https://gscs-b2c.lge.com/open/downloadFile?fileId=NFI5c4lx2JbkkYTBd4M1g)
found standard Set VCP construction. [LG Switch 7.90 for Mac](https://gscs-b2c.lge.com/open/downloadFile?fileId=rt4Uduu3HDA6fh5ME5VAng)
constructs a KVM request for `0x55` with argument 3. The final wire value
was not captured. Both that build and Windows 7.85 check bit 13 of A1
for KVM support. The observed `0x0009` lacks that bit. This software
capability check is distinct from the scaler's Set checks.

[Mondeck's profile for another LG model](https://github.com/DemenkovK/mondeck/blob/73f80b6/crates/core/src/builtin_profiles.toml)
uses `0x55 = 3`, already unsuccessful here. A useful reason to reopen
this investigation would be a same-model single-picture trace showing
USB-B to USB-C with continuous video, a documented independent selector,
or a reliable menu focus readback. Require repeated physical round trips
and a restored mapping before changing the supported profile.
