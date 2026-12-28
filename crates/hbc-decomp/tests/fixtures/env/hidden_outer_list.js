// A method reads the outer list; the function around its class has a local list
// that printed under the same name (react-native-keyboard-aware-scroll-view).
(function () {
var events = ["show", "hide"];
function wrap(Base, types) {
  "noinline";
  class Aware extends Base {
    mount() {
      var self = this;
      events.forEach(function (e) { self.log.push(e + self.log.length); });
      return this.log.join();
    }
  }
  var list = [types.func, types.object];
  Aware.kinds = types.oneOf(list);
  return Aware;
}
class Base0 { constructor() { this.log = []; } }
var A = wrap(Base0, { func: 1, object: 2, oneOf: function (l) { return l.join("|"); } });
print(new A().mount(), A.kinds);
print(events.length);
})();
