# Windows Clean project rules

Apply the relevant general guidance from the owner's [agent rules](https://github.com/mostafa-hashem/agents-rules) to this native Rust application.

- Keep Windows interop, inventory, cleanup policy, and the UI separate. Explain safety assumptions at FFI and filesystem boundaries.
- Keep interface text in the localization module and developer text in English. Use native controls and system typography for keyboard navigation and accessibility.
- Confirm the vendor uninstall and leftover cleanup separately. Keep destructive operations off the UI thread, prevent duplicate actions, and report outcomes after verification.
- Keep leftover candidates opt-in. Respect other installed products, reparse points, shared locations, and Windows-managed data. Report unavailable actions and failed items.
- Run Cargo formatting, Clippy, tests, and a Windows release build. Exercise destructive integration paths with disposable fixtures only.
