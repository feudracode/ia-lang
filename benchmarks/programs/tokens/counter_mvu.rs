#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub count: i64,
    pub step: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Inc,
    Dec,
    Reset,
}

pub fn init() -> State {
    State { count: 0, step: 1 }
}

pub fn update(state: State, event: Event) -> State {
    assert!(state.step >= 1, "precondition failed");
    let next = match event {
        Event::Inc => State { count: state.count + state.step, step: state.step },
        Event::Dec => State { count: state.count - state.step, step: state.step },
        Event::Reset => State { count: 0, step: state.step },
    };
    assert!(next.step >= 1, "postcondition failed");
    next
}

pub fn view(state: &State) -> String {
    format!(
        "<div class=\"card\"><h1>Counter</h1><p>Value: {}</p><button data-ia-click=\"Dec\">-1</button><button data-ia-click=\"Reset\">Reset</button><button data-ia-click=\"Inc\">+1</button></div>",
        state.count
    )
}
