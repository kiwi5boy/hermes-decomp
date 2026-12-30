// Names a target reads. Mattermost 3382 printed two undeclared: `id`, set on both sides of a
// branch and read only as the key of a `delete`, and `pair`, whose first item is the key
// its second is stored under (`map[pair[0]] = pair[1]`).
function forget(streams, reverse, stream) {
  delete reverse[streams[stream.id] ? streams[stream.id].id : stream.id];
  delete streams[stream.id];
  return JSON.stringify([streams, reverse]);
}
var store = (function () {
  function _arrayWithHoles(r) { if (Array.isArray(r)) return r; }
  function _iterableToArrayLimit(r, l) { var a = []; for (var x of r) { a.push(x); if (a.length === l) break; } return a; }
  function _nonIterableRest() { throw new TypeError("Invalid attempt to destructure non-iterable instance."); }
  function _slicedToArray(r, e) { return _arrayWithHoles(r) || _iterableToArrayLimit(r, e) || _nonIterableRest(); }
  function store(message, name, text) {
    if (name === "map") {
      var _entry = text.split("="), _entry2 = _slicedToArray(_entry, 2), key = _entry2[0], value = _entry2[1];
      message[name][key] = value;
    } else {
      message[name] = text;
    }
    return JSON.stringify(message);
  }
  return store;
})();
// The step of a `for`, set on both sides of a branch.
function climb(up, n) {
  var out = [], step;
  if (up) step = n.length; else step = -n.length;
  for (var i = 0; Math.abs(i) < 9; i += step) out.push(i);
  return out.join();
}
print(climb(true, "abcd"), climb(false, "abc"));
print(forget({ a: { id: "x" } }, { x: 1, a: 2, b: 3 }, { id: "a" }));
print(forget({ a: { id: "x" } }, { x: 1, a: 2, b: 3 }, { id: "b" }));
print(store({ map: { p: 0 } }, "map", "q=7"), store({}, "name", "r"));
