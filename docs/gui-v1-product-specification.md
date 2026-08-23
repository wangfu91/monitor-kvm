# monitor-kvm GUI v1 product specification

- **Status:** Approved for v1 implementation
- **Date:** 2026-08-22
- **Product:** `monitor-kvm`
- **Target release:** First GUI/background-agent release after CLI v0.1
- **Target platforms:** macOS and Windows
- **UI framework:** GPUI

## 1. Product summary

The v1 GUI turns two computers connected to one LG DualUp 28MQ780 in vertical Picture-by-Picture (PBP) mode into a workspace that feels closer to one continuous desktop.

An agent runs on both the Mac and Windows PC. After one-time OS permission and layout setup, the agents automatically find each other on a trusted private LAN by confirming that both computers see the same physical monitor. The user can then:

1. Hold a chosen modifier and push the pointer against the shared PBP boundary.
2. See a preview at the corresponding position on the other half.
3. Release the modifier to move the monitor's USB KVM and continue from that boundary.
4. Use a global keyboard shortcut when an immediate KVM toggle is more convenient.

The app switches only the monitor's independent USB upstream. It does not change PBP mode or either video input.

## 2. Product decision summary

The following decisions are part of this draft:

| Area | v1 decision |
|---|---|
| Platforms | macOS and Windows only |
| Monitor | LG DualUp 28MQ780 only, using the audited built-in profile |
| Display mode | Vertically stacked PBP: one computer on top and one on bottom |
| Physical wiring | Mac video and USB through USB-C; Windows video through DisplayPort and USB through USB-B |
| Layout | The user chooses which computer is shown on top and which is shown on bottom |
| Background operation | One agent runs on each computer; closing the window leaves the agent running |
| Pairing | Account-free, code-free, automatic LAN discovery |
| Network assumption | Trusted private LAN only |
| Same-monitor identity | Normalized EDID manufacturer plus the same non-empty text EDID serial |
| Product IDs | `0x5BF5` and `0x5BF6` are validated DualUp connection variants; equality is not required |
| Edge safety | Selected modifier, outward edge push, destination preview, release to commit |
| Pointer continuity | Preserve normalized horizontal position and emerge just inside the corresponding destination boundary |
| Shortcut safety | Arm on shortcut press and switch as soon as the full chord is released |
| KVM write safety | Fresh read, no-op detection, at most one write, no retry |
| Pairing fallback | No PIN, IP-address entry, account, or manual peer selection in v1 |
| Linux | Deferred, including Wayland-specific behavior |

## 3. Problem and intended outcome

The DualUp can show two computers at once, but its integrated USB KVM still makes the keyboard and mouse belong to only one computer at a time. Switching through the monitor controls or a command interrupts the mental model of one vertically continuous workspace.

The desired outcome is that moving between the two PBP halves feels intentional, predictable, and spatially continuous while preserving the CLI's conservative hardware safety model.

The product should feel:

- **Spatial:** top and bottom in the app match the physical PBP arrangement.
- **Intentional:** merely touching an edge never moves the KVM.
- **Continuous:** the pointer appears at the corresponding boundary instead of an unrelated previous position.
- **Quiet:** the app normally lives in the menu bar or system tray.
- **Recoverable:** uncertain hardware outcomes never cause automatic repeated writes.
- **Local:** no account, cloud relay, or internet service is needed.

## 4. Target user and jobs

### Primary user

A single person who uses one Mac and one Windows PC on the same LG DualUp, with a shared keyboard and pointing device connected to the monitor's USB hub.

### Jobs to be done

- Move control from the upper computer to the lower computer without reaching for the monitor controls.
- Move control back while keeping the pointer's horizontal position understandable.
- Toggle the KVM from the keyboard when pointer crossing is inconvenient.
- Change the app's top/bottom arrangement after changing the monitor's PBP layout.
- See immediately whether the other agent, display, permissions, and KVM control path are ready.
- Pause or quit automatic behavior without uninstalling the app.

## 5. Goals

