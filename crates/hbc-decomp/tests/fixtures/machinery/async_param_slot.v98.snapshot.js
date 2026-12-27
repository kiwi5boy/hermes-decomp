
// === Orphan Functions ===

function global() {
  function get(arg0) {
    const obj = { ok: arg0.url.length > 3, text: `got ${arg0.url}` };
    return Promise.resolve(obj);
  }
  async function fetchJson(url, arg1) {
    const retries = arg1;
    const closure_0$3 = url;
    const closure_1$2 = retries;
    const obj = { url, retries };
    let closure_2 = await get(obj);
    function describe() {
      return closure_0$3 + ":" + closure_1$2;
    }
    if (closure_2.ok || !(closure_1$2 > 0)) {
      const push = closure_0.push;
      const tmp10 = describe();
      push.call(closure_0, `${tmp10}=${closure_2.text}`);
      return closure_2;
    } else {
      return fetchJson(closure_0$3 + "/again", closure_1$2 - 1);
    }
  }
  let closure_0 = [];
  const json = fetchJson("url", 1);
  json.then(() => {
    globalThis.print(closure_0.join(" "));
  });
}
