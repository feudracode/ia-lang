function benchArena(frames) {
  const arena = new ArrayBuffer(4096);
  const view = new DataView(arena, 0, 128);
  let checksum = 0n;
  const mod = 1000000007n;
  for (let f = 0; f < frames; f++) {
    const bf = BigInt(f);
    for (let j = 0; j < 16; j++) {
      view.setBigInt64(j * 8, (bf + BigInt(j)) * 7n, true);
    }
    for (let j = 0; j < 16; j++) {
      checksum = (checksum + view.getBigInt64(j * 8, true)) % mod;
    }
  }
  return checksum.toString();
}

console.log(benchArena(50000));