1. Provide reliable modifier-assisted pointer handoff in both directions.
2. Reposition the destination cursor at the corresponding PBP boundary.
3. Provide a configurable global KVM shortcut.
4. Automatically discover and connect exactly one matching Mac–Windows pair on the local LAN.
5. Require no code entry, account, IP address, or recurring connection setup.
6. Let the user swap the top/bottom computer assignment at any time.
7. Preserve all current guarded KVM switching guarantees.
8. Work correctly when either computer has additional displays or uses display scaling.
9. Run unobtrusively in the background and start automatically after setup.

## 6. Non-goals

The following are explicitly outside v1:

- Linux or Wayland support.
- Left/right PBP layouts or more than two computers.
- Monitors other than the LG DualUp 28MQ780.
- Automatically changing PBP mode or video inputs.
- Automatically determining which source occupies the top or bottom half.
- Reversed or arbitrary Mac/Windows USB wiring.
- Modifier-free edge crossing.
- Drag-and-drop between computers.
- Shared clipboard, files, audio, or application windows.
- Forwarding keyboard, mouse, trackpad gestures, or clicks over the network.
- Continuous remote input while the physical KVM is switching.
- Cloud discovery, remote access, accounts, or internet traversal.
- Manual PIN pairing, IP-address entry, or recovery pairing.
- Guaranteed zero-latency switching.
- Arbitrary DDC/CI, MCCS, HID, or VCP writes.

## 7. Supported topology and terminology

### Required topology

| Computer | Video connection | Monitor USB upstream | Audited VCP target |
|---|---|---|---|
| Mac | USB-C | USB-C | `usb-c`, VCP `0x55=1` |
| Windows PC | DisplayPort | USB-B | `usb-b`, VCP `0x55=0` |

The PBP layout may place either computer on top. Picture position does not change the USB mapping.

### Terms

- **Local computer:** the computer whose app instance is currently handling an interaction.
- **Peer:** the other paired computer.
- **Control owner:** the computer currently receiving the monitor-connected keyboard and pointing device.
- **Shared edge:** the lower edge of the top PBP source and the upper edge of the bottom PBP source.
- **Handoff:** the coordinated cursor placement and USB KVM switch from one computer to the other.
- **Monitor fingerprint:** a privacy-preserving hash derived from normalized EDID manufacturer and text serial.
- **Ready:** monitor, peer, permissions, layout, secure session, and KVM control checks are all healthy.

## 8. Core user experience

### 8.1 First launch

The app opens a compact setup window. It does not require an account or ask for a pairing code.

#### Step 1: Prepare the display

The app asks the user to:

- Enable vertical PBP on the DualUp.
- Keep both Mac and Windows pictures visible.
- Confirm the supported Mac USB-C and Windows DisplayPort plus USB-B wiring.

The agent reads the attached display identity and native mode. A `2560 × 1440` native half-panel format is corroborating evidence of PBP, not proof by itself.

#### Step 2: Grant permissions

The app explains each permission immediately before the operating system prompt:

- macOS local-network access for Bonjour discovery.
- macOS Accessibility/Input Monitoring access required by the final event-monitoring implementation for global pointer and modifier observation and cursor placement.
- Windows private-network firewall access for local discovery and peer communication.

The Windows app must not request administrator privileges. The app remains usable for diagnostics if permissions are denied, but seamless crossing stays disabled until the required permissions are available.

#### Step 3: Find the peer automatically

Both agents advertise and browse for the app's local service. The setup UI shows `Searching for the other computer…` until exactly one compatible Mac–Windows pair reports the same monitor fingerprint.

No peer is trusted by computer name, IP address, friendly display name, or product code alone.

#### Step 4: Arrange the two pictures

The window shows two computer cards in a vertical stack. Each card includes:

- Computer name.
- Operating system.
- Connection status.
- Fixed USB destination for the supported topology.
- Top or bottom picture position.

The user can drag the cards or choose **Swap top and bottom**. The picture arrangement is shared with the peer and persisted on both computers.

#### Step 5: Confirm controls

