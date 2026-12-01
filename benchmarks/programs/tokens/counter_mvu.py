from dataclasses import dataclass
from enum import Enum


@dataclass(frozen=True)
class State:
    count: int
    step: int


class Event(Enum):
    INC = "Inc"
    DEC = "Dec"
    RESET = "Reset"


def init() -> State:
    return State(count=0, step=1)


def update(state: State, event: Event) -> State:
    assert state.step >= 1, "precondition failed"
    match event:
        case Event.INC:
            next_state = State(count=state.count + state.step, step=state.step)
        case Event.DEC:
            next_state = State(count=state.count - state.step, step=state.step)
        case Event.RESET:
            next_state = State(count=0, step=state.step)
    assert next_state.step >= 1, "postcondition failed"
    return next_state


def view(state: State) -> str:
    return (
        f'<div class="card"><h1>Counter</h1><p>Value: {state.count}</p>'
        f'<button data-ia-click="Dec">-1</button>'
        f'<button data-ia-click="Reset">Reset</button>'
        f'<button data-ia-click="Inc">+1</button></div>'
    )
