// A constructor whose \`prototype\` is replaced is no class: a class's own is read-only.
(function () {
function Component(p) { this.props = p; }
Component.prototype.isC = {};
Component.prototype.render = function () { return "r" + this.props; };
function Dummy() {}
Dummy.prototype = Component.prototype;
function Pure(p) { this.props = p; }
var pp = (Pure.prototype = new Dummy());
pp.constructor = Pure;
Object.assign(pp, { x: 1 });
pp.isPure = true;
var p = new Pure(4);
print(p.render(), p instanceof Component, p.isPure, p.x);
function Sub(a) { Component.call(this, a); }
Sub.prototype = Object.create(Component.prototype, { constructor: { value: Sub } });
Sub.prototype.more = function () { return "m" + this.props; };
var s = new Sub(5);
print(s.render(), s.more(), s.constructor === Sub);
})();
