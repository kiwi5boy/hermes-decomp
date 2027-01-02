//! The environment model against ground truth: every fixture in
//! `tests/fixtures/env` is decompiled, run, and must print what its bytecode
//! prints (V98_ENV_PLAN.md E1).
//!
//! Each fixture isolates one way a closure reaches a variable (an async body,
//! a generator state, a block, a class, a parameter scope, deep nesting) and
//! prints a value from every closure, so a capture resolved to the wrong scope
//! prints a different value or throws. `<name>.vN.expected` is what hvm prints
//! for `<name>.vN.hbc` (`scripts/build/build_env_fixtures.sh` rebuilds both),
//! so the oracle is the bytecode's behaviour, not the source's.
//!
//! The decompiled program runs under node, wrapped with shims (`SHIMS`) and a
//! call to the `global` function the decompiler prints the top level as. No
//! node on PATH skips the run with a note.
//!
//! `KNOWN` lists the runs that fail today and why. It is a ratchet: a listed run
//! that starts passing fails the test until it is taken off the list, and an
//! unlisted run that fails is a regression.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use hbc_decomp::{BytecodeFile, BytecodeFormat, DecompileOptionsV2};

// (fixture, version, why it fails). Keep the reason to the observed cause;
// `env:` marks a cause in the environment model (V98_ENV_PLAN.md), `other:` one
// outside it that the fixture happens to reach first.
const KNOWN: &[(&str, u32, &str)] = &[
    // Self-creating families (SELF_CREATING_SHARED_PLAN.md SC2b, INLINED_HELPERS_PLAN.md B3,
    // PARENT_CYCLES_PLAN.md). Each prints differently, and wrongly, with the parked parent-cycle
    // fix: the ts-pattern one then hoists `optional` to the top level.
    ("inlined_mutual_pair", 98, "env: functions creating each other: one helper is called by every copy, but their capture of `outer`'s `t` is unplaced (`closure_unknown_0`)"),
    ("inlined_mutual_pair", 99, "env: functions creating each other: one helper is called by every copy, but their capture of `outer`'s `t` is unplaced (`closure_unknown_0`)"),
    ("inlined_self_node", 98, "env: the self-created `get` reads `make`'s parameter through an environment the graph cannot place (`closure_unknown_0`)"),
    ("inlined_self_node", 99, "env: the self-created `get` reads `make`'s parameter through an environment the graph cannot place (`closure_unknown_0`)"),
    ("moves_keep_values", 96, "other: a property read stays below a spread whose own iterator changes it (04_transforms/MOVES.md). No app case known"),
    ("moves_keep_values", 98, "other: a property read stays below a spread whose own iterator changes it (04_transforms/MOVES.md). No app case known"),
    ("moves_keep_values", 99, "other: a property read stays below a spread whose own iterator changes it (04_transforms/MOVES.md). No app case known"),
];

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("env")
}

// What the CLI's `decompile` runs with by default.
fn options() -> DecompileOptionsV2 {
    DecompileOptionsV2 {
        resolve_strings: true,
        propagate: true,
        simplify: true,
        recover_structures: true,
        ..DecompileOptionsV2::default()
    }
}

fn decompile(path: &Path) -> Result<String, String> {
    decompile_with(path, &options())
}

fn decompile_with(path: &Path, options: &DecompileOptionsV2) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let file = BytecodeFile::parse_auto(&bytes).map_err(|e| format!("parse: {e}"))?;
    let format = BytecodeFormat::for_version(file.header.version)
        .map_err(|e| format!("no opcode table for v{}: {e}", file.header.version))?;
    hbc_decomp::decompile_all_v2_with_closures(&file, &format, options)
        .map_err(|e| format!("decompile: {e}"))
}

