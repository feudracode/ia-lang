export type Shape =
  | { readonly kind: "circle"; readonly r: number }
  | { readonly kind: "rect"; readonly w: number; readonly h: number }
  | { readonly kind: "triangle"; readonly b: number; readonly h: number };

export function area(s: Shape): number {
  switch (s.kind) {
    case "circle":
      return 3.14159265 * s.r * s.r;
    case "rect":
      return s.w * s.h;
    case "triangle":
      return 0.5 * s.b * s.h;
  }
}

export function fibIter(n: number): number {
  if (n < 0) throw new Error("precondition failed: n >= 0");
  let a = 0;
  let b = 1;
  for (let i = 0; i < n; i++) {
    const next = a + b;
    a = b;
    b = next;
  }
  if (a < 0) throw new Error("postcondition failed");
  return a;
}
