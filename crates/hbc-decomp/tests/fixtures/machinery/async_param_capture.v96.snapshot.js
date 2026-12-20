
// === Orphan Functions ===

function global() {
  const tmp = (() => {
    async function activateAsync(arg0) {
      let tmp = arg0;
      if (tmp === undefined) {
        tmp = dflt;
      }
      await null;
      closure_2.push(`on:${tmp}:${dflt}`);
    }
    async function launchAsync(arg0) {
      let tmp = arg0;
      if (tmp === undefined) {
        const obj = { k: 1 };
        tmp = obj;
      }
      await null;
      return closure_0.map(tmp);
    }
    function launch() {
      return launchAsync(closure_0);
    }
    let closure_0 = {
      map(arg0) {
        return "mapped:" + arg0.k;
      }
    };
    const dflt = "dflt";
    let closure_2 = [];
    activateAsync("dflt");
    const activateAsyncResult1 = activateAsync("x");
    activateAsyncResult1.then(() => {
      const promise = launch();
      promise.then((result) => {
        closure_2.push(result);
        globalThis.print(closure_2.join(" "));
      });
    });
  })();
}
