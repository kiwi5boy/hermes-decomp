// versions: 96 98 99
// A call whose result is used once, then a store into a variable the callee reads
// (Preact's `currentHook = 1` before `useReducer(...)`): the call must not move past it.
// The callees are picked at run time, so hermesc cannot inline them.
(function () {
  var hook = 0, seen = [];
  function get(type) { seen.push((hook || type) + ":" + type); hook = 0; return type; }
  var memo = globalThis.none || function (f, deps) { get(7); return f(deps); };
  var reducer = globalThis.none || function (r, init) { get(2); return [init, r]; };
  var view = globalThis.none || function (a, b, c) { return [a, b, c]; };
  function panel(props) {
    hook = 9;
    var icon = memo(function (d) { return { n: props.name, d: d }; }, []);
    hook = 1;
    var pair = reducer(function (a) { return a + 1; }, 4);
    return view(icon, pair[1](pair[0]), props.open);
  }
  globalThis.api = [panel, function () { return seen.join(); }];
})();
print(JSON.stringify(api[0]({ open: true, name: "a" })), JSON.stringify(api[0]({ open: false, name: "b" })));
print(api[1]());
