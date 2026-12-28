// versions: 96
// `finally`s around a `yield`, stopped (.return, .throw) at each step: nested with a
// `yield` in the inner one, in a loop its body leaves by `continue` or `return`, and
// around a `yield*`, whose `.return` has two ways out.
function drive(name, make, steps) {
  print("-- " + name);
  for (const how of ["next", "return", "throw"]) for (let n = 0; n <= steps; n++) {
    let g; try { g = make(); } catch (e) { print("make threw " + e.message); continue; }
    const out = [];
    try {
      for (let i = 0; i < n; i++) out.push(g.next("s" + i));
      out.push(how === "next" ? g.next("end") : how === "return" ? g.return("R") : g.throw(new Error("T")));
      out.push(g.next("after"));
    } catch (e) { out.push("threw " + (e.message === "T" ? "T" : e.name)); }
    print(how + n + " " + JSON.stringify(out));
  }
}
function* nested() { try { try { yield 1; } finally { print("a"); yield 2; } } finally { print("b"); } }
function* leaves() { for (let i = 0; i < 3; i++) { try { if (i === 1) continue; yield i; if (i === 2) return "r"; } finally { print("f" + i); } } }
function* array() { try { yield* [1, 2]; } finally { print("fin"); } yield* "ab"; }
function* inner() { try { yield 1; yield 2; return "i"; } finally { print("inner"); } }
function* both() { try { try { yield* inner(); } finally { print("one"); } yield 3; } finally { print("two"); } }
drive("nested", () => nested(), 7);
drive("leaves", () => leaves(), 5);
drive("array", () => array(), 6);
drive("both", () => both(), 5);
