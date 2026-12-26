// Factories called on the spot, as Reanimated's worklets are: hermesc -O inlines
// them, so one function creates a scope for each, all with slots 0 and 1. Three or
// more shared one set of names, and only the last one's values were stored
// (CoachRX 233 module 2670).
function useHandlers(state, source, onStart, onEnd, other, onFail) {
  const start = (function (init) {
    const data = init.data;
    const s = init.state;
    const cb = init.onStart;
    const f = function start(event) {
      s.value = 1;
      cb(s, event);
    };
    f.data = data;
    return f;
  })({ data: "start", state: state, onStart: onStart });
  const end = (function (init) {
    const data = init.data;
    const s = init.source;
    const cb = init.onEnd;
    const f = function end(event) {
      s.value = 2;
      cb(s, event);
    };
    f.data = data;
    return f;
  })({ data: "end", source: source, onEnd: onEnd });
  const fail = (function (init) {
    const data = init.data;
    const s = init.other;
    const cb = init.onFail;
    const f = function fail(event) {
      s.value = 3;
      cb(s, event);
    };
    f.data = data;
    return f;
  })({ data: "fail", other: other, onFail: onFail });
  return [start, end, fail];
}
function useUnpacked(state, source, onStart, onEnd, other, onFail) {
  const start = (function (init) {
    const [data, s, cb] = init;
    const f = function start(event) {
      s.value = 1;
      cb(s, event);
    };
    f.data = data;
    return f;
  })(["start", state, onStart]);
  const end = (function (init) {
    const [data, s, cb] = init;
    const f = function end(event) {
      s.value = 2;
      cb(s, event);
    };
    f.data = data;
    return f;
  })(["end", source, onEnd]);
  const fail = (function (init) {
    const [data, s, cb] = init;
    const f = function fail(event) {
      s.value = 3;
      cb(s, event);
    };
    f.data = data;
    return f;
  })(["fail", other, onFail]);
  return [start, end, fail];
}
function run(use) {
  const a = { value: 0 };
  const b = { value: 0 };
  const c = { value: 0 };
  const log = [];
  const made = use(a, b, (s, e) => log.push("start", s.value, e), (s, e) => log.push("end", s.value, e), c, (s, e) => log.push("fail", s.value, e));
  made[0]("x");
  made[1]("y");
  made[2]("z");
  return [a.value, b.value, c.value, made.map((f) => f.data).join(","), log.join(" ")].join(" ");
}
print(run(useHandlers));
print(run(useUnpacked));