The app presents:

- Handoff modifier, defaulting to `Control`/`Ctrl`.
- Global shortcut, defaulting to `Control–Option–K` on macOS and `Ctrl–Alt–K` on Windows. These represent the same physical modifier positions on a conventional shared keyboard.
- **Launch at login**, enabled by default with a visible toggle.
- A short interactive explanation of push, preview, release, and cancel.

Setup finishes only when both agents are ready. The app then minimizes to the menu bar or system tray.

### 8.2 Main window

The main window prioritizes current readiness rather than configuration density.

#### Primary status

- `Ready — Mac mini ↕ Windows PC`
- `Searching for the other computer`
- `Permission needed`
- `Peer offline`
- `Display arrangement needs attention`
- `Automatic switching paused`
- `Switch outcome uncertain`

#### Layout card

The two computer cards visually mirror the physical top/bottom arrangement. A single **Swap top and bottom** control changes the assignment. The app does not infer this assignment from `0x5BF5` or `0x5BF6` until future hardware testing proves what those variants mean.

#### Immediate actions

- **Switch to other computer**
- **Pause edge switching** / **Resume edge switching**
- **Open settings**
- **Copy diagnostics**

The switch action is enabled only when the peer is online and ready. The existing CLI and monitor joystick remain recovery paths outside the GUI's guarded flow.

### 8.3 Menu bar and system tray

Closing the main window keeps the agent running. The menu bar or tray menu contains:

- Current paired-computer and readiness status.
- **Switch to other computer**.
- **Pause edge switching**.
- **Open monitor-kvm**.
- **Quit monitor-kvm**.

The icon must communicate ready, paused, and attention states without relying on color alone. Quitting unregisters input observation and the global shortcut, stops network advertising, and closes the peer session.

## 9. Pointer handoff interaction

### 9.1 Eligibility

An edge handoff may arm only when all of the following are true:

- Seamless crossing is enabled and not paused.
- The pointer is on the detected LG PBP display, not another attached display.
- The pointer is at that computer's configured shared edge.
- The peer is online, authenticated, and ready.
- Both agents report the same monitor fingerprint.
- Both agents have a valid top/bottom arrangement with no duplicate position.
- The peer has acknowledged that it can place the destination cursor.
- No handoff or cooldown is already active.

### 9.2 Gesture

1. The user holds the configured modifier.
2. The user moves the pointer to the shared edge.
3. The user continues pushing outward against that edge.
4. After the intent threshold is met, the source edge highlights and a click-through pointer preview appears on the destination half.
5. Releasing the modifier commits the handoff.

The initial internal defaults are:

- Shared-edge hit area: the outermost 1 logical pixel.
- Corner guard: first and last 24 logical pixels do not trigger.
- Outward-motion threshold: 8 logical pixels of cumulative attempted movement while pinned at the edge.
- Intent window: 300 milliseconds.
- Destination inset: 8 logical pixels inside the destination shared edge.
- Post-handoff cooldown: 750 milliseconds.

These values are implementation tunables, not user settings in v1. Hardware usability testing may adjust them without changing the product contract.

### 9.3 Preview

The preview is a lightweight, always-on-top, click-through overlay that never activates or steals keyboard focus.

- The source shows a restrained highlight at the armed boundary.
- The destination shows a ghost pointer at the mapped horizontal position.
- The destination may show a short label such as `Release Ctrl to switch to Windows`.
- The preview follows meaningful horizontal changes while the gesture remains armed.
- Reduced-motion preferences remove nonessential animation.

The preview must disappear immediately when the gesture is cancelled, committed, times out, or loses readiness.

### 9.4 Pointer mapping

For vertical PBP, horizontal position is normalized across the source LG display's usable width:

`normalized_x = (pointer_x - display_left) / display_width`

The destination maps `normalized_x` to its own LG display's logical coordinate space and clamps it outside the corner-guard region. This mapping must use logical desktop coordinates so different scaling factors and backing-pixel resolutions do not break continuity.

