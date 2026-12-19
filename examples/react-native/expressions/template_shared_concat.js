// Template literals in one function share one load of HermesInternal.concat
// (`const concat = HermesInternal.concat`), each a call of the local. Through
// the local the call is still a template literal, numbers included (`${x}${y}`
// joins, it does not add).
function name(prefix, a, b, n) {
  let s = n > 1 ? "_" + n : "";
  if (a) {
    return `${prefix}_${a}${s}`;
  } else if (b) {
    return `${prefix}-${b}${s}`;
  }
  return `${prefix}${s}`;
}
function nums(x, y) {
  if (x) { return `${x}${y}`; }
  return `${y}${x}!`;
}
print(name("E", "a", 0, 2), name("E", 0, "b", 1), name("E", 0, 0, 3), nums(1, 2), nums(0, 5));
