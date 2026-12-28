// A bundle inside a module (browserify): the functions of its table write their own
// `module.exports`, the first parameter, not the outer module's.
globalThis.lib = (function () {
  const mods = {
    1: [function (require, module, exports) { module.exports = { name: "one", two: require(2) }; }],
    2: [function (require, module, exports) { module.exports = function two() { return "two"; }; }],
  };
  const list = [
    function (e, t, r) { e.exports = { Buffer: "buffer" }; },
    function (e, t, r) { e.exports = r(0).Buffer + "!"; },
  ];
  const seen = {};
  function req(i) {
    if (!seen[i]) { const m = (seen[i] = { exports: {} }); mods[i][0].call(m.exports, req, m, m.exports); }
    return seen[i].exports;
  }
  function pick(i) { const m = { exports: {} }; list[i].call(m.exports, m, m.exports, pick); return m.exports; }
  return { one: req(1), text: pick(1) };
})();
print(lib.one.name, lib.one.two(), lib.text);
