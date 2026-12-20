// A generator handed to a helper, as Babel hands an async generator body to
// `_wrapAsyncGenerator`. Its `yield*` delegates; it is not an `await`, so the
// body stays a generator (it used to become `async` with the star dropped).
function drive(gf) { return function () { var it = gf.apply(this, arguments), out = [], r; while (!(r = it.next(out.length)).done) out.push(r.value); return out.join(",") + "=" + r.value; }; }
function* pair(a) { var got = yield a; yield a + got; return "p"; }
var run = drive(function* (n) { var r = yield* pair(n); yield r; return "done"; });
print(run(3));
// Babel's loop closure: `yield* _loop(i)` into a generator the body defines.
// Inside a real `_asyncToGenerator` body it may read as `await _loop(i)`; either
// way the delegation must keep its result (the loop's `break`).
var each = drive(function* () { var _loop = function* (i) { yield i * 10; return i === 2; }; for (var i = 0; i < 4; i++) { if (yield* _loop(i)) break; } return i; });
print(each());
