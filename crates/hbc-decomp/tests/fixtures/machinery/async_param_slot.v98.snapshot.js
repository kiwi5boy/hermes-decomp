
// === Orphan Functions ===

function global() {
  function get(url) {
    const obj = { ok: url.url.length > 3, text: `got ${url.url}` };
    return Promise.resolve(obj);
  }
  async function fetchJson(url, arg1) {
    const closure_0$2 = url;
    const retries = arg1;
    const closure_0$3 = closure_0$2;
    const closure_1$2 = retries;
    const obj = { url: closure_0$2, retries };
    let closure_2 = await get(obj);
    function describe() {
      return closure_0$3 + ":" + closure_1$2;
    }
    if (closure_2.ok || !(closure_1$2 > 0)) {
      closure_0.push(`${describe()}=${closure_2.text}`);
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
