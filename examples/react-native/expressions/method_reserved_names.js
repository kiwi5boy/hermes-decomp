// Methods named by a reserved word: compiled, they carry no name of their own.
var o = {
  async return(a){ await a; return "return " + a; },
  async if(a, b){ await b; return this.x + a + b; },
  *delete(a){ yield a; yield this.x; },
  *in(a){ yield a; },
  new(a){ return "new " + a; },
  async plain(a){ await a; return "plain " + a; },
  x: "x",
};
print(Object.keys(o).join());
print([...o.delete(1)].join(), [...o.in(2)].join(), o.new(3));
o.return(4).then(function(v){ print(v); return o.if(5, 6); }).then(function(v){ print(v); return o.plain(7); }).then(function(v){ print(v); });
