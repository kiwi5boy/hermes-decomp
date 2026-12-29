// A factory whose methods replace its own functions: react-query's `notifyManager`.
(function () {
  const later = (f) => f();
  function createNotifyManager() {
    let queue = [], transactions = 0;
    let notifyFn = (callback) => { callback(); };
    let batchNotifyFn = (callback) => { callback(); };
    let scheduleFn = later;
    const flush = () => {
      const originalQueue = queue;
      queue = [];
      if (originalQueue.length) scheduleFn(() => { batchNotifyFn(() => { originalQueue.forEach((callback) => { notifyFn(callback); }); }); });
    };
    return {
      batch: (callback) => { let result; transactions++; try { result = callback(); } finally { transactions--; if (!transactions) flush(); } return result; },
      schedule: (callback) => { if (transactions) queue.push(callback); else scheduleFn(() => { notifyFn(callback); }); },
      setNotifyFunction: (fn) => { notifyFn = fn; },
      setBatchNotifyFunction: (fn) => { batchNotifyFn = fn; },
      setScheduler: (fn) => { scheduleFn = fn; },
    };
  }
  const m = createNotifyManager();
  m.schedule(() => print("plain"));
  m.setNotifyFunction((f) => { print("notify"); f(); });
  m.setBatchNotifyFunction((f) => { print("batch"); f(); });
  m.setScheduler((f) => { print("schedule"); f(); });
  m.schedule(() => print("one"));
  m.batch(() => { m.schedule(() => print("two")); m.schedule(() => print("three")); });
  globalThis.other = createNotifyManager;
})();
