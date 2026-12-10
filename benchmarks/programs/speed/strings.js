function run(n) {
  let total = 0;
  for (let i = 0; i < n; i++) {
    const s = `item-${i}-x`;
    total += s.length;
    if (s.includes("77")) total += 1;
  }
  return total;
}
console.log(run(1000000));
