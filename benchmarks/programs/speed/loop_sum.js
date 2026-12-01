function runLoop(n) {
  let acc = 1;
  for (let i = 0; i < n; i++) {
    acc = (acc * 31 + i) % 1000000007;
  }
  return acc;
}

console.log(runLoop(20000000));
