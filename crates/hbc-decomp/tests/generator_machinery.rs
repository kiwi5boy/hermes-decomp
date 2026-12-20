//! Characterisation of the generator and async machinery (IDENTITY_PLAN.md A3
//! step 4.0): the whole decompiled text of the fixtures that go through
//! `keep_raw_machines`, `adopt_collapsed_machines`, `unwrap_async_wrappers`,
//! `separate_step_env_names` and `bind_parked_slots`, none of which has a unit
//! test of its own. Step 4 moves those functions to identities and must not
//! change what they print, so this pins today's output byte for byte.
//!
//! `env_model` says whether the output runs right; this says whether it is the
//! same. A change that is meant to alter the text is re-recorded with
//! `HD_BLESS=1 cargo test --test generator_machinery`, and the diff of the
//! snapshot is the change's review.
//!
//! What each fixture covers (checked 2026-12-20):
//! - `machinery/raw_machines` (v98, v99): the one shape the lift still leaves
//!   raw, a yield and an await in a `for...of` inside try/finally.
//!   `keep_raw_machines`' `createGenerator(step)` rewrite and parked scopes, its
//!   restore of an async function W15 unwrapped, `bind_parked_slots` on the
//!   wrappers, and `separate_step_env_names`' one name per parked slot (its
//!   clash rename does not fire on any fixture; the v98 bundles reach it). The
//!   fixture lives apart from `env` because its output does not run right yet:
//!   the raw step prints the array iterator's `IteratorNext` as `.next()` and
//!   never sees the iterator go `undefined` at the end (LATER_FIXES_PLAN.md L5).
//! - `env/raw_generators`, `env/parked_scopes` (v98, v99): written to stay raw,
//!   both lift completely since L5. Collapsed machines, so
//!   `adopt_collapsed_machines` and `bind_parked_slots`.
//! - `env/param_slot` (v98, v99): an async function whose machine lifts and is
//!   collapsed into its wrapper after W15's unwrap.
//! - `env/async_closures` (v96): W15's unwrap where the machine is native.
//! - `env/async_param_slot` (v96, v98, v99): an async function's parameter
//!   copied into a slot named after the key it is sent under, the parameter's
//!   own name (step 4b's `url`): the slot must never be declared beside it.
//! - `env/async_param_capture` (v96, v98, v99): a parameter named like a
//!   variable of the enclosing function its body reads; it takes `arg<i>`.

use hbc_decomp::{BytecodeFile, BytecodeFormat, DecompileOptionsV2};
use std::path::{Path, PathBuf};

// (folder under tests/fixtures, <name>.v<N>)
const CASES: &[(&str, &str)] = &[
    ("machinery", "raw_machines.v98"),
    ("machinery", "raw_machines.v99"),
    ("env", "raw_generators.v98"),
    ("env", "raw_generators.v99"),
    ("env", "parked_scopes.v98"),
    ("env", "parked_scopes.v99"),
    ("env", "param_slot.v98"),
    ("env", "param_slot.v99"),
    ("env", "async_closures.v96"),
    ("env", "async_param_slot.v96"),
    ("env", "async_param_slot.v98"),
    ("env", "async_param_slot.v99"),
    ("env", "async_param_capture.v96"),
    ("env", "async_param_capture.v98"),
    ("env", "async_param_capture.v99"),
];

fn tests_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests")
}

// What the CLI's `decompile` runs with by default (as `env_model`).
fn options() -> DecompileOptionsV2 {
    DecompileOptionsV2 {
        resolve_strings: true,
        propagate: true,
        simplify: true,
        recover_structures: true,
        ..DecompileOptionsV2::default()
    }
}

fn decompile(path: &Path) -> String {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let file = BytecodeFile::parse_auto(&bytes).expect("fixture parses");
    let format = BytecodeFormat::for_version(file.header.version).expect("opcode table");
    hbc_decomp::decompile_all_v2_with_closures(&file, &format, &options()).expect("decompiles")
}

#[test]
fn generator_machinery_output_is_unchanged() {
    let bless = std::env::var_os("HD_BLESS").is_some();
    let fixtures = tests_dir().join("fixtures");
    let snapshots = fixtures.join("machinery");
    let mut changed = Vec::new();
    for &(dir, case) in CASES {
        let got = decompile(&fixtures.join(dir).join(format!("{case}.hbc"))).replace('\r', "");
        let snapshot = snapshots.join(format!("{case}.snapshot.js"));
        if bless {
            std::fs::create_dir_all(&snapshots).unwrap();
            std::fs::write(&snapshot, &got).unwrap();
            continue;
        }
        let want = std::fs::read_to_string(&snapshot)
            .unwrap_or_else(|e| panic!("{case}: no snapshot ({e}); record with HD_BLESS=1"))
            .replace('\r', "");
        if got != want {
            let line = got
                .lines()
                .zip(want.lines())
                .position(|(g, w)| g != w)
                .unwrap_or_else(|| got.lines().count().min(want.lines().count()));
            changed.push(format!(
                "{case}: differs from line {}:\n  got:  {:?}\n  want: {:?}",
                line + 1,
                got.lines().nth(line).unwrap_or(""),
                want.lines().nth(line).unwrap_or(""),
            ));
        }
    }
    assert!(
        changed.is_empty(),
        "the machinery's output moved (re-record with HD_BLESS=1 if meant):\n{}",
        changed.join("\n")
    );
}
