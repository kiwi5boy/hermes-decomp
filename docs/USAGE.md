# CLI reference

Binary: **`hermes-decomp`**. Input: a `.hbc` or React Native `.bundle`. `<command> --help` lists every flag.

## Common flags

| Flag | Description |
|---|---|
| `--layout <auto\|legacy\|modern>` | File header layout (default: `auto`) |
| `--function-layout <auto\|legacy16\|modern12>` | Per-function header layout (default: `auto`) |
| `--format-version <N>` | Override detected HBC bytecode version |
| `--cache-dir <DIR>` | Keep analysis caches here instead of next to the input (or `HERMES_DECOMP_CACHE_DIR`) |
| `--log <SPEC>` | Tracing, as an `env_logger` filter (`debug`, `modname=trace,closure=debug`). Overrides `RUST_LOG` |

`cascade` takes only `--format-version` of the first three; `create` and `asm-check` take none.

Log targets: `modname`, `require`, `closure`, `pipeline`, `timing`, `slotname`, `renames`, `decl`, `hoist`,
`ipa`, `cascade`, `depmap`, `genlift`, `supers`. `timing=debug` prints each pass's time and a sorted
summary; `timing=trace` adds the 20 slowest functions per pass; `stages=trace` prints a slow function's stages
as they start.

## Commands

### Info / versions

```bash
hermes-decomp info app.hbc
hermes-decomp versions          # HBC opcode tables 40-99
```

### Disasm

```bash
hermes-decomp disasm app.hbc --function 5 --output disasm.txt
# --show-offsets  --no-labels  --no-strings  --info  --literals  --tries
# --literals   also list the strings an object or array literal takes from its table
```

### Decompile

```bash
hermes-decomp decompile app.hbc -o decompiled.js
hermes-decomp decompile app.hbc --function 5
hermes-decomp decompile app.hbc --modules 100-150,200
hermes-decomp decompile app.hbc --module-name "Login*,Auth*"
hermes-decomp decompile app.hbc --exclude-module-name "react*,lodash*"
hermes-decomp decompile app.hbc --from-module 42 --module-depth 3
hermes-decomp decompile app.hbc --deep
hermes-decomp decompile app.hbc --function 5 --json
```

| Option | Effect |
|---|---|
| `--function N` | Fast preview of one function: captures print as `closure_<level>_<slot>`, nested bodies are left out. For the full text use `--modules <id>` |
| `--json` | The IR, not JavaScript. With `--function N`, from the whole-program IR |
| `--deep` | More naming passes: more real names instead of `argN`, slower. Never replaces a name already found |
| `--stable` | Names that stay the same across builds, and no module id comments, for smaller diffs |
| `--show-offsets` | `// @001c` over each statement with one certain place in its function; the rest have none (`disasm` shows all) |
| `--assembly` | The file's sections, and those offsets, counted in the file, in the margin |
| `--cascade <file>` | Apply confirmed name proposals (see **Cascade**). Never uses the cache |
| `--no-cache` | Neither read nor write the cache |

Also: `--resolve-closures`, `--expand` / `--expand-depth N`, `--no-strings`, `--no-propagate`,
`--no-simplify`, `--no-structure`, `--check-dead-code`.

Full-bundle `decompile` and runs with `-o` print **progress on stderr**.

**Analysis cache:** the first run writes `<input>.hdcache` next to the file (~0.2s reloads later).
Keyed by SHA-256(bytecode) **and** SHA-256(binary). Delete it or pass `--no-cache` to force a
rebuild. In a `--cache-dir`, entries are `<input name>-<hash of its full path>.hdcache`, safe to share
between processes; a moved input gets a new one.

### Explore / analyze

```bash
hermes-decomp tui app.hbc
hermes-decomp tui app.hbc --input2 app_v2.hbc   # split-view diff
# --diff-code

hermes-decomp bin-diff v1.hbc v2.hbc            # --diff-code
hermes-decomp xref app.hbc --query "loginWithToken"
hermes-decomp xref app.hbc --query 42 --kind function
hermes-decomp xref app.hbc --query "Compliance" --exact   # this entry only, case included
hermes-decomp xref app.hbc --all --json                   # every reader of every string

hermes-decomp graphviz app.hbc --function 5 --open
hermes-decomp callgraph app.hbc
hermes-decomp callgraph app.hbc --function 42 --depth 3 --dot > calls.dot

hermes-decomp extract app.hbc -o modules/       # --no-strings
hermes-decomp modules app.hbc --limit 50      # --ids: no names or exports, no decompile
hermes-decomp deps app.hbc --module 0 --depth 3

hermes-decomp dump app.hbc --kind strings
hermes-decomp dump app.hbc --kind obj-shapes --json
# kinds: strings, functions, cjs-modules, regexp, obj-shapes,
#   function-sources, string-kinds, sections, big-int, array-buffer

hermes-decomp closures app.hbc --function 5
hermes-decomp debug app.hbc --vars    # also --scopes, --callees
```

`xref` tags each reader of a string: `operand`, `object-key`, `object-value`, `array-element`,
`switch-case` or `function-name`; of a function: `creates` or `calls-direct`. Without `--exact` the
query is a case-insensitive substring.

