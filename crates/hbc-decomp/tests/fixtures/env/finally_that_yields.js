// versions: 96
// A generator whose `finally` yields, throws, or does both inside another, closed with
// `.return()` (examples/react-native/expressions/gen_finally_suspends.js, three calls each).
// v96 has a copy of the `finally` on each `.return` side; one that yields was not read, so the
// printed generator kept a catch that rethrows and `.return()` ran none of it.
function* pauses(c, log){ try { yield 1; } finally { yield 2; log("t"); } log("after"); }
function* maybe(c, log){ try { yield 1; } finally { if (c) yield 2; } }
function* nested(c, log){ try { yield 1; } finally { try { if (c) yield 2; } finally { log("i"); } } }
function* throwing(c, log){ try { yield 1; } catch (x) { log(x); } finally { if (c) throw "own"; } }
function* outer(c, log){ try { try { yield 1; } finally { if (c) throw "own"; } } finally { log("o"); } }
function* noted(c, log){ let bad = false, err; try { yield 1; } catch (x) { bad = true; err = x; } finally { try { if (c) yield 2; } finally { if (bad) throw err; } } }
// Babel's `for await`, with a span ended around it.
function* stream(c, log){
  const it = source(c, log), seen = { a: [], b: ["b"] };
  try {
    let step, open = false, bad = false, err;
    try { for (; open = !(step = yield it.next()).done; open = false) { seen.a.push(step.value); yield step.value; } }
    catch (x) { bad = true; err = x; }
    finally { try { if (open && it.return != null) yield it.return(); } finally { if (bad) throw err; } }
  } finally { const all = [...Object.values(seen.a), ...seen.b]; log("end " + all.length); }
}
function source(c, log){ let n = 0; const it = { next: function(){ n++; return "n" + n; } }; if (c) it.return = function(){ log("closed"); return "r"; }; return it; }
function drive(name, make, c, calls){
  const out = [], g = make(c, function(x){ out.push(x); });
  for (let i = 0; i < calls.length; i++) {
    try {
      const r = calls[i] === "n" ? g.next({ done: i > 2, value: "v" + i }) : calls[i] === "t" ? g.throw("e" + i) : g.return("r" + i);
      out.push(typeof r.value === "object" ? "obj " + r.done : r.value + " " + r.done);
    } catch (e) { out.push("threw " + e); }
  }
  print(name, c, calls.join(""), out.join(","));
}
const kinds = ["n", "t", "r"], all = { pauses, maybe, nested, throwing, outer, noted, stream };
for (const name in all) for (const c of [false, true])
  for (const w of kinds) for (const x of kinds) for (const y of kinds) drive(name, all[name], c, [w, x, y]);
