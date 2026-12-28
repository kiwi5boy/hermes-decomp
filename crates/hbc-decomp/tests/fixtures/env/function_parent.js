// React's `Component` and TypeScript's ES5 classes: functions a subclass runs on its own object.
(function (g) {
  function Component(props) { this.props = props; this.refs = {}; }
  Component.prototype.isComponent = {};
  Component.prototype.show = function () { return this.name() + ":" + this.props; };
  Component.prototype.name = function () { return "component"; };
  // Reached through an object, as another module's is.
  g.lib = { Component: Component };
  var __extends = function (d, b) { for (var p in b) if (b.hasOwnProperty(p)) d[p] = b[p]; function __() { this.constructor = d; } d.prototype = b === null ? Object.create(b) : (__.prototype = b.prototype, new __()); };
  var Button = (function (_super) {
    __extends(Button, _super);
    function Button(props) { var _this = _super.call(this, props + 1) || this; _this.pressed = false; return _this; }
    Button.prototype.name = function () { return "button" + this.pressed; };
    return Button;
  })(g.lib.Component);
  var Link = (function (_super) {
    __extends(Link, _super);
    function Link() { return _super !== null && _super.apply(this, arguments) || this; }
    Link.prototype.name = function () { return "link"; };
    return Link;
  })(Button);
  g.made = [new Component(1), new Button(2), new Link(3)];
  g.kinds = [Component, Button, Link];
})(globalThis);
made.forEach(function (c) { print(c.show(), typeof c.isComponent, kinds.map(function (k) { return c instanceof k; }).join()); });
