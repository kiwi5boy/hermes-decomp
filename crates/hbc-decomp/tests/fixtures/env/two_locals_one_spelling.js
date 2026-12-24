// versions: 98 99
// Two variables of one spelling copied into each other (BINDING_MODEL.md §5 step 2): a
// parameter and the local that copies it, then moves on, both printed under the
// parameter's name. Dropping `x = x` between them merged the two: the copy's later write
// landed on the parameter, and a read of the parameter after it saw the copy's value
// (Sentry's `addBreadcrumb` default printed `num = 100` over the argument; get-intrinsic's
// `getBaseIntrinsic`, React's `findCurrentFiberUsingSlowPath` and the events module's
// `removeListener`, all in Equinox, are the same shape and print apart here already).
(function () {
  var intrinsics = { "%Array%": "A", "%Map%": "M" };
  var aliases = { Arr: ["Array"] };
  // Each function through an array, so hermesc keeps it a function of its own.
  var getBaseIntrinsic = [function getBaseIntrinsic(name, allowMissing) {
    var intrinsicName = name;
    var alias;
    if (Object.prototype.hasOwnProperty.call(aliases, intrinsicName)) {
      alias = aliases[intrinsicName];
      intrinsicName = "%" + alias[0] + "%";
    }
    if (Object.prototype.hasOwnProperty.call(intrinsics, intrinsicName)) {
      return intrinsicName + "=" + intrinsics[intrinsicName] + " from " + name;
    }
    return allowMissing ? null : "missing " + name;
  }][0];
  var addBreadcrumb = [function addBreadcrumb(crumb, maxBreadcrumbs) {
    var max = typeof maxBreadcrumbs === "number" ? maxBreadcrumbs : 100;
    if (max <= 0) return "none";
    return crumb + ":" + max + ":" + maxBreadcrumbs;
  }][0];
  var findRoot = [function findRoot(fiber) {
    var alternate = fiber.alternate;
    if (!alternate) return fiber.name;
    var a = fiber;
    var b = alternate;
    while (a.parent) {
      a = a.parent;
      b = b.parent || b;
    }
    return a === fiber ? fiber.name : alternate.name + "/" + fiber.name;
  }][0];
  var removeListener = [function removeListener(events, type, listener) {
    var list = events[type];
    var found = list.listener;
    if (!found) found = listener;
    return found + "|" + listener;
  }][0];
  print(getBaseIntrinsic("Arr"), getBaseIntrinsic("%Map%"), getBaseIntrinsic("Nope", true));
  print(addBreadcrumb("c", 5), addBreadcrumb("d"), addBreadcrumb("e", 0));
  print(findRoot({ name: "f", alternate: { name: "g" } }), findRoot({ name: "h", parent: { name: "p" }, alternate: { name: "i", parent: null } }));
  print(removeListener({ t: { listener: "L1" } }, "t", "L2"), removeListener({ t: {} }, "t", "L3"));
})();
