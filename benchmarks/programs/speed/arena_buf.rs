use std::hint::black_box;

fn bench_arena(frames: i64) -> i64 {
    let mut arena = vec![0u8; 4096];
    let mut checksum: i64 = 0;
    for f in 0..frames {
        let buf = &mut arena[0..128];
        for j in 0..16usize {
            let v = (f + j as i64) * 7;
            buf[j * 8..(j + 1) * 8].copy_from_slice(&v.to_le_bytes());
        }
        for j in 0..16usize {
            let v = i64::from_le_bytes(buf[j * 8..(j + 1) * 8].try_into().unwrap());
            checksum = (checksum + v) % 1_000_000_007;
        }
    }
    checksum
}

fn main() {
    println!("{}", bench_arena(black_box(50_000)));
}
