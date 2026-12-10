use std::collections::HashMap;
use std::hint::black_box;

fn run(n: i64) -> i64 {
    let mut m: HashMap<i64, i64> = HashMap::new();
    for i in 0..n {
        *m.entry((i * 7919) % 1000).or_insert(0) += 1;
    }
    let mut acc = 0;
    for k in 0..1000 {
        let c = *m.get(&k).unwrap_or(&0);
        acc = (acc + c * c + k) % 1000000007;
    }
    acc
}

fn main() {
    println!("{}", run(black_box(1000000)));
}
