// The catch leaves past the code behind its try, through the finally around both.
(function () {
  var log = [];
  function make(ref) {
    return function* (item, at = null) {
      if (ref.current) return;
      ref.current = true;
      try {
        log.push("restoring");
        try { yield item.sha; } catch (e) { log.push("failed"); return; }
        log.push("restored " + item.short);
        if (at != null) { var err = yield at; if (err != null) log.push("error " + err); }
      } finally { ref.current = false; }
    };
  }
  function drive(steps, at, busy) {
    log.length = 0; var ref = { current: busy }, it = make(ref)({ sha: 1, short: "s" }, at);
    for (var i = 0; i < steps.length; i++) { try { var r = it[steps[i]](i); log.push(steps[i] + " " + r.value + " " + r.done + " " + ref.current); } catch (e) { log.push("out " + e + " " + ref.current); } }
    print(log.join(", "));
  }
  drive(["next", "next"]); drive(["next", "throw", "next"]); drive(["next", "next", "next"], 5); drive(["next", "next", "throw"], 5);
  drive(["next", "return"]); drive(["next", "next", "return"], 5); drive(["next", "next"], 5, true); drive(["return", "next"]);
  globalThis.k = [make, drive];
})();
