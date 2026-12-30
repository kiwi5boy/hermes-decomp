// An object or array is filled in, then handed to a call whose result fills another. The
// call reads it full, so it may not be printed above the filling.
(function () {
  function make(type, props, key) { return type + JSON.stringify(props) + (key || ""); }
  function flat(list) { return list.filter(Boolean).join("+"); }
  var rt = { make: make, makes: make, S: { flat: flat } };
  var fns = {
    nested(flag, x, key) {
      return rt.make("Sheet", {
        children: rt.makes("Stack", { style: x.style, children: [rt.make("A", { n: key }), flag ? rt.make("B", { n: x.n }) : null] }, key + "-in"),
      }, key);
    },
    styled(p) {
      return rt.make("Text", { style: rt.S.flat([p.base, p.on && p.extra, p.last]), role: p.role });
    },
    copied(p, rest) {
      return { theme: Object.assign({ mode: p.mode, parts: p.parts || {} }, rest), n: p.n };
    },
    listed(p) {
      return [rt.S.flat([p.base, p.on || p.extra]), rt.make("L", { a: [p.on && 1, p.base] })];
    },
  };
  var p = { base: "b", on: true, extra: "e", last: "l", role: "r", mode: "m", n: 7 };
  print(fns.nested(true, { style: "s", n: 2 }, "k"));
  print(fns.nested(false, { style: "s", n: 2 }, "q"));
  print(fns.styled(p));
  print(JSON.stringify(fns.copied(p, { z: 1 })));
  print(JSON.stringify(fns.listed(p)));
})();
