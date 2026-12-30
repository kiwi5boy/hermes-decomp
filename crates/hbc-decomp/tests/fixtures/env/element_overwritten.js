// An element filled by a call and stored over: the call still runs.
var n = 0;
function read() {
  n = n + 1;
  return n;
}
function last(k) {
  var a = [read(), read(), read(), read()];
  a[3] = 0;
  return a.concat(n + k);
}
function first(k) {
  var a = [read(), read()];
  a[0] = k;
  return a.concat(n);
}
function palette(count) {
  var out = [];
  while (count-- > 0) {
    var c = [read(), read(), read(), read()];
    c[3] = 0;
    out.push(c.join(" "));
  }
  return out;
}
function plain(k) {
  var a = [k, k + 1];
  a[1] = read();
  return a.concat(n);
}
print(last(1).join());
print(first(7).join());
print(palette(3).join());
print(plain(4).join());
