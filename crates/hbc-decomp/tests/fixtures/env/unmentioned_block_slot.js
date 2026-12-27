// versions: 96 98 99
// A variable only an inner function stores and reads, declared in a block of
// a function with a temporary that is named alike. Reselect's `lastResult` and
// the memoized function beside it were both `applyResult`: the first call put
// its result where the function was. React's stack-frame `prefix` was taken
// for declared, and was not.
globalThis.memo = function (fn) {
  var last = null, value;
  return function () {
    var key = [].slice.call(arguments).join();
    if (key !== last) { last = key; value = fn.apply(null, arguments); }
    return value;
  };
};
globalThis.creator = function (memoize) {
  return function (inputs, fn, extra) {
    if (typeof fn !== "function") throw new Error("no function");
    {
      var count = 0;
      var lastResult;
      var wrapped = memoize.apply(undefined, [function () {
        count++;
        return fn.apply(null, arguments);
      }].concat(extra));
      var check = memoize(function () {
        const params = [];
        for (let i = 0; i < inputs.length; i++) params.push(inputs[i].apply(null, arguments));
        lastResult = wrapped.apply(null, params);
        return lastResult;
      });
      return Object.assign(check, {
        wrapped: wrapped,
        lastResult: function () { return lastResult; },
        count: function () { return count; },
      });
    }
  };
};
var select = globalThis.creator(globalThis.memo)(
  [function (s) { return s.a; }, function (s) { return s.b; }],
  function (a, b) { return a + b; },
  []
);
var out = [String(select.lastResult())];
out.push(select({ a: 1, b: 2, toString: function () { return "one"; } }));
out.push(select({ a: 3, b: 4, toString: function () { return "two"; } }));
out.push(select.lastResult(), select.count(), typeof select.wrapped);
print(out.join());
