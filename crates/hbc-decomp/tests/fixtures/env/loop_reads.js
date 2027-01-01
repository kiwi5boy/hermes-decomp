// A value read at the top of each pass of a loop with several ways out: read once before the
// loop, every pass worked on the first.
(function (global) {
  'use strict';
  function isBytes(x) { return x !== null && typeof x === 'object' && typeof x.length === 'number'; }
  function concat(list, room) {
    var out = [];
    var pos = 0;
    for (var i = 0; i < list.length; ++i) {
      var buf = list[i];
      if (isBytes(buf)) {
        if (pos + buf.length > room) { out.push('cut'); break; }
        out.push(buf.join('')); pos += buf.length;
      } else { throw new TypeError('bad ' + i); }
    }
    return out.join('|');
  }
  // up a tree: three ways out of the loop
  function owner(node) {
    var found = null;
    while (node !== null) {
      var tag = node.tag;
      if (tag === 3) { found = 'root ' + node.name; break; }
      if (tag === 1) { found = 'class ' + node.name; if (node.ok) { break; } }
      node = node.up;
    }
    print('found ' + found);
    return found;
  }
  function first(list, seen) {
    var i = 0, r = 'none';
    for (; i < list.length; i++) {
      var k = list[i];
      if (k === 3) { r = 'three'; break; }
      if (seen[k]) { if (seen[k] > 1) { r = 'twice'; break; } continue; }
      seen[k] = 2;
    }
    print(r + ' at ' + i);
  }
  // lodash's baseConformsTo
  function conforms(object, source, props) {
    var length = props.length;
    if (object == null) { return !length; }
    while (length--) {
      var key = props[length], predicate = source[key], value = object[key];
      if ((value === undefined && !(key in object)) || !predicate(value)) { return false; }
    }
    return true;
  }
  global.conforms = conforms;
  global.concat = concat; global.owner = owner; global.first = first;
  print(concat([[1, 2], [3], [4, 5]], 9));
  print(concat([[1, 2], [3], [4, 5]], 4));
  try { concat([[1], 7], 9); } catch (e) { print(e.message); }
  var root = { tag: 3, name: 'r', up: null };
  owner({ tag: 5, name: 'a', up: { tag: 1, name: 'b', ok: true, up: root } });
  owner({ tag: 5, name: 'a', up: root });
  first([1, 2, 3], {}); first([1, 2, 1], {}); first([1, 2], {});
  function big(n) { return n > 5; }
  function text(t) { return typeof t === 'string'; }
  var rules = { a: big, b: text };
  print(global.conforms({ a: 9, b: 'x' }, rules, ['a', 'b']), global.conforms({ a: 1, b: 'x' }, rules, ['a', 'b']));
  print(global.conforms({ b: 'x' }, rules, ['a', 'b']), global.conforms(null, rules, []));
})(globalThis);
