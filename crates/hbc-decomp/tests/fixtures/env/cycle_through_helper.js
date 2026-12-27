// versions: 98 99
// A function that calls itself from a callback of its own callback (Discord 1752,
// `hasInlineStyles`): hermesc inlines it into the inner one, which creates the outer one again.
// The inner one is created by `isTransform` too, which has to see the helper it calls.
(function () {
  function hasInline(style) {
    return !!style && Object.keys(style).some(function (key) {
      var value = style[key];
      return value === "shared" || (key === "transform" && isTransform(value));
    });
  }
  function isTransform(value) {
    return !!Array.isArray(value) && value.some(function (item) { return hasInline(item); });
  }
  var api = globalThis.api = { has: hasInline, is: isTransform };
  print(api.has({ x: 1 }), api.has({ x: "shared" }), api.has(null), api.is([{ y: "shared" }]), api.is(1));
  print(api.has({ transform: [{ y: 1 }, { transform: [{ y: "shared" }] }] }), api.has({ transform: [{ y: 1 }] }));
})();
