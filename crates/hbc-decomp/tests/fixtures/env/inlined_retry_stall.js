// versions: 98 99
// handleUpload's stall timer (CoachRX `startUploadTask`, PARENT_CYCLES_PLAN.md §7): hermesc
// inlines `start` into the retry arrow its error callback queues, so the callback and the arrow
// create each other, and only `start` creates them from outside. The inlined `watch` makes one
// compiled stall timer, created by `start`, by the arrow's inlined copy of it, and by the
// progress callback shared between the two. Each must write its own `stalled` and cancel its
// own `task`: the loop's one way in names the family against `start`, and the arrow reads a copy.
(function () {
  var log = [];
  var queue = [];
  var nextId = 1;
  var budget = 20; // a wrong copy that never counts up still stops
  function setT(fn) { queue.push(fn); return nextId++; }
  function clearT(id) { log.push("clear" + id); }
  var makeTask = [function (n) {
    return {
      cancel: function () { log.push("cancel" + n); },
      on: function (progress, err, ok) {
        progress(n * 10);
        if (n < 3) err({ code: "retry" }); else ok("done" + n);
      }
    };
  }][0];
  async function run(limit) {
    var result = null;
    var size = await Promise.resolve(limit * 10);
    var start = function (attempt, earlier) {
      var task = makeTask(attempt);
      var stalled = false;
      var timeout = null;
      var last = 0;
      function watch() {
        clearT(timeout);
        timeout = setT(function () { stalled = true; task.cancel(); });
      }
      watch();
      task.on(
        function (bytes) { if (bytes !== last) { last = bytes; watch(); } },
        function (e) {
          clearT(timeout);
          var details = { code: e.code, attempt: attempt, stalled: stalled };
          if (e.code === "retry" && attempt < limit && budget-- > 0) {
            let delay = attempt * 2;
            setT(function () { log.push("retry" + delay); start(attempt + 1, details); });
            setT(function () { log.push("after" + delay + details.code); });
          } else result = "fail" + attempt + stalled + (earlier ? earlier.attempt : "");
        },
        function (v) { clearT(timeout); result = v + "@" + attempt + "/" + size + stalled + (earlier ? earlier.attempt : ""); }
      );
    };
    start(1, null);
    while (queue.length) queue.shift()();
    return result;
  }
  var api = { run: run };
  api.run(5).then(function (a) { return api.run(2).then(function (b) { print(a, b, log.join(",")); }); });
})();
