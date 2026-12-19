// hermesc inlines a small helper into each caller: each inlined copy builds
// its own environment and creates the helper's inner function on it, one
// compiled function on several scopes. Each scope's slot is its own variable,
// written by its copy and read by the closure made there, and a register the
// next copy reuses for its result is not that slot. A helper that builds an
// object keeps its key order: `default` is set after the keys are copied.
(function () {
  var regexes = {};
  function isFunction(x) {
    return (typeof Function !== "undefined" && x instanceof Function) ||
      Object.prototype.toString.call(x) === "[object Function]";
  }
  function addRegexToken(token, regex, strictRegex) {
    regexes[token] = isFunction(regex) ? regex : function (isStrict) {
      return isStrict && strictRegex ? strictRegex : regex;
    };
  }
  function interop(m) {
    if (m && m.__esModule) return m;
    var n = {};
    if (m) Object.keys(m).forEach(function (k) {
      if (k !== "default") Object.defineProperty(n, k, { enumerable: true, get: function () { return m[k]; } });
    });
    n.default = m;
    return n;
  }
  var match1to4 = /\d{1,4}/, match4 = /\d{4}/, match2 = /\d\d/;
  addRegexToken("YY", match1to4, match4);
  addRegexToken("Y", match1to4);
  addRegexToken("MM", match2, match4);
  var a = interop({ x: 1 });
  var b = interop({ y: 2 });
  var c = interop({ z: 3 });
  print(regexes.YY(true).source, regexes.YY(false).source, regexes.Y(true).source, regexes.MM(false).source);
  print(a.x, a.default.x, b.y, b.default.y, c.z, Object.keys(a).join(), Object.keys(b).join(), Object.keys(c).join());
})();
