// A method taken off its object and called alone gets no `this`; folded back, `o.m(x)` gave it
// the object. One called on its object keeps it.
(function (global) {
  'use strict';
  function who(x) { return ((this && this.name) || 'none') + x; }
  function byKey(src, key, v) { var p = src[key]; return p(v); }
  function byName(src, v) { var p = src.test, w = v.x; if (w === undefined) { return 0; } return p(w); }
  function twice(src) { var p = src.test; return p(1) + p(2); }
  function deep(box) { var p = box.inner.test; return 'got ' + p(5) + box.inner.test(6); }
  function result(get) { var pair = get(4), set = pair[1]; return set(7); }
  function inLoop(list) { var out = ''; for (var i = 0; i < list.length; i++) { var f = list[i]; out += f(i) + ','; } return out; }
  function walk(src, keys, o) { var i = keys.length; while (i--) { var k = keys[i], p = src[k], w = o[k]; if ((w === undefined && !(k in o)) || p(w) !== 'none' + w) { return false; } } return true; }
  function maybe(props, v) { var on = props.on; return on ? on(v) : 'no'; }
  function held(src) { var p = src.test; return function (v) { return p(v) + src.test(v); }; }
  function method(src, v) { var n = v.x; return src.test(n); }
  global.all = [byKey, byName, twice, deep, result, inLoop, walk, maybe, held, method];
  var o = { name: 'o', test: who };
  var fns = [who, who], pair = [4, who];
  fns.name = pair.name = 'list';
  print(byKey(o, 'test', 1), byName(o, { x: 2 }), twice(o));
  print(deep({ inner: o }), result(function (n) { return pair; }), inLoop(fns));
  print(walk(o, ['test'], { test: 3 }), maybe({ name: 'p', on: who }, 8), maybe({}, 8));
  print(held(o)(9), method(o, { x: 4 }));
})(globalThis);
