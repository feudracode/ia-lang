def run(n):
    total = 0
    for i in range(n):
        s = f"item-{i}-x"
        total += len(s)
        if "77" in s:
            total += 1
    return total

print(run(1000000))
