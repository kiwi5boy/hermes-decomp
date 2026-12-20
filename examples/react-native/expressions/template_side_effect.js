// A template literal with a call or a yield in it is read twice: each read
// is the value, not another run of the call (F9 copied it into every read).
var n = 0; function f(){ n++; return n; }
var s = "x" + f() + "y"; print(s); print(s.length, n);
function* h(){ var t = "a" + (yield 1) + "b"; yield t.length; return t; }
print([...h()].join(","));
