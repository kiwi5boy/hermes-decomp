// versions: 98 99
// handleUpload's shape (CoachRX, PARENT_CYCLES_PLAN.md): an async function's retry starter,
// kept as a function, whose error callback calls it again, so hermesc inlines the starter into
// the callback and the callback creates itself. Each callback must read its own attempt and timer.
(function () {
  var log = [];
  var keep = [];
  var nextId = 1;
  function setT() { return nextId++; }
  function clearT(id) { log.push("clear" + id); }
  function makeTask(n) {
    return { on: function (ok, err) { if (n < 3) err({ code: "retry" }); else ok("done" + n); } };
  }
  async function run(limit) {
    var result = null;
    var size = await Promise.resolve(limit * 10);
    var start = function (attempt) {
      var timeout = setT();
      makeTask(attempt).on(
        function (v) { clearT(timeout); result = v + "@" + attempt + "/" + size; },
        function (e) {
          clearT(timeout);
          if (e.code === "retry" && attempt < limit) start(attempt + 1);
          else result = "fail" + attempt;
        }
      );
    };
    start(1);
    keep.push(start);
    return result;
  }
  var api = { run: run };
  api.run(5).then(function (a) { return api.run(2).then(function (b) { print(a, b, log.join(","), keep.length); }); });
})();
