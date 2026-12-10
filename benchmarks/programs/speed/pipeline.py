def run(n):
    xs = list(range(n))
    acc = 0
    for x in filter(lambda x: x % 2 == 0, map(lambda x: x * 3, xs)):
        acc = (acc + x) % 1000000007
    return acc

print(run(2000000))
