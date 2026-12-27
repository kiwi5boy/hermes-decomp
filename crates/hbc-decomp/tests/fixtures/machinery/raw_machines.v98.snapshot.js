
// === Orphan Functions ===

function global() {
  let out;
  let walk;
  let drain;
  let g;
  let h;
  globalThis.walk = function walk(arg0, arg1) {
    let closure_1_4;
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
      const tmp2 = c8;
      if (c8 === 2) {
        c8 = 3;
        throw new TypeError("Generator functions may not be called on executing generators");
      } else if (tmp2 === 3) {
        if (arg0 === 1) {
          throw value;
        } else if (arg0 === 2) {
          return { value, done: true };
        } else {
          return { value: undefined, done: true };
        }
      } else {
        while (true) {
          try {
            c8 = 2;
            let tmp3 = c5;
            if (0 === c5) {
              if (arg0 === 1) {
                c8 = 3;
                throw value;
              } else if (arg0 === 2) {
                c8 = 3;
                let obj3 = { value, done: true };
                return obj3;
              } else {
                closure_0$2 = closure_1;
                c1 = undefined;
                closure_2$2 = undefined;
                c7 = 1;
                closure_3 = closure_0;
                let tmp37 = closure_0[Symbol.iterator]();
                closure_3 = closure_0;
                closure_2 = tmp37;
              }
            } else if (1 === tmp3) {
              let tmp16 = closure_6;
              c7 = 0;
              let out3 = globalThis.out;
              let arr = globalThis.out.push("done:" + closure_0$2);
              throw tmp16;
            } else if (2 === tmp3) {
              let tmp12 = closure_6;
              c7 = 1;
              if (closure_2?.return != null) {
                closure_2.return();
              }
              throw tmp12;
            } else if (arg0 === 1) {
              c8 = 3;
              throw value;
            } else if (arg0 === 2) {
              c7 = 1;
              if (closure_2?.return != null) {
                closure_2.return();
              }
              c7 = 0;
              let out2 = globalThis.out;
              let arr4 = globalThis.out.push("done:" + closure_0$2);
              c8 = 3;
              break;
            } else {
              closure_2$2 = value;
              let arr5 = globalThis.out.push(((arg0) => closure_0$2 + arg0)(c1) + ":" + closure_2$2);
              c7 = 1;
            }
            let tmp21 = closure_2;
            let nextResult = closure_2.next();
            closure_2 = tmp21;
            if (tmp21 === undefined) {
              c7 = 0;
              let out4 = globalThis.out;
              let arr6 = globalThis.out.push("done:" + closure_0$2);
              c8 = 3;
              return { value: undefined, done: true };
            } else {
              c7 = 2;
              c1 = nextResult;
              let tmp24 = c1;
              c5 = 3;
              c8 = 1;
              let obj4 = { value: tmp24, done: false };
              return obj4;
            }
          } catch (tmp28) {
            closure_6 = tmp28;
            if (0 === c7) {
              c8 = 3;
              throw tmp28;
            } else {
              if (1 === c7) {
                c5 = 1;
                continue;
              } else {
                c5 = 2;
                continue;
              }
              continue;
            }
          }
        }
        return { value, done: true };
      }
    });
  };
  globalThis.drain = async function drain(arg0, d) {
    let closure_1$2;
    let closure_6;
    let closure_0 = arg0;
    let closure_1 = d;
    const closure_0$2 = closure_1;
    let iter;
    let closure_3$2;
    closure_1$2 = 0;
    try {
      const tmp21 = closure_0[Symbol.iterator]();
      let closure_3 = closure_0;
      let closure_2 = tmp21;
      while (true) {
        let tmp14 = closure_2;
        iter = closure_2.next();
        closure_2 = tmp14;
        if (iter.done) {
          break;
        }
        iter = iter.value;
        try {
          let _Promise = Promise;
          closure_3$2 = await Promise.resolve(iter * 10);
          let tmp2 = closure_1$2;
          closure_1$2 = tmp2 + ((arg0) => arg0 + 1)(closure_3$2);
          continue;
        } catch (tmp18) {
          closure_6 = tmp18;
          let tmp4 = closure_6;
          if (closure_2?.return != null) {
            closure_2.return();
          }
          throw tmp4;
        }
      }
    } catch (tmp18) {
      closure_6 = tmp18;
      globalThis.out.push("drained:" + closure_0$2 + ":" + closure_1$2);
      throw closure_6;
    }
    globalThis.out.push(`drained:${closure_0$2}:${closure_1$2}`);
    return closure_1$2;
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
