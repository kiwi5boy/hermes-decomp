// versions: 96 98 99
// `argument_left_out` where the helper also runs on its own: the inlined copy's scope holds
// only the argument left out, so no instruction stores or reads it there, and the closures
// read an outer variable of the helper's name for it (Discord modules 861, 11321).
(function (global) {
  var log = [];
  global.fill = function (obj, key, make) { obj[key] = make(obj[key]); };
  function wrap(onDone, skip) {
    if (skip && !global.native) return;
    global.fill(global, "load", function (original) {
      return function (a) {
        if (!onDone) log.push("start " + a);
        var r = original(a);
        return [1].map(function () { if (onDone) { onDone(r); } else { log.push("end " + r); } return r; })[0];
      };
    });
  }
  global.wrap = wrap;
  function original(a) { return "got " + a; }
  global.addStart = function (first, skip) {
    log.push("add " + first);
    return function () {
      wrap(undefined, skip);
      return "wrapped " + skip;
    };
  };
  global.native = true;
  global.load = original;
  log.push(global.addStart("x", 0)());
  global.load("one");
  global.load = original;
  log.push(global.addStart("y", "no")());
  global.wrap(function (r) { log.push("own " + r); });
  global.load("two");
  print(log.join("\n"));
})(typeof globalThis !== "undefined" ? globalThis : this);
