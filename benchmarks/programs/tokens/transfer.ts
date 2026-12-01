export interface Transfer {
  readonly from: bigint;
  readonly to: bigint;
  readonly amount: bigint;
}

export type Result<T, E> = { readonly ok: true; readonly value: T } | { readonly ok: false; readonly error: E };

export function applyTransfer(balance: bigint, tx: Transfer): Result<bigint, string> {
  if (tx.amount <= 0n) {
    throw new Error("precondition failed: tx.amount > 0");
  }
  const res: Result<bigint, string> =
    tx.amount > balance
      ? { ok: false, error: "insufficient_funds" }
      : { ok: true, value: balance - tx.amount };
  if (res.ok) {
    if (res.value !== balance - tx.amount) throw new Error("postcondition failed");
  } else {
    if (!(tx.amount > balance)) throw new Error("postcondition failed");
  }
  return res;
}

export function batchTwo(balance: bigint, a: Transfer, b: Transfer): Result<bigint, string> {
  if (a.amount <= 0n || b.amount <= 0n) {
    throw new Error("precondition failed");
  }
  const afterA = applyTransfer(balance, a);
  if (!afterA.ok) return afterA;
  const afterB = applyTransfer(afterA.value, b);
  if (!afterB.ok) return afterB;
  return { ok: true, value: afterB.value };
}
