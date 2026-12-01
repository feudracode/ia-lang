export interface State {
  readonly count: number;
  readonly step: number;
}

export type Event = { readonly type: "Inc" } | { readonly type: "Dec" } | { readonly type: "Reset" };

export function init(): State {
  return { count: 0, step: 1 };
}

export function update(state: State, event: Event): State {
  if (state.step < 1) throw new Error("precondition failed");
  let next: State;
  switch (event.type) {
    case "Inc":
      next = { count: state.count + state.step, step: state.step };
      break;
    case "Dec":
      next = { count: state.count - state.step, step: state.step };
      break;
    case "Reset":
      next = { count: 0, step: state.step };
      break;
  }
  if (next.step < 1) throw new Error("postcondition failed");
  return next;
}

export function view(state: State): string {
  return `<div class="card"><h1>Counter</h1><p>Value: ${state.count}</p><button data-ia-click="Dec">-1</button><button data-ia-click="Reset">Reset</button><button data-ia-click="Inc">+1</button></div>`;
}
