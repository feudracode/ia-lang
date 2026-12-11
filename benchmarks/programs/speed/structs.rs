use std::hint::black_box;

struct P { x: i64, y: i64 }

fn step(p: P, i: i64) -> P { P { x: p.y + i, y: (p.x * 3 + 1) % 1000003 } }

fn run(n: i64) -> i64 {
    let mut acc = 0;
    for i in 0..n {
        let q = step(P { x: i, y: i * 2 }, i);
        acc = (acc + q.x + q.y) % 1000000007;
    }
    acc
}

fn main() {
    println!("{}", run(black_box(3000000)));
}
