
// === Orphan Functions ===

function global() {
  const tmp = (() => {
    function get(arg0) {
      const obj = { ok: arg0.url.length > 3, text: `got ${arg0.url}` };
      return Promise.resolve(obj);
    }
    async function fetchJson(url, retries) {
      const obj = { url, retries };
      const tmp = await get(obj);
      if (tmp.ok || !(retries > 0)) {
        closure_0.push(`${url}:${retries}=${tmp.text}`);
        return tmp;
      } else {
        return fetchJson(url + "/again", retries - 1);
      }
    }
    let closure_0 = [];
    const json = fetchJson("url", 1);
    json.then(() => {
      globalThis.print(closure_0.join(" "));
    });
  })();
}
