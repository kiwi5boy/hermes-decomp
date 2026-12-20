// L4: yield* put back from the delegation loop hermesc lowers it to: v96 (a
// resumable function) and v98/v99 (a generator machine). Plain, in a loop, in
// a try, in for-of, inside an expression, two in one generator, a delegate
// with no .throw, and .throw through to the delegate.
function* inner(){ var x = yield 1; yield x*2; return 7; }
function* outer(){ var r = yield* inner(); yield r; }
var it=outer(); print(it.next().value, it.next(5).value, it.next().value);
function* thrower(){ try { yield 1; yield 2; } catch (e) { yield "caught " + e; } finally { print("fin"); } }
function* wrap(){ var n = 0; for (var i = 0; i < 2; i++) { n += (yield* thrower()) === undefined ? 1 : 0; } return n; }
var w = wrap(); print(w.next().value, w.throw("boom").value, w.next().value, w.next().value);
function* arr(){ var a = yield* [1,2,3]; yield a; yield* "ab"; }
print([...arr()].join(","));
function* g(n){ for (var i = 0; i < n; i++) { var got = yield i; if (got) print("got " + got); } return "r" + n; }
function* inTry(){ try { var v = yield* g(2); yield "v=" + v; } catch (e) { yield "c:" + e; } finally { print("fin2"); } return "end"; }
var t = inTry(); print(t.next().value, t.next("a").value, t.throw("x").value, JSON.stringify(t.next()));
var t2 = inTry(); print(t2.next().value, t2.next().value, t2.next().value, JSON.stringify(t2.next()));
function* forOf(lists){ var out = []; for (var l of lists) { out.push(yield* l); } return out.join("|"); }
var f = forOf([[1,2], g(1)]); var r, seen = []; while (!(r = f.next(7)).done) seen.push(r.value); print(seen.join(","), r.value);
function* expr(){ var s = "x" + (yield* g(1)) + "y"; yield s.length; return s; }
print([...expr()].join(","));
var noThrow = { [Symbol.iterator]() { return { i: 0, next() { return { value: this.i, done: this.i++ > 1 }; } }; } };
function* deleg(){ yield* noThrow; }
var d = deleg(); d.next(); try { d.throw("boom"); } catch (e) { print("err " + (e instanceof TypeError)); }
// Two delegations to one generator from a loop (a counter copy parked in the
// setup, read after the yield*).
function* stepTo(i){ var got = yield "s" + i; return i === 2 ? { v: got } : 0; }
function* runSteps(){ for (var i = 0; i < 4; i++) { var r = yield* stepTo(i); if (r) return r.v; } return false; }
var gs = runSteps(), rs, seenSteps = []; while (!(rs = gs.next("n")).done) seenSteps.push(rs.value); print(seenSteps.join(","), rs.value);
var gs2 = runSteps(); gs2.next(); try { gs2.throw("t"); } catch (e) { print("thrown " + e); }
