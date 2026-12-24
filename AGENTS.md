## Product scope

- Monitor KVM currently serves one user and two computers, one Mac and one Windows PC, managed and upgraded together.
- Backward compatibility is not required. Both clients are expected to run the same version.
- Existing local settings and pairing data are disposable. Breaking changes and clean resets are acceptable.
- Do not maintain legacy protocols, compatibility negotiation, migration code, or parallel implementations.
- Prefer a small, understandable implementation with minimal maintenance overhead.
- Keep physical USB switching as the current architecture. Do not introduce network input forwarding or software KVM functionality without an explicit product decision.
