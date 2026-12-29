// A call that never returns ends its block: the handler after it is only its handler.
(function () {
  function fail(a) { "noinline"; throw new Error("no " + a); }
  function report(f, w, e) { "noinline"; print("report", f.tag, w, e.message); }
  function effects(f) { "noinline"; print("effects", f.tag, f.flags); }
  function commit(f, current, flags) {
    "noinline";
    switch (f.tag) {
      case 0: effects(f); if (flags & 4) print("zero"); break;
      case 1:
        effects(f);
        if (null === current) {
          if (flags & 4) print("mount", f.tag);
          else if (flags & 64) { try { fail(f.tag); } catch (e) { report(f, f.up, e); } }
        }
        if (flags & 512) print("ref");
        break;
      case 2:
        effects(f);
        if (null === current) {
          if (flags & 4) print("mount", f.tag);
          else if (flags & 64) { try { print("before"); fail(f.tag); } catch (e) { report(f, f.up, e); } }
        }
        if (flags & 1024) print("two");
        break;
      case 3: try { print("three", f.up.x); } catch (e) { report(f, 0, { message: e instanceof TypeError }); } if (flags & 512) print("ref3"); break;
      default: effects(f);
    }
    return f.tag;
  }
  for (var tag = 0; tag < 5; tag++)
    for (var i = 0, fl = [0, 4, 64, 512, 1600]; i < fl.length; i++)
      print(commit({ tag: tag, flags: fl[i], up: i & 1 ? { x: i } : null }, tag === 2 && i === 3 ? {} : null, fl[i]));
  function* outer(it) {
    try { var r = yield* it; print("r", r); } catch (e) { print("caught", e instanceof TypeError); yield "after"; }
    return "end";
  }
  var plain = { [Symbol.iterator]() { return { next(v) { return { value: v, done: false }; } }; } };
  var g = outer(plain);
  print(JSON.stringify(g.next(1)), JSON.stringify(g.next(2)));
  try { print(JSON.stringify(g.throw(new Error("x")))); print(JSON.stringify(g.next())); } catch (e) { print("out", e instanceof TypeError); }
})();
