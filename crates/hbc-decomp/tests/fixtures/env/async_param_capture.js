// versions: 96 98 99
// IDENTITY_PLAN.md A3 step 4b, I2 CaptureAndParam: a parameter named from what
// its callers pass (`activateAsync(DefaultTag)`) is the name of a variable of
// the enclosing function the body also reads (its default). Printed under one
// name, the parameter shadowed it: `tag = DefaultTag` read the parameter
// (CoachRX's `activateKeepAwakeAsync(ExpoKeepAwakeDefaultTag)`, and
// `launchCameraAsync(module_2904)`, which called `module_2904.mapDeprecatedOptions`
// on its options object).
(function () {
  var helpers = { map: function (o) { return "mapped:" + o.k; } };
  var DefaultTag = "dflt";
  var out = [];
  async function activateAsync(tag = DefaultTag) {
    await null;
    out.push("on:" + tag + ":" + DefaultTag);
  }
  async function launchAsync(options = { k: 1 }) {
    await null;
    return helpers.map(options);
  }
  function activate() { return activateAsync(DefaultTag); }
  function launch() { return launchAsync(helpers); }
  activate();
  activateAsync("x").then(function () {
    launch().then(function (m) { out.push(m); print(out.join(" ")); });
  });
})();
