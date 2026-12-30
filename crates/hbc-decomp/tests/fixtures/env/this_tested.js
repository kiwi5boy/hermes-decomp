"use strict";
// `if (!this)` is a test like any other inside a function: `this` is what the call gave it.
var defaults = { n: 0 }, mods = [function () { return defaults; }], deps = [7, 0];
function req(i) { return mods[i](); }
function bind(flag, func, self) {
  var Ctor = function () { this.made = 1; };
  function wrapper() {
    var fn = this && this !== req(deps[1]) && this instanceof wrapper ? Ctor : func;
    return fn.apply(flag ? self : this, arguments);
  }
  return wrapper;
}
function transform(list, by) {
  var context = this || req(deps[1]);
  list.forEach(function (x) { print(x * by + context.n); });
}
print(bind(1, function (a) { return this.n + a; }, { n: 4 })(3));
var P = bind(0, function () { return { made: "called" }; });
print(new P().made);
transform.call({ n: 5 }, [1, 2], 10);
