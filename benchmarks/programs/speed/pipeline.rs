use std::hint::black_box;

fn run(n: i64) -> i64 {
    let xs: Vec<i64> = (0..n).collect();
    xs.iter().map(|x| x * 3).filter(|x| x % 2 == 0).fold(0, |acc, x| (acc + x) % 1000000007)
}

fn main() {
    println!("{}", run(black_box(2000000)));
}
