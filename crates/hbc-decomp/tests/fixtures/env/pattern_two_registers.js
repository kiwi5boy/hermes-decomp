// versions: 96 98 99
// An element of an array pattern used in two template strings: hermesc keeps it in two
// registers, and both reads must find it (semver's `makeSafeRegex`).
globalThis.pairs = [["\\s", 1], ["\\d", 16]];
globalThis.safe = function (value) {
  for (const [token, max] of globalThis.pairs) {
    value = value.split(`${token}*`).join(`${token}{0,${max}}`).split(`${token}+`).join(`${token}{1,${max}}`);
  }
  return value;
};
print(globalThis.safe("a\\s*b\\d+c\\s+"));
globalThis.one = function (list, f) {
  const [first, second] = list;
  if (f(first)) return first + second + `${first}`;
  return `${second}/${first}`;
};
print(globalThis.one(["x", "y"], (v) => v === "x"), globalThis.one(["x", "y"], (v) => v === "y"));
