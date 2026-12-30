# Checking against real Hermes

How to run patched bytecode on a real VM, and the test suites that compare this crate with Hermes itself.
The gate and its lists are in [GATES.md](GATES.md).

`<hermes>`, `<pins>` and `<bundles>` stand for folders of your choice: where your Hermes clone and its
builds are, where the pinned sources go, and where your app bundles are.

A patched `.hbc` that reparses is not the same as one that runs. Every defect
found in the write path's modern branch produced an image that reparsed perfectly
and was mis-executed or rejected by the real engine, so reparsing is the weaker
check by a wide margin. Verify by running the output.

`hvm` is a standalone command-line Hermes VM driver: give it a `.hbc` path and it
executes it, printing the program's output and exiting non-zero on an uncaught
error. It is an ordinary subprocess, so the crate stays fully Rust with no C++,
no FFI and no C++ in `build.rs` — nothing needs to link `hermesvm`.

## One binary per bytecode version

An `hvm` refuses anything but its own version:

```
$ hvm file-v96.hbc
Wrong bytecode version. Expected 99 but got 96
```

No single VM covers everything. Build the ones you need:

```powershell
# Builds hvm + hermesc for that version into a git worktree beside your clone,
# applies the MSVC/CMake portability patches, and smoke-tests the result.
./scripts/build_hermes_vm.ps1 -Version 96 -HermesRepo <hermes>\hermes-src -Fixtures
```

Supported versions are 96 (the layout the Equinox bundles use), 98 and 99. The
script prints the environment variable to set when it finishes.

`-HermesRepo` is a plain clone with full history; each version is built in its own
`git worktree` beside it, so the clone is never touched. Keep the clone's directory
name *out* of the `hermes-v<N>` pattern — the script refuses to run if the worktree
path it derives turns out to be the clone itself.

```powershell
96, 98, 99 | ForEach-Object {
    ./scripts/build_hermes_vm.ps1 -Version $_ -HermesRepo <hermes>\hermes-src -Fixtures
}
```

⚠️ **v99 means the React Native release branch**, `origin/260318099.0.0-stable`,
not `static_h`. Both declare `BYTECODE_VERSION = 99` and their
`BytecodeFileFormat.h` is byte-identical, so nothing about the header layout can
tell them apart — but `static_h` carries a later `NewFastArray` that takes a third
operand, making the instruction 5 bytes where a shipped v99 bundle has 4. RN ships
from the release branch, so that is the dialect this crate encodes.

## Running the checks

```powershell
$env:HERMES_VM_V96 = '<hermes>\hermes-v96\build\bin\Release\hvm.exe'
$env:HERMES_VM_V99 = '<hermes>\hermes-v99\build\bin\Release\hvm.exe'
cargo test --test vm_verify
```

`crates/hbc-decomp/tests/vm_verify.rs` runs each write op against committed
fixtures and asserts on the VM's stdout and exit code. With no `HERMES_VM_V*` set
the tests still run and still assert everything that does not need a VM; only the
"and it runs" step is skipped, with a printed note. CI without a Hermes build
therefore degrades to reparse-only coverage rather than failing.

Three further suites work the same way, each checking against a different external
source of truth. All are opt-in, so a checkout without these artifacts still builds
and tests — see **Requiring the oracles** below for how to make a run refuse to skip.
(The round-trip corpus is the exception: see **The round-trip corpus** below.)

| Suite | Checks against | Env |
|---|---|---|
| `tests/vm_verify.rs` | a real Hermes VM: does the patched image run | `HERMES_VM_V96` / `_V98` / `_V99` |
| `tests/upstream_pin.rs` | the Hermes sources: does our format model still match `FUNC_HEADER_FIELDS` and `BytecodeList.def` | `HERMES_SRC_V96` / `_V97` / `_V98` / `_V99` |
| `tests/corpus.rs` | a production bundle, plus `hbcdump` as a second disassembler | `HBC_CORPUS_BUNDLE`, `HBC_CORPUS_LIMIT`, `HERMES_HBCDUMP_V96` |
| `hbc-decomp-cli/tests/stdout_contract.rs` | the process boundary: stdout, stderr, exit codes | none |

