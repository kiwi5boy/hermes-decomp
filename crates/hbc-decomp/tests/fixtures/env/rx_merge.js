// RxJS's `mergeInternals`: `doInnerSub` returns nothing and is inlined where a value comes
// in, where a buffered one is taken, and in the scheduled callback; the function itself is
// gone from the bytecode.
(function () {
  function makeSubscriber(dest, onNext, onDone, onError, onFinal) {
    let closed = false;
    const end = (f) => { if (closed) return; closed = true; f(); if (onFinal) onFinal(); };
    return {
      next(v) { if (!closed) onNext ? onNext(v) : dest.next(v); },
      error(e) { end(() => onError ? onError(e) : dest.error(e)); },
      complete() { end(() => onDone ? onDone() : dest.complete()); }
    };
  }
  const innerFrom = (list) => ({ later: null, subscribe(s) {
    const go = () => { for (const v of list) s.next(v); s.complete(); };
    if (list.wait) jobs.push(go); else go();
    return s;
  } });
  const executeSchedule = (dest, scheduler, work) => { scheduler.push(work); };
  const jobs = [];
  const run = () => { while (jobs.length) jobs.shift()(); };
  function mergeInternals(source, subscriber, project, concurrent, onBeforeNext, expand, innerSubScheduler, additionalFinalizer) {
    var buffer = [];
    var active = 0;
    var index = 0;
    var isComplete = false;
    var checkComplete = function () {
      if (isComplete && !buffer.length && !active) subscriber.complete();
    };
    var outerNext = function (value) { return active < concurrent ? doInnerSub(value) : buffer.push(value); };
    var doInnerSub = function (value) {
      expand && subscriber.next(value);
      active++;
      var innerComplete = false;
      innerFrom(project(value, index++)).subscribe(makeSubscriber(subscriber, function (innerValue) {
        onBeforeNext === null || onBeforeNext === void 0 ? void 0 : onBeforeNext(innerValue);
        if (expand) outerNext(innerValue); else subscriber.next(innerValue);
      }, function () { innerComplete = true; }, undefined, function () {
        if (innerComplete) {
          try {
            active--;
            var _loop_1 = function () {
              var bufferedValue = buffer.shift();
              if (innerSubScheduler) {
                executeSchedule(subscriber, innerSubScheduler, function () { return doInnerSub(bufferedValue); });
              } else {
                doInnerSub(bufferedValue);
              }
            };
            while (buffer.length && active < concurrent) _loop_1();
            checkComplete();
          } catch (err) { subscriber.error(err); }
        }
      }));
    };
    source.subscribe(makeSubscriber(subscriber, outerNext, function () { isComplete = true; checkComplete(); }));
    return function () { additionalFinalizer === null || additionalFinalizer === void 0 ? void 0 : additionalFinalizer(); };
  }
  globalThis.merge = mergeInternals;
  const sink = (n) => ({ next(v) { print(n, "next", v); }, error(e) { print(n, "error", e); }, complete() { print(n, "done"); } });
  const wait = (l) => { l.wait = true; return l; };
  globalThis.merge(innerFrom([1, 2, 3]), sink("a"), (v, i) => [v * 10, i], 9)(); run();
  globalThis.merge(innerFrom([1, 2, 3, 4]), sink("b"), (v, i) => wait([v * 10, i]), 2, (v) => print("before", v))(); run();
  globalThis.merge(innerFrom([1, 2, 3]), sink("c"), (v, i) => wait([v, i]), 1, null, false, jobs, () => print("final"))(); run();
  globalThis.merge(innerFrom([1, 2]), sink("d"), (v, i) => v < 5 ? [v * 2] : [], 3, undefined, true)(); run();
  globalThis.merge(innerFrom([1, 2]), sink("e"), (v) => { if (v > 1) throw "bad"; return wait([v]); }, 1)(); run();
  globalThis.keep = [mergeInternals, makeSubscriber];
})();
