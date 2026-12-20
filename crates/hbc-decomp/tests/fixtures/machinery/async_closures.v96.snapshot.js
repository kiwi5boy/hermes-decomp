
// === Orphan Functions ===

function global() {
  let log;
  let outer;
  globalThis.outer = function outer(arg0) {
    let closure_0 = arg0;
    let closure_1 = `o:${arg0}`;
    return async function run(arg0) {
      let c0;
      const result = arg0 * 2;
      c0 = result;
      await null;
      await null;
      globalThis.log.push(`${closure_1}/${result}/${arg0}`);
      const items = [1, 2];
      const mapped = items.map((item) => closure_0 + item + c0);
      return mapped.join(",");
    };
  };
  globalThis.log = [];
  const promise = globalThis.outer("a")(3);
  return promise.then((result) => {
    globalThis.log.push(result);
    globalThis.print(globalThis.log.join(" | "));
  });
}
