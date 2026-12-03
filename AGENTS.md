# Instructions for coding agents

- Development happens on Linux (WSL or a VM). `crates/sahai-core` builds and tests anywhere; keep everything that
  is not drawing the window there, with tests, so that it can be checked without GPUI.
- The Windows and macOS builds come only from CI (README.md, "Windows 版と macOS 版のビルド"): do not try to
  cross-build them. A pull request is not done until `.github/workflows/ci.yml` passes on its last push, on all
  three platforms. When a job fails, read its log, fix the cause on the same branch and push again.
- `cargo fmt --all`, and `cargo clippy --workspace --all-targets -- -D warnings` where GPUI's Linux packages are
  installed (otherwise `-p sahai-core`), before pushing.
- What someone needs to carry on goes in README.md, committed with the change: decisions and why, pitfalls, and
  state the code does not show. Write it as things are now; rewrite old text in place instead of appending.
  Never keep it in a harness's own memory.
- User-facing text (the UI, README.md) is Japanese; code, comments and commit messages are English.
- After changing what the window shows, take screenshots with `tools/ui-shot/shot.py` (README.md, "UI の
  スクリーンショット"), look at the pictures yourself before opening the pull request, and put them in it. Extend
  `tools/ui-shot/fixture.json` when the change shows a state it lacks. The pictures are Linux's rendering: they check
  layout and states, not the final look on Windows and macOS.
