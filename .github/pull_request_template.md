## What and why

<!-- What this changes and why. Link the issue it fixes, if any. Security problems: see SECURITY.md, not here. -->

## How you checked it

<!-- The commands you ran and what you saw. Say what you did not check. -->

## Required

- [ ] Based on `dev`.
- [ ] `scripts/quick-check.sh` passes.
- [ ] Tests for the change pass (`cargo nextest run -p <crate>`); new behaviour has a test.
- [ ] Game mechanics: a parity scenario against Vanilla covers the change (see `docs/development.md#parity-tests`), and `cargo xtask parity quick` passes.
- [ ] No code copied from GPL-family projects or Mojang, no Mojang data or assets; third-party code has its licence in `NOTICE`.

## Recommended

- [ ] Commits signed off (`git commit -s`).
