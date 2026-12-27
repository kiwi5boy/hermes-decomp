// versions: 98 99
// Sentry's time-to-display (CoachRX module 1563): a helper inlined into two callers runs a
// generator, whose timer callback, made after a `yield`, reads the helper's argument and the
// module's variables. The generator's block hangs off the helper's scope, one per caller.
(function (global) {
  var log = [];
  var timers = [];
  var frames = new Map();
  var limit = 10;
  function wait() { return "waited"; }
  function spawn(make) {
    var g = make();
    var step = g.next();
    while (!step.done) { step = g.next(step.value); }
    return step.value;
  }
  function capture(id) {
    return spawn(function* () {
      if (global.native !== false) {
        try {
          var start = yield wait();
          var timer = function () {
            if (frames.get(id)) {
              frames.delete(id);
              log.push("cleaned " + id + " after " + limit);
            }
          };
          timers.push(timer);
          if (!frames.has(id)) { frames.set(id, { start: null, timer: timer }); }
          var frame = frames.get(id);
          if (frame) { frame.start = start; log.push("start " + id + " " + frame.start); }
        } catch (e) { log.push("failed " + id + " " + e); }
      }
    });
  }
  global.first = function (span) { log.push("first"); capture(span.id); return span; };
  global.second = function (span) { log.push("second"); capture(span.id); return span; };
  global.first({ id: "one" });
  global.second({ id: "two" });
  log.push("held " + frames.size);
  timers.forEach(function (t) { t(); });
  log.push("left " + frames.size);
  print(log.join("\n"));
})(typeof globalThis !== "undefined" ? globalThis : this);
