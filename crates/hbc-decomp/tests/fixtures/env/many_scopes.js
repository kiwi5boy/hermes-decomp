// versions: 98 99
// moment's factory (CoachRX 1987): one function in which hermesc inlined more helpers than a
// byte can number scopes, each on an environment of its own. The accessors past the 127th all
// read the first one's unit (`date`, `minutes` and `seconds` returned the full year).
(function () {
  function cell(n) { return function () { return n; }; }
  function accessor(unit, keep) { return function (v) { return unit + (keep ? "!" : "?") + v; }; }
  var cells = [];
  cells.push(cell(0), cell(1), cell(2), cell(3), cell(4));
  cells.push(cell(5), cell(6), cell(7), cell(8), cell(9));
  cells.push(cell(10), cell(11), cell(12), cell(13), cell(14));
  cells.push(cell(15), cell(16), cell(17), cell(18), cell(19));
  cells.push(cell(20), cell(21), cell(22), cell(23), cell(24));
  cells.push(cell(25), cell(26), cell(27), cell(28), cell(29));
  cells.push(cell(30), cell(31), cell(32), cell(33), cell(34));
  cells.push(cell(35), cell(36), cell(37), cell(38), cell(39));
  cells.push(cell(40), cell(41), cell(42), cell(43), cell(44));
  cells.push(cell(45), cell(46), cell(47), cell(48), cell(49));
  cells.push(cell(50), cell(51), cell(52), cell(53), cell(54));
  cells.push(cell(55), cell(56), cell(57), cell(58), cell(59));
  cells.push(cell(60), cell(61), cell(62), cell(63), cell(64));
  cells.push(cell(65), cell(66), cell(67), cell(68), cell(69));
  cells.push(cell(70), cell(71), cell(72), cell(73), cell(74));
  cells.push(cell(75), cell(76), cell(77), cell(78), cell(79));
  cells.push(cell(80), cell(81), cell(82), cell(83), cell(84));
  cells.push(cell(85), cell(86), cell(87), cell(88), cell(89));
  cells.push(cell(90), cell(91), cell(92), cell(93), cell(94));
  cells.push(cell(95), cell(96), cell(97), cell(98), cell(99));
  cells.push(cell(100), cell(101), cell(102), cell(103), cell(104));
  cells.push(cell(105), cell(106), cell(107), cell(108), cell(109));
  cells.push(cell(110), cell(111), cell(112), cell(113), cell(114));
  cells.push(cell(115), cell(116), cell(117), cell(118), cell(119));
  cells.push(cell(120), cell(121), cell(122), cell(123), cell(124));
  cells.push(cell(125), cell(126), cell(127), cell(128), cell(129));
  var api = {
    year: accessor("FullYear", true), month: accessor("Month", false), date: accessor("Date", true),
    hours: accessor("Hours", false), minutes: accessor("Minutes", true)
  };
  var sum = 0;
  for (var i = 0; i < cells.length; i++) sum += cells[i]() * (i + 1);
  print(cells.length, sum, cells[126](), cells[129]());
  print(api.year(1), api.month(2), api.date(3), api.hours(4), api.minutes(5));
})();
