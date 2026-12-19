# Instructions for coding agents

- Development happens on Linux (WSL or a VM). `crates/sahai-core` builds and tests anywhere; keep everything that
  is not drawing the window there, with tests, so that it can be checked without GPUI.
- The Windows and macOS builds come only from CI (README.md, "Windows 版と macOS 版のビルド"): do not try to
  cross-build them. A pull request is not done until `.github/workflows/ci.yml` passes on its last push, on all
  three platforms. When a job fails, read its log, fix the cause on the same branch and push again.
- `cargo fmt --all`, and `cargo clippy --workspace --all-targets -- -D warnings` where GPUI's Linux packages are
  installed (otherwise `-p sahai-core`), before pushing.
  The Android app's crate is outside the workspace: format and lint it as README.md, "Android 版", says.
- A change to the Android app is tried on the emulator before it is handed over: every screen, both ways back from
  it, and typing with the real keyboard (README.md, "Android 版"). Repeat it after the last change, not only once.
- What someone needs to carry on goes in README.md, committed with the change: decisions and why, pitfalls, and
  state the code does not show. Write it as things are now; rewrite old text in place instead of appending.
  Never keep it in a harness's own memory.
- User-facing text (the UI, README.md) is Japanese; code, comments and commit messages are English.
