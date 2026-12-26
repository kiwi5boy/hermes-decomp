// versions: 98 99
// web-vitals' `bindReporter` and moment's `addRegexToken`: a helper inlined into several
// functions, called without its last argument. No instruction stores into that slot of the
// helper's scope, so the shared closure reads `undefined`, from a name nothing declared.
(function () {
  function cleanup(type, fn, stop) {
    return function (x) { if (stop) stop(); return type + fn(x); };
  }
  function lcp(fn) { return cleanup("lcp:", fn); }
  function cls(fn) { return cleanup("cls:", fn); }
  function inp(fn) { return cleanup("inp:", fn, function () { print("stopped"); }); }
  var api = { lcp: lcp, cls: cls, inp: inp };
  globalThis.api = api;
  var twice = function (x) { return x * 2; };
  print(globalThis.api.lcp(twice)(1), globalThis.api.cls(twice)(2), globalThis.api.inp(twice)(3));
})();
