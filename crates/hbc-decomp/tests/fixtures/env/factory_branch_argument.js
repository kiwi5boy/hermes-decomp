// A value set in each branch, then handed to a function that creates itself: every branch's
// value must reach the call (React Navigation's getRouteConfigsFromChildren, `options`).
(function () {
function collect(children, key, options) {
  return children.reduce((acc, c) => {
    if (c.kids) { acc.push(...collect(c.kids, c.key, c.type !== "group" ? options : options != null ? [...options, c.opt] : [c.opt])); return acc; }
    acc.push([key, options, c.name]); return acc;
  }, []);
}
globalThis.go = function (t) { const r = collect(t); print(JSON.stringify(r)); return r.length; };
})();
go([{ name: "a" }, { type: "group", key: "g", opt: 1, kids: [{ name: "b" }, { type: "frag", key: "f", kids: [{ name: "c" }] }, { type: "group", key: "h", opt: 2, kids: [{ name: "d" }] }] }]);
