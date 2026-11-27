# Manual Verification

- Proactively run checks that can reveal implementation mistakes, including
  `cargo check`, Clippy, type checking, and compilation.
- Prefer scoped checks for the affected packages over a full-workspace check
  when that is sufficient to validate the change.
- Do not proactively run behavioral or runtime validation such as integration
  tests, browser/device interaction, service launch, smoke tests, or manual
  audio/video verification.
- Finish implementation with a concise description of the changed files and
  behavior, then leave behavioral verification to the user.
