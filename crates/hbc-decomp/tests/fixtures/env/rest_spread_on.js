// versions: 96 98 99
// An object rest whose object goes straight into a larger expression: a spread, a call's
// argument, a returned value. The keys it leaves out stay out.
(function (global) {
  function show(label, o) {
    print(label, Object.keys(o).sort().map(function (k) { return k + "=" + o[k]; }).join(","));
  }
  global.Button = function (props) {
    const { ref, title, ...rest } = props;
    const out = { size: title.length, ...rest };
    out.last = ref;
    return out;
  };
  global.passOn = function (props, f) {
    const { onBlur, "data-id": id, ...others } = props;
    return f(id, others);
  };
  global.onlyRest = function ({ kind, ...left }) {
    return left;
  };
  global.each = function (list) {
    return list.map(({ hidden, ...item }) => ({ ...item, n: list.length }));
  };
  // The source is changed after the rest is taken.
  global.before = function (state) {
    const { a, ...rest } = state;
    state.b = "late";
    return { a2: a, ...rest };
  };
  show("button", global.Button({ ref: 1, title: "abc", color: "red" }));
  show("passOn", global.passOn({ onBlur: 1, "data-id": 7, x: 2 }, function (id, o) { return { id: id, ...o }; }));
  show("onlyRest", global.onlyRest({ kind: 1, y: 2 }));
  global.each([{ hidden: 1, z: 3 }, { hidden: 2, z: 4 }]).forEach(function (o) { show("each", o); });
  show("before", global.before({ a: 1, b: 2 }));
})(typeof globalThis !== "undefined" ? globalThis : this);
