// versions: 96 98 99
// A generator stopped by `.return()` or `.throw()` during a `yield*`: the inner one is
// closed, then the `finally`s around the `yield*` run, one that suspends or delegates too.
function log(x) { print(JSON.stringify(x)); }
function* i() { try { yield 1; yield 2; } finally { print("inner"); } }
function* a() { try { yield* i(); } finally { print("fin"); } }
function* b() { try { yield* [1, 2]; } finally { print("fin"); } }
function* c() { try { const r = yield* i(); print("r", r); yield 5; } finally { yield 9; print("fin"); } }
function* d(xs) { try { try { yield* i(); } finally { print("one"); } yield 4; } finally { print("two"); } }
function* e(xs) { for (const x of xs) { yield* i(); print("next"); } return "end"; }
function* f(xs) { try { for (const x of xs) yield* [x, x + 1]; } finally { print("out"); } }
function* g() { try { yield* i(); yield* i(); } finally { print("fin"); } return 3; }
function* h() { try { yield 0; } finally { yield* i(); print("fin"); } }
function* k() { try { yield* i(); } catch (e) { print("caught", e); } finally { print("fin"); } yield 8; }
function* n() { yield* i(); return 6; }
function* o() { const r = yield* i(); yield r; }
for (const make of [a, b, c, d, e, f, g, h, k, n, o]) {
  for (const how of ["return", "throw", "next"]) for (let at = 0; at < 6; at++) {
    print(make.name, how, at);
    const it = make([1, 5]);
    try { for (let j = 0; j < at; j++) log(it.next(j)); log(it[how](7)); log(it.next()); log(it.return(8)); log(it.next()); } catch (x) { print("threw", x === 7 ? x : x.name); }
  }
}
