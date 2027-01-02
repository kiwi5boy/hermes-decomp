# Log: speed, the gate and its checks

Finished work, most recent first, moved here from [STATUS.md](../../STATUS.md) on 2026-12-31. Each entry is as it was
written then: "above", "below" and the numbers are of its own date.

## 2027-01-02

- **A function that uses another module fails the gate** (`wip/module-targets`). The input comparison took a module for anything, so a swapped import went unseen. `module_check.py`
  gives both sides the module's id: in the app each loader call is followed from the factory's parameter, and a variable only ever set to one module; in ours each use of an
  import is compiled as a global `mod$N`. None of about 153,000 functions in the nine apps uses another module. 81 rows of the first measurement were read or explained by
  script: like functions paired in the wrong order, and four worklets. With two imports swapped in 2,146 modules it finds 1,293; 828 of the rest use them only while the module loads,
  which it leaves out, and 25 are missed.

- **The input comparison knows which module an `import(…)` loads** (`wip/import-targets`). The app passes `dependencyMap[8]` and the recompile check's wrapper passed `0`,
  so each of the 1,141 rows about them said nothing. The wrapper now reads the module off a list of its own, as the app does, and `input_check.py` puts the module's id
  in place of the index on both sides (the app's lists as `loader_check.py` reads them). All 1,141 rows go, no new one in any app, and four work counts of Discord with them.
  With a wrong id planted in every import, all are seen in the other six apps that have any; in Discord all but 10 of 908: three stand in a module's body, which
  this check leaves out, and seven are in functions it did not flag. The path as written, which some apps pass too, is left to the lost text.

## 2027-01-01

- **The input comparison sees more of what a function does** (`wip/input-check-deeper`): what it tests, returns, throws and puts at a key, which parameter it uses,
  and what JSX gets. Of 280 planted mistakes in each app it finds 120 in Rocket.Chat and 121 in Mattermost, 101 before in each. It is still weak on local variables
  (10 and 8 of 40). Rows 9,884 to 7,699: 1,016 new, 3,201 gone. No wrong code found in the new ones: the 558 `param` rows were checked by script, most others read
  as listed, and 79 `call` and `new` rows of Status, minified, only skimmed. The order lists lose 6 rows and gain one, a false alarm: Expensify 7299 `F82590` is paired with
  another function's stretch (`TabBarItemInternal`).
- **A decompile that never ended** (`wip/inlined-new-hang`), in `feat/s3` since `4c819a5`. The table of captured variables that matching an inlined `new` needs was
  filled by a parallel loop when a body first asked for it, itself inside a parallel loop: a core waiting for its part took up another body, asked again and
  waited for itself. It is filled before the bodies are matched now. CoachRX 2.1.233, five at a time: 3 of 20 runs hung before, none of 20 after, same output.
- **Dead code, one variable hook, and the environment plan in stages** (`wip/tidy-one`), output byte-identical in the nine apps, about 630 lines fewer.
  `analysis/liveness.rs` and a closure-naming step that did nothing are gone, and seven helpers that had a second copy have one. The tree walks call
  `visit_var` with where the variable stands (`VarAt`: read, store, `let`, class name), so 42 visitors override one method instead of three. They were kept as
  they were: most see the name of a `let` but not of a class. `plan_env_levels` (1,097 lines in `ir_gen.rs`) is `pipeline/env_plan/`: the entry and the shared
  functions, the walks up the scopes, the functions placed with their creator, and the accesses.
- **Work repeated per block, per nesting level or per function** (`wip/speed-three`), output byte-identical in the nine apps: Status 68 s to 60 s, Discord 74 s
  to 68 s, each alone. In Status's function 273: dominators were a set of blocks per block, and predecessors a scan of every block (3.2 s, now 0.01 s); the
  environment state of 2,300 registers was copied into each of 2,939 blocks; the outer slot names were added again for each nested function (23 s of processor
  time in W17, now 2 s); array patterns and reads after a body copied statements or sets per level. In Discord: slot names walked every decided scope for
  some blocks (1.05 s to 0.43 s a call, two calls), W16g's plan every block scope for each function (1.7 s to 0.1 s), and W16j, W11, SC2c and the copies' names now read the bodies on all cores.
- **Three steps that repeated themselves** (`wip/speed-two`), output byte-identical in the nine apps: Status 88 s to 71 s, Discord 81 s to 73 s. The table of
  every module's import name was built again for each module printed (129 s of processor time in Discord). The start of a block was searched for backwards
  from every `CreateThis` in it (18,500 in Status's function 273, 7.8 s). Nested sequences copied their statements at each level on the way to statements (11 s).
- **Methods called without their object** (`wip/detached-calls`): the input comparison took the object itself and no `this` for the same receiver, so it was blind
  to `o.m(x)` for `m(x)`. It lists one now (`WITHOUT ITS OBJECT call .m`) where the app makes more calls of that name without `this` and ours more on the object.
  Imports are left out. On the output before the fix it names 782 functions, after it 17 in Discord, calls of what `await import(…)` gave: the app's
  generator gets that through a parameter, which looks like any value.
- **What the app does in a loop and ours does outside it** (`wip/loop-headers`): the input comparison was blind to a read moved before its loop, since what
  it reads is the same. It now counts reads, sums, tests and calls by name in and out of each function's loops, and lists one the app does more often inside
  where ours does more outside (`IN A LOOP read .tag`). On the output before the loop fix it names 9 more rows in Rocket.Chat and 6 in Equinox, all of them the
  fault. 63 rows are left in the nine apps, each looked at and none wrong: sums hermesc moves out of our loop, a pair's second half read on the way out, a
  worklet's object of copies.

## Settled: read, nothing to fix

- **The `lost` lists:** read for all seven apps, the rows whose text is elsewhere in the module by group and sample. What is left is
  harmless: enum tables printed as one object, pieces of a joined string, `fn.call(obj, …)`, places in a module's import list, and
  code the app cannot reach.

## 2026-12-31

- **The full check compares which calls are in a `try`** (`wip/try-ends`): `calls in a try` rows in the work counts, from `disasm --tries`. 129 rows
  at the start. In 80, the app has an empty `finally {}`, which we leave out (matched by script). About 30 of the other 49 were looked at:
  those traced are mostly module loads printed as imports, and a few compiler copies. The rest are not read, six async functions among them.
- **The input comparison sees more, with less noise** (`wip/input-check-more`): it compares what a `typeof` tests and the
  `this` an `.apply` hands on, and says when ours does one operation twice in place of two. `f.call(x)` counts as `f(x)`,
  which was most of the v96 lists. Of 160 mistakes planted in Rocket.Chat and in Mattermost it finds 106 and 104; it found
  37 and 36. Most of what it still misses are two local variables swapped (7 and 6 of 40 found). The lists go from 15,705
  rows to 10,143. Of the 339 new ones 156 were read, none of them wrong code; the other 183, unnamed functions paired with a
  neighbour, were sampled.
- **Printing a very large module** (`wip/print-speed`), output byte-identical in the nine apps: Status's module 15, 18 MB of text, searched each
  line for every name still undeclared, and the whole text for every name it owns. Status's codegen 25 s to 5.6 s, 99 s to 80 s in all.
- **Nested loops no longer double the work** (`wip/separate-speed`), output byte-identical in the nine apps: `merged_locals.rs`, new in
  `wip/names-apart-early`, walked each loop's body twice, 2^d for loops d deep. BlueWallet 195 s to 15 s; alone, Expensify takes 54 s, Discord
  80 s and Status 99 s. Compare the decompile times in `<label>.times.tsv` before a merge: this one was missed.
- **A faster full gate** (`wip/check-speed`), every row file unchanged: the nine apps' step takes 581 s instead of 878 s. The recompile step
  listed the modules by decompiling the whole app again; `modules --ids` reads them from the entry function. The input comparison takes a
  function's differences once, not once per operation. Recompile step: Expensify 385 s to 78 s, Discord 306 s to 107 s.
- **The full check compares what each operation works on** (`wip/input-check`): `scripts/measure/input_check.py`, from the compile the recompile
  check does anyway; lists in `scripts/build/inputs/` (`inputs.sh`), tests in `input_test.py`. Of 60 wrong variables planted in CoachRX 233's output it
  finds 51, the work counts none. The lists start at 15,705 rows, sorted by kind before, few read one by one. The recompile step got faster with it:
  functions that cannot match are not scored, and the two compiles of a batch overlap (one Status module prints as 18 MB, 56 s a compile).
- **The work counts take our `const require = globalThis.__r;` line as the module's loader** (`wip/own-require-line`), not as a read of `__r`
  that the app lacks: `scripts/measure/recompile_wrap.mjs`, a test in `order_test.py`.

## 2026-12-30

- **The rest of the input comparison was read**, all nine apps, no other fault: 2,531 generators by script, the unexplained ones by eye; about 640
  functions where only one side has a comparison or a sum, some 40 closely and the rest skimmed; about 63,000 module bodies and very long functions,
  leftovers by example. Not compared: Status functions 273 and 635 (602,000 and 794,000 instructions), and functions the script could not pair.
- **Status joins the gate** (`wip/module-return`): all 3,597 modules parse; its first results are its limits. Its four never-set variables are the
  libraries' own unpassed `undefined` and an optional argument. The wrong-variable check walked a function once per merged pair and had not
  finished Status in six minutes; it walks once now, with the same verdicts.
- **Status finishes** (`wip/giant-function`): 98 s and 4.6 GB, where it was stopped at 10 minutes and 30 GB. Its main function has 601,644
  instructions, 7,368 registers and about 18,500 constants, and some twelve steps walked the function, or copied a table of its names, once
  per name, branch or nested function. They now do it once. The output of the eight apps of the gate is byte-identical. New log:
  `--log stages=trace` prints a slow function's stages as they start.
- **Mattermost joins the gate, CoachRX 230 is back**: three v96 apps in place of one.
- **Code out of order is a list, not a ceiling** (`wip/order-list`, `scripts/build/out_of_order/`): each row has its module, function and
  the app's order, so a new one no longer passes in the place of a fixed one. The same rows as the counts had, 473 in seven apps; few read.

## 2026-12-29

- **The order check** (`wip/order-check-names`) keeps names past an `if`, knows `new`, and no longer compares two different
  functions. Out of order on the same output: 577 → 450 in the six apps, limits lowered to match.
- **The full gate in half the time** (`wip/gate-speed`): 12.5 min to 5 (6.5 when the decompiler has to be built). The bundles run side by side, a bundle's
  checks together, and one compile of the output feeds the lost text and the work counts. Every result file is the same. Cores are the limit now, not memory
  (15 GB at the peak); each step's seconds are in `target/ratchets/<label>.times.tsv`.

## 2026-12-28

- **Speed** (`wip/speed-discord`, `d0b0562`), output byte-identical: nine passes run in parallel or no longer repeat
  work. Discord 90 s to 75 s on the quick build.

## 2026-12-27

- **Speed** (`wip/speed-serial-passes`, `wip/speed-allocator`), output unchanged: CoachRX 233 28.5 s to 12.6 s, Discord 188 s to 65 s.
- **Short-circuit shapes left from G3d** (`(a && b || c) && d`, also in a loop): checked, right on v96, v98 and v99.
- **Plans archived:** finished stages moved to `done/`, open parts kept under the old names.

## 2026-12-26

- **Samples for large-app regressions** (`e03c9b2`), and ratchet rows by variable, not name (`649abd1`).
- **Package names for modules:** measured, not worth building; about half of 44 sampled labels were wrong.

## 2026-12-25

- **Recompile check** (`wip/recompile-check`): `recompile_check.py`, now in the gate.

## 2026-12-23 and earlier

- **Speed, output byte-identical** (23 and 24): Discord about 58 → 6 min, `d875afe` to `f35e2eb`.
