// versions: 98 99
// A helper that makes a class, inlined at both its calls: two classes of one name.
(function () {
  function build(base, label) {
    class Icon extends base {
      render() { return label + ":" + this.size() + ":" + super.render(); }
    }
    Icon.label = label;
    return Icon;
  }
  globalThis.make = function (base) {
    const main = build(base, "main");
    main.Button = build(base, "button");
    return main;
  };
})();
class Base { render() { return "base"; } size() { return 3; } }
const Made = globalThis.make(Base);
print(new Made().render(), new Made.Button().render(), Made.label, Made.Button.label, Made === Made.Button);
