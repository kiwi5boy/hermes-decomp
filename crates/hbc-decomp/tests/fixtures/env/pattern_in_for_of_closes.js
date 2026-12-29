// `const [k, { v }] = ...` in a loop: the close after the inner pattern reads as a `finally`.
(function () {
  globalThis.f = function (o) { var r = {}; for (const [k, { defaultStyle }] of Object.entries(o)) { if (k !== "z") Object.assign(r, defaultStyle); } return r; };
  print(JSON.stringify(f({ a: { defaultStyle: { q: 1 } }, z: { defaultStyle: { w: 2 } } })));
})();