- Top to bottom: emerge just below the destination's upper edge.
- Bottom to top: emerge just above the destination's lower edge.
- The destination is always the identified LG display, even when another display is primary.

### 9.5 Commit order

1. Modifier release ends the input chord before USB moves, avoiding a stuck modifier on either operating system.
2. The source confirms that the peer's readiness acknowledgement is recent.
3. The source sends the final normalized position and intended direction.
4. The destination places its cursor at the mapped boundary and acknowledges preparation.
5. The source performs the guarded KVM operation: fresh read, no-op check, and at most one Set request.
6. Both agents enter cooldown and clear the overlay.

The app never forwards live mouse input over the network. Cursor placement is a single handoff action.

### 9.6 Cancellation

The user can cancel before release by:

- Moving more than 24 logical pixels away from the shared edge while continuing to hold the modifier.
- Pressing `Escape`.
- Losing the peer connection or any readiness condition.
- Pausing edge switching from the tray on the peer through a previously synchronized state.

After cancellation, releasing the modifier does nothing and no KVM write is sent.

## 10. Global shortcut

The shortcut is available while the agent runs, regardless of whether its main window is open.

### Behavior

1. The operating system recognizes the configured global chord.
2. The app validates peer and monitor readiness.
3. The shortcut arms on key-down.
4. The KVM switch begins as soon as the entire chord is released.

Waiting for release is a deliberate safety choice. Switching on initial key-down can move the physical keyboard before key-up events arrive, leaving modifiers logically held on the source or leaking releases to the destination. The release-based action should still feel immediate while avoiding that cross-computer state hazard.

The shortcut toggles the USB KVM but does not reposition the cursor. Without a spatial crossing gesture, the destination retains its previous cursor position.

### Rules

- Auto-repeat must not cause additional switches.
- One physical chord produces at most one KVM operation.
- A 750-millisecond cooldown prevents bounce.
- Shortcut conflicts are detected during setup and settings changes.
- The shortcut is configured locally on each operating system because system conflicts may differ.
- If the peer is offline or unready, the app does not write and shows a short nonblocking explanation.

## 11. Automatic peer discovery and trust

### 11.1 Monitor identity

The same physical DualUp was validated to expose:

- The same normalized EDID manufacturer (`GSM`) on macOS and Windows.
- The same non-empty text EDID serial on both operating systems.
- Different product codes: `0x5BF6` on the tested macOS USB-C connection and `0x5BF5` on the tested Windows DisplayPort connection.
- The same friendly name (`LG SDQHD`).

The complete `{manufacturer, product code, serial}` tuple must therefore not be used for equality.

The v1 matching rule is:

1. Both displays have the normalized manufacturer `GSM`.
2. Both expose the same non-empty, normalized text EDID serial descriptor.
3. Each product code belongs to the profile's narrowly validated DualUp variant set, initially `{0x5BF5, 0x5BF6}`.
4. Friendly name and native PBP geometry are supporting diagnostics, not identity secrets.

Normalization trims only EDID NUL bytes and ASCII surrounding whitespace and normalizes the EISA manufacturer to uppercase. It must not perform fuzzy serial matching.

The discoverable fingerprint is derived with a domain-separated hash over the normalized manufacturer and serial. The raw serial is not advertised, displayed by default, or included in shareable diagnostics.

### 11.2 Discovery rules

- Use DNS Service Discovery/mDNS on the local link.
- Advertise protocol version, platform, app instance, supported profile, and monitor-fingerprint hash.
- Do not advertise a control port on public network interfaces when the platform exposes network-profile information.
- Do not use cloud relays, broadcast beyond the local link, or connect to arbitrary user-entered addresses.
- Accept only an opposite-platform peer with the same protocol version, supported profile, and fingerprint.
- Automatically connect only when exactly one compatible peer exists.

If zero or more than one compatible peers are found, automatic pairing remains blocked. v1 shows the reason but offers no PIN or address-entry fallback.

### 11.3 First trust and reconnection

