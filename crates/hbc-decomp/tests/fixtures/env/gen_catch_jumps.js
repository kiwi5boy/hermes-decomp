// versions: 96
// A `catch` that jumps, in a generator, beside a `finally` that does: `.return()` ends the first
// with the value sent in, and the second goes on with the loop.
function drive(name, make) {
  for (const how of ["next", "return", "throw"]) {
    const g = make(3), out = [];
    try {
      out.push(g.next());
      for (let i = 0; i < 5; i++) out.push(i === 1 && how !== "next" ? g[how](how === "throw" ? new Error("T") : "R") : g.next());
    } catch (e) { out.push("threw " + e.message); }
    print(name, how, JSON.stringify(out));
  }
}
function* caught(n) { for (var i = 0; i < n; i++) { try { yield i; } catch (e) { if (i === 1) break; else continue; } if (i === 1) break; } return "c" + i; }
function* always(n) { for (var i = 0; i < n; i++) { try { yield i; } finally { print("f" + i); continue; } } return "a" + i; }
function* both(n) { for (var i = 0; i < n; i++) { try { try { yield i; } catch (e) { print("caught " + e.message); } } finally { print("b" + i); if (i > 0) break; else continue; } } return "b" + i; }
drive("caught", caught);
drive("always", always);
drive("both", both);
