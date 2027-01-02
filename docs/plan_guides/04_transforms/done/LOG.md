# Log: what the output prints

Finished work, most recent first, moved here from [STATUS.md](../../STATUS.md) on 2026-12-31. Each entry is as it was
written then: "above", "below" and the numbers are of its own date.

## Settled: read, nothing to fix

- **Calls and stores in another order than the app's:** read on 2026-12-29 (Done, statement order). What is left is by design, or two
  like functions compared. The limits are in the table above.

## 2027-01-01

- **A method goes back to its call, and a dynamic import is one** (`wip/method-calls`).
  - *Calls.* `post = http.post; request = { url: urlOf(id) }; post.call(http, request)` is `http.post({ url: urlOf(id) })`. The bytecode reads the method before the
    arguments; the inliners keep a literal on its own line, and the read may not pass a call in it. `objects/method_calls.rs` puts the values that hold the read up into the
    call, each in its turn by the inliners' own rule (`eval_order.rs`), then the method; where that would change the order of anything, all stays. It runs in every
    function after W16h, before and after the literals close. A module the factory itself loads keeps its line, or it would no longer print as an import.
    `f.call(o, …)` lines: 87,420 to 54,285 in the nine apps, and of the ones a script finds fixable 27,875 to 954 (loops, `yield`, methods read by a computed name). The rest have a
    branch or another statement between, are read elsewhere, or are real (`hasOwnProperty.call`). A value an element's tag is read from keeps its line: a call can't be
    written there, and printed as `React.createElement` with no `React` (Discord 17815). Compared function by function with the text before, no call is lost, and but for
    Equinox 861, which makes an empty object earlier, none changed places with another. Fixture `env/method_calls`.
  - *Imports.* `asyncRequire(12600, dependencyMap.paths)` is what Metro makes of `import("./x")`, and prints as `import("Name" /* 12600 */)`, with the path as written where the
    app has it (Expensify's chunks): 1,174 in seven apps. The load of `asyncRequire` and the list of dependencies go where nothing else reads them
    (`module_hoist/dynamic.rs`). hermesc compiles no `import(…)`, so `recompile_wrap.mjs` gives the recompile check Metro's call back. Fixture `bundles/dynamic_imports`.

  Open literals: 18,348 to 17,950, those that waited for a method's read.
- **A number key is not a slot, and literals close** (`wip/literals-close`). Six changes:
  - *Wrong code, in all nine apps.* `o[0] = 7` on `{ a: null }` printed as `o.a = 7`: a store by value with a number key was taken for the literal's slot of that number. 122
    literals had 594 wrong values, most of them TypeScript enums (`{ UNKNOWN: "UNKNOWN" }` for `{ UNKNOWN: 0, 0: "UNKNOWN" }`). `ir/builder/number_keys.rs` finds
    the whole numbers registers hold on every path, and such a store is `o[0] = 7`. Fixture `number_keys`.
  - *v96 literals.* `PutNewOwnById` is only ever a literal's own property, so the store keeps that (`AssignTarget::Member.own`) and W16i gives the literal a `null` for it,
    as v98 does itself (`objects/own_stores.rs`). An assignment after the literal stays one. Fixture `literal_own_stores`.
  - *Imports.* A module load is a call until W16h makes it an import, so a literal would not close past one. The functions W16h changed go through W16i and the
    JSX pass once more. A module loaded in place, behind a branch, still blocks. Fixture `bundles/literal_past_imports`.
  - *JSX.* `<View {...{ style, children }} />`, from a literal folded into an element made before it, prints as attributes and children.
  - *Exports that run code.* `exports.status = { dark: f() }; g()` printed `export const status` below `g()`. It stays above when both run code (`codegen/esm_order.rs`);
    about 180 modules change. An older fault: a closed literal only showed it more often. One that is a function called where it
    stands, and reads a name declared below it, stays below: the app reads `undefined` there, our `let` would throw (Status 1804). Fixture `bundles/exports_that_run`.
  - A JSX attribute `count={…}` no longer makes the pattern that declares `count` a `let`.
  - 11 Mattermost worklets whose source now stands in `factory({ init: { code } })` print their compiled body, as all written that way do. Finding those sources too was
    tried and taken back: 270 bodies more, each reading `this.__closure.x` where the app reads the captured variable.

  Open literals: 51,251 to 18,348, v96 31,058 to 4,994. Compared function by function with the text before, no call
  inside a function changed places with another, but for `jsx(…)`, which only makes an element (its `key` prints first), and `"a_b".split("_")`. Of the rest 14,619 need a name for a value that can't move. Discord's leftover `jsx(…)` calls: 29,807 to 11,781.
- **Parameter defaults that stood below something are in the header** (`wip/defaults-left`). Tests of `arguments[N]` go from 332 to 61 in the nine apps. 192 of them were in
  `async` functions of Babel's: the count of parameters was read off the wrapper, which has none, not off the `function*` inside it (`ClosureContext.declared_by`). One of
  Mattermost's, `_Bi`, had its hand-written test taken for a default by that, and has it back. The others stood inside a larger expression, below a function that reads
  the parameter, below a pattern (`f(a, { p, q }, t = now())`: the pattern is then the parameter, and the native functions' `length` is right), into an outer variable, or
  were made in steps. Each goes up only where nothing it passes can tell. The test of a default nothing reads is gone: its value is not in the bytecode. Left on purpose:
  checks written by hand, defaults built with branches, and calls guarded by "Trying to call a non-function". On v98 and v99 Babel's `async` helper is inlined and the function
  prints as a generator, so the first does nothing there; no app has one. Fixtures `defaults_in_babel_async`, `defaults_left_babel`, `defaults_left`.
- **An import's form says what the app loads** (`wip/import-star`): `import X` is the default export (`importDefault`), `import * as X` is all a module exports (`require`) or its
  namespace (`importAll`). All three printed as `import X`. About 344,000 imports change in the nine apps and nothing else does, but for BlueWallet 1094, which re-exports
  a whole module and now says `export * as pbkdf2 from`. A member of an `importDefault` value is no longer a re-export. `loader_check.py` compares each import's form with the
  bytecode. It follows class constructors and the functions a generator makes now, which it had missed. `import * as X` with `X()` is a whole module that is
  a function (`module.exports = function …`): strict ES modules have no such thing, but the app calls what `require` gives it.
- **Each of Metro's loaders keeps its own import and its own name** (`wip/loader-kinds`). Discord is the one app of the nine that calls more than `require`.
  One module loaded by `require` and by `importDefault` printed as one import, so the default export and all the exports were one variable
  (1,466 places); a call left where the app makes it printed `require` whichever it was; and a library's own loader, bundled inside a module, printed as Metro's
  (Discord 10939, Status 15). The loader now goes with the import from the match to the text. Two variables of one function that hold one module through two
  loaders take the names an import gets (`GuildIcon`, `GuildIconDefault`), or they met as `react = react_mod2`. 1,259 Discord modules and one Status module change, no
  import is lost. `loader_check.py` compares the loaders with the bytecode: 1,555 rows in Discord and 2 in Status before, none in any app now. Fixture `bundles/module_loaders`.
- **A module that only calls `require` inside a literal or a template** (`wip/whole-walks`) kept no names for its factory's parameters: the walk that tells them apart
  didn't look there. It printed `const require = globalThis.__r` and no `import`. In eight Discord modules (354, 399, 1826, 1827, 6379, 7843, 7845, 7847) it was wrong too:
  they call `importDefault`, and we printed `require`, so they got all of a module's exports for its default. 239 modules change in the nine apps, 220 lose the
  `globalThis.__r` line, none loses an import. Of 24 hand-written walks counted, seven skipped something they look for. Five now end in
  `Expression::for_each_child`, which names every kind; the other four of those change no app. `substitute_expr` and the `+` to template step stay as they were, with the reason beside them.
- **A helper put back in place of inlined copies had one scope for two** (`wip/helper-scopes`): a function that calls itself is inlined into itself, and that into
  each caller, which then has two scopes for one callback. The helper B3 built from two such callers has one scope, and both callbacks set the outer flag.
  Discord 2020 (`handleLoadMessages` and four more) did, where `||` hid it; the fixture `env/helper_two_scopes` printed `false` for `true`. Such copies now
  stay where they are. In the nine apps only Discord 2020 changes, but for the numbers in `make_helper<n>`.
- **More inlined subclass constructors are `new X()` again** (`wip/inlined-new-rest`, HBC 98 and later): 98 of the 114 places left in Discord and 3 of the 6 in
  CoachRX 233, about 1,600 lines fewer. What the match did not know: an object argument hermesc took apart (`new EntitlementRecord({ id, skuId: sku_id, … })`; a
  property the constructor never reads is not in the app), a parameter default applied ahead, a local that only stands for another variable or the class, an
  object the constructor makes and stores, and a function it makes that reads `this`. Those functions are now compared body by body
  (`inlined_around.rs`); before, two of one outer shape were taken for the same. Found with it: a constructor that returns from a branch took the caller's
  `return o` along, so the caller returned nothing. No app had it. Fixtures `inlined_derived_more`, `inlined_derived_not` (must stay).
- **A method called without its object got it back** (`wip/detached-calls`): `const { getState } = store; getState()` passes no `this`, and printed
  `store.getState()`, which passes `store`. Three steps wrote the read back into the call: the register inliner (F7), the property chains (F19) and the named
  inliner (W13 and after). `transforms/inline/called_apart.rs` finds such a read for all three, and it stays in its variable, so the text reads as the source
  did: `const { getSnapshot, value } = arg0`, `const [tmp9, tmp10] = useState(…)`. Before W12 the call still shows the `undefined` it passes; after it, a plain
  call of a variable holding a property always passes none, since a real receiver has become `f.call(o, …)`. An import is called that way too,
  `(0, mod.fn)(x)`, and still prints `mod.fn(x)`: what an environment holds, `require(…)` and a helper around it, and the module's own `exports`. So do the
  functions of an `await import(…)`. 863 calls in 782 functions of the nine apps had it; 17 are left, all of an `await import`. Whether any called function used
  the `this` it got was not read. Fixture `env/called_apart`.
- **Reads at the top of a loop ran once** (`wip/loop-headers`): a loop whose first block both reads and tests (`buf = list[i]; if (!isBuffer(buf)) break`)
  printed the reads before the `while` when it had two or more ways out besides, so every pass worked on the first value: Buffer's `concat` gave
  `12|12|12` for `12|3|45`. `recover_loop` (`structure/loops.rs`) kept them inside only with one other way out; the limit is gone. 149 loops in the nine
  apps took that path, and print `while (true)` with the reads inside now: React's commit, unwind and error walks, lodash's `isMatch`, React
  Navigation's links, inflate, a red-black tree. Not every one was wrong before. Found by one row of Expensify's input list. Fixture `env/loop_reads`.
- **Array patterns only of lists** (`wip/index-patterns`): `a = x[0]; b = x[1]` printed as `[a, b] = x` whatever `x` was, which throws for an object with
  numbered keys. It is one now only where every value the register is given is a list (`destructuring/lists.rs`): a literal, `arguments`, a list method's
  or a React hook's result, or `f(x, n)`, taken for Babel's `_slicedToArray`. About 1,900 of the nine apps' patterns went, 1,060 of them reads of the React
  compiler's cache in Discord. Fixture `env/index_reads`.
- **A function's own seventh parameter read as the module's dependency list** (same branch): `arg6[0]` in any function under a module printed as a module
  id. BlueWallet 1970 `blockmix_salsa8` added 4 and 987 for two words of its block, and Equinox's GraphQL overlap check would have shown it once its pattern
  went. The list is a parameter only in the module's own function (`depmap_rewrite.rs`). The input comparison had listed BlueWallet's rows, in a list read by sample.
- **Leftover lines of a v96 `new` and a `for…in`** (`wip/unread-rows`): hermesc reads `X.prototype` only for the object of a `new`, and the read printed as
  a line of its own; it goes with that object now. An `if (x != null)` before a `for…in` went in only to hold copies, most of a value already there:
  those copies go, and the test with the last of them. About 9,900 `prototype` lines went in the four v96 apps and 576 of 813 tests in the nine, 17,400 lines
  in all, since a value used once now folds into its `new`. Some defaults v96 left in the body print as parameters for it. Fixture `env/leftover_lines`.
- **v96 generators held to their blocks too** (`wip/finally-v96`): of 5,256, the block matcher finds five to read: Mattermost 15873, 30678 and 41529
  print a `finally` as copies, in async functions, which nothing stops early; Mattermost 41907 and Status 36515 are false alarms. All are right, and
  672 catches print as the `finally` the matcher says. The full check lists such a generator (`unfit_machines/`). What a `.return` side does past its
  `finally`s was read without what is known there, so 58 of React's and others' `for await` loops did not fit, nor CoachRX 233's 44009, which is off the
  list. Checked by turning the v96 fold off: 65 of CoachRX 230's generators are then listed. The nine apps print the same bytes.
- **The block matcher beside the fold** (`wip/finally-blocks`): compared catch by catch in the v98 and v99 generators, both see a `finally` in 430;
  the fold stays and the matcher checks it. A `finally` no `.return()` reaches has no copy for one, so the fold never looked for it: such a machine,
  and an async function's, is now folded as plain code too where that gives a `finally` more (and, unless async, no `yield` is in its `try`). Four of BlueWallet's
  print as one (34176, 34178, 36333, 38490), and Discord's forum loader loses two empty branches; the other seven apps print the same bytes. The
  matcher now takes a slot for what it was last given, a test decided where the copy was made, and a `catch` of the app's that does what the `finally`
  around it does. Confirmed but printed as copies, right: BlueWallet 34183, 36886, 37386; Rocket.Chat 38334; Expensify 98044; Discord 152443. The six
  functions of `unfit_machines/` stay, each for a reason of its own. Fixture `env/finally_unstopped`.

## 2026-12-31

- **Copies of a `finally` searched for quickly** (`wip/finally-speed`): a body is searched for the copy from each statement, and every candidate was
  put in canonical form first. `may_be_copy` counts statements before that. Shopify 2.271.0 (a one-off test, v96, 69,138 functions) had functions
  of 750 to 1,300 instructions at 35 s and more and was stopped after several minutes; it now takes 77 s. The nine apps print the same bytes.
- **A generator's `finally` lost on its ordinary `return`s** (`wip/unfit-machines`): Rocket.Chat's `downloadMediaFile` (38624) left a finished
  download in its queue on three of its ways out. hermesc knew the key and the job on the first way out and wrote them into that copy of the
  `finally`, so the right reading was refused (`constants_past` now reads them); and the lifter takes the copy off each `return` inside a `try`,
  trusting that a `finally` prints around it, which the reading left had not. Each such copy is now held to the `finally`s around its `return`
  (`finally_match::Fit`), and a reading with none there is never printed. Expensify and Discord each print one more plain `finally` for it. The
  full check lists the generators no reading was seen to fit (`unfit_machines.sh`): six, all read and right. Fixture `env/finally_known_key`.
- **Calls in a `try` on one side only, read** (no change): 125 functions, 80 by a script (an empty `finally` the app has and we leave out) and
  nearly all of the rest by hand: no call is in or out of a `try` wrongly. Functions with no counterpart are 34,817, not the 950 written here
  before, nearly all getters and Babel's helpers; of the 942 with calls in a `try` about 880 are two helpers left out on purpose.
- **Nested `finally`s of v98 and v99 generators** (`wip/finally-matcher`): three of BlueWallet's event streams (36613, 36614, 36670) were not closed
  when stopped early. The states leave some `try`s open to two readings, in a `catch` or around it and its `try`, and one was taken for all of them
  (`Shape::in_catch`, now a bit for each); the fold then took any `finally` for a `.return` side's. `ir/builder/finally_match.rs` tells from the blocks
  whether each side runs the `finally`s around its `yield`, and a reading where one does not is left for where no other is right. Async functions'
  are not asked: nothing stops them. Printed differently: those three and Discord 155902, which does the same as before. Fixture
  `env/finally_stream`; `env/finally_sides_apart` is off `KNOWN`. `RUST_LOG=finally_match=info` prints what it matched.
- **Nested `finally`s of v96 generators** (`wip/finally-sides`): msgpack's `decodeMultiAsync` in Mattermost skipped its cleanup when stopped early.
  None of a generator's `finally`s fold if one `.return` side differs from them, and three differences were not real: a variable whose value the
  side knows (`finally_copies_open`, now read either way per register), `globalThis` loaded once for two cleanups, and a `return` out of several,
  where only the outermost copy is right before it (`fold_out`). `finally`s printed: Equinox 127 to 134, Mattermost 302 to 312; 8 of 13 such
  functions are done, and the other 5 are async or run by `__awaiter`, which nothing stops early, so they only print their cleanup twice. Plain functions do so in
  about 49 places of the nine apps; those are right, only longer, and stay. LiveKit's `attemptReconnect`, listed until now as skipping its
  cleanup, never did: `__awaiter` does not stop a generator. Fixtures `env/finally_sides`, and `env/finally_sides_apart` for two v98 and v99
  faults it turned up. The work counts took a `.return` side for the source's where the jump falls through to it (`return_sides`).
- **The same in generators and v96 async functions, and their `finally`s** (`wip/try-ends-async`): Sentry's stream wrappers, Node's `pump` and
  LiveKit's `connect` printed a cleanup as its copies, so a stream stopped early skipped it. The copies of a `finally` were not seen as one where
  they read a second name of an object, a constant past an `if`, `JSON` off `globalThis`, `[7]` in its other form, or a `this`, `null` or number left
  in a register (`machine_cfg.rs`, `fold_finally`; `generator_cfg.rs`, `finally_copies`). A way out of several `finally`s drops all their copies
  (`strip_chains`). `finally`s printed: Mattermost 244 to 302, Equinox 114 to 127, CoachRX 2.1.230 132 to 139; the other six apps are unchanged.
  Fixture `env/try_ways_out_async`, which stops and throws into two wrappers at each `yield`. The work counts leave out the calls on a v96
  generator's `.return` sides, which hermesc copies for each `await`. What is left: STATUS, order of work.
- **Code after a `try` with several ways out is behind it** (`wip/try-ends`): `try { if (!f()) return; } catch { return; } g();` printed `g()` in the
  `try`, so the `catch` took its error. One way out that can throw follows the `try`; the others get a label (`labels.rs`, `ways_out`). Code that
  cannot throw (plain values, `===`, `!`, `typeof`, literals) stays in the `try`. A `finally` copied to each way out is found by reading that `try`
  whole again, with the ones inside it if need be (`ir_gen.rs`, `tree_with_finallys`). Functions with calls moved in: 112 before, 25 after.
  Fixture `env/try_ways_out`, run on three VMs. Cost: more labels, and a shared `return` at times written out on each path.
- **A call in JSX props ran twice** (`wip/jsx-props-left`): `({ children: useMemo(f) }); return <View>{useMemo(f)}</View>`. The props object goes once
  nothing else reads it, and reads were counted by name, so a captured `obj` nearby kept a local `obj`. 6 calls in Mattermost, Expensify and
  Discord, about 32 objects left behind in all. The gate now allows none that repeats a call (docs/GATES.md, "Props left behind"). Found by looking for
  calls made more often on one path than in the app; the most suspicious of those rows were read, not all.
- **A module the app loads only behind a branch is loaded there** (`wip/conditional-require`), not by an import, which always loads: React's
  production and development files, polyfills, the file of the other platform. Some of these were plain imports that Metro moved to their use; the
  bytecode does not say which. `module_hoist/optional.rs`, fixture `conditional_modules`.
  A kept `require("react-native" /* 5054 */)` has the module's id where another module has the name too.

## 2026-12-30

- **An inlined subclass constructor is `new X()` again** (`wip/inlined-new`, HBC 98 and later): 278 calls in Discord and 13 in CoachRX 233 printed as
  `Reflect.construct(Object.getPrototypeOf(X), […], X)` and a copy of the constructor's body. All of the constructor must be there, or the call stays:
  `class_patterns/inlined_derived.rs`. Fixture `inlined_derived_new`.
- **An optional module's load left its `try`** (`wip/try-require`): `try { x = require(N) } catch {}` became a top-level import, outside the `catch`.
  A module that a factory's own body loads only inside a `try` is now loaded there (`module_hoist/optional.rs`). In functions it is still an import:
  Metro's inline requires put ordinary imports there. Fixture `bundles/optional_modules`. Found by comparing the module bodies, below.
- **`eval(code)` printed as `eval()`** (`wip/direct-eval`): the code sat where `this` goes. 19 places in eight apps, among them Reanimated's
  worklet loader and Expensify's bundle loader. From HBC 97 the test whether `eval` is still the builtin is gone too: `builder/direct_eval.rs`.
  `CallRequire` had the same mistake; none of the nine apps has one, so that half is untested. Fixture `direct_eval`. Found by reading the calls,
  `new`s and property stores that only one side has, in all nine apps: the only fault there (repeated shapes read by example).
- **A `new` hermesc knows only by its result was lost** (`wip/new-without-pick`, HBC 98 and later): `CreateThisForNew` + `Construct` or `Call` with no
  `SelectObject` printed an empty object with the real one thrown away, or a call without its `new`. In rrule, chroma and mux (Discord), RxJS
  `SafeSubscriber`, web streams, `UAParser`, jQuery `Deferred` and Redux Toolkit. Fixture `new_without_pick`. Found by searching for objects made
  and thrown away. The input comparison now runs over whole apps too: 454,936 functions, 9,381 with the same operation on other inputs, 466 of them
  still so when compiled alone; no fault among those, read mostly as one line each. What this
  round left out was read later (above). Not in the gate.
- **A new object first used past a branch was lost** (`wip/late-new`, HBC 98 and later): `n = new C(a); if (b) ...; use(n)` used the register's older value,
  such as `C.prototype`. 8 functions, all in BlueWallet's two copies of bignumber.js (power, `integerValue`, fractions, random). Fixture
  `known_new_after_branch`. No count showed it. Found by comparing what each operation works on with the app's, over 2,067 functions printed and
  compiled alone; no other fault was found there. That comparison leaves out generators, classes and module bodies, and is not in the gate.
- **A comparison compared again lost its parentheses** (`wip/comparison-parens`): `!(a === (b === c))` printed as `a !== b === c`. 31 places in six apps,
  among them BlueWallet's `loadPublicKey` and React Compiler's memo checks. The gate now allows no chain of comparisons (docs/GATES.md). No count
  showed it, as the number of comparisons was right. Fixture `comparison_of_comparison`. Found while looking for lost calls: no more were found.
- **A call replaced in a list was lost** (`wip/overwritten-element`): `a = [f(), g()]; a[1] = 0` printed as `[f(), 0]`, so `g` never ran. The object fold kept
  such a store, the array fold did not check. Wrong before: `parse_ClrtClient` and `parse_Palette` in Expensify's spreadsheet reader, whose position
  was a byte short after each colour. Fixture `element_overwritten`. Found by going through the 8,955 "ours does less" rows; no other loss was found.
- **An update before a second one was lost** (`wip/dropped-updates`): of two stores in a row to one element or property, a cleanup step dropped the first,
  also when the second reads it (`d[31] &= 127; d[31] |= 64`). Wrong before: ed25519's `sign` and Google's 64-bit `Long` multiply (Status), the
  duration helpers, the stemmers' cursor and `x = x || 0` before a sum (Discord), `l += 2` in a spreadsheet writer (Expensify). Fixture
  `element_updated_twice`. The gate missed it, since the work counts left stores out, and 48 rows it did list as harmless were this bug: a listed
  row is no proof. A store made fewer times than the app's is a row now (194, read: literals, `finally` copies, one `?:` for two branches).
- **No app loses a block** (`wip/status-faults`): a `break` out of a search loop and the loop's own end can meet at one block after it. The labelled
  block for that ending started inside the loop, at the test that decides both, so the end's way printed as nothing. It starts at the loop where code is lost
  otherwise. Wrong before: React's search for a Suspense boundary (Status, two copies) and, parked until now as harmless, zlib's `inflate_fast` in
  Expensify, which did not write back its position and bits at the end of a compressed block. The other seven apps are byte-identical.
  Fixture `loop_search_then_else`. Status's `hResult` was the `delete` fault below.
- **Loops that test `undefined`** (same branch): a loop whose header begins with statements and tests `undefined` had those statements printed
  once, before the loop, so it tested the first value forever (BlueWallet's bech32 decoder; also both CoachRX, Mattermost and Rocket.Chat). Only
  headers that step an iterator are taken out now. Fixture `loop_header_tests_undefined`.
- **A module's early `return`** (same branch) leaves a labelled block: ES modules may not `return`. The parse check allowed it, which hid seven modules that did not
  parse (Equinox 102, 130, 291, 362; BlueWallet 1605, 1762; Expensify 2719) beside Status's three. It counts them now. What such a
  module loads after the `return` goes ahead of the block, so every path still loads it. Fixture `module_returns_early`.
- **More literals close** (`wip/open-literals`): a block that cannot leave the list no longer keeps one open, nor a function made in between when
  nothing runs before the last value, and an object read only for its method goes into the call (`title: LANGUAGES.default.t("Chats")`). Open
  literals 4,275 to 3,155 in CoachRX 233, BlueWallet and Rocket.Chat. Fixture `open_literals`. The 7 new order rows and 2 work rows were
  read: a call past an `if` that calls nothing joins the next stretch, which then looks like another one of the module.
- **Patterns declared in place** (`wip/patterns-from-code`): `let a; tmp = { a: 1 }; ({ a } = tmp);` is `const { a } = tmp;`. Whether a
  name is used in between was a search of the text, which took a property or a string for the variable; the code is asked too. So is it for a
  module's own `let x;` and `const require`: some were for a name bound over several lines, or in a string.
- **A module's statements as data, step 2** (`wip/module-lines`): a line carries the names its statement declares, and as what; four
  steps ask it instead of parsing the text.
- **A module's statements as data, step 1** (`wip/module-lines`): three steps that edited its text, and one rename, changed nothing in
  seven apps and 704 samples and are gone. Left: what a line declares, the names it reads and writes, `const { a } = x`, two renames.
- **`--assembly` prints the same code as without it** (`wip/assembly-offsets`), by the offsets of `--show-offsets`, counted in the
  file. Its margin was full and its code wrong; now 18 to 30% of statements have an offset. `disasm` shows them all.
- **`--show-offsets` prints the same code as without it** (`wip/show-offsets`, `transforms/codegen/offsets.rs`): the offsets were
  comments among the statements, and about 210 of 667 samples ran wrong. Now a statement gets its offset when it is printed, from a
  name, string or function its function's bytecode has at one instruction; 18 to 30% of statements have one. A test compares every sample.
- **An `async` function with a rest parameter threw** (`wip/rest-generators`, `generator_wrapper.rs`): on v98 and v99 it printed as a
  function that calls `.next()` on a promise, a generator as one inside another. 5 `async` functions in CoachRX 233; 11 generators in
  BlueWallet. Samples `async_rest`. And **the defaults left in bodies are counted**: 47 real ones in six apps, two kinds of them placed
  (`b = Buffer.from([2])`, and one nothing reads, `b = o.x`). Sample `placed_defaults`.
- **Babel classes with async methods print as classes** (`wip/async-class-methods`, `class_patterns/babel.rs`): an entry that gets its
  function later is read whole, a class stored straight into the exports is found, and so is one named `_X`. Rebuilt: BlueWallet 583 to 884,
  Rocket.Chat 439 to 574, Equinox 647 to 662. Samples `babel_async_methods`, and `async_class_methods` (a bundle).
- **A literal made for one value of another goes where it is read** (`wip/inner-literals`, `objects/inner.rs`): `{ title: t("a"), prompt: t("b", { count: n }) }`,
  not two literals and a store. Stores left waiting on a later literal: Equinox 24 to 1, CoachRX 233 610 to 295, BlueWallet 368 to 137,
  Rocket.Chat 377 to 79. A `{ key, value }` stays, since a Babel class is read by its entries. Sample `inner_literals`.
- **The three small known faults** (`wip/small-faults`). A v96 generator's `finally` left by `break` or `continue` prints as one
  (`gen_finally_jumps`, off the `KNOWN` list; `gen_catch_jumps`). `--show-offsets` finds a v96 generator's yields; the flag turned
  out to break far more than that (Open items). `return __d(fn, id)` was already found, since `ff73b86`.
- **Each nested function prints once, after those it makes** (`wip/print-once`, `rendering/in_order.rs`), those built from
  bytecode included; before, all printed with holes and then again until nothing changed. Same output in all six apps.
- **Methods are put together from a printed function's parts, not its text** (`wip/methods-as-data`, `codegen/function_text.rs`):
  90 more async and generator functions print as methods, and a default that is a function loses its parentheses. Loop and
  `catch` variables are renamed in the statements.
- **Checks on nested functions read their bodies, not their text** (`wip/bodies-as-data`, `free_names.rs`, `codegen/nested_facts.rs`):
  a parameter's default no longer stays in the body because a property or an inner variable has the same name; getters,
  `export *` loops and private names print the same as before.
- **A function `new` may be called on is not printed as a method** (`wip/method-or-function`, `rendering/constructed.rs`):
  `{ P: function (t) { … } }` came out as `{ P(t) { … } }`, on which `new` throws. BlueWallet's BSON classes and Equinox's
  CSS syntax errors were. Fixture `constructed_in_literal`.
- **More parameter defaults in the header** (`wip/late-defaults`, `default_steps.rs`): made in several steps, read off
  `this`, or below other code. About 380 headers in six apps. Fixture `late_param_defaults`.
- **Imports and exports are data until the module prints** (`wip/esm-as-data`, `codegen/esm_lines.rs`, `esm_clashes.rs`, `esm_scan.rs`):
  no step takes a printed line apart again; about 1,600 lines fewer. Output the same but for one Expensify line
  (`export { default as default }` is now `export { default }`).

## 2026-12-29

- **One rule for a value written at several reads** (`wip/one-fold-rule`, `inline/inline_named/`): a name, a constant or a test of those may be
  repeated; a property read or a call was made once and stays in its variable. A name read once past an `if` is read by its own name
  (`wip/single-read-names`). A props object that reads a captured namesake is no longer left beside its element (six in Discord).
- **Whose method reads `super`** (`wip/method-home`) is worked out once from the bodies (`codegen/method_homes.rs`); codegen no longer looks
  for `Object.getPrototypeOf(…)` in printed text. One-line methods made from arrows are indented as the others are.
- **Props an element lost** (`wip/jsx-written-props`): `Object.assign(obj, props); jsx(Tag, obj)` printed the literal `obj` started
  as (`<Tag a={1} />`), and a call moved above the filling of the object it reads (`<View>{null}</View>`, `flatten(items)` before
  `items` was filled). Only the accepted work-count rows showed any of it (204 gone).
- **Lines nothing uses** (`wip/leftover-lines`): `Object.create(C.prototype);` before `new C()` (885 lines, one left) and an unused `const prototypeOf = …` in methods
  that read `super` (491, none left). A class made for one instance, `new (_createClass(C, …))()`, prints with its methods.
- **Three tests and sources that printed wrong** (`wip/work-count-read`), found by reading work-count rows. *A test for `NaN` stays:* `x !== x` printed as
  `false` since the first release (lodash's `defaultTo`, `isMatchWith`; all six apps). *A test of `this` stays:* `if (!this)` was taken as always true
  (axios's `this || defaults`, lodash's `createBind`). *A worklet prints its own source,* looked up by module and name: 42 of the 276 checked in Equinox
  printed another file's. Fixtures `env/{nan_tests,this_tested}`. The work check now pairs functions of one name first; the six lists were written
  again, 9,521 rows new and 1,085 gone. The new rows where ours does less were gone through, a lone `<` by its pattern (default arguments): no lost code.
- **The named inliner in steps** (`wip/inline-named-split`): the 330-line main function of `inline_named.rs` is a struct per block with one record per
  folded definition, in six files under `inline/inline_named/`. All seven apps print the same, byte for byte.
- **One rule for when code may move, the rest** (`wip/move-rule-rest`). Literals moved down, the property fold before JSX and the fills ask the
  shared rule, told which captured variables a call may change; a temporary and a captured variable share a name only while both hold the
  same value (`closure/apart/together.rs`). *Real cases fixed:* React Native's image `srcset` reader (five apps), React's scheduler comparing
  after a call. A property the app reads once is no longer read again when it is written out late (`inline_named/block.rs`): 253 work-count rows
  gone. Fixtures `env/{moves_literals_down,copy_then_change,moves_put_back,read_once}`. *Left:* one literal inside another between two calls
  prints right but stays open ([MOVES.md](../MOVES.md)).
- **Work done once is printed once** (2026-12-29): a sum, a join or a looked-up key read in several places stays in its variable
  (`inline_named/`, `concat_propagate.rs`; fixture `env/work_once`), where each read used to do it again. The full gate now compares
  how often each function does its work (`work_check.py`, `work_counts.sh`).
- **One rule for when code may move, first part** (`wip/move-rule`). String joins, folds into a literal and the property fold before JSX ask
  the inliners' rule (`inline/eval_order.rs`; [MOVES.md](../MOVES.md) lists every pass that moves code). *Real cases fixed:* a join
  added twice in BlueWallet 2634 (`</svg>`), Equinox 649 and Discord 1714 and 1457. *Left:* a property read beside a spread whose own
  iterator changes it (`env/moves_keep_values`, on the known list; no app case). *Next:* done below.
- **Statement order, self-inlined helpers, `finally`s that leave** (`wip/merge-finally-order`). *Order:* an export the module uses
  while it loads is set where the app sets it (74 uses in five apps read it too early: Discord's pako and chrono, Expensify's
  Reanimated flags), counted by `early_exports.mjs` in the gate; an object literal's calls keep their order (Equinox 5900 ran a
  filter before the `map` above it). The 590 rows of six apps: all 16 with calls in another order and all 25 with property stores
  were read. Of 150 slot stores, those that cross a call of the app's were read or checked for touching the slot, the 81 that cross only library calls or
  module loads were sampled. Of 399 module loads, every row where a call that is not a load could have moved was read (38), five could not be matched to our side, and the rest were settled
  by script: only the loads moved. *Self-inlined:* a helper inlined into itself through a callback is
  called again (`mergeInternals`; Rocket.Chat's nested lists, CoachRX 233's photo upload retry and Discord's Spotify and image
  retries kept the first attempt's values). *`finally`:* `finally { return }` in a generator, and a `return` lost past a `catch` (BlueWallet).
- **v96 `async` functions** (`wip/v96-async-helper`): `helper(function* () {…})` with Babel's `_asyncToGenerator`, recognised by what
  the helper does, prints as a plain `async` function (Equinox 854 calls, CoachRX 230 901). Only a generator such a helper or
  `spawnAsync` is given prints as `async`: Babel's async generators and TypeScript's `__awaiter` keep their helper and their `yield`s.
  A v96 function that sets up shared variables and returns the generator it makes is a plain function again, so the generator runs.

## 2026-12-28

- **Two new apps, first part** (`wip/two-apps`): modules registered without a dependency list are found (about 1,600 in the
  two), machines that test the resumed value early lift, `__awaiter` gets a generator, an export written twice compiles,
  classes that share a constructor print apart, and nothing falls into a handler behind a call that always throws.
- **From another fork's fixes** (`wip/other-forks`): `x++` converts to a number as Hermes does, `[a, ...b]` with `b` made
  after the literal, `"s" + (n + 1)` keeps its sum, module ids too large for an integer, and `Cargo.lock` counts in the
  cache's fingerprint. Largest functions first was tried: same output, no faster, dropped.
- **A `finally` around a labelled block** (Discord 17107): a `catch` that leaves past the code behind its `try` folds.
- **Five small items** (`wip/small-items`): Babel classes the rebuild missed (`Reflect.construct`, wrapped natives), member
  array patterns, generator defaults that act run at the call, a resume register shared by several entries, setters that
  stored into a throwaway local (react-query's `notifyManager`), `try` ranges and `catch` exits (lodash's
  `defineProperty`, prop-types, React's scheduler), and two more kinds in the hidden-variable check, lost writes and reads
  in a loop before the write.
- **Small gaps from the lost-text lists** (`wip/small-gaps`): an export that is only ever `undefined` prints
  (`export const X = undefined;`), and a test whose outcomes are equal stays where it reads a property. The recompile
  check leaves out the path Metro passes `require` where the bytecode uses it for nothing else. All 188 rows of
  Expensify and Discord were read first: none was wrong code.
- **A property read whose value nothing uses is kept** (`wip/unused-reads`): `arg0.type;`, or in its pattern. It runs a getter,
  and throws on a missing object. Reads of a literal, `arguments` and a global are still dropped. About 60 to 130
  lines an app, and 82 rows fewer in the lost-text lists.
- **A constructor is a class only when a call without `new` fails** (`wip/called-parents`): the bytecode's mark on a native
  class, or Babel's check. React's `Component`, lodash's `Hash` and TypeScript's ES5 classes print as functions, so a subclass
  can run them. Classes: Equinox 823 to 671, CoachRX 233 625 to 580, CoachRX 230 631 to 589, Expensify 851 to 735, Discord
  2,025 to 1,899; those with `extends` are as many as before. TypeScript's subclasses stay functions.
- **Defaults print in the object pattern** (`wip/param-pattern-defaults`, `4806a6e`): `const { a = 1, b } = props`, in the
  body, not yet in the parameter list. Tests written out went from 2,158 to 774 in CoachRX 233, 3,490 to 1,192 in Discord.
- **A pattern inside an array pattern** (`wip/nested-patterns`, `bfb8ad7`) prints inside it.
- **Older Babel subclasses are classes** (`wip/older-babel-classes`, `c3572d6`): 14 more in Equinox, 13 in CoachRX 230. The
  unread `const self = this;` and `const prototype = …` beside `new X(…)` go: 24,000 lines in three apps.
- **Classes whose `prototype` is replaced** (`wip/class-prototype`, fixtures `proto_replaced`, `known_new`, `babel_sub`,
  `ts_extends`): such a constructor is a function; Babel's subclasses print as `class X extends Y` with `super(…)`; a
  constructor hermesc inlined the `new` of is a `new` again; a class called without `new` is a function. The recompile
  check ignores a lost `key` or `constructor` in a module that prints a class.
- **Babel's parameter defaults** (`wip/babel-defaults`, `537b10f`, fixture `babel_defaults`) print in the parameter list:
  `arguments[N] === undefined` tests fell on Equinox from 971 to 67, CoachRX 230 717 to 85, Expensify 25 to 2.
- **Native async generators and `for await`** (`wip/native-async-gen`, fixtures `native_async_gen`, `native_for_await`):
  a v99 `async function*` prints as one; an async function with a native `for await` is lifted on v98 and v99.

## 2026-12-27

- **Parameter defaults** (`wip/param-defaults`): `function f(a, b = 2)` prints so, generators and `async` functions
  too. The header counts parameters up to the first default, so a test on one past it is the compiler's and one within
  it the source's. 2,576 defaults in CoachRX 233 and Expensify, 10,800 lines fewer; a function's `length` is right, and
  a generator's defaults run when it is called
- **`for...of` and its `catch`es** (`wip/v96-forof-catch`): the source's `catch` in a `for...of` was dropped, silently,
  where it broke, returned or went on (10 in CoachRX 233 and Expensify: React Native's observers, Firebase's
  components): only `IteratorClose r, 1` marks the compiler's. A loop with a global read is a `for...of` again
  (about 240 in four apps, v96 generators' closes with them), and a `try` whose every way out returns or jumps
  has its `finally` back. Comparing the copies went on for ever where one held a `NaN` (Discord 30863).
- **Array patterns, and `yield*` in a `finally`** (`wip/generator-patterns`): a pattern prints when it does the same on
  every path (holes, defaults, a rest, in generators too): 2,600 fewer lines on CoachRX 233. v96 lost the default of
  `[a, b = a]`. A call in a pattern printed its hidden receiver (`str.replace(str, …)`). A `.return()` during a `yield*`
  runs the `finally`s around it on v98/v99 (CoachRX 230 4546), and one inside a `for...of` in nested `try`s reads as
  the source has it (Discord's role save)
- **`finally`s, defaults and patterns that suspend** (`wip/generator-finally`): v96 `.return()` runs a `finally` that
  yields, is left early or is around a `yield*`; a captured parameter's default stays (Expensify, Sentry's HTTP module);
  a pattern's later elements are values (Discord 5736)
- **Generators stopped inside a `for...of`** (`wip/v96-forof-finally`): the iterator is closed and the `finally` runs, v96
  to v99; 175 loops closed by hand in CoachRX 233, Expensify and Discord are `for...of` again. A closure above such a
  loop reads the loop's variable.
- **Patterns declared in place** (`wip/patterns-in-place`): `const { a, b } = x`, 17,000 fewer lines on CoachRX 233.
- **Retry loops and skipped code** (`wip/retry-loops`): lost blocks, counted in printed code only, 12 on all five apps.

## 2026-12-26

- **Object rest** (`wip/object-rest`): one inside a larger expression keeps its omitted keys out (162 lines); a
  default export set on the marked exports; wide module ids as the bundle writes them.

## 2026-12-25

- **Code after a `try` printed inside it** (`wip/v96-finally`), and errors lost after the handler.
- **A `finally` that throws or suspends** (`wip/swallowed-error`): no raw generator left on any bundle.
- **Lost values, writes, calls, exports and text** (`wip/recompile-finds`, `wip/boolean-values`,
  `wip/lost-exports`, `wip/dropped-objects`, `wip/call-and-text`), found with the recompile check.
- **Two silent errors found against npm source** (`54e3752`).
- **Labelled blocks** (`wip/labelled-blocks`): lost blocks 12,161 → 1,206, undeclared 19,776 → 11,323.

## 2026-12-24

- **Conditions that lost their second half** (`wip/lost-conditions`): lost blocks 13,953 → 12,161.
- **Raw generator machines** (`wip/discord-raw-machines`): 35 → 6.
- **Builtin calls taken for the bundle's own** (`wip/builtin-calls`), and small fixes (`wip/small-fixes`).
- **Array defaults, object rests, function expressions, classes, B2 double effects, parent cycles**
  (`713420d`, `8522dae`, `c93a032`, `a9572db`, `89eb505`). OUTPUT_DEFECTS_PLAN.md §10–12.

## 2026-12-23 and earlier

- **LATER_FIXES_PLAN:** item 1, L1–L4, L5's `gen_delegate` and `gen_try_catch_finally`.
- **GENERATOR_LIFT_PLAN:** G0, G1, G2, G3a, G3b, G3c, G3d (most of it).