The agents create persistent cryptographic identities locally. The first unambiguous same-monitor connection establishes an encrypted session and pins the peer's public key without a code prompt.

This is trust on first use, not proof against a malicious first-contact peer. It is accepted in v1 because the product is explicitly scoped to a trusted private LAN.

On later connections:

- The stored peer key must match.
- A changed key blocks reconnection and never silently replaces the saved key.
- The user may choose **Reset paired computer** in settings, confirm the destructive reset, and let automatic discovery start again.
- Resetting trust does not add a manual pairing path.

Peer private keys and trust records must use platform-protected storage where available. They must not be written to logs or shareable diagnostics.

### 11.4 Connection health

- The tray and main window show live peer readiness.
- The app should detect a lost peer within 5 seconds under normal local-network conditions.
- Sleep, wake, network changes, and app restarts trigger discovery and authenticated reconnection.
- No KVM write begins from an edge gesture or GUI shortcut when the destination has not recently acknowledged readiness.

## 12. KVM safety contract

The GUI and background agent must reuse the current audited monitor profile and core switching behavior rather than introducing a parallel write path.

Every KVM-changing action follows these rules:

1. Open exactly one profile-matching device.
2. Read VCP `0x55` immediately before the requested change.
3. Reject unrecognized values or an unexpected maximum.
4. Send no write if the target is already selected.
5. Otherwise send exactly one audited Set request: `0` for USB-B or `1` for USB-C.
6. Never retry a Set request automatically.
7. Never write after a failed read.
8. Treat the validated macOS `kIOReturnNotResponding` reply-request race after the Set submit as an expected control-interface disconnect.
9. Treat any other mid-request failure as indeterminate.

When the outcome is indeterminate, the app clears all pending handoff state and shows:

> Switch outcome is uncertain. Use the monitor joystick or open monitor-kvm on the other computer. No retry was sent.

## 13. Readiness and failure states

| State | User-facing behavior | Automatic KVM writes |
|---|---|---|
| Ready | Normal icon; edge, shortcut, and switch action available | Allowed through guarded path |
| Edge switching paused | Paused icon; shortcut and explicit switch remain available | Edge only is blocked |
| Peer offline | Attention state; explain that the other agent is unavailable | Blocked |
| Searching | Progress state; no manual address field | Blocked |
| Multiple matching peers | Explain that automatic pairing is ambiguous | Blocked |
| Monitor mismatch | Explain that the two agents do not report the same DualUp | Blocked |
| Missing EDID serial | Explain that automatic same-monitor verification is unavailable | Blocked |
| Unsupported display mode | Ask the user to enable vertical PBP | Blocked |
| Permission denied | Link to the relevant OS settings | Blocked for affected feature |
| Hotkey conflict | Keep previous valid shortcut or disable the shortcut with explanation | Edge remains available |
| Saved peer key changed | Require reset before reconnecting | Blocked |
| KVM read failure | Show diagnostic error; send no write | Blocked |
| KVM Set outcome indeterminate | Show persistent recovery guidance; do not retry | Blocked until readiness is re-established |

Errors remain visible in the tray status and main window until resolved. Transient successful handoffs should not produce notification-center noise.

## 14. Settings

### Layout

- Top computer.
- Bottom computer.
- Swap top and bottom.
- Detected LG display on each computer.

### Controls

- Enable seamless edge crossing.
- Handoff modifier.
- Platform-local global shortcut.
- Pause/resume edge switching.

### Startup

- Launch at login.
- Keep running when the main window closes; this is always on while the agent is launched.

### Connection

- Peer name and operating system.
- Ready/offline/attention state.
- Last successful contact.
- Masked monitor identity for troubleshooting.
- Reset paired computer.

### Diagnostics

- Local monitor-control health.
- Peer-discovery health.
- Permission status.
- Display and layout status.
- Copy privacy-filtered diagnostics.

Advanced trigger thresholds and arbitrary hardware identifiers are not exposed as v1 settings.

## 15. Accessibility and platform behavior

