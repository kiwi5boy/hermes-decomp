// versions: 96 98 99
// SheetJS's `write_BrtMargins(ws["!margins"])`: the parameter takes its name
// from the key, which is no identifier. The signature printed it cleaned, the
// body under the name cleaned and numbered, which nothing declares.
(function () {
  function write(margins, keys) {
    "noinline";
    if (margins && margins.left == null) margins.left = 1;
    keys.forEach(function (key) { print(key, margins[key]); });
    return keys.length;
  }
  globalThis.sheet = function (ws) {
    return write(ws["!margins"], ["left", "right"]);
  };
  globalThis.sheets = function (list) {
    return list.map(function (ws) { return write(ws["!margins"], ["left"]); });
  };
})();
print(sheet({ "!margins": { right: 2 } }));
print(sheets([{ "!margins": { left: 3 } }]).length);
