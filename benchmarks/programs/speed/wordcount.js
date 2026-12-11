function run(n) {
  const m = new Map();
  for (let i = 0; i < n; i++) {
    const k = (i * 7919) % 1000;
    m.set(k, (m.get(k) ?? 0) + 1);
  }
  let acc = 0;
  for (let k = 0; k < 1000; k++) {
    const c = m.get(k) ?? 0;
    acc = (acc + c * c + k) % 1000000007;
  }
  return acc;
}
console.log(run(1000000));
