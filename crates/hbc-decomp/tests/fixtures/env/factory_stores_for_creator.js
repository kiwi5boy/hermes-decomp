// jQuery's `inspect`: inlined twice, and the callback it makes calls it again. The
// callback only stores its copy's `selected`, which that copy reads after the calls.
globalThis.lib = (function () {
  function each(list, fn) {
    for (let i = 0; i < list.length; i++) {
      if (fn(i, list[i]) === false) break;
    }
  }
  function find(structure, options, extra) {
    var inspected = {};
    var seeking = extra === "transport";
    function inspect(dataType) {
      var selected;
      inspected[dataType] = true;
      each(structure[dataType] || [], function (_, factory) {
        var value = factory(options, extra);
        if (typeof value === "string" && !seeking && !inspected[value]) {
          options.dataTypes.unshift(value);
          inspect(value);
          return false;
        } else if (seeking) {
          return !(selected = value);
        }
      });
      return selected;
    }
    return inspect(options.dataTypes[0]) || (!inspected["*"] && inspect("*"));
  }
  return { find };
})();
const t = (name) => (o) => name && name + ":" + o.dataTypes[0];
const run = (s, types, extra) => {
  const o = { dataTypes: types };
  print(String(lib.find(s, o, extra)), o.dataTypes.join());
};
run({ json: [t("json")], "*": [t("any")] }, ["json"], "transport");
run({ json: [t("")], "*": [t(""), t("any"), t("late")] }, ["json"], "transport");
run({ "*": [t("any")] }, ["text"], "transport");
run({}, ["text"], "transport");
run({ "*": [() => "script"], script: [() => "json"], json: [t("x")] }, ["text"], "filter");
