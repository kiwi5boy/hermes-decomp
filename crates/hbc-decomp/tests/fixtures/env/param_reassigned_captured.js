// A captured parameter given a new value from its old one: the parameter is
// still read after a variable of its name is written.
function classify(name, tags) {
  name = name?.toLowerCase() ?? "none";
  return tags.map((tag) => name + ":" + tag).join();
}
globalThis.classify = classify;
print(classify("A.JS", ["x", "y"]), classify(null, ["z"]));
