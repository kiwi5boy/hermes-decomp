// A generator that never yields: Babel's `_loop` for a loop whose body returns or
// continues, called with `yield*` (Expensify).
(function () {
function* plain(x) { return x * 2; }
function* throwing(x) { if (x > 1) { throw new Error("t" + x); } return "ok"; }
function* loop(items, log) {
  var _loop = function* (item) {
    if (item === 2) return 0;
    log.push(function () { return item; });
    if (item === 4) return { v: "done" + item };
  }, r;
  for (var i = 0; i < items.length; i++) {
    r = yield* _loop(items[i]);
    if (r === 0) continue;
    if (r) return r.v;
  }
  yield "end";
}
var g = plain(4);
print(JSON.stringify(g.next()), JSON.stringify(g.next()));
g = throwing(2);
try { g.next(); } catch (e) { print(e.message); }
print(JSON.stringify(throwing(1).next()));
var log = [], l = loop([1, 2, 3], log);
print(JSON.stringify(l.next()), JSON.stringify(l.next()), log.map(function (f) { return f(); }).join());
print(JSON.stringify(loop([1, 4, 5], log).next()));
var u = plain(1); print(JSON.stringify(u.return(7)), JSON.stringify(u.next()));
})();
