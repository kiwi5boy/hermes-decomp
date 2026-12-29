// A `return` from a loop in a `try` with both a `catch` and a `finally`, in a generator: what
// the compiler of a `for await` leaves. It passes the code after the loop by.
(function () {
  function run(it) { var out = [], r; try { do { r = it.next(out.length); out.push(JSON.stringify(r)); } while (!r.done && out.length < 12); } catch (e) { out.push("threw " + e.message); } return out.join(" "); }
  function* step(x) { yield "s" + x; if (x === 9) throw new Error("nine"); return x === 5 ? { v: "found" } : 0; }
  function* join(list) {
    var it, r, s, open = false, bad = false, err;
    try {
      for (it = list[Symbol.iterator](); open = !(r = it.next()).done; open = false) {
        s = yield* step(list[0]);
        if (s === 0) continue;
        if (s) return s.v;
      }
    } catch (e) { bad = true; err = e; }
    finally { try { if (open && it.return != null) yield it.return(); } finally { if (bad) throw err; } }
    throw new Error("closed");
  }
  function own(a) { var i = 0; return { [Symbol.iterator]() { return { next() { return { done: i >= a.length, value: a[i++] }; }, return() { print("closed it"); return "r"; } }; }, 0: a[0] }; }
  globalThis.k = join;
  print(run(join([5]))); print(run(join([1]))); print(run(join([9]))); print(run(join([]))); print(run(join(own([5])))); print(run(join(own([1, 2])))); print(run(join(own([9]))));
})();