fn node_available() -> bool {
    Command::new("node")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

// A generator machine the decompiler could not lift prints as
// `HermesBuiltin.createGenerator(step)`, the `CreateGenerator` instruction,
// which node lacks. The shim gives it the instruction's contract (`next`,
// `throw` and `return` call the step with 0, 1 and 2 and hand back its
// `{ value, done }`), so the run tests the machine itself. An async function
// whose machine does not lift keeps Hermes' `HermesBuiltin.spawnAsync(body,
// this, arguments)`, which drives the generator `body` returns as the runtime
// does. A raw async machine's `for await` starts its loop with Hermes'
// `HermesBuiltin.makeAsyncIterator(iterable)`, which the shim takes from its
// definition in Hermes (lib/InternalJavaScript/04-AsyncIterator.js): the
// iterable's own async iterator, else its sync one with each value awaited
// when it is a promise.
const SHIMS: &str = "globalThis.print = (...a) => console.log(...a);
globalThis.HermesBuiltin = { createGenerator: (step) => ({ next: (v) => step(0, v), \
throw: (e) => step(1, e), return: (v) => step(2, v), [Symbol.iterator]() { return this; } }), \
makeAsyncIterator: (o) => { if (o[Symbol.asyncIterator]) return o[Symbol.asyncIterator](); \
const it = o[Symbol.iterator](); const handle = async (r) => r.done ? r : \
({ done: false, value: r.value instanceof Promise ? await r.value : r.value }); \
return { async next() { return handle(it.next()); }, \
async return(v) { return handle(typeof it.return === 'function' ? it.return(v) : { done: true, value: v }); }, \
async throw(e) { return handle(typeof it.throw === 'function' ? it.throw(e) : { done: true, value: e }); } }; }, \
spawnAsync: (body, self, args) => new Promise((resolve, reject) => { const it = body.apply(self, args); \
const go = (k, v) => { let r; try { r = it[k](v); } catch (e) { return reject(e); } \
if (r.done) resolve(r.value); else Promise.resolve(r.value).then((x) => go('next', x), (e) => go('throw', e)); }; \
go('next'); }) };
";

// Run `program` under node; stdout on a clean exit, the first error line
// otherwise. A decompiled state machine can loop, so the run is time-boxed.
fn run_node(program: &str, scratch: &Path) -> Result<String, String> {
    let script = scratch.with_extension("run.js");
    let wrapped = format!("{SHIMS}{program}\n;global();\n");
    std::fs::write(&script, wrapped).map_err(|e| e.to_string())?;
    let mut child = Command::new("node")
        .arg(&script)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let start = Instant::now();
    while child.try_wait().map_err(|e| e.to_string())?.is_none() {
        if start.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            return Err("timed out".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&script);
    let stdout = String::from_utf8_lossy(&out.stdout).replace('\r', "");
    if out.status.success() {
        Ok(stdout)
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let error = stderr
            .lines()
            .find(|l| l.contains("Error"))
            .unwrap_or("non-zero exit")
            .trim()
            .to_string();
        Err(error)
    }
}

#[test]
fn decompiled_fixtures_print_what_their_bytecode_prints() {
    if !node_available() {
        println!("  env_model: node not on PATH, skipping the runs");
        return;
    }
    let dir = fixture_dir();
    let scratch_dir = std::env::temp_dir().join(format!("env_model_{}", std::process::id()));
    std::fs::create_dir_all(&scratch_dir).unwrap();

    let mut hbcs: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "hbc"))
        .collect();
    hbcs.sort();
    assert!(!hbcs.is_empty(), "no fixtures in {}", dir.display());

    let mut problems = Vec::new();
    let mut table = Vec::new();
    for hbc in &hbcs {
        // <name>.v<N>.hbc
        let stem = hbc.file_stem().unwrap().to_string_lossy().to_string();
        let (name, version) = stem.rsplit_once(".v").expect("<name>.v<N>.hbc");
        let version: u32 = version.parse().expect("version number");
        let expected = std::fs::read_to_string(hbc.with_extension("expected"))
            .unwrap_or_else(|e| panic!("{stem}: missing .expected: {e}"))
            .replace('\r', "");
        let outcome = decompile(hbc).and_then(|js| {
            let got = run_node(&js, &scratch_dir.join(&stem))?;
            if got == expected {
                Ok(())
            } else {
                Err(format!(
                    "printed {:?}, expected {:?}",
                    got.trim(),
                    expected.trim()
                ))
            }
        });
        let known = KNOWN
            .iter()
            .find(|(n, v, _)| *n == name && *v == version)
            .map(|(_, _, why)| *why);
        let status = match (&outcome, known) {
            (Ok(()), None) => "pass".to_string(),
            (Err(e), Some(why)) => format!("known: {why} ({e})"),
            (Ok(()), Some(why)) => {
                problems.push(format!("{stem} passes now: take it off KNOWN (was: {why})"));
                "PASSES (listed as known)".to_string()
            }
            (Err(e), None) => {
                problems.push(format!("{stem} fails: {e}"));
                format!("FAIL: {e}")
            }
        };
        table.push(format!("  {stem:<24} {status}"));
    }
    let _ = std::fs::remove_dir_all(&scratch_dir);
    println!("{}", table.join("\n"));
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

// The guard PARENT_CYCLES_PLAN.md asks of any parent-cycle fix, in seconds instead
// of a Discord run. ts-pattern's `optional`s (chainable's, and array chainable's)
// have a creator per matcher and create themselves. The parked fix gave one a
// parent, hoisted one declaration to the top level, and Discord's module 5745 then
// wrote a module `const` and read the wrong pattern. INLINED_HELPERS_PLAN.md B3a
// gives each one factory over its creation block, called at every creation: two
// declarations, one per compiled function, each inside its factory (the
// fixture's run is checked with the others).
// Offsets are found when a statement is printed. As comments among the statements they
// changed the code of 210 samples.
#[test]
fn offsets_leave_the_code_alone() {
    use rayon::prelude::*;
    let with_offsets = DecompileOptionsV2 {
        include_offsets: true,
        ..options()
    };
    let assembly = DecompileOptionsV2 {
        assembly_mode: true,
        ..with_offsets.clone()
    };
    let is_offset = |l: &&str| {
        (l.trim().strip_prefix("// @"))
            .is_some_and(|at| at.len() >= 4 && at.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    let bundles = fixture_dir().with_file_name("bundles");
    let samples: Vec<PathBuf> = [fixture_dir(), bundles]
        .iter()
        .flat_map(|dir| std::fs::read_dir(dir).expect("fixtures"))
        .map(|entry| entry.expect("fixture").path())
        .filter(|path| path.extension().is_some_and(|e| e == "hbc"))
        .collect();
    let found: usize = samples
        .par_iter()
        .map(|path| {
            let plain = decompile(path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
            let placed = decompile_with(path, &with_offsets).expect("the same file");
            let in_file = decompile_with(path, &assembly).expect("the same file");
            for text in [&placed, &in_file] {
                let code: Vec<&str> = text.lines().filter(|l| !is_offset(l)).collect();
                assert_eq!(code, plain.lines().collect::<Vec<_>>(), "{path:?}");
            }
            placed.lines().filter(is_offset).count()
        })
        .sum();
    assert!(found > 1000, "only {found} statements have an offset");

    // `"x"` is loaded at 0068, far above the call that takes it.
    let hbc = fixture_dir().join("ts_generator_twice.v98.hbc");
    let js = decompile_with(&hbc, &with_offsets).expect("a sample");
    let line = js.lines().position(|l| l.contains("iter.next(\"x\")"));
    let above = js.lines().nth(line.expect("the call") - 1);
    assert_eq!(above.map(str::trim), Some("// @00ac"));
    // The same instruction, counted from the start of the file.
    let bytes = std::fs::read(&hbc).expect("a sample");
    let file = BytecodeFile::parse_auto(&bytes).expect("a sample");
    let start = file.function_headers[0].offset();
    let js = decompile_with(&hbc, &assembly).expect("a sample");
    let line = js.lines().position(|l| l.contains("iter.next(\"x\")"));
    let above = js.lines().nth(line.expect("the call") - 1);
    let expected = format!("// @{:08x}", start + 0xac);
    assert_eq!(above.map(str::trim), Some(expected.as_str()));
}

#[test]
fn tspattern_optional_is_one_factory_per_function() {
    for v in [98, 99] {
        let hbc = fixture_dir().join(format!("inlined_family_tspattern.v{v}.hbc"));
        let js = decompile(&hbc).unwrap_or_else(|e| panic!("v{v}: {e}"));
        let copies = js.matches("function optional(").count();
        assert_eq!(
            copies, 2,
            "v{v}: `optional` printed {copies} times, expected one per compiled function (2)"
        );
        let factories = js.matches("=> (function optional(").count();
        assert_eq!(
            factories, 2,
            "v{v}: {factories} of the two `optional`s are in a factory"
        );
    }
}

// Plan B's exit on ts-pattern (INLINED_HELPERS_PLAN.md B3): the matchers call one
// `chainable`, all 13 of them: one's argument reads a property that a call in
// between could change, and is read before it.
#[test]
fn tspattern_matchers_call_one_chainable() {
    for v in [98, 99] {
        let hbc = fixture_dir().join(format!("inlined_family_tspattern.v{v}.hbc"));
        let js = decompile(&hbc).unwrap_or_else(|e| panic!("v{v}: {e}"));
        for tag in ["any", "unknown", "string", "number", "bool"] {
            let call = format!("and_helper({{ tag: \"{tag}\" }})");
            assert!(js.contains(&call), "v{v}: no `{call}`");
        }
        assert_eq!(js.matches("and_helper(").count(), 13, "v{v}");
    }
}

// A module loaded in a `try` of the factory's is loaded there, where its `catch` answers
// a load that fails. One a function tries, or also loaded outside the `try`, is an import.
#[test]
fn an_optional_module_is_loaded_in_its_try() {
    let bundles = fixture_dir().with_file_name("bundles");
    for v in [98, 99] {
        let hbc = bundles.join(format!("optional_modules.v{v}.hbc"));
        let js = decompile(&hbc).unwrap_or_else(|e| panic!("v{v}: {e}"));
        for line in [
            "  message = require(\"module_1\");",
            "  exports.found = require(\"name\").name;",
            "  exports.found = require(\"module_3\").name;",
            "import * as _mod3 from \"module_3\" /* 3 */;",
            "    return name.name;",
        ] {
            assert!(js.contains(line), "v{v}: no `{line}`");
        }
        assert_eq!(js.matches("\nimport ").count(), 2, "v{v}");
    }
}

// `exports.status = { dark: log("dark") }; log("merged")`: the export's line is not below the
// call that follows it.
#[test]
fn an_export_that_runs_code_stays_above_code_that_does() {
    let bundles = fixture_dir().with_file_name("bundles");
    for v in [96, 98, 99] {
        let hbc = bundles.join(format!("exports_that_run.v{v}.hbc"));
        let js = decompile(&hbc).unwrap_or_else(|e| panic!("v{v}: {e}"));
        let at = |text: &str| {
            js.find(text)
                .unwrap_or_else(|| panic!("v{v}: no `{text}` in\n{js}"))
        };
        let order = ["export const status", "\"merged\"", "export const both"].map(at);
        assert!(order.is_sorted(), "v{v}: {order:?} in\n{js}");
        assert!(at("\"merged\"") < at("export const plain"), "v{v}:\n{js}");
        // v98 and v99 put the `undefined` there themselves.
        if v == 96 {
            assert!(at("const later =") < at("export const early"), "v96:\n{js}");
        }
    }
}

// A literal closes below the imports its last value needs, and stays above a load that
// runs in place.
#[test]
fn a_literal_closes_past_imports() {
    let bundles = fixture_dir().with_file_name("bundles");
    for v in [96, 98, 99] {
        let hbc = bundles.join(format!("literal_past_imports.v{v}.hbc"));
        let js = decompile(&hbc).unwrap_or_else(|e| panic!("v{v}: {e}"));
        for line in [
            "height: this.asset.height, uri, scale: obj2.pick(this.asset.scales, ratio.ratio) };",
            ".name = ",
        ] {
            assert!(js.contains(line), "v{v}: no `{line}` in\n{js}");
        }
        let literal = js.find("{ size: global.size").expect("the literal");
        let load = js.find("require(\"module_4\")").expect("the load");
        assert!(literal < load, "v{v}: the load is first in\n{js}");
    }
}

// `import("./x")` is a call of Metro's `asyncRequire` with the list of bundles; the app's own
// use of that function is what it is.
#[test]
fn a_dynamic_import_is_one() {
    let bundles = fixture_dir().with_file_name("bundles");
    for v in [96, 98, 99] {
        let hbc = bundles.join(format!("dynamic_imports.v{v}.hbc"));
        let js = decompile(&hbc).unwrap_or_else(|e| panic!("v{v}: {e}"));
        for line in [
            "return import(\"HomeScreen\" /* 3 */);",
            "return import(\"./screens/Settings\" /* 4 */);",
            "[import(\"HomeScreen\" /* 3 */), import(\"SettingsScreen\" /* 4 */)]",
            ".prefetch(3, dependencyMap.paths)",
            "return asyncRequire(arg0, arg1);",
        ] {
            assert!(js.contains(line), "v{v}: no `{line}` in\n{js}");
        }
        let last = js.split("=== Module 5").nth(1).expect("the last module");
        let own = last.split("// ===").next().unwrap_or_default();
        assert!(
            !own.contains("import *"),
            "v{v}: the loader is left in\n{own}"
        );
    }
}

// A module's variable that holds `this` is not left with the name `self`: a module declares
// nothing under a global's name, and reading it threw.
#[test]
fn a_module_variable_holding_this_is_declared() {
    let bundles = fixture_dir().with_file_name("bundles");
    for v in [98, 99] {
        let hbc = bundles.join(format!("module_keeps_this.v{v}.hbc"));
        let js = decompile(&hbc).unwrap_or_else(|e| panic!("v{v}: {e}"));
        for line in [
            "let self2, self_2;",
            "          self_2 = self;",
            "    for (let iter = self_2; iter; iter = iter.next) {",
        ] {
            assert!(js.contains(line), "v{v}: no `{line}`");
        }
    }
}

// The same where hermesc worked part of the constructor out, or the constructor makes a
// function that reads `this`. A `Reflect.construct` that does anything else stays.
#[test]
fn an_inlined_subclass_constructor_worked_out_ahead_is_a_new() {
    for v in [98, 99] {
        let text = |name: &str| {
            let hbc = fixture_dir().join(format!("{name}.v{v}.hbc"));
            decompile(&hbc).unwrap_or_else(|e| panic!("v{v}: {e}"))
        };
        let js = text("inlined_derived_more");
        for line in [
            "= new Card(arg0);",
            "= new Cash(arg0);",
            "= new Feature(\"one\");",
            "= new Feature(\"three\");",
            "= new Trial(\"a\", \"first\");",
            "= new Trial(\"b\", \"second\", true);",
            "= new Walk(list, fn);",
            "= new Bad(\"a comment\");",
            "= new Row({ id: the_id, label: the_label, list: the_list, by: the_by });",
        ] {
            assert!(js.contains(line), "v{v}: no `{line}`");
        }
        assert!(!js.contains("Reflect.construct("), "v{v}");
        let js = text("inlined_derived_not");
        assert_eq!(js.matches("= Reflect.construct(").count(), 8, "v{v}");
    }
}

// A module a factory loads only where a branch goes is loaded there: an import always loads.
#[test]
fn a_module_behind_a_branch_is_loaded_there() {
    let bundles = fixture_dir().with_file_name("bundles");
    for v in [98, 99] {
        let hbc = bundles.join(format!("conditional_modules.v{v}.hbc"));
        let js = decompile(&hbc).unwrap_or_else(|e| panic!("v{v}: {e}"));
        for line in [
            "  module.exports = require(\"module_1\");",
            "  module.exports = require(\"module_2\");",
            "const name = global.mode.bind || require(\"module_4\").name;",
            "import * as _mod5 from \"module_5\" /* 5 */;",
            "import * as _mod6 from \"module_6\" /* 6 */;",
        ] {
            assert!(js.contains(line), "v{v}: no `{line}`");
        }
        assert_eq!(js.matches("\nimport ").count(), 2, "v{v}");
    }
}

// A subclass's constructor hermesc inlined is `new C(...)` again, whatever it does around
// `super`, and a `Reflect.construct` that is not all of the constructor stays.
#[test]
fn an_inlined_subclass_constructor_is_a_new() {
    for v in [98, 99] {
        let hbc = fixture_dir().join(format!("inlined_derived_new.v{v}.hbc"));
        let js = decompile(&hbc).unwrap_or_else(|e| panic!("v{v}: {e}"));
        for line in [
            "= new Stamp();",
            "= new Label(\"wide\", 7);",
            "= new Counted(3);",
            "= new Field();",
            "= new Own(2);",
            "= Reflect.construct(Object.getPrototypeOf(Own), [\"other\"], Own);",
        ] {
            assert!(js.contains(line), "v{v}: no `{line}`");
        }
        assert_eq!(js.matches("Reflect.construct(").count(), 1, "v{v}");
    }
}

// `try { if (!x) return; … } finally { F }`: F, copied to both ways out, is one `finally`, not a
// `catch` with a copy behind each. And `try { return f() === true; }` is not cut at the call,
// nor a `return { … }` put behind a label.
#[test]
fn a_try_with_several_ways_out_reads_as_written() {
    for v in [96, 98, 99] {
        let hbc = fixture_dir().join(format!("try_ways_out.v{v}.hbc"));
        let js = decompile(&hbc).unwrap_or_else(|e| panic!("v{v}: {e}"));
        let at = js.find("function staysAFinally").expect("the function");
        let next = js.find("function catchInAFinally").expect("the function");
        assert!(js[at..next].contains("} finally {"), "v{v}: no `finally`");
        let test = "return fn(\"a\") === true;";
        assert!(js[at..].contains(test), "v{v}: no `{test}`");
        let both = js.find("function catchInAFinally").expect("the function");
        let next = js.find("function testsTheLast").expect("the function");
        assert!(
            js[both..next].contains("} finally {"),
            "v{v}: no `finally` around a `catch`"
        );
        let why = js.find("function saysWhy").expect("the function");
        assert!(!js[why..].contains("label0"), "v{v}: a label for a literal");
    }
}

// Each `finally` of these generators once, in place: printed as its copies, a `.return()` runs
// none, and a way out of two of them runs one twice.
#[test]
fn a_generators_finallys_read_as_written() {
    let hbc = fixture_dir().join("try_ways_out_async.v96.hbc");
    let js = decompile(&hbc).expect("decompiles");
    for (name, next, cleanup, finallys) in [
        ("function* stream(", "globalThis.note = ", "obj.calls.a", 3),
        ("function joined(", "globalThis.form = ", "tidy();", 3),
    ] {
        let at = js.find(name).unwrap_or_else(|| panic!("no {name}"));
        let end = js[at..].find(next).unwrap_or_else(|| panic!("no {next}"));
        let body = &js[at..at + end];
        assert_eq!(body.matches("} finally {").count(), finallys, "{body}");
        let once = 1 + usize::from(name.contains("joined"));
        assert_eq!(body.matches(cleanup).count(), once, "{body}");
    }
}

// A `return` out of several `finally`s, and a side that knows what the `finally` reads from a
// variable: each `finally` prints once.
#[test]
fn nested_finallys_of_a_generator_read_as_written() {
    let hbc = fixture_dir().join("finally_sides.v96.hbc");
    let js = decompile(&hbc).expect("decompiles");
    for (name, next, finallys) in [
        ("function* two(", "globalThis.three = ", 2),
        ("function* three(", "globalThis.caught = ", 3),
        ("function* between(", "globalThis.known = ", 2),
        ("function decode(", "globalThis.a = ", 3),
    ] {
        let at = js.find(name).unwrap_or_else(|| panic!("no {name}"));
        let end = js[at..].find(next).unwrap_or_else(|| panic!("no {next}"));
        let body = &js[at..at + end];
        assert_eq!(body.matches("} finally {").count(), finallys, "{body}");
    }
}

// A `finally` no `.return()` can reach has no copy for one: it is a `finally` all the same.
#[test]
fn a_finally_nothing_stops_reads_as_written() {
    for v in [98, 99] {
        let hbc = fixture_dir().join(format!("finally_unstopped.v{v}.hbc"));
        let js = decompile(&hbc).unwrap_or_else(|e| panic!("v{v}: {e}"));
        assert_eq!(js.matches("} finally {").count(), 4, "v{v}: {js}");
    }
}

// The prototype hermesc reads for a `new` is not the app's, and a test for null that guards
// copies doing nothing is ours.
#[test]
fn a_new_and_a_for_in_leave_no_line_behind() {
    for v in [96, 98, 99] {
        let hbc = fixture_dir().join(format!("leftover_lines.v{v}.hbc"));
        let js = decompile(&hbc).unwrap_or_else(|e| panic!("v{v}: {e}"));
        let reads = js.lines().filter(|l| l.ends_with(" = Box.prototype;"));
        assert!(reads.count() <= 1, "v{v}: {js}");
        assert!(!js.contains("RangeError.prototype"), "v{v}: {js}");
        // `count`'s: a variable it copies has no value before the loop.
        assert_eq!(js.matches("!= null) {").count(), 1, "v{v}: {js}");
    }
}

// A Babel class with async methods: each entry of its method list gets its function
// after the list has it, and the class prints whole all the same.
#[test]
fn a_babel_class_with_async_methods_prints_as_one() {
    let bundles = fixture_dir().with_file_name("bundles");
    for v in [98, 99] {
        let hbc = bundles.join(format!("async_class_methods.v{v}.hbc"));
        let js = decompile(&hbc).unwrap_or_else(|e| panic!("v{v}: {e}"));
        for line in [
            "class Store {",
            "  load() {",
            "  both() {",
            "  static make() {",
            "class _Under {",
            "  get() {",
        ] {
            assert!(js.contains(line), "v{v}: no `{line}`");
        }
        assert!(!js.contains("value: null"), "v{v}: an entry is left");
    }
}

fn has_lines(name: &str, versions: &[u32], lines: &[&str]) {
    for v in versions {
        let js = decompile(&fixture_dir().join(format!("{name}.v{v}.hbc"))).expect("decompiles");
        for line in lines {
            assert!(js.contains(line), "{name} v{v}: no `{line}` in\n{js}");
        }
    }
}

// The properties a v96 literal gets one by one are in it; an assignment after it is not.
#[test]
fn a_literals_own_stores_are_in_it() {
    has_lines(
        "literal_own_stores",
        &[96],
        &[
            "const obj = { first: 1, size: num, name: value, last: str2 };",
            "return { k: 1, inner: obj2, z: num };",
            "const obj = { a: num };\n      closure_0.use(obj);\n      obj.b = ",
            "obj.y = num;",
        ],
    );
}

// A method whose arguments hold a literal is called on its object, and only where nothing
// changes places.
#[test]
fn a_method_goes_back_to_its_call() {
    has_lines(
        "method_calls",
        &[96, 98, 99],
        &[
            "return arg0.post({ url: arg1.make(body), body });",
            "return arg0.post([fn(1)], { k: fn(2) });",
            "return arg0.post({ k: arg0.post([fn(3)], 1) }, fn(4));",
            "return arg0.post(obj);",
            // What the app has between, its own order, another object.
            "return post.call(arg0, obj);",
            "return post.call(arg0, tmp2, tmp);",
            "return post.call(arg1, [fn(13)]);",
        ],
    );
}

// A number key is a property of its own, not a slot of the literal's shape.
#[test]
fn a_number_key_is_not_a_slot() {
    has_lines(
        "number_keys",
        &[96, 98, 99],
        &[
            "[0] = 7;",
            "[1] = 5;",
            "0: 6",
            "P: 0, 0: \"P\", Q: 1, 1: \"Q\"",
        ],
    );
}

#[test]
fn a_babel_async_functions_defaults_are_parameters() {
    has_lines(
        "defaults_in_babel_async",
        // The helper's own code is inlined on v98 and v99, and stays.
        &[96],
        &[
            "_send(arg0, arg1, flag = false, num = 7) {",
            "_options(arg0, tmp = {}, tmp3 = make()) {",
            "_byHand(arg0, arg1) {",
        ],
    );
}

#[test]
fn defaults_above_which_something_stands_are_parameters() {
    has_lines(
        "defaults_left_babel",
        &[96, 98, 99],
        &[
            "below(num = 100) {",
            "outer(arg0 = true) {",
            ".make(arg0.size || ",
            "unread() {\n",
            // Inside an expression.
            "insideObject(arg0 = ",
            "insideLength(arg0, length = arg0.length) {",
            "insideAfter(arg0) {",
            // Below a pattern.
            "pattern(arg0, { p, q }, nowResult = ",
        ],
    );
    has_lines(
        "defaults_left",
        &[98, 99],
        &[
            "pattern(arg0, { p, q }, nowResult = ",
            "first({ p, q = 2 }, nowResult = ",
            "outer(arg0 = true) {",
            "hand(arg0, arg1) {",
        ],
    );
}
