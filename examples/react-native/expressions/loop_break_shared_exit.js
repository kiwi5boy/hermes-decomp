// A loop with statements before its first test, whose `break` and its last
// test's way out reach the same code after it. Hoisted out (counted as two
// exits through an empty jump and a `return`), the statements ran once and the
// loop never ended; in a generator body the `break` arm printed empty.
function run(plan) { var attempts = 0, i = 0;
  for (; attempts < 4;) { attempts++; var r = plan[i++]; if (r === 0) break; if (r) return r.v; } return false + ":" + attempts; }
globalThis.runPlan = run;
print(globalThis.runPlan([undefined, { v: "ok" }]), globalThis.runPlan([undefined, 0]), globalThis.runPlan([]), globalThis.runPlan([0]));
function* tries() { var attempts = 0;
  for (; attempts < 4;) { attempts++; var got = yield attempts; if (got === 0) break; if (got) return got.v; } return false; }
function go(gf, plan) { var g = gf(), r = g.next(), i = 0, seen = []; while (!r.done) { seen.push(r.value); r = g.next(plan[i++]); } return seen.join(",") + "=" + r.value; }
print(go(tries, [undefined, { v: "ok" }]), go(tries, [undefined, 0]), go(tries, []), go(tries, [0]));
// Babel's loop closure, `yield* _loop()` with 0 for `break`.
function* closures() { var attempts = 0; var _loop = function* () { attempts++; var x = yield attempts; if (x === "stop") return 0; if (x === "ok") return { v: "done" + attempts }; };
  for (; attempts < 4;) { var _ret = yield* _loop(); if (_ret === 0) break; if (_ret) return _ret.v; } return false; }
print(go(closures, ["a", "ok"]), go(closures, ["a", "stop"]), go(closures, ["a", "b", "c", "d"]), go(closures, ["stop"]));
// The loop rotated, as Discord's compiler left it: its other exit is the merge
// of the `if`s around it, held there, and a copy of it runs on into `return`.
function* rotated() { var st = { n: 0 }; var _loop = function* () { st.n++; var x = yield st.n; if (x === "stop") return 0; if (x === "ok") return { v: "done" + st.n }; };
  var c;
  if (st.n < 4) { c = yield* _loop(); if (c !== 0) { while (true) { if (c) return c.v; if (!(st.n < 4)) break; c = yield* _loop(); if (c === 0) break; } } }
  return false; }
print(go(rotated, ["a", "ok"]), go(rotated, ["a", "stop"]), go(rotated, ["a", "b", "c", "d"]), go(rotated, ["stop"]));
