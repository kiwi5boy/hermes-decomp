// RxJS's `retry`: the error handler subscribes again, which makes the handler again. The
// count of tries and the subscription are the caller's, one for all of them.
(function () {
  function makeSubscriber(dest, onNext, onDone, onError) {
    return {
      dest, closed: false,
      next(v) { if (!this.closed) onNext ? onNext(v) : dest.next(v); },
      error(e) { if (!this.closed) onError ? onError(e) : dest.error(e); },
      complete() { onDone ? onDone() : dest.complete(); },
      unsubscribe() { this.closed = true; }
    };
  }
  const operate = (init) => (source) => ({ subscribe(sub) { init(source, sub); return sub; } });
  function retry(config) {
    const { count = Infinity, delay, resetOnSuccess = false } = config;
    return count <= 0 ? (x) => x : operate((source, subscriber) => {
      let soFar = 0;
      let innerSub;
      const subscribeForRetry = () => {
        let syncUnsub = false;
        innerSub = source.subscribe(makeSubscriber(subscriber, (value) => {
          if (resetOnSuccess) soFar = 0;
          subscriber.next(value);
        }, undefined, (err) => {
          if (soFar++ < count) {
            const resub = () => {
              if (innerSub) {
                innerSub.unsubscribe();
                innerSub = null;
                subscribeForRetry();
              } else {
                syncUnsub = true;
              }
            };
            if (delay != null) {
              const notifier = typeof delay === "number" ? timer(delay) : delay(err, soFar);
              const notifierSubscriber = makeSubscriber(subscriber, () => {
                notifierSubscriber.unsubscribe();
                resub();
              }, () => { subscriber.complete(); });
              notifier.subscribe(notifierSubscriber);
            } else {
              resub();
            }
          } else {
            subscriber.error(err);
          }
        }));
        if (syncUnsub) {
          innerSub.unsubscribe();
          innerSub = null;
          subscribeForRetry();
        }
      };
      subscribeForRetry();
    });
  }
  const jobs = [];
  const timer = (n) => ({ subscribe(s) { jobs.push(() => s.next(n)); return s; } });
  const make = (name, good) => {
    let n = 0;
    return { subscribe(s) { n++; print(name, "try", n); if (n > 6) { print("too many"); return s; } s.next(n); if (n < good) s.error("e" + n); else s.complete(); return s; } };
  };
  const sink = (name) => ({ next(v) { print(name, "next", v); }, error(e) { print(name, "error", e); }, complete() { print(name, "done"); } });
  const run = () => { while (jobs.length) jobs.shift()(); };
  retry({ count: 2 })(make("a", 9)).subscribe(sink("a"));
  retry({ count: 2, delay: 5 })(make("b", 9)).subscribe(sink("b")); run();
  retry({ count: 3, delay: (e, k) => { print("delay", e, k); return timer(k); } })(make("c", 3)).subscribe(sink("c")); run();
  retry({ count: 1, delay: 1, resetOnSuccess: true })(make("d", 4)).subscribe(sink("d")); run();
  globalThis.keep = [retry, makeSubscriber];
})();