- All setup, settings, and tray actions must be keyboard operable.
- Controls need accessible names, focus indicators, and semantic state descriptions.
- Ready, paused, warning, and error states must not rely on color alone.
- Overlays must respect reduced-motion and increased-contrast preferences where the platform exposes them.
- The destination preview must not steal focus or intercept clicks.
- Permission instructions must name the exact operating-system settings page and provide a direct open-settings action where supported.
- Screen-reader users must be able to arrange top/bottom using explicit controls rather than drag alone.

## 16. Privacy and security

### Explicit v1 threat model

The product is intended for a trusted private home or office LAN. It does not claim secure silent first-time pairing on hostile shared networks.

### Requirements

- No account, cloud backend, analytics, or internet dependency.
- Encrypt peer traffic.
- Pin the automatically discovered peer key after first contact.
- Reject changed peer keys until the user resets trust.
- Use authenticated messages with replay protection.
- Never treat the EDID serial as a password or cryptographic secret.
- Advertise a derived monitor fingerprint, not the raw serial.
- Mask personal hostnames and hardware identifiers in shareable diagnostics where they are not needed.
- Never expose a network operation for arbitrary VCP codes or values.
- A peer may request only defined handoff coordination actions; the local agent validates readiness, direction, and the audited KVM target before any hardware write.
- Bind discovery and control to local interfaces and private-network firewall scope where supported.

## 17. Functional requirements

| ID | Requirement |
|---|---|
| FR-01 | A GPUI desktop app and background agent run on macOS and Windows. |
| FR-02 | Closing the main window leaves the background agent active; Quit stops all background behavior. |
| FR-03 | Each agent identifies the connected LG PBP display and obtains manufacturer, product code, text EDID serial, native mode, and logical bounds. |
| FR-04 | Agents automatically discover a compatible opposite-platform peer on the same local link. |
| FR-05 | Agents auto-connect only when exactly one peer reports the same valid monitor fingerprint. |
| FR-06 | The first connection pins a peer key; later key changes block silently replacing trust. |
| FR-07 | The user can arrange the paired computers as top and bottom and swap them later. |
| FR-08 | Edge arming requires the configured modifier and outward motion at the configured shared edge. |
| FR-09 | An armed handoff shows a destination pointer preview and commits only on modifier release. |
| FR-10 | Cancellation clears overlays and sends no KVM write. |
| FR-11 | Committed handoff preserves normalized horizontal pointer position and emerges inside the corresponding destination edge. |
| FR-12 | A configurable global shortcut toggles the KVM after its full chord is released. |
| FR-13 | Every GUI, edge, tray, and shortcut switch uses the existing guarded read-before-write core. |
| FR-14 | Peer-offline, permission, identity, mode, ambiguity, and indeterminate-outcome states block automatic switching. |
| FR-15 | Edge detection and destination placement are limited to the identified LG display in multi-display environments. |
| FR-16 | The app reconnects after sleep, wake, network changes, and agent restart without repeating normal setup. |
| FR-17 | Shareable diagnostics omit raw EDID serials, peer keys, backend paths, and unnecessary personal identifiers. |
| FR-18 | The user can pause edge switching while retaining the shortcut and explicit switch action. |

## 18. Non-functional targets

These targets should be validated during implementation and hardware testing:

- Idle CPU usage below 1% average per agent on the verified systems.
- No blocking work in global input callbacks or the GPUI render loop.
- Preview update visible within 100 milliseconds at the 95th percentile on a healthy private LAN.
- Guarded KVM operation begins within 100 milliseconds of modifier or shortcut chord release, excluding the monitor's own switching time.
- Peer loss reflected in the UI within 5 seconds.
- No more than one KVM Set request for one accepted user action.
- No automatic retry, even after timeout or disconnect.
- No pointer oscillation or reverse retrigger during the 750-millisecond cooldown.
- Background memory usage target below 150 MB per agent, to be tightened after the first GPUI prototype.

## 19. Acceptance criteria

### Setup and pairing