`--json` works on `xref`, `bin-diff`, `callgraph`, `modules`, `deps`, `closures`, `dump`, `secrets` and
`decompile`. `modules --json` stops at `--limit`, with the total count; `deps --json` adds the dependents.

### Cascade (offline name proposals)

A reader (human or model) proposes names; the bytecode decides which are applied. No network.
After the CASCADE paper (arXiv 2507.17691).

```bash
hermes-decomp cascade extract app.hbc -o candidates.json      # functions worth naming
# ... write proposals.json from candidates.json ...
hermes-decomp cascade verify app.hbc proposals.json           # report what the bytecode confirms
hermes-decomp decompile app.hbc --cascade proposals.json -o out.js
```

A rejected proposal changes nothing. The file is tied to the bundle it was made for.

### Secrets / Frida

```bash
hermes-decomp secrets app.hbc
hermes-decomp secrets app.hbc --json --show-full

hermes-decomp frida-hooks app.hbc --module 42 -o ./hooks
hermes-decomp frida-hooks app.hbc --module 42 --export "login,logout" -o ./hooks
# writes before.js / after.js / agent.js / run.sh
```

### Bytecode write path (not JS recompilation)

HASM = our disasm dialect. Patches the binary. Does **not** recompile decompiled JS.

```bash
hermes-decomp emit-hasm app.hbc --function 5 -o f5.hasm
hermes-decomp asm app.hbc f5.hasm --function 5 -o app_patched.hbc   # edit f5.hasm in between
hermes-decomp asm-check app.hbc --function 5
hermes-decomp patch-function app.hbc --function 5 --hasm f5.hasm -o app2.hbc
hermes-decomp inject-stub app.hbc --function 5 --kind log -o app2.hbc

hermes-decomp patch-string app.hbc --old "done" --new "finished" -o app2.hbc
hermes-decomp patch-string app.hbc --id 42 --new "hello" -o app2.hbc
hermes-decomp add-string app.hbc --value "myNewString" -o app2.hbc      # prints the new id
hermes-decomp add-string app.hbc --value "myProp" --identifier -o app2.hbc
hermes-decomp retarget-string app.hbc --from "H:mm" --to "HH:mm" -o app2.hbc
hermes-decomp retarget-string app.hbc --from-id 5 --to-id 42 -o app2.hbc
hermes-decomp patch-operand app.hbc --at 0xD83E27 --string "black" -o app2.hbc
hermes-decomp patch-operand app.hbc --function 42 --insn-offset 0x1A --string-id 72 -o app2.hbc

hermes-decomp regexp-set app.hbc --index 12 --donor donor.hbc -o app2.hbc   # --donor-index N
hermes-decomp regexp-repoint app.hbc --function 42 --insn-offset 0x1A --index 7 -o app2.hbc

hermes-decomp create --version 96 -o tiny.hbc
hermes-decomp create --version 98 --string global --string "héllo" -o tiny98.hbc
```

Legacy (HBC 96 and below) and modern files (97 and above) are both supported, checked on real Hermes
VMs. Where a target can be named two ways (`--at` or `--function` + `--insn-offset`, `--old` or `--id`),
give exactly one. A patched file that reparses may still not run: see [VM_CHECKS.md](VM_CHECKS.md).

| Command | Notes |
|---|---|
| `asm`, `patch-function` | `.handler <start>, <end>, <target>` lines carry a function's try/catch: they can move, not be added or removed, and a resize without them is refused. A resize of a function with debug info needs `--allow-stale-debug-info`, which drops its line numbers |
| `inject-stub` | Moves handlers and line numbers itself. Refuses a function whose frame is too small and cannot grow |
| `patch-string` | In place at the same length, unless another string shares the storage; otherwise rebuilds the string table |
| `add-string` | Existing ids do not change. `--identifier` for property and symbol names. A value already there is added again, with a note |
| `--unpacked-strings` | On `patch-string` and `add-string`: every string gets its own storage (a larger file) |
| `retarget-string` | Makes one entry resolve to another's value, for every instruction that uses it. No rebuild |
| `patch-operand` | One string operand of one instruction. The string must exist and its id must fit the operand. `--operand-index` where there are several |
| `regexp-set` | Takes compiled bytecode from a donor file. `.source` and `.flags` keep the old text: fix with `add-string` + `patch-operand` |
| `regexp-repoint` | Points one `CreateRegExp` at another existing entry. Copies `.source` and `.flags` if another instruction uses that entry |

Both regexp commands refuse a pattern with fewer capture groups than the old one. To make a donor (any of
v96, v98 and v99 will do):

```bash
echo 'var re = /^nope-(\d+)$/i; print(re.test(""));' > donor.js
hermesc -emit-binary -out donor.hbc donor.js
hermes-decomp dump donor.hbc --kind regexp          # entry 0 is the pattern, decoded
```

### Self-update

```bash
hermes-decomp update --check
hermes-decomp update --install
hermes-decomp update --version v0.1.7
```

Optional: `HERMES_DECOMP_UPDATE_CHECK=1` for a one-line notice when a newer release exists.
