
// === Orphan Functions ===

function global() {
  globalThis.ticks = function* ticks(arg0, arg1) {
    let closure_2;
    let closure_0 = arg0;
    let closure_1 = arg1;
    const closure_0$2 = closure_0;
    const closure_1$2 = closure_1;
    let closure_3;
    closure_2 = 0;
    if (closure_2 < closure_1) {
      do {
        closure_3 = yield closure_2;
        let tmp2 = globalThis;
        let out = globalThis.out;
        let arr = globalThis.out.push(((arg0) => closure_0$2 + arg0 + ":" + closure_3 + ":" + closure_2)(closure_2));
        closure_2 = closure_2 + 1;
      } while (closure_2 < closure_1$2);
    }
  };
  globalThis.out = [];
  class Box {
    constructor(base) {
      this.base = base;
    }
    async collect(arg0) {
      let closure_3;
      const self = this;
      let closure_1 = arg0;
      let closure_4 = self;
      const closure_1$2 = closure_1;
      let closure_0;
      let closure_2 = [];
      closure_3 = 0;
      if (closure_3 < closure_1) {
        do {
          let tmp9 = globalThis;
          let _globalThis = globalThis;
          let _Promise = globalThis.Promise;
          closure_0 = await _Promise.resolve(closure_3 * 10);
          let arr = closure_2.push(() => closure_4.base + ":" + closure_0 + ":" + closure_3 + ":" + closure_1$2);
          closure_3 = closure_3 + 1;
        } while (closure_3 < closure_1$2);
      }
      const mapped = closure_2.map((fn) => fn());
      return mapped.join(",");
    }
  }
  const prototype = Box.prototype;
  globalThis.g = globalThis.ticks("t", 3);
  globalThis.g.next();
  globalThis.g.next("a");
  globalThis.g.next("b");
  globalThis.g.next("c");
  const obj = Object.create(Box.prototype);
  obj.base = "b";
  const collectResult = obj.collect(3);
  return collectResult.then((result) => {
    globalThis.out.push(result);
    globalThis.print(globalThis.out.join(" | "));
  });
}
