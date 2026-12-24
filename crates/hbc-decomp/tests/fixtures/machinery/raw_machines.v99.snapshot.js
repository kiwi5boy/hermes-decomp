
// === Orphan Functions ===

function global() {
  let out;
  let walk;
  let drain;
  let g;
  let h;
  globalThis.walk = function walk(arg0, arg1) {
    let closure_2;
    let closure_3;
    let closure_6;
    let closure_0$2;
    let c1;
    let closure_2$2;
    let closure_0 = arg0;
    let closure_1 = arg1;
    let c5 = 0;
    let c8 = 0;
    let c7 = 0;
    return HermesBuiltin.createGenerator(function walk(arg0, value) {
      if (c8 === 2) {
        c8 = 3;
        throw new TypeError("Generator functions may not be called on executing generators");
      } else if (c8 === 3) {
        if (arg0 === 1) {
          throw value;
        } else if (arg0 === 2) {
          return { value, done: true };
        } else {
          return { value: undefined, done: true };
        }
      } else {
        try {
          c8 = 2;
          if (0 === c5) {
            if (arg0 === 1) {
              c8 = 3;
              throw value;
            } else if (arg0 === 2) {
              c8 = 3;
              return { value, done: true };
            } else {
              closure_0$2 = closure_1;
              c1 = undefined;
              closure_2$2 = undefined;
              c7 = 1;
              closure_3 = closure_0;
              closure_2 = closure_0[Symbol.iterator]();
            }
          } else if (1 === c5) {
            c7 = 0;
            const out3 = globalThis.out;
            globalThis.out.push("done:" + closure_0$2);
            throw closure_6;
          } else if (2 === c5) {
            c7 = 1;
            closure_2.return();
            throw closure_6;
          } else if (arg0 === 1) {
            c8 = 3;
            throw value;
          } else if (arg0 === 2) {
            c7 = 1;
            closure_2.return();
            c7 = 0;
            const out2 = globalThis.out;
            globalThis.out.push("done:" + closure_0$2);
            c8 = 3;
            return { value, done: true };
          } else {
            closure_2$2 = value;
            globalThis.out.push(((arg0) => closure_0$2 + arg0)(c1) + ":" + closure_2$2);
            c7 = 1;
          }
          const nextResult = closure_2.next();
          const tmp19 = closure_2;
          if (tmp19 === undefined) {
            c7 = 0;
            const out4 = globalThis.out;
            globalThis.out.push("done:" + closure_0$2);
            c8 = 3;
            return { value: undefined, done: true };
          } else {
            c7 = 2;
            c1 = nextResult;
            c5 = 3;
            c8 = 1;
            return { value: c1, done: false };
          }
        } catch (tmp26) {
          closure_6 = tmp26;
          if (0 === c7) {
            c8 = 3;
            throw tmp26;
          } else if (1 === c7) {
            c5 = 1;
          } else {
            c5 = 2;
          }
        }
      }
    });
  };
  globalThis.drain = function drain(arg0, d) {
    return HermesBuiltin.spawnAsync((arg0, arg1) => {
      let closure_2;
      let closure_3;
      let closure_6;
      let closure_0$2;
      let closure_1$2;
      let c2;
      let closure_3$2;
      let closure_0 = arg0;
      let closure_1 = arg1;
      let c5 = 0;
      let c8 = 0;
      let c7 = 0;
      return HermesBuiltin.createGenerator((arg0, value) => {
        if (c8 === 2) {
          c8 = 3;
          throw new TypeError("Generator functions may not be called on executing generators");
        } else if (c8 === 3) {
          if (arg0 === 1) {
            throw value;
          } else if (arg0 === 2) {
            return { value, done: true };
          } else {
            return { value: undefined, done: true };
          }
        } else {
          try {
            c8 = 2;
            if (0 === c5) {
              if (arg0 === 1) {
                c8 = 3;
                throw value;
              } else if (arg0 === 2) {
                c8 = 3;
                return { value, done: true };
              } else {
                closure_0$2 = closure_1;
                c2 = undefined;
                closure_3$2 = undefined;
                closure_1$2 = 0;
                c7 = 1;
                closure_3 = closure_0;
                closure_2 = closure_0[Symbol.iterator]();
              }
            } else if (1 === c5) {
              c7 = 0;
              const out2 = globalThis.out;
              globalThis.out.push("drained:" + closure_0$2 + ":" + closure_1$2);
              throw closure_6;
            } else if (2 === c5) {
              c7 = 1;
              closure_2.return();
              throw closure_6;
            } else if (arg0 === 1) {
              c8 = 3;
              throw value;
            } else if (arg0 === 2) {
              closure_2.return();
              c7 = 0;
              globalThis.out.push("drained:" + closure_0$2 + ":" + closure_1$2);
              c8 = 3;
              return { value, done: true };
            } else {
              closure_3$2 = value;
              const tmp3 = closure_1$2;
              closure_1$2 = tmp3 + ((value) => value + 1)(closure_3$2);
              c7 = 1;
            }
            const nextResult = closure_2.next();
            const tmp20 = closure_2;
            if (tmp20 === undefined) {
              c7 = 0;
              const out3 = globalThis.out;
              globalThis.out.push("drained:" + closure_0$2 + ":" + closure_1$2);
              c8 = 3;
              return { value: closure_1$2, done: true };
            } else {
              c7 = 2;
              c2 = nextResult;
              const resolved = Promise.resolve(c2 * 10);
              c5 = 3;
              c8 = 1;
              return { value: resolved, done: false };
            }
          } catch (tmp31) {
            closure_6 = tmp31;
            if (0 === c7) {
              c8 = 3;
              throw tmp31;
            } else if (1 === c7) {
              c5 = 1;
            } else {
              c5 = 2;
            }
          }
        }
      });
    }, this, arguments);
  };
  globalThis.out = [];
  globalThis.g = globalThis.walk([1, 2, 3], "w");
  const nextResult = globalThis.g.next();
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
