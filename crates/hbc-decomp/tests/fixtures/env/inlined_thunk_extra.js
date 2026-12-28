// A function its maker returned, inlined beside the call that made it: the call goes
// back to the original, and what the copy makes still reads its argument.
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
  var api = { dispatch: function (x) { return "d" + x; }, getState: function () { return "s"; } };
  var h = mw(api)(function (a) { return "next " + a; });
  print(h("plain"));
  print(h(function (d, g, e) { return [d(1), g(), e].join(","); }));
}
run(thunk);
run(thunk.withExtra("extra"));
})();
