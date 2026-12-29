var log = [];
function mk(n) { return { get name() { log.push("name"); return n; }, type: "t" }; }
var fs = {};
(function (o) {
  var list = [1, 2];
  o.classify = function (file) { let name = file.name, type = file.type; name = name?.toLowerCase() ?? ""; return list.find((x) => name === "ab" && type === "t" && x === 2); };
  o.once = function (file) { let name = file.name; const seen = () => name; const type = file.type; name = name == null ? "" : name + type; return [name, seen()]; };
})(fs);
for (var n of ["AB", null, "x"]) for (var k of ["classify", "once"]) { log = []; var r = fs[k](mk(n)); print(k, JSON.stringify(r), log.join()); }
