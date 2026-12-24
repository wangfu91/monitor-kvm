## Project scope

- Monitor KVM supports physical USB switching between a paired Mac and Windows PC. Keep network input forwarding and software KVM out of scope unless explicitly approved.
- Both hosts in a pair should run the same release or build. Upgrade them together. Mixed-version operation and backward compatibility are not supported.
- Maintain one implementation of the current protocol and settings format. Avoid legacy code paths, version negotiation, and migration layers.
- Document breaking changes and any required reset or re-pairing steps. Preserve user settings and pairing data unless the user explicitly authorizes a reset.
- Prefer the simplest implementation that meets these requirements and is easy for contributors to maintain.
