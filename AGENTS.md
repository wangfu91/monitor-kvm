# Working on monitor-kvm

## Hardware safety

- Start with read-only identification. Follow [contribution rules](CONTRIBUTING.md).
  Automated tests must never write to real hardware.
- Before a manual switch, obtain explicit consent covering the display,
  hosts and experiment. Record the original input, picture mode, USB
  mapping and physical ownership. Establish a recovery path first.
- Test PBP and single-picture modes separately. Read the current OSD state
  before acting. Stop on an unknown state instead of replaying a fixed
  key sequence.
- Restore the original mapping and inputs at the end of an authorized
  experiment and verify restoration. If the user stops the experiment,
  end exploration immediately. Respect any instruction to stop all writes.
  Report any unverified or incomplete restoration.

## Evidence

- Check VCP readback, video routing and actual USB ownership separately.
  Record device, firmware, cabling and host configuration with results.
- Use [hardware validation](docs/hardware-validation.md) and
  [DualUp single-picture evidence](docs/dualup-single-picture.md).
  Keep conclusions scoped to tested hardware and firmware.
