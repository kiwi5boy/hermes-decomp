// yield* inside try/finally: the delegation's `return` arm runs on into the
// generator's own return path, a copy of the finally (with a yield of its own
// in loopy). That copy belongs around the yield*, not inside it.
function* inner(){ var x = yield 1; yield x + 1; return "iv"; }
function* outer(){ try { var r = yield* inner(); yield "got " + r; } finally { print("fin"); } }
var g = outer(), r, seen = []; while (!(r = g.next(10)).done) seen.push(r.value); print(seen.join(","));
var g2 = outer(); g2.next(); try { g2.throw("t"); } catch (e) { print("thrown " + e); }
function* loopy(lists){ var out = []; try { for (var l of lists) out.push(yield* l); } finally { yield "end"; } return out.join("|"); }
var g3 = loopy([inner(), ["a", "b"]]), r3, s3 = []; while (!(r3 = g3.next(5)).done) s3.push(r3.value); print(s3.join(","), r3.value);
function* early(){ try { yield* inner(); } finally { yield "late"; } }
var g4 = early(); g4.next(); print(JSON.stringify(g4.next(2)), JSON.stringify(g4.next()), JSON.stringify(g4.next()));
