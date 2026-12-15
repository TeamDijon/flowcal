# Changelog

Flowcal follows semantic versioning. Release candidates (`-rc.N`) come before a minor release while users report.

## Unreleased

- `compare` records configured app actions in the outbox by default. Use `--call-apps-twice` to allow live delivery on both stores in production mode.
- Flowcal refuses cyclic workflow links at parse time and lists the step IDs in cycle order.

## 0.1.0

The first public release.

- `flowcal run`, `validate`, `scenario`, `check`, `compare`, `diff`, `export`, `prompt`, `match`, `tasks`, `conform`, `--version`.
- The engine: conditions, Flow Liquid, Run code (QuickJS), For each, Wait, Fail, Get run data, the trigger snapshot.
- The catalogue of Shopify's and Flow's triggers and actions, each with a handler; what a store cannot model fails
  `not covered`, never a guessed pass.
- Two stores: a fixture file, or local-storefront (lsf) running beside it.
- The conformance kit (`fixtures/conformance/`, `node scripts/conformance.mjs`) and two examples (`examples/`).
- Binaries for Linux (static, musl), macOS and Windows, on x64 and ARM64, with `SHA256SUMS`.
