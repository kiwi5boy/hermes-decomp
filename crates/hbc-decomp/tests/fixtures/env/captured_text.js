// A text built from a captured variable, stored back into it and returned
// (Reanimated's `convertAnimationObjectToKeyframes` in Equinox): it was built
// a second time, from the new value.
globalThis.keyframes = function (name, steps) {
  var out = "@keyframes " + name + " { ";
  for (var k in steps) {
    out += k + "% { ";
    steps[k].forEach(function (s) { out += s + "; "; });
    out += "} ";
  }
  out += "} ";
  return out;
};
globalThis.closed = function (o, each) {
  let out = o.name;
  each(function (s) { out += s; });
  out += "} ";
  return out;
};
print(closed({ name: "n" }, function (f) { f("a"); f("b"); }));
print(keyframes("fade", { 0: ["opacity: 0"], 100: ["opacity: 1", "top: 0"] }));
