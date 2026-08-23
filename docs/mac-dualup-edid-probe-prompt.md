# Prompt: Verify LG DualUp display identity on macOS

You are Codex running on the Mac connected to one input of an LG DualUp 28MQ780 monitor. The monitor must be in Picture-by-Picture (PBP) mode, with this Mac visible in one half and a Windows PC visible in the other half.

Your task is to determine whether macOS can read the same unique display identity that Windows reads from this physical monitor. Do not assume that a USB HID device serial, display EDID serial, and monitor enclosure serial are the same thing.

## Known Windows reference

The active LG display on Windows reports the following through the official `WmiMonitorID` EDID interface:

- Manufacturer/EISA ID: `GSM` (LG Electronics)
- Product code: `5BF5`
- Friendly name: `LG SDQHD`
- Text EDID serial: `<redacted in the repository copy; use the value from the local Windows probe>`

The monitor's unique serial is intentionally omitted from this shareable prompt. When running the probe, substitute the exact value from the private Windows result.

Equivalent values may appear on macOS in numeric or hexadecimal form. For example, the product code may appear as `0x5BF5`. Decode values before comparing them.

## Safety and scope

This is a read-only hardware investigation.

- Do not change any repository files.
- Do not change display settings, PBP layout, inputs, or KVM state.
- Do not send DDC/CI, MCCS, HID output, or VCP commands to the monitor.
- Do not install software unless the user explicitly approves it.
- Temporary probe source or binaries may be created under `/tmp` and removed afterward.
- Prefer built-in macOS tools and public CoreGraphics/IOKit APIs.
- If a permission or tooling limitation blocks one method, try the other safe read-only methods before declaring the result inconclusive.

## Investigation

1. Confirm the LG display is online and record its current pixel dimensions and mode. In PBP, a `2560 x 1440` mode is expected, but resolution alone is only supporting evidence and is not a unique identifier.

2. Collect display information with built-in tools, beginning with:

   ```sh
   system_profiler SPDisplaysDataType -json
   ioreg -lw0
   ```

   Narrow the `ioreg` output with `rg` if available, otherwise use a suitable built-in fallback. Look for relevant properties such as:

   - `IODisplayEDID`
   - `DisplayVendorID`
   - `DisplayProductID`
   - `DisplaySerialNumber`
   - `DisplayProductName`

   Do not conclude that EDID is unavailable merely because a legacy `AppleDisplay` class query returns no rows; external-display registry structure can differ across Mac hardware and macOS versions.

3. Query CoreGraphics for every online display using a small temporary Swift, Objective-C, or C probe if necessary. Record at least:

   - `CGDirectDisplayID`
   - `CGDisplayVendorNumber`
   - `CGDisplayModelNumber`
   - `CGDisplaySerialNumber`
   - current pixel width and height
   - whether the display is built-in, online, and active

4. Obtain the raw EDID for the LG display through IOKit if it is exposed. Decode and report both serial representations independently:

   - The 32-bit numeric EDID serial in base-block bytes 12–15, interpreted little-endian.
   - Any monitor descriptor whose tag is `0xFF`, containing the manufacturer-provided text serial. Trim NUL bytes, line endings, and surrounding whitespace only.

   Also decode the EDID manufacturer/EISA ID and product code. Preserve the raw EDID as hex in the investigation output, or provide a SHA-256 digest plus the relevant decoded byte ranges if the output would be unwieldy.

5. Carefully map the IOKit EDID record to the online LG CoreGraphics display. If there are duplicate, stale, virtual, AirPlay, Sidecar, or built-in display records, identify and exclude them with evidence. Do not select a record only because its serial happens to match the expected value.

6. Compare the Mac results with the private Windows reference. The most important comparison is the exact text EDID serial; `CGDisplaySerialNumber` may expose only a numeric EDID field and therefore must not be treated as equivalent to the text descriptor without decoding the raw EDID.

7. If macOS exposes no raw EDID or text serial, explain exactly which APIs and registry properties were tried and what they returned. Distinguish “the monitor did not provide a serial” from “this macOS API did not expose it.”

## Required conclusion

Return a concise report containing:

### Environment

- Mac model and macOS version
- Connection type used by the Mac, if discoverable (USB-C, DisplayPort, or HDMI)
- Confirmation that PBP was active
- LG display mode/resolution

### Identity evidence

| Field | macOS value | Windows reference | Match? | Source/API |
|---|---|---|---|---|
| Manufacturer/EISA ID |  | `GSM` |  |  |
| Product code |  | `5BF5` |  |  |
| Text EDID serial (`0xFF`) |  | `<insert private Windows value>` |  |  |
| Numeric EDID serial |  | Not yet recorded | N/A |  |
| Friendly/product name |  | `LG SDQHD` |  |  |

### Verdict

Choose exactly one verdict and justify it with the collected evidence:

- **CONFIRMED** — macOS exposes the same non-empty text EDID serial, manufacturer, and product identity as Windows.
- **PARTIALLY CONFIRMED** — manufacturer/product match and macOS exposes a potentially useful identifier, but the Windows text serial cannot be matched exactly.
- **DISPROVED FOR THIS CONNECTION** — the correctly mapped LG display exposes a different non-empty identity on macOS than Windows. Recheck decoding and display mapping before using this verdict.
- **INCONCLUSIVE** — the available macOS interfaces do not expose enough identity data to compare safely.

### Product implication

State whether `{manufacturer, product code, text EDID serial}` can safely be used as the monitor-matching condition for automatic Mac–Windows LAN discovery on this tested setup. Remember that an EDID serial is an identifier, not a secret or cryptographic proof.

Include the exact commands and any temporary probe source used so the result can be reproduced. Report observed evidence rather than relying only on documentation or assumptions.
