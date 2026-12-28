
// === Orphan Functions ===

function global() {
  async function activateAsync(closure_0$2 = dflt) {
    await null;
    closure_2.push(`on:${closure_0$2}:${dflt}`);
  }
  async function launchAsync(obj2 = { k: 1 }) {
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
