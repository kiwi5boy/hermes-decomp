// Endings too long to copy, and one a `try` is left for: each prints once, after
// a labelled block, and the jumps to it are `break`s. Copied nowhere, the jumps
// printed as nothing and the code ran on into the wrong branch.
(function () {
var log = [];
var masks = [0, 5, 511], counts = [0, 1, 2, 3, 4, 9];
function on(n, k) { return (n >> k) & 1; }
// 18 blocks: past what the structurer copies.
function long(a, n) {
  if (!a || (a.kind === "x" && Number(a.n) > 2)) {
    var s = "long";
    if (on(n, 0)) { s += "0"; log.push(s); }
    if (on(n, 1)) { s += "1"; log.push(s); }
    if (on(n, 2)) { s += "2"; log.push(s); }
    if (on(n, 3)) { s += "3"; log.push(s); }
    if (on(n, 4)) { s += "4"; log.push(s); }
    if (on(n, 5)) { s += "5"; log.push(s); }
    if (on(n, 6)) { s += "6"; log.push(s); }
    if (on(n, 7)) { s += "7"; log.push(s); }
    if (on(n, 8)) { s += "8"; log.push(s); }
    return s;
  }
  if (a.kind === "y") log.push("y");
  return "short " + a.n;
}
// In a loop: a `continue` and a `break` of the loop inside the block.
function looped(items, n) {
  var out = [];
  for (var i = 0; i < items.length; i++) {
    var it = items[i];
    if (!it || (it.kind === "x" && Number(it.n) > 2)) {
      if (it && it.stop) break;
      var s = "loop" + i;
      if (on(n, 0)) { s += "0"; log.push(s); }
      if (on(n, 1)) { s += "1"; log.push(s); }
      if (on(n, 2)) { s += "2"; log.push(s); }
      if (on(n, 3)) { s += "3"; log.push(s); }
      if (on(n, 4)) { s += "4"; log.push(s); }
      if (on(n, 5)) { s += "5"; log.push(s); }
      if (on(n, 6)) { s += "6"; log.push(s); }
      if (on(n, 7)) { s += "7"; log.push(s); }
      out.push(s);
      continue;
    }
    if (it.kind === "y") continue;
    if (it.kind === "end") break;
    out.push(it.kind + it.n);
  }
  return out.join(",");
}
// The jump leaves a `try`: a throw in the ending is not for this `catch`.
function leaves(a) {
  var s = "";
  if (a) {
    try {
      if (a.kind === "x") {
        if (Number(a.n) > 2) { s = "out"; }
        else { s = log.push("in") > 0 ? "ran" : ""; return s + a.n; }
      } else {
        s = a.run();
        if (!s) return "empty";
      }
    } catch (e) {
      return "caught " + e.message;
    }
  } else s = "none";
  if (a && a.fail) throw new Error("after " + s);
  log.push("after " + s);
  return s;
}
// A `switch` whose cases share an ending with the code after it.
function cases(k, a) {
  switch (k) {
    case "a": if (a > 1) break; return "a";
    case "b": log.push("b"); if (a > 2) return "b"; break;
    case "c": if (a === 0) { log.push("c0"); break; } if (a > 3) return "c3"; log.push("c");
    default: if (a === 9) return "nine"; log.push("default");
  }
  for (var i = 0; i < a; i++) if (on(a, i)) log.push("bit " + i);
  return k + a;
}
var xs = [null, { kind: "x", n: 5 }, { kind: "x", n: 1 }, { kind: "y", n: 9 }, { kind: "z", n: 9 }];
xs.forEach(function (a) { masks.forEach(function (n) { log.push(long(a, n)); }); });
log.push(looped(xs, 5), looped(xs, 0), looped([{ kind: "z", n: 1 }, { kind: "end" }, null], 1), looped([null, { kind: "x", n: 7, stop: 1 }, null], 255));
var run = function (v) { return function () { if (v === "bad") throw new Error("run"); return v; }; };
[null, { kind: "x", n: 5 }, { kind: "x", n: 1 }, { kind: "q", run: run("ok") }, { kind: "q", run: run("") }, { kind: "q", run: run("bad") }].forEach(function (a) { log.push(leaves(a)); });
try { leaves({ kind: "x", n: 5, fail: 1 }); } catch (e) { log.push("thrown " + e.message); }
["a", "b", "c", "d"].forEach(function (k) { counts.forEach(function (a) { log.push(cases(k, a)); }); });
print(log.join("\n"));
})();
