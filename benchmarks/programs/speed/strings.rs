use std::hint::black_box;

fn run(n: i64) -> i64 {
    let mut total = 0;
    for i in 0..n {
        let s = format!("item-{i}-x");
        total += s.len() as i64;
        if s.contains("77") {
            total += 1;
        }
    }
    total
}

fn main() {
    println!("{}", run(black_box(1000000)));
}
