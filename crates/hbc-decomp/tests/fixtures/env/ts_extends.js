// TypeScript's ES5 classes: `__extends` replaces the constructor's `prototype`.
(function () {
var __extends = (function () {
  var extendStatics = function (d, b) {
    extendStatics = Object.setPrototypeOf || function (d, b) { for (var p in b) if (Object.prototype.hasOwnProperty.call(b, p)) d[p] = b[p]; };
    return extendStatics(d, b);
  };
  return function (d, b) {
    if (typeof b !== "function" && b !== null) throw new TypeError("Class extends value " + String(b) + " is not a constructor or null");
    extendStatics(d, b);
    function __() { this.constructor = d; }
    d.prototype = b === null ? Object.create(b) : (__.prototype = b.prototype, new __());
  };
})();
var Animal = (function () {
  function Animal(name) { this.name = name; }
  Animal.prototype.speak = function () { return this.name + " speaks"; };
  Animal.make = function (n) { return new this(n); };
  return Animal;
}());
var Dog = (function (_super) {
  __extends(Dog, _super);
  function Dog(name, age) {
    var _this = _super.call(this, name) || this;
    _this.age = age;
    return _this;
  }
  Dog.prototype.speak = function () { return _super.prototype.speak.call(this) + " woof " + this.age; };
  return Dog;
}(Animal));
var Puppy = (function (_super) {
  __extends(Puppy, _super);
  function Puppy() { return _super !== null && _super.apply(this, arguments) || this; }
  Puppy.prototype.small = function () { return true; };
  return Puppy;
}(Dog));
var d = new Dog("rex", 3), p = new Puppy("bit", 1);
print(d.speak(), d instanceof Animal, d.constructor === Dog);
print(p.speak(), p.small(), p instanceof Dog, Puppy.make("z").name);
})();
