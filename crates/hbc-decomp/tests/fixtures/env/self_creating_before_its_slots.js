// versions: 98 99
// lodash's `createHybrid`: its `wrapper` is made ahead of the variables it
// reads, one of them itself, and the call hermesc inlined into it makes a
// wrapper again.
(function () {
  function hybrid(fn, mask, partials, arity) {
    const isAry = mask & 128, isCurried = mask & 24, isFlip = mask & 512;
    const Ctor = mask & 2 ? undefined : function (x) { return ["ctor", x]; };
    function wrapper() {
      const args = partials ? partials.slice() : [];
      for (let i = 0; i < arguments.length; i++) args.push(arguments[i]);
      if (isCurried && args.length < arity) {
        const next = hybrid(fn, (mask | 32) & ~512, args, arity);
        next.placeholder = wrapper.placeholder;
        next.depth = (wrapper.depth || 0) + 1;
        return next;
      }
      if (isFlip) args.reverse();
      if (isAry) args.length = arity;
      const target = this instanceof wrapper ? Ctor : fn;
      return target.apply(this, args);
    }
    return wrapper;
  }
  globalThis.hybrid = hybrid;
})();
const show = function () { return Array.prototype.join.call(arguments, "-"); };
const curry = globalThis.hybrid(show, 8, undefined, 3);
curry.placeholder = "_";
print(curry(1)(2)(3), curry(1, 2)(3), curry(1)(2).depth, curry(1)(2).placeholder);
print(globalThis.hybrid(show, 512, [0], 2)(1, 2), globalThis.hybrid(show, 128, undefined, 1)(7, 8));
print(JSON.stringify(new (globalThis.hybrid(show, 0, undefined, 1))(5)));
