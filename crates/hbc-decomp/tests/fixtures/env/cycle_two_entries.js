// versions: 98 99
// Two callbacks that create each other, each also created by a function of its own
// (Reanimated's `isInlineStyleTransform` and `hasInlineStyles`): hermesc inlines the functions
// between them. The one that reads nothing of its creator is declared where both entries
// see it; the other reads its creator's `style` and stays inside each.
(function () {
  function isTransform(value) {
    if (!Array.isArray(value)) return false;
    return value.some(function (item) { return hasInline(item); });
  }
  function hasInline(style) {
    if (!style) return false;
    return Object.keys(style).some(function (key) {
      var value = style[key];
      return value === "shared" || (key === "transform" && isTransform(value));
    });
  }
  globalThis.api = {
    a: isTransform,
    b: hasInline
  };
  print(api.a([{ x: 1 }]), api.a([{ x: "shared" }]), api.a(3));
  print(api.b({ transform: [{ transform: [{ y: "shared" }] }] }), api.b({ transform: [{ y: 1 }] }), api.b(null));
})();
