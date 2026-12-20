// versions: 96 98 99
// IDENTITY_PLAN.md A3 step 4b: an async function's parameter is copied into
// its machine's scope because a closure reads it, and the slot is named after
// the key it is sent under, the parameter's own name. The parameter and the
// slot are two variables in the bytecode: the output must never declare the
// slot as a second `url` beside the parameter.
(function () {
  var log = [];
  function get(req) { return Promise.resolve({ ok: req.url.length > 3, text: "got " + req.url }); }
  async function fetchJson(url, retries) {
    var res = await get({ url: url, retries: retries });
    var describe = function () { return url + ":" + retries; };
    if (!res.ok && retries > 0) return fetchJson(url + "/again", retries - 1);
    log.push(describe() + "=" + res.text);
    return res;
  }
  fetchJson("url", 1).then(function () { print(log.join(" ")); });
})();
