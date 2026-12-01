def run_loop(n: int) -> int:
    acc = 1
    for i in range(n):
        acc = (acc * 31 + i) % 1000000007
    return acc


print(run_loop(20000000))