1. With one Mac and one Windows PC on the same private LAN and the same DualUp, both agents connect without code or address entry after OS approvals.
2. The tested `GSM/0x5BF6` Mac and `GSM/0x5BF5` Windows identities match because their non-empty text serial is equal.
3. Two peers with different serials never auto-pair even when model and friendly name match.
4. More than one matching peer produces an ambiguity state and no fallback selector.
5. A changed saved peer key blocks reconnection until the user resets the relationship.
6. A missing or blank text serial blocks automatic pairing.

### Layout

1. The user can configure Mac-top/Windows-bottom.
2. The user can configure Windows-top/Mac-bottom.
3. Changing picture position does not change Mac=`usb-c` and Windows=`usb-b` target mapping.
4. The updated layout is reflected on both agents.

### Pointer handoff

1. Touching the shared edge without the modifier never arms or switches.
2. Holding the modifier without outward edge motion never previews or switches.
3. A valid outward push shows the preview on the other LG half at the corresponding horizontal position.
4. Moving away or pressing Escape cancels with no write.
5. Releasing the modifier after a valid preview performs one guarded switch.
6. Top-to-bottom placement enters near the destination's top edge.
7. Bottom-to-top placement enters near the destination's bottom edge.
8. Destination horizontal position is within 2% of the source normalized position, excluding corner clamping.
9. The gesture works when the two operating systems use different scaling settings.
10. Additional attached displays neither trigger the handoff nor receive the destination cursor.
11. Cooldown prevents an immediate reverse handoff.

### Shortcut and explicit switching

1. One shortcut chord produces at most one switch.
2. Holding the chord does not repeat.
3. The switch begins only after the chord is fully released.
4. A shortcut conflict is reported without replacing a working previous shortcut.
5. An offline or unready peer causes no write.
6. The shortcut leaves the destination cursor at its previous location.

### Hardware safety

1. A failed read causes zero writes.
2. An already-selected target causes zero writes.
3. A requested change causes at most one Set request.
4. An indeterminate Set outcome causes zero retries and displays recovery guidance.
5. The validated macOS post-submit control-interface disconnect is reported as expected rather than retried.
6. No GUI or peer message can request a VCP code or value outside the audited profile.

### Lifecycle and recovery

1. Closing the window leaves discovery, edge observation, and shortcut registration active.
2. Quitting removes hooks, shortcuts, overlays, advertisements, and sessions.
3. Launch-at-login restores ready operation without reopening onboarding.
4. Sleep and wake restore discovery and readiness without replacing peer trust.
5. Denied permissions produce actionable instructions and no repeated OS prompts in a loop.

## 20. Release validation matrix

Before release, hardware testing must cover:

- Mac on top and Windows on bottom.
- Windows on top and Mac on bottom.
- KVM initially assigned to each computer.
- Different scaling settings on the two PBP halves.
- At least one additional physical display on the Mac and on Windows where available.
- Wired and Wi-Fi private LAN paths where available.
- Peer app quit, crash, sleep, wake, and network interruption during idle, preview, and commit preparation.
- macOS local-network and input/accessibility permission denial and recovery.
- Windows private-network firewall denial and recovery.
- Global shortcut conflict and held-key behavior.
- At least 200 alternating hardware handoffs with write counts recorded.
- Set timeout and indeterminate-outcome fault injection proving there is no retry.
- Multiple matching service advertisements and mismatched monitor fingerprints.
- App upgrade preserving layout and peer trust.

An early feasibility spike must validate GPUI windowing on both platforms, menu bar/system tray integration, no-activate transparent overlays, platform input observation, cursor placement, launch-at-login, and clean background shutdown before the full UI is built.

## 21. Diagnostics and observability

The app keeps bounded local diagnostic events for troubleshooting, including:

- Agent lifecycle and version.
- Permission and readiness transitions.
- Discovery counts and protocol compatibility.
- Peer connection and key-match result without logging keys.
- Monitor identity match result without logging the raw serial.
- Handoff state transitions and normalized coordinates.
- KVM read, no-op, one-write, expected-disconnect, and indeterminate outcomes.
- Hook/event-tap health and re-registration.