```powershell
$env:HERMES_SRC_V99     = '<hermes>\hermes-v99'
$env:HERMES_HBCDUMP_V96 = '<hermes>\hermes-v96\build\bin\Release\hbcdump.exe'
$env:HBC_CORPUS_BUNDLE  = '<bundles>\index.android.bundle'
$env:HBC_CORPUS_LIMIT   = '0'   # sweep every function (~9s); default 2000
cargo test
```

`upstream_pin` is the one worth running after any Hermes bump: it re-derives the
modern header layout and the whole opcode table from a checkout and fails if either
disagrees with what this crate ships. Upstream has changed both **without bumping
the bytecode version**, so the version number alone is not a safe signal.

It needs source only, no build, so there is a cheaper way to get its four checkouts
than building VMs — one that also guarantees they are the exact commits the tables
record:

```powershell
python scripts/fetch_pinned_hermes.py <pins>
# v96: 2afc7b09f -> <pins>\hermes-v96 (fetched)   ... and 97, 98, 99
```

Each is a blobless, sparse checkout at that version's `GitCommitHash` — about 1.6 MB
each and a few seconds for all four, against ~1.5 GB for a full clone. The sparse set is
`include/hermes/BCGen/HBC` plus `lib/BCGen/HBC` (the v96 debug-info check reads
`DebugInfo.cpp`); a tree fetched by an older script is widened on reuse.

## Requiring the oracles

An unset variable means "I do not have this oracle" and
the suite skips with a printed note. That is what keeps an unconfigured checkout
testable, but it also means a run can be green while asserting almost nothing.
`HBC_REQUIRE_ORACLES` names the oracles a run refuses to do without:

```powershell
$env:HBC_REQUIRE_ORACLES = 'src'          # every HERMES_SRC_V<N>
$env:HBC_REQUIRE_ORACLES = 'src,vm'       # ...and an hvm per fixture version
$env:HBC_REQUIRE_ORACLES = 'all'          # src, vm, hbcdump, corpus
```

An absent oracle then fails with the variable to set rather than skipping. Two
things are errors regardless of this setting: a variable that is *set* but does not
point at what it claims (a stale path silently degrading to a no-op is the failure
this exists to remove), and an unknown token in the list itself.

CI runs `cargo test --workspace` with `HBC_CORPUS_OPTIONAL=1`, then fetches the four pinned
checkouts and re-runs `upstream_pin` under `HBC_REQUIRE_ORACLES=src`, so the
bundled format tables cannot drift from the upstream commits they record without
the build going red. `vm_verify` and `corpus` need a Hermes build and a third-party
bundle respectively, so they stay opt-in on a public runner.

`corpus` is the one worth running before trusting a change against a real bundle: it
sweeps every function for encode/decode symmetry and diffs the disassembly against
`hbcdump`. The fixtures contain no overflowed string entries at all; a production
bundle has ~1,400.

## The round-trip corpus

Separate from the production-bundle `corpus` suite above, the
library tests read a generated corpus of small bytecode files compiled by `hermesc`. It is
not committed; build it once:

```bash
bash scripts/build/fetch_hermesc.sh
bash scripts/build/build_corpus.sh
```

Without it the tests that read real bytecode **fail** and say so — they used to return early
and pass having asserted nothing. Set `HBC_CORPUS_OPTIONAL=1` to skip them instead, which is
what CI does. Tracked crash-regression fixtures (a few hundred bytes per version) run
everywhere, CI included.

## Running every gate

Before a change lands:

```bash
cargo build --release --workspace
bash scripts/build/gates.sh          # --quick skips the parse check
```

`gates.sh` runs clippy with warnings denied, the test suite, the round-trip corpus (a
decompiler crash on a present bytecode is a FAIL), and a parse check of the decompiled
JavaScript against a recorded ceiling per bundle. A bundle not on the machine is skipped
rather than failed. See `CONTRIBUTING.md`.

Two other binaries from the same build are useful as read-side oracles:
`hbcdump -mode=objdump` (reference disassembly plus a string table with kinds,
byte ranges and identifier hashes) and `hermesc` (minting known-good fixtures).
