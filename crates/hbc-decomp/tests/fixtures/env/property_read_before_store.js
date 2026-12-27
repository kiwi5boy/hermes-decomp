// versions: 96 98 99
// A literal's property read, then written again: the store must not fold into the literal
// above the read (`walk` was null and the call threw), nor drop a value that is a call.
function log(x) { print("ran", x); return x; }
function readThenClear(f) {
  var o = { a: 1 };
  o.walk = f;
  var walk = o.walk;
  o.walk = null;
  walk(o.a);
  print(o.walk);
  return walk;
}
function pair(f) {
  var o = { walk: f };
  var was = o.walk;
  o.walk = 2;
  return [was, o];
}
function byKey(f, k) {
  var o = { walk: f };
  var was = o[k];
  o.walk = 3;
  return [was, o];
}
function overwritten() {
  var o = { a: log("first"), b: log("second") };
  o.a = log("third");
  return o;
}
readThenClear(print);
print(pair("was")[0], pair("was")[1].walk, byKey("key", "walk")[0], byKey("key", "walk")[1].walk);
print(JSON.stringify(overwritten()));
