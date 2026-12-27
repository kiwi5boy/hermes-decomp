// versions: 96 98 99
// React Native's injected handlers (Equinox modules 876, 1985): one function sets a variable
// that its own scope never says, and a function further in reads it. Each named it by its own
// depth, `closure_1_2` and `closure_2_2`, so the reader never saw the handler.
(function (global) {
  var log = [];
  function make(name) {
    var handler, flushes;
    global["set" + name] = function (fn, n) { handler = fn; flushes = n; };
    global["run" + name] = function (value) {
      return [value].map(function (v) {
        if (handler != null) { return handler(v) + " x" + flushes; }
        return "no handler for " + v;
      })[0];
    };
  }
  make("First");
  make("Second");
  log.push(global.runFirst("a"));
  global.setFirst(function (v) { return "handled " + v; }, 3);
  log.push(global.runFirst("b"));
  log.push(global.runSecond("c"));
  print(log.join("\n"));
})(typeof globalThis !== "undefined" ? globalThis : this);
