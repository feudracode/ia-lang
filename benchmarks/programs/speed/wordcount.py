def run(n):
    m = {}
    for i in range(n):
        k = (i * 7919) % 1000
        m[k] = m.get(k, 0) + 1
    acc = 0
    for k in range(1000):
        c = m.get(k, 0)
        acc = (acc + c * c + k) % 1000000007
    return acc

print(run(1000000))
