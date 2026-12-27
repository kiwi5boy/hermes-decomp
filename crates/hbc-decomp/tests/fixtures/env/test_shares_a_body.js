// versions: 96 98 99
// A test whose second half takes statements of its own to work out, in a loop: both ways
// into the body must reach it (exifreader's `parseTags`).
(function (global) {
  var tags = { list: { 5: { name: "five" }, 7: { name: function (v) { return "seven " + v.length; } } } };
  function load(id) { return id === 0 ? tags : null; }
  var ids = [0];
  function readTag(view, at, all) {
    if (view[at] !== 28) return { tag: null, size: 0 };
    var code = view[at + 1], size = view[at + 2];
    if (!all && !load(ids[0]).list[code]) return { tag: undefined, size: size };
    var value = [];
    for (var i = 0; i < size; i++) value.push(view[at + 3 + i]);
    var known = load(ids[0]).list[code];
    var name = known ? (typeof known.name === "function" ? known.name(value) : known.name) : "undefined-" + code;
    return { tag: { id: code, name: name, value: value }, size: size };
  }
  global.parse = function (view, start, end, all) {
    var out = [], seen = {};
    var last;
    while (start < end && start < view.length) {
      var r = readTag(view, start, all);
      if (r.tag === null) break;
      if (r.tag) {
        if ("name" in r.tag) last = r.tag.name;
        if (seen[r.tag.id] === undefined) {
          seen[r.tag.id] = r.tag.value;
          out.push(r.tag.id + "/" + r.tag.name + "/" + r.tag.value.join("+"));
        } else {
          out.push("again " + last);
        }
      }
      start += 3 + r.size;
    }
    return out.join(" ");
  };
  var data = [28, 5, 2, 10, 11, 28, 6, 1, 12, 28, 7, 3, 1, 2, 3, 28, 5, 1, 4, 0, 0, 0];
  print("known", global.parse(data, 0, data.length, false));
  print("all", global.parse(data, 0, data.length, true));
})(typeof globalThis !== "undefined" ? globalThis : this);
