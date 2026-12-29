// A function that keeps `this` in a local and also reads the global `self`:
// the local must not take the global's name.
globalThis.self = { tag: "global" };
globalThis.show = function (x) { print(x); };
globalThis.pick = function (a) {
  var me = this;
  show(me.tag);
  if (a) { me = a; }
  show(me.tag);
  show(typeof self !== "undefined" ? self.tag : "none");
  return me.tag + self.tag;
};
show(pick.call({ tag: "mine" }));
show(pick.call({ tag: "mine" }, { tag: "other" }));
