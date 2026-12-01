from dataclasses import dataclass
from typing import Union


@dataclass(frozen=True)
class Transfer:
    from_id: int
    to_id: int
    amount: int


@dataclass(frozen=True)
class Ok:
    value: int


@dataclass(frozen=True)
class Err:
    error: str


Result = Union[Ok, Err]


def apply_transfer(balance: int, tx: Transfer) -> Result:
    assert tx.amount > 0, "precondition failed: tx.amount > 0"
    res: Result = Err("insufficient_funds") if tx.amount > balance else Ok(balance - tx.amount)
    if isinstance(res, Ok):
        assert res.value == balance - tx.amount
    else:
        assert tx.amount > balance
    return res


def batch_two(balance: int, a: Transfer, b: Transfer) -> Result:
    assert a.amount > 0 and b.amount > 0, "precondition failed"
    after_a = apply_transfer(balance, a)
    if isinstance(after_a, Err):
        return after_a
    after_b = apply_transfer(after_a.value, b)
    if isinstance(after_b, Err):
        return after_b
    return Ok(after_b.value)
