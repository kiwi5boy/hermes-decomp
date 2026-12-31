//! Where the analysis cache goes: next to the input, or in the folder that
//! `--cache-dir` or `HERMES_DECOMP_CACHE_DIR` names.

use std::path::{Path, PathBuf};
use std::process::Command;

fn command(input: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_hermes-decomp"));
    c.arg("modules").arg(input);
    c.env_remove("HERMES_DECOMP_CACHE_DIR");
    c
}

fn run(c: &mut Command) {
    let out = c.output().expect("the CLI runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|d| {
            d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

// Two inputs called `app.hbc`, in folders of their own.
fn inputs(root: &Path) -> [PathBuf; 2] {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../hbc-decomp/tests/fixtures");
    ["plain", "calls"].map(|fixture| {
        let dir = root.join(fixture);
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("app.hbc");
        std::fs::copy(fixtures.join(format!("{fixture}.v96.hbc")), &input).unwrap();
        input
    })
}

fn scratch(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("hdcache-dir-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

#[test]
fn the_cache_is_next_to_the_input_by_default() {
    let root = scratch("default");
    let [plain, _] = inputs(&root);
    run(&mut command(&plain));
    assert_eq!(
        names(plain.parent().unwrap()),
        ["app.hbc", "app.hbc.hdcache"]
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_cache_folder_holds_an_entry_per_input() {
    let root = scratch("folder");
    let [plain, calls] = inputs(&root);
    let by_flag = root.join("by").join("flag");
    let by_env = root.join("env");

    // The flag wins over the variable, and the folder is made.
    run(command(&plain)
        .env("HERMES_DECOMP_CACHE_DIR", &by_env)
        .arg("--cache-dir")
        .arg(&by_flag));
    assert_eq!(names(&by_flag).len(), 1);
    assert!(!by_env.exists());

    // Several processes at once, two inputs of one name: an entry each, whole,
    // and no temporary file left.
    let children: Vec<_> = [&plain, &calls, &plain, &calls]
        .iter()
        .map(|i| {
            command(i)
                .env("HERMES_DECOMP_CACHE_DIR", &by_env)
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    let entries = names(&by_env);
    assert_eq!(entries.len(), 2, "{entries:?}");
    assert!(entries
        .iter()
        .all(|n| n.starts_with("app.hbc-") && n.ends_with(".hdcache")));

    // A later run reads its entry.
    let out = command(&calls)
        .env("HERMES_DECOMP_CACHE_DIR", &by_env)
        .args(["--log", "debug"])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(log.contains("[cache] hit"), "{log}");

    // Nothing was written beside the inputs.
    for input in [&plain, &calls] {
        assert_eq!(names(input.parent().unwrap()), ["app.hbc"]);
    }
    std::fs::remove_dir_all(&root).unwrap();
}

// `--ids` lists the same modules as the full listing, and leaves no cache.
#[test]
fn ids_alone_are_the_full_listings() {
    let root = scratch("ids");
    let bundle = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../hbc-decomp/tests/fixtures/bundles/shared_module_names.v98.hbc");
    let input = root.join("app.hbc");
    std::fs::copy(bundle, &input).unwrap();

    let modules = |ids: &[&str]| {
        let out = command(&input).arg("--json").args(ids).output().unwrap();
        assert!(out.status.success());
        let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let modules = doc["modules"].as_array().unwrap().clone();
        modules
            .iter()
            .map(|m| ["module_id", "function_id", "dependencies"].map(|k| m[k].clone()))
            .collect::<Vec<_>>()
    };
    let ids = modules(&["--ids"]);
    assert_eq!(names(&root), ["app.hbc"]);
    assert_eq!(ids.len(), 9);
    assert_eq!(ids, modules(&[]));
    std::fs::remove_dir_all(&root).unwrap();
}
