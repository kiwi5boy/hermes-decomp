
// === Orphan Functions ===

function global() {
  globalThis.walk = function* walk(arg0, arg1) {
    let closure_0 = arg0;
    let closure_1 = arg1;
    const closure_0$2 = closure_1;
    let item10052;
    let closure_2;
    try {
      for (const item10052 of closure_0) {
        closure_2 = yield item10052;
        let out = globalThis.out;
        let arr = globalThis.out.push(((arg0) => closure_0$2 + arg0)(item10052) + ":" + closure_2);
        continue;
      }
    } finally {
      const out2 = globalThis.out;
      globalThis.out.push("done:" + closure_0$2);
    }
  };
  globalThis.drain = async function drain(arg0, d) {
    let closure_1$2;
    let closure_0 = arg0;
    let closure_1 = d;
    const closure_0$2 = closure_1;
    let item10055;
    let closure_3;
    closure_1$2 = 0;
    try {
      for (const item10055 of closure_0) {
        let _Promise = Promise;
        closure_3 = await Promise.resolve(item10055 * 10);
        let tmp2 = closure_1$2;
        closure_1$2 = tmp2 + ((arg0) => arg0 + 1)(closure_3);
        continue;
      }
    } finally {
      globalThis.out.push("drained:" + closure_0$2 + ":" + closure_1$2);
    }
    return closure_1$2;
  };
  globalThis.out = [];
  globalThis.g = globalThis.walk([1, 2, 3], "w");
  globalThis.g.next();
  globalThis.g.next("a");
  globalThis.g.return(9);
  globalThis.h = globalThis.walk([4], "v");
  globalThis.h.next();
  globalThis.h.next("b");
  globalThis.h.next("c");
  const drainResult = globalThis.drain([1, 2], "d");
  return drainResult.then((result) => {
    globalThis.out.push(result);
    globalThis.print(globalThis.out.join(" | "));
  });
}
