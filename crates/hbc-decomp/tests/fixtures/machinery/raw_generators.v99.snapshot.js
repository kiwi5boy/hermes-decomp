
// === Orphan Functions ===

function global() {
  let done;
  let out;
  let counter;
  let branchy;
  let g;
  let r;
  let b;
  let b1;
  let b2;
  let b3;
  globalThis.counter = function* counter(arg0) {
    let closure_1;
    let closure_0 = arg0;
    const closure_0$2 = closure_0;
    closure_1 = 0;
    if (closure_1 < closure_0) {
      do {
        yield closure_1 * 10;
        closure_1 = closure_1 + 1;
      } while (closure_1 < closure_0$2);
    }
    return "end";
  };
  globalThis.branchy = function* branchy(arg0) {
    let closure_0 = arg0;
    if (closure_0 > 1) {
      yield "big";
    } else {
      yield "small";
    }
    yield "after";
  };
  globalThis.out = [];
  globalThis.g = globalThis.counter(3);
  const iter = globalThis.g.next();
  globalThis.r = iter;
  if (!iter.done) {
    do {
      let out2 = globalThis.out;
      let r2 = globalThis.r;
      let arr = globalThis.out.push(globalThis.r.value);
      let g2 = globalThis.g;
      let iter2 = globalThis.g.next();
      globalThis.r = iter2;
      done = iter2.done;
    } while (!done);
  }
  globalThis.out.push(globalThis.r.value);
  globalThis.b = globalThis.branchy(2);
  globalThis.b1 = globalThis.b.next().value;
  globalThis.b2 = globalThis.b.next().value;
  globalThis.b3 = globalThis.b.next().done;
  globalThis.out.push(globalThis.b1, globalThis.b2, globalThis.b3);
  return globalThis.print(globalThis.out.join(","));
}
