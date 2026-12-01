from dataclasses import dataclass
from typing import Union


@dataclass(frozen=True)
class Circle:
    r: float


@dataclass(frozen=True)
class Rect:
    w: float
    h: float


@dataclass(frozen=True)
class Triangle:
    b: float
    h: float


Shape = Union[Circle, Rect, Triangle]


def area(s: Shape) -> float:
    match s:
        case Circle(r):
            return 3.14159265 * r * r
        case Rect(w, h):
            return w * h
        case Triangle(b, h):
            return 0.5 * b * h


def fib_iter(n: int) -> int:
    assert n >= 0, "precondition failed: n >= 0"
    a, b = 0, 1
    for _ in range(n):
        a, b = b, a + b
    assert a >= 0, "postcondition failed"
    return a
