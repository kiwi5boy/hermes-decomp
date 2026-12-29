// TypeScript's `async` for older targets: `__awaiter` steps a generator with `next` and `throw` alone.
(function () {
  var __awaiter = (this && this.__awaiter) || function (thisArg, _arguments, P, generator) {
    function adopt(value) { return value instanceof P ? value : new P(function (resolve) { resolve(value); }); }
    return new (P || (P = Promise))(function (resolve, reject) {
      function fulfilled(value) { try { step(generator.next(value)); } catch (e) { reject(e); } }
      function rejected(value) { try { step(generator["throw"](value)); } catch (e) { reject(e); } }
      function step(result) { result.done ? resolve(result.value) : adopt(result.value).then(fulfilled, rejected); }
      step((generator = generator.apply(thisArg, _arguments || [])).next());
    });
  };
  function Call(log) { this.log = log; this.ready = false; }
  Call.prototype.start = function (signal, late) {
    return __awaiter(this, void 0, void 0, function* () {
      if (this.over) { return; }
      this.log.push("start " + signal.id);
      const was = this.ready;
      this.ready = true;
      try {
        if (signal.over) { return; }
        if (signal.ignored) { return this.reject(signal); }
        if (signal.kind === "web") {
          try { this.prepare(signal); }
          catch (e) { this.log.push("failed " + e); yield this.reject(signal); throw e; }
        }
        this.log.push("ack " + late);
      } finally {
        if (!was) { this.log.push("initialized"); }
        this.log.push("contact");
        this.log.push("confirmed");
      }
      yield this.reject(signal);
      this.log.push("end");
    });
  };
  Call.prototype.reject = function (s) { return Promise.resolve("rejected " + s.id); };
  Call.prototype.prepare = function (s) { if (s.bad) throw "bad"; };
  function show(signal) {
    var log = [];
    var done = function (how) { return function (v) { print(how + " " + v + ": " + log.join(", ")); }; };
    return new Call(log).start(signal, 1).then(done("ok"), done("error"));
  }
  show({ id: 1 }).then(function () { return show({ id: 2, over: true }); })
    .then(function () { return show({ id: 3, ignored: true }); })
    .then(function () { return show({ id: 4, kind: "web" }); })
    .then(function () { return show({ id: 5, kind: "web", bad: true }); });
  globalThis.k = [Call];
})();