No analytics or diagnostics leave the machine automatically. **Copy diagnostics** produces a privacy-filtered Markdown or JSON report suitable for an issue.

## 22. Risks and mitigations

| Risk | Mitigation |
|---|---|
| The EDID serial is spoofable | Trusted-private-LAN scope, encrypted session, TOFU peer-key pinning, key-change block |
| Duplicate or missing EDID serial | Require a non-empty exact match and exactly one peer; otherwise block |
| Product code differs by connection | Use product codes as a narrow compatibility set, not the cross-platform equality key |
| Product codes may encode input or PBP position | Do not infer layout until controlled swap testing establishes meaning |
| Accidental edge activation | Modifier, outward-motion threshold, destination preview, release-to-commit, cancellation, corner guard |
| Modifier or shortcut keys stick across KVM switch | Commit only after the controlling chord is fully released |
| Peer disappears during handoff | Require recent readiness and destination preparation before hardware write |
| Monitor Set outcome is uncertain | Never retry; show recovery guidance and re-establish readiness |
| Global input callback affects responsiveness | Keep callback work minimal and move processing to a dedicated worker |
| GPUI platform integrations differ | Isolate native integrations behind platform adapters and complete an early feasibility spike |
| Scaling or extra displays break mapping | Identify the LG display explicitly and map normalized logical coordinates |
| Background app feels hidden | Persistent tray/menu status, clear launch-at-login setting, actionable attention state |

## 23. Approved implementation decisions

The following choices were approved on 2026-08-22:

1. **Fixed wiring:** v1 supports Mac over USB-C and Windows over DisplayPort plus USB-B; only top/bottom picture placement is configurable.
2. **Shortcut timing:** the shortcut switches on full chord release, not initial key-down, to avoid stuck cross-computer modifiers.
3. **Defaults:** `Control`/`Ctrl` for edge handoff and `Control–Option–K`/`Ctrl–Alt–K` for the global shortcut.
4. **Startup:** Launch at login is visibly enabled by default when setup completes.
5. **Strict readiness:** automatic and GUI switching are blocked when the peer is offline, even though the underlying CLI may still be able to change the monitor.
6. **No pairing fallback:** discovery ambiguity or unavailable EDID identity remains a blocking state in v1.

## 24. Implementation boundary

This specification was approved for implementation on 2026-08-22. Engineering follows this sequence:

1. A platform-feasibility spike.
2. A shared agent/domain architecture and authenticated local protocol design.
3. Display-identity and coordinate adapters.
4. Background lifecycle, permissions, and tray/menu shell.
5. Pairing and readiness.
6. Global shortcut.
7. Edge gesture, preview overlay, cursor placement, and coordinated commit.
8. GPUI setup, status, layout, settings, and diagnostics UI.
9. Automated tests and the hardware validation matrix.

## 25. Evidence and platform references

Repository evidence:

- [`README.md`](../README.md)
- [`hardware-validation.md`](hardware-validation.md)
- [`mac-dualup-edid-probe-prompt.md`](mac-dualup-edid-probe-prompt.md)
- Existing guarded switch behavior in `src/core.rs`
- Current macOS HID transport in `src/transport/macos.rs`
- Current Windows DDC/CI transport in `src/transport/windows.rs`

External platform references:

- [Apple Bonjour](https://developer.apple.com/bonjour/)
- [Apple: Understanding local network privacy](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy)
- [Apple `CGEventTapCreate`](https://developer.apple.com/documentation/coregraphics/cgevent/tapcreate%28tap%3Aplace%3Aoptions%3Aeventsofinterest%3Acallback%3Auserinfo%3A%29)
- [Microsoft `RegisterHotKey`](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-registerhotkey)
- [Microsoft low-level mouse input guidance](https://learn.microsoft.com/en-us/windows/win32/winmsg/lowlevelmouseproc)
- [GPUI source in the Zed repository](https://github.com/zed-industries/zed/tree/main/crates/gpui)
