#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    Circle(f64),
    Rect(f64, f64),
    Triangle(f64, f64),
}

pub fn area(s: Shape) -> f64 {
    match s {
        Shape::Circle(r) => 3.14159265 * r * r,
        Shape::Rect(w, h) => w * h,
        Shape::Triangle(b, h) => 0.5 * b * h,
    }
}

pub fn fib_iter(n: i64) -> i64 {
    assert!(n >= 0, "precondition failed: n >= 0");
    let mut a: i64 = 0;
    let mut b: i64 = 1;
    for _ in 0..n {
        let next = a + b;
        a = b;
        b = next;
    }
    assert!(a >= 0, "postcondition failed");
    a
}
