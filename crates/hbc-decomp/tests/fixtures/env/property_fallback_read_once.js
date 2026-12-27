// versions: 96 98 99
// `o.message || ""` kept in a variable and read in several places was written
// out at each of them, and asked the object again every time.
globalThis.reads = 0;
globalThis.make = function (text) {
  return { get message() { globalThis.reads++; return text; } };
};
globalThis.label = function (o, extra) {
  var text = o.message || "none";
  var sum = text;
  if (extra) sum = text + extra;
  return sum + text.length;
};
print([label(make("ab"), "!"), label(make(""), "?"), label(make("c")), reads].join());
