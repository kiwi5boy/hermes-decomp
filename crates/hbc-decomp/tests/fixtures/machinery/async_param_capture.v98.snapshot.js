
// === Orphan Functions ===

function global() {
  async function activateAsync(arg0) {
    let closure_0 = arg0;
    let closure_0$2;
    let tmp2 = closure_0;
    if (closure_0 === undefined) {
      tmp2 = dflt;
    }
    closure_0$2 = tmp2;
    await null;
    closure_2.push(`on:${closure_0$2}:${dflt}`);
  }
  async function launchAsync(arg0) {
    let closure_0 = arg0;
    let obj2;
    let obj3 = closure_0;
    if (closure_0 === undefined) {
      obj3 = { k: 1 };
    }
    obj2 = obj3;
    await null;
    return obj.map(obj2);
  }
  const obj = {
    map(arg0) {
      return "mapped:" + arg0.k;
    }
  };
  const dflt = "dflt";
  let closure_2 = [];
  activateAsync("dflt");
  const activateAsyncResult1 = activateAsync("x");
  activateAsyncResult1.then(() => {
    const promise = launchAsync(obj);
    promise.then((result) => {
      closure_2.push(result);
      globalThis.print(closure_2.join(" "));
    });
  });
}
