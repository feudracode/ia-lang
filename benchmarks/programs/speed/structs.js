function step(p, i) { return { x: p.y + i, y: (p.x * 3 + 1) % 1000003 }; }
function run(n) {
  let acc = 0;
  for (let i = 0; i < n; i++) {
    const q = step({ x: i, y: i * 2 }, i);
    acc = (acc + q.x + q.y) % 1000000007;
  }
  return acc;
}
console.log(run(3000000));
