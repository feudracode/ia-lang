#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transfer {
    pub from: u64,
    pub to: u64,
    pub amount: u64,
}

pub fn apply_transfer(balance: u64, tx: Transfer) -> Result<u64, &'static str> {
    assert!(tx.amount > 0, "precondition failed: tx.amount > 0");
    let res = if tx.amount > balance {
        Err("insufficient_funds")
    } else {
        Ok(balance - tx.amount)
    };
    match &res {
        Ok(next) => assert_eq!(*next, balance - tx.amount),
        Err(_) => assert!(tx.amount > balance),
    }
    res
}

pub fn batch_two(balance: u64, a: Transfer, b: Transfer) -> Result<u64, &'static str> {
    assert!(a.amount > 0 && b.amount > 0, "precondition failed");
    let after_a = apply_transfer(balance, a)?;
    let after_b = apply_transfer(after_a, b)?;
    Ok(after_b)
}
