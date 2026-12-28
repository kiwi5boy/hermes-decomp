// Discord's `stringifyErrors`: its two callbacks each inline it, so each makes both. The array
// callback reads only a variable every copy shares; the key callback reads the object.
globalThis.lib = (function () {
  let sep = ", ";
  function stringifyErrors(body) {
    if (body == null) return "";
    if (typeof body === "string") return body;
    if (body != null && body.message) return body.message;
    if (Array.isArray(body)) return body.reduce((acc, x) => acc.concat(stringifyErrors(x)), []).join(sep);
    if (typeof body === "object") return Object.keys(body).reduce((acc, k) => { const s = stringifyErrors(body[k]); return s ? acc.concat(`${s} (${k})`) : acc; }, []).join(sep);
    return "";
  }
  return { stringifyErrors, by(s) { sep = s; } };
})();
print(lib.stringifyErrors({ a: "x", b: ["y", { c: "z", d: { e: "w", a: { message: "m" } } }], f: null }));
print(lib.stringifyErrors([{ a: { b: "p" } }, [{ q: ["r", { s: "t" }] }], "u"]));
lib.by("; "); print(lib.stringifyErrors([{ a: { b: "p", c: ["q", "r"] } }, "s"]));
