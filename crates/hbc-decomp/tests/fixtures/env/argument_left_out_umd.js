// versions: 96 98 99
// URI.js's module wrapper: one factory, inlined where it is called with the global object
// and where the call leaves it out, whose inner function reads both of the factory's
// variables. Left out, `root` is undefined there, not the wrapper's own (Expensify 4411).
(function (global) {
  var log = [];
  function make(mode) {
    var module = mode === "module" ? { exports: {} } : undefined;
    var define = mode === "define" ? function (f) { module = { exports: f({ lib: "given" }) }; } : undefined;
    var host = { lib: "host" };
    (function (root, factory) {
      if (typeof module === "object" && module.exports) {
        module.exports = factory();
      } else if (typeof define === "function") {
        define(factory);
      } else {
        root.lib = factory(root);
      }
    })(host, function (root) {
      var _lib = root && root.lib;
      return {
        noConflict: function () {
          if (root && root.lib === this) { root.lib = _lib; }
          return typeof root + " " + String(_lib);
        }
      };
    });
    return module ? module.exports : host.lib;
  }
  ["module", "define", "host"].forEach(function (m) { log.push(m + ": " + make(m).noConflict()); });
  print(log.join("\n"));
})(typeof globalThis !== "undefined" ? globalThis : this);
