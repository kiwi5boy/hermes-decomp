// URI.js's module wrapper in a module of its own, so the wrapper is folded into the
// module's top level: the factory is called with `root` left out, and what its inner
// function reads there is declared, unset (Expensify 4411).
const started = {};
globalThis.runtime = function (id) {
  return started[id];
};
__d(function (g, r, i, a, m, e, d) {
  (function (root, factory) {
    "use strict";
    if (typeof m === "object" && m.exports) {
      m.exports = factory();
    } else if (typeof g.define === "function" && g.define.amd) {
      g.define(factory);
    } else {
      root.IPv6 = factory(root);
    }
  })(this, function (root) {
    "use strict";
    var _IPv6 = root && root.IPv6;
    function best(address) { return address.toLowerCase().split(":").length; }
    return {
      best: best,
      noConflict: function () {
        if (root && root.IPv6 === this) { root.IPv6 = _IPv6; }
        return this;
      }
    };
  });
}, 1, []);
