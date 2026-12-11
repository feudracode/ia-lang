function run(n) {
  const xs = [];
  for (let i = 0; i < n; i++) xs.push(i);
  return xs.map((x) => x * 3).filter((x) => x % 2 === 0).reduce((acc, x) => (acc + x) % 1000000007, 0);
}
console.log(run(2000000));
