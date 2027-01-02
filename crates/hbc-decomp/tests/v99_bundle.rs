//! A shipped HBC 99 bundle, decompiled where its v99-only shapes meet the output.
//!
//! CoachRX 2.1.233 (versionCode 533) is the first CoachRX build on the HBC 99
//! VM. Its port review recorded the decompiler's noise on the functions the
//! patch touches; each test pins one shape that is gone and must stay gone:
//!
//! - `DayRenderer` (F25707): hermesc inlined `getItemsForDay` three times and
//!   kept a `typeof f === "function"` guard per copy. It printed as three
//!   nested `if (...) { rest } else { throw }`; it prints as flat guards.
//! - `TopbarApp` (F24085): a props object made whole with placeholders and
//!   filled by `PutOwnBySlotIdx` inside an `if`, and two arrays filled by
//!   `DefineOwnInDenseArray` around other code, printed as placeholders plus a
//!   store per value; they print as literals.
//! - `AccountScreen` (F25831): the `withTopbarApp` literal printed twice.
//! - `TopbarApp` again, through the whole-program stages (`--modules`): the
//!   destructuring that stores `navigation` into its environment slot kept the
//!   placeholder `closure_0` while the nested `onPress` read `navigation`, and
//!   v99's `slot = undefined` initialiser, merged with the local, clobbered
//!   `mode` before `if (!mode)`. These two are `#[ignore]`d for a debug
//!   `cargo test` (the module takes minutes unoptimised); `gates.sh` runs them
//!   with `--release --include-ignored`.
//! - Private members (modules 126, 1803): class accessors stored with
//!   `defineProperty` after the class, and private methods kept in environment
//!   slots, both printed outside the class body, where `this.#x` does not
//!   parse; a private method's calls lost their receiver. Whole-program, so
//!   `#[ignore]`d like the TopbarApp check.
//! - A parameter prologue (module 2005): an async arrow with destructured
//!   parameters runs them before an extra suspend, and stayed a raw machine.
//! - `xref`: UI text lives in object literal buffers in v99; the old operand-only
//!   scan found no reader of `"Nothing Rx'd today"`. It has exactly two.
//!
//! Opt-in: `HBC_V99_BUNDLE` names the bundle (the `.backup` from the CoachRX
//! 2.1.233 workspace, or `C:/apks/bench/coachrx-2.1.233.hbc`). Unset, each test
//! prints `[skip]`; `HBC_REQUIRE_ORACLES=v99` makes it required.

mod common;
use common::Oracle;

use hbc_decomp::{BytecodeFile, BytecodeFormat, DecompileOptionsV2};

fn bundle() -> Option<(BytecodeFile, BytecodeFormat)> {
    let path = common::oracle_path(
        Oracle::V99,
        None,
        |p| {
            std::fs::read(p)
                .ok()
                .and_then(|b| BytecodeFile::parse_auto(&b).ok())
                .is_some_and(|f| f.header.version == 99)
        },
        "an HBC 99 bundle",
    );
    let Some(path) = path else {
        common::skip_or_fail(
            Oracle::V99,
            None,
            "the HBC 99 bundle shapes are not checked",
        );
        return None;
    };
    let mut file = BytecodeFile::parse_auto(&std::fs::read(path).unwrap()).unwrap();
    let format = file.resolve_format().unwrap();
    Some((file, format))
}

fn function_js(file: &BytecodeFile, format: &BytecodeFormat, id: u32) -> String {
    hbc_decomp::decompile_function_v2(file, format, id, &DecompileOptionsV2::optimized()).unwrap()
}

#[test]
fn inlined_call_guards_are_flat() {
    let Some((file, format)) = bundle() else {
        return;
    };
    let js = function_js(&file, &format, 25707);
    assert!(
        js.contains("function DayRenderer("),
        "not DayRenderer:\n{js}"
    );
    let guards = js
        .matches("!== \"function\") {\n    throw new TypeError(\"Trying to call a non-function\");")
        .count();
    assert_eq!(guards, 3, "three guards at the body's own level:\n{js}");
    assert!(!js.contains("} else {\n    throw new TypeError"), "{js}");
}

#[test]
fn placeholder_literals_fold() {
    let Some((file, format)) = bundle() else {
        return;
    };
    let js = function_js(&file, &format, 24085);
    assert!(js.contains("function TopbarApp("), "not TopbarApp:\n{js}");
    assert!(
        js.contains("{ label: rightButton, onPress: rightButtonOnPress, disabled: rightButtonDisabled, style: memo.saveButton, theme: mode }"),
        "Link's props as one literal, inside its `if`:\n{js}"
    );
    assert!(js.contains("[memo.titleText, titleTextStyle]"), "{js}");
    assert!(!js.contains("label: null"), "{js}");
}

#[test]
fn a_literal_prints_once() {
    let Some((file, format)) = bundle() else {
        return;
    };
    let js = function_js(&file, &format, 25831);
    assert!(
        js.contains("function AccountScreen("),
        "not AccountScreen:\n{js}"
    );
    assert_eq!(js.matches("leftText: \"Profile\"").count(), 1, "{js}");
}

