// An ending two tests jump to, with a branch of its own, so it is no plain
// `return` tail: held back to print after the outer `if`, the second test's way
// there printed as nothing (Sentry's `isValidSampleRate`: `NaN` passed).
(function () {
var log = [];
var debug = true;
function warn(s) { log.push("warn " + s); }
function validRate(rate) {
  if (!(typeof rate === "number" || typeof rate === "boolean") || (typeof rate === "number" && isNaN(rate))) {
    if (debug) warn("not a rate: " + String(rate));
    return false;
  }
  if (rate === true || rate === false) return true;
  if (rate < 0 || rate > 1) {
    if (debug) warn("out of range: " + rate);
    return false;
  }
  return true;
}
// The ending runs on to the end of the function instead.
function label(a, b) {
  var out = "";
  if (!a || (a.kind === "x" && Number(a.n) > b)) {
    if (debug) out += "bad ";
    log.push("label");
    return out + "none";
  }
  if (a.kind === "y") out += "y";
  else log.push("other " + a.kind);
  return out + a.n;
}
// Inside a `try` the ending is after, a throw in it is not the `catch`'s.
function guarded(a) {
  if (!a || a.skip) {
    if (debug) warn("guarded");
    if (a && a.fail) throw new Error("ending");
    return "ending";
  }
  try {
    if (a.kind === "x" && Number(a.n) > 1) throw new Error("body");
    log.push("ran " + a.n);
  } catch (e) {
    return "caught " + e.message;
  }
  return "done";
}
// In a loop, with a `continue` past the ending.
function loops(items) {
  var n = 0;
  for (var i = 0; i < items.length; i++) {
    var it = items[i];
    if (!it || (it.kind === "x" && isNaN(it.n))) {
      if (debug) warn("item " + i);
      return -1;
    }
    if (it.kind === "y") continue;
    n += it.n;
  }
  return n;
}
[0.5, 2, -1, NaN, true, false, "1", null].forEach(function (r) { log.push(String(r) + " " + validRate(r)); });
debug = false;
log.push(validRate(NaN), validRate("x"), validRate(1));
debug = true;
[null, { kind: "x", n: 5 }, { kind: "x", n: 1 }, { kind: "y", n: 9 }, { kind: "z", n: 9 }].forEach(function (a) { log.push(label(a, 2)); });
[null, { skip: 1 }, { kind: "x", n: 5 }, { kind: "x", n: 1 }, { kind: "y", n: 5 }].forEach(function (a) { log.push(guarded(a)); });
try { guarded({ skip: 1, fail: 1 }); } catch (e) { log.push("thrown " + e.message); }
log.push(loops([{ kind: "x", n: 1 }, { kind: "y", n: 2 }, { kind: "z", n: 3 }]), loops([{ kind: "x", n: NaN }]), loops([{ kind: "z", n: 1 }, null]));
print(log.join("\n"));
})();
