use std::hint::black_box;

fn run_loop(n: i64) -> i64 {
    let mut acc: i64 = 1;
    for i in 0..n {
        acc = (acc * 31 + i) % 1_000_000_007;
    }
    acc
}

fn main() {
    println!("{}", run_loop(black_box(20_000_000)));
}
