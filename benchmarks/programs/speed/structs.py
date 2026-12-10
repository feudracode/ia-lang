class P:
    __slots__ = ("x", "y")
    def __init__(self, x, y):
        self.x = x
        self.y = y

def step(p, i):
    return P(p.y + i, (p.x * 3 + 1) % 1000003)

def run(n):
    acc = 0
    for i in range(n):
        q = step(P(i, i * 2), i)
        acc = (acc + q.x + q.y) % 1000000007
    return acc

print(run(3000000))