// Module 3317 holds TopbarApp in 2.1.233.
fn topbar_module_js() -> Option<String> {
    let (file, format) = bundle()?;
    let filter = hbc_decomp::ModuleFilter {
        id_ranges: vec![(3317, 3317)],
        ..Default::default()
    };
    let js = hbc_decomp::decompile_filtered_v2(
        &file,
        &format,
        &DecompileOptionsV2::optimized(),
        Some(&filter),
    )
    .unwrap();
    let start = js
        .find("function TopbarApp(")
        .expect("TopbarApp in module 3317");
    let end = start + js[start..].find("\n}\n").expect("its end");
    Some(js[start..end].to_string())
}

#[test]
#[ignore = "whole-program; gates.sh runs it with --release"]
fn whole_program_topbar_reads_what_it_wrote() {
    let Some(js) = topbar_module_js() else { return };
    // The slot is written under the name its nested reader uses.
    assert!(
        js.contains("let { navigation, leftText, rightIcon: rightIcon2 } = arg0;")
            && js.contains("const rightIcon = rightIcon2;"),
        "{js}"
    );
    assert!(js.contains("navigation.goBack()"), "{js}");
    assert!(!js.contains("closure_0"), "{js}");
    // `mode` keeps the prop, with its default, through to the selector fallback.
    let fallback = js.find("if (!mode)").expect("the fallback");
    let read = js.find("testID = \"topbar\", mode").expect("the prop read");
    assert!(read < fallback, "{js}");
    assert!(!js[read..fallback].contains("mode = undefined;"), "{js}");
}

// An async arrow with destructured parameters: HBC 99 runs the destructuring
// in the generator's entry label and suspends once, with no resume protocol
// in front, and the wrapper steps it past that suspend with one `.next()`.
// The machine stayed raw, and where such a machine lifted, the step's suspend
// printed as a stray `await undefined;`. Module 2005 is CoachRX's
// `prescriptions/getPrescriptions` thunk.
#[test]
#[ignore = "whole-program; gates.sh runs it with --release"]
fn whole_program_a_parameter_prologue_lifts_without_its_suspend() {
    let Some((file, format)) = bundle() else {
        return;
    };
    let filter = hbc_decomp::ModuleFilter {
        id_ranges: vec![(2005, 2005)],
        ..Default::default()
    };
    let js = hbc_decomp::decompile_filtered_v2(
        &file,
        &format,
        &DecompileOptionsV2::optimized(),
        Some(&filter),
    )
    .unwrap();
    let thunk = js
        .find("\"prescriptions/getPrescriptions\", async (")
        .expect("the thunk is an async arrow");
    let body = &js[thunk..];
    // Each slot the pattern fills has its key's name, there and where it is read.
    assert!(body.contains("const { getState, dispatch } = "), "{js}");
    assert!(body.contains("= getState().auth.token;"), "{js}");
    assert!(body.contains("= await _default.get({ url: "), "{js}");
    let first_await = body.find("await ").unwrap();
    assert!(!body[first_await..].starts_with("await undefined;"), "{js}");
    assert!(
        !js.contains("Generator functions may not be called"),
        "{js}"
    );
}

// HBC 99 compiles class accessors to `defineProperty` stores after the class
// and private methods to closures in environment slots; both read private
// names, which only parse inside the class body. Module 126 is
// `DOMRectReadOnly`, 1803 TanStack's `QueryObserver`.
#[test]
#[ignore = "whole-program; gates.sh runs it with --release"]
fn whole_program_private_members_stay_in_their_class() {
    let Some((file, format)) = bundle() else {
        return;
    };
    let filter = hbc_decomp::ModuleFilter {
        id_ranges: vec![(126, 126), (1803, 1803)],
        ..Default::default()
    };
    let js = hbc_decomp::decompile_filtered_v2(
        &file,
        &format,
        &DecompileOptionsV2::optimized(),
        Some(&filter),
    )
    .unwrap();
    // Accessors are the class's, not stores after it.
    assert!(js.contains("  get x() {\n    return this.#x;"), "{js}");
    assert!(
        !js.contains("Object.defineProperty(prototype, \"x\""),
        "{js}"
    );
    // A private method is a method, called on its receiver.
    assert!(js.contains("  #updateTimers() {"), "{js}");
    assert!(js.contains("self.#updateTimers();"), "{js}");
    assert!(!js.contains("_updateTimers"), "{js}");
}

#[test]
fn xref_reads_literal_buffers() {
    let Some((file, format)) = bundle() else {
        return;
    };
    let hits = hbc_decomp::analysis::find_string_xrefs_matching(
        &file,
        &format,
        "Nothing Rx'd today",
        hbc_decomp::analysis::StringMatch::Exact,
    );
    let mut fns: Vec<u32> = hits.iter().map(|h| h.function_id).collect();
    fns.sort_unstable();
    assert_eq!(fns, vec![25707, 36994], "{hits:?}");
    assert!(hits
        .iter()
        .all(|h| h.via == hbc_decomp::analysis::XrefVia::ObjectValue));
}
