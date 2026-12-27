// versions: 96 98 99
// `useCallback(first, deps)` between two callbacks that are built in place (Reanimated's
// worklet factories): the call must not move past the stores of the second one's variables.
// The callee is a value of the function's own, so nothing else holds the call back.
(function () {
  var shared = "none", seen = [];
  var hooks = {
    callback: function (f, deps) { seen.push(shared + ":" + deps.length); return f; },
    reaction: function (f, g) { seen.push(shared); return f() + g(); },
  };
  function hook(props) {
    var callback = props.hooks.callback, reaction = props.hooks.reaction;
    var first = callback(function () { return props.a; }, [props.a, props.b]);
    var [left, right] = [props.b, props.c];
    shared = right;
    return reaction(function () { return left + shared; }, first);
  }
  globalThis.api = [hook, function () { return seen.join(); }, hooks];
})();
print(api[0]({ hooks: api[2], a: 1, b: 2, c: "x" }), api[0]({ hooks: api[2], a: 3, b: 4, c: "y" }));
print(api[1]());
