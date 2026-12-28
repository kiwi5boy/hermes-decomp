// A function made by its creator and by a copy of it inlined below prints under the
// first: a local on the way hid the outer variable it reads (redux-thunk).
(function () {
function createThunk(extra) {
  return function (api) {
    var dispatch = api.dispatch, getState = api.getState;
    return function (next) {
      return function (action) {
        if (typeof action === "function") return action(dispatch, getState, extra);
        return next(action);
      };
    };
  };
}
var thunk = createThunk();
thunk.withExtra = createThunk;
function run(mw) {
  "noinline";
  var api = { dispatch: function (x) { return "d" + x; }, getState: function () { return "s"; } };
  var h = mw(api)(function (a) { return "next " + a; });
  print(h("plain"));
  print(h(function (d, g, e) { return [d(1), g(), e].join(","); }));
}
run(thunk);
run(thunk.withExtra("extra"));
})();
