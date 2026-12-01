import struct


def bench_arena(frames: int) -> int:
    arena = bytearray(4096)
    checksum = 0
    for f in range(frames):
        for j in range(16):
            struct.pack_into("<q", arena, j * 8, (f + j) * 7)
        for j in range(16):
            (v,) = struct.unpack_from("<q", arena, j * 8)
            checksum = (checksum + v) % 1000000007
    return checksum


print(bench_arena(50000))
