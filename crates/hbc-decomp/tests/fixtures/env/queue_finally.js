// A generator that drains a queue until told to stop, and cleans up in its `finally`.
(function () {
  function drain(source, log) {
    var queue = [], errors = [], stopped = false, wake = null;
    var abort = function () { log.push("abort"); };
    source.on(function (v) { queue.push(v); }, function (e) { errors.push(e); });
    return (function* () {
      try {
        while (!stopped) {
          if (queue.length > 0) { yield queue.shift(); }
          else if (errors.length > 0) { var error = errors.shift(); throw error; }
          else {
            var next = yield { wait: function () { return wake; } };
            if (!stopped && next) yield next;
          }
        }
      } finally {
        stopped = true;
        abort();
        source.close();
      }
    })();
  }
  function run(name, values, errors, act) {
    var log = [], it = drain({
      on: function (v, e) { values.forEach(v); errors.forEach(e); },
      close: function () { log.push("close"); }
    }, log);
    try { act(it, log); } catch (e) { log.push("threw " + e); }
    print(name + ": " + log.join(", "));
  }
  var step = function (it, log, v) { var r = it.next(v); log.push(typeof r.value + " " + r.done); };
  run("return", [1, 2], [], function (it, log) { step(it, log); log.push(it.return(7).value); step(it, log); });
  run("throw", [1, 2], [], function (it, log) { step(it, log); it.throw("no"); });
  run("error", [1], ["bad"], function (it, log) { step(it, log); step(it, log); step(it, log); });
  run("wait", [], [], function (it, log) { step(it, log); step(it, log, "x"); step(it, log); log.push(it.return(8).value); });
  globalThis.k = [drain];
})();
