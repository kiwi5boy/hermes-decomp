// A value with effects read only inside a branch is computed where it was,
// every time: F7 moved `got = yield ...` (and a call) into the branch, so it
// ran only when the branch did.
function* step(i){ var got = yield "s" + i; return i === 2 ? { v: got } : 0; }
var out = []; for (var i = 0; i < 4; i++) { var g = step(i); out.push(g.next().value); out.push(JSON.stringify(g.next("x").value)); } print(out.join(" "));
var calls = 0; function tick(){ calls++; return calls; }
function pick(c){ var t = tick(); if (c) return t; return -1; }
print(pick(false), pick(true), calls);
