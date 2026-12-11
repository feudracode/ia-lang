import { instantiateIaWasm, MvuHost } from "./ia-runtime.js";

const EXAMPLES = {
  calculator_ui: "@hot_reload\npub struct State {\n    display: str,\n    expr_label: str,\n    acc: f64,\n    pending_op: str,\n    fresh_entry: bool,\n    error_msg: str,\n    history: List<str>,\n}\n\npub enum Event {\n    Digit(str),\n    Dot,\n    Op(str),\n    Equals,\n    Clear,\n    ClearEntry,\n    ToggleSign,\n    Percent,\n    ClearHistory,\n}\n\npub fn init() -> State [pure] {\n    State { display: \"0\", expr_label: \"\", acc: 0.0, pending_op: \"\", fresh_entry: true, error_msg: \"\", history: [] }\n}\n\npub fn apply_binary_op(lhs: f64, op: str, rhs: f64) -> Result<f64, str> [pure] {\n    if op == \"+\" {\n        return ok(lhs + rhs)\n    }\n    if op == \"-\" {\n        return ok(lhs - rhs)\n    }\n    if op == \"*\" {\n        return ok(lhs * rhs)\n    }\n    if op == \"/\" {\n        if rhs == 0.0 {\n            return err(\"Cannot divide by zero\")\n        }\n        return ok(lhs / rhs)\n    }\n    ok(rhs)\n}\n\npub fn parse_display(s: str) -> f64 [pure] {\n    match str_parse_f64(s) {\n        ok(v) => v,\n        err(_) => 0.0,\n    }\n}\n\npub fn fmt_calc_num(v: f64) -> str [pure] {\n    let rounded = f64_to_i64(v)\n    if i64_to_f64(rounded) == v {\n        i64_to_str(rounded)\n    } else {\n        f64_to_str(v)\n    }\n}\n\npub fn append_history(hist: List<str>, item: str) -> List<str> [pure]\n    ensures(r => r.len() >= 1)\n{\n    let mut out: List<str> = []\n    let n = hist.len()\n    let start = if n >= 4 {\n        n - 3\n    } else {\n        0\n    }\n    let mut i = start\n    while i < n {\n        if let some(v) = hist.get(i) {\n            out.push(v)\n        }\n        i = i + 1\n    }\n    out.push(item)\n    out\n}\n\npub fn update(state: State, event: Event) -> State [pure] {\n    match event {\n        Event::Clear => init(),\n        Event::ClearEntry => State { display: \"0\", expr_label: state.expr_label, acc: state.acc, pending_op: state.pending_op, fresh_entry: true, error_msg: \"\", history: state.history },\n        Event::ClearHistory => State { display: state.display, expr_label: state.expr_label, acc: state.acc, pending_op: state.pending_op, fresh_entry: state.fresh_entry, error_msg: state.error_msg, history: [] },\n        Event::Digit(d) => {\n            if state.fresh_entry || state.display == \"0\" || state.error_msg.len() > 0 {\n                return State { display: d, expr_label: state.expr_label, acc: state.acc, pending_op: state.pending_op, fresh_entry: false, error_msg: \"\", history: state.history }\n            }\n            if state.display.len() >= 16 {\n                return state\n            }\n            State { display: state.display + d, expr_label: state.expr_label, acc: state.acc, pending_op: state.pending_op, fresh_entry: false, error_msg: \"\", history: state.history }\n        },\n        Event::Dot => {\n            if state.fresh_entry || state.error_msg.len() > 0 {\n                return State { display: \"0.\", expr_label: state.expr_label, acc: state.acc, pending_op: state.pending_op, fresh_entry: false, error_msg: \"\", history: state.history }\n            }\n            if state.display.contains(\".\") {\n                return state\n            }\n            State { display: state.display + \".\", expr_label: state.expr_label, acc: state.acc, pending_op: state.pending_op, fresh_entry: false, error_msg: \"\", history: state.history }\n        },\n        Event::ToggleSign => {\n            if state.display == \"0\" || state.error_msg.len() > 0 {\n                return state\n            }\n            let next_disp = if state.display.starts_with(\"-\") {\n                state.display.slice(1, state.display.len())\n            } else {\n                \"-\" + state.display\n            }\n            State { display: next_disp, expr_label: state.expr_label, acc: state.acc, pending_op: state.pending_op, fresh_entry: state.fresh_entry, error_msg: \"\", history: state.history }\n        },\n        Event::Percent => {\n            let cur = parse_display(state.display) / 100.0\n            State { display: fmt_calc_num(cur), expr_label: state.expr_label, acc: state.acc, pending_op: state.pending_op, fresh_entry: true, error_msg: \"\", history: state.history }\n        },\n        Event::Op(next_op) => {\n            let rhs = parse_display(state.display)\n            if state.pending_op != \"\" && !state.fresh_entry {\n                match apply_binary_op(state.acc, state.pending_op, rhs) {\n                    ok(val) => {\n                        let vs = fmt_calc_num(val)\n                        State { display: vs, expr_label: f\"{vs} {next_op}\", acc: val, pending_op: next_op, fresh_entry: true, error_msg: \"\", history: state.history }\n                    },\n                    err(msg) => State { display: \"Error\", expr_label: msg, acc: 0.0, pending_op: \"\", fresh_entry: true, error_msg: msg, history: state.history },\n                }\n            } else {\n                let lhs_s = fmt_calc_num(rhs)\n                State { display: lhs_s, expr_label: f\"{lhs_s} {next_op}\", acc: rhs, pending_op: next_op, fresh_entry: true, error_msg: \"\", history: state.history }\n            }\n        },\n        Event::Equals => {\n            if state.pending_op == \"\" {\n                return state\n            }\n            let rhs = parse_display(state.display)\n            let lhs_s = fmt_calc_num(state.acc)\n            let rhs_s = fmt_calc_num(rhs)\n            match apply_binary_op(state.acc, state.pending_op, rhs) {\n                ok(val) => {\n                    let res_s = fmt_calc_num(val)\n                    let expr = f\"{lhs_s} {state.pending_op} {rhs_s}\"\n                    let entry = f\"{expr} = {res_s}\"\n                    State { display: res_s, expr_label: f\"{expr} =\", acc: val, pending_op: \"\", fresh_entry: true, error_msg: \"\", history: append_history(state.history, entry) }\n                },\n                err(msg) => State { display: \"Error\", expr_label: msg, acc: 0.0, pending_op: \"\", fresh_entry: true, error_msg: msg, history: state.history },\n            }\n        },\n    }\n}\n\npub fn view(state: State) -> Html [pure] {\n    let mut hist_items: List<Html> = []\n    for item in state.history {\n        hist_items.push(div(\"\", [text(item)]))\n    }\n    let hist_block = if state.history.len() > 0 {\n        div(\"ia-calc-hist\", [el(\"div\", \"style=\\\"display:flex;justify-content:space-between;align-items:center;margin-bottom:6px;\\\"\", [text(\"History\"), btn_attrs(\"class=\\\"ia-pill\\\"\", \"Clear\", \"ClearHistory\")]), div(\"\", hist_items)])\n    } else {\n        div(\"ia-calc-hist\", [text(\"Tap numbers and operators (+ - * / =)\")])\n    }\n    div(\"ia-calc\", [div(\"ia-calc-screen\", [div(\"ia-calc-expr\", [text(state.expr_label)]), div(\"ia-calc-display\", [text(state.display)])]), div(\"ia-calc-grid\", [btn_attrs(\"class=\\\"ia-calc-btn ia-calc-util\\\"\", \"C\", \"Clear\"), btn_attrs(\"class=\\\"ia-calc-btn ia-calc-util\\\"\", \"CE\", \"ClearEntry\"), btn_attrs(\"class=\\\"ia-calc-btn ia-calc-util\\\"\", \"+/-\", \"ToggleSign\"), btn_attrs(\"class=\\\"ia-calc-btn ia-calc-op\\\"\", \"/\", \"Op:/\"), btn_attrs(\"class=\\\"ia-calc-btn\\\"\", \"7\", \"Digit:7\"), btn_attrs(\"class=\\\"ia-calc-btn\\\"\", \"8\", \"Digit:8\"), btn_attrs(\"class=\\\"ia-calc-btn\\\"\", \"9\", \"Digit:9\"), btn_attrs(\"class=\\\"ia-calc-btn ia-calc-op\\\"\", \"*\", \"Op:*\"), btn_attrs(\"class=\\\"ia-calc-btn\\\"\", \"4\", \"Digit:4\"), btn_attrs(\"class=\\\"ia-calc-btn\\\"\", \"5\", \"Digit:5\"), btn_attrs(\"class=\\\"ia-calc-btn\\\"\", \"6\", \"Digit:6\"), btn_attrs(\"class=\\\"ia-calc-btn ia-calc-op\\\"\", \"-\", \"Op:-\"), btn_attrs(\"class=\\\"ia-calc-btn\\\"\", \"1\", \"Digit:1\"), btn_attrs(\"class=\\\"ia-calc-btn\\\"\", \"2\", \"Digit:2\"), btn_attrs(\"class=\\\"ia-calc-btn\\\"\", \"3\", \"Digit:3\"), btn_attrs(\"class=\\\"ia-calc-btn ia-calc-op\\\"\", \"+\", \"Op:+\"), btn_attrs(\"class=\\\"ia-calc-btn ia-calc-zero\\\"\", \"0\", \"Digit:0\"), btn_attrs(\"class=\\\"ia-calc-btn\\\"\", \".\", \"Dot\"), btn_attrs(\"class=\\\"ia-calc-btn ia-calc-eq\\\"\", \"=\", \"Equals\")]), hist_block])\n}\n\npub fn main() [io] {\n    let mut s = init()\n    s = update(s, Event::Digit(\"1\"))\n    s = update(s, Event::Digit(\"2\"))\n    s = update(s, Event::Op(\"+\"))\n    s = update(s, Event::Digit(\"3\"))\n    s = update(s, Event::Digit(\"0\"))\n    s = update(s, Event::Equals)\n    println(f\"Calculator result: {s.display}\")\n}\n\ntest \"calculator performs chained operations safely\" {\n    let mut s = init()\n    s = update(s, Event::Digit(\"1\"))\n    s = update(s, Event::Digit(\"2\"))\n    s = update(s, Event::Op(\"+\"))\n    s = update(s, Event::Digit(\"3\"))\n    s = update(s, Event::Digit(\"0\"))\n    s = update(s, Event::Equals)\n    assert s.display == \"42\"\n    assert s.history.len() == 1\n    s = update(s, Event::Op(\"*\"))\n    s = update(s, Event::Digit(\"2\"))\n    s = update(s, Event::Equals)\n    assert s.display == \"84\"\n}\n\ntest \"calculator handles decimals, sign toggle, and div by zero\" {\n    let mut s = init()\n    s = update(s, Event::Digit(\"2\"))\n    s = update(s, Event::Dot)\n    s = update(s, Event::Digit(\"5\"))\n    s = update(s, Event::Op(\"*\"))\n    s = update(s, Event::Digit(\"4\"))\n    s = update(s, Event::Equals)\n    assert s.display == \"10\"\n    s = update(s, Event::ToggleSign)\n    assert s.display == \"-10\"\n    s = update(s, Event::Op(\"/\"))\n    s = update(s, Event::Digit(\"0\"))\n    s = update(s, Event::Equals)\n    assert s.display == \"Error\"\n    assert s.error_msg == \"Cannot divide by zero\"\n}\n",

  todo_ui: "@hot_reload\npub struct TodoItem {\n    id: i64,\n    text: str,\n    done: bool,\n}\n\n@hot_reload\npub struct State {\n    draft: str,\n    next_id: i64,\n    filter: str,\n    items: List<TodoItem>,\n}\n\npub enum Event {\n    SetDraft(str),\n    Add,\n    Toggle(i64),\n    Remove(i64),\n    SetFilter(str),\n    ClearDone,\n}\n\npub fn init() -> State [pure] {\n    State { draft: \"\", next_id: 3, filter: \"all\", items: [TodoItem { id: 1, text: \"Ship IA v0.3 Vibe Coding Edition\", done: true }, TodoItem { id: 2, text: \"Build WebAssembly Calculator UI\", done: false }] }\n}\n\npub fn count_open(items: List<TodoItem>) -> i64 [pure]\n    ensures(r => r >= 0 && r <= items.len())\n{\n    let mut open = 0\n    for it in items {\n        if !it.done {\n            open = open + 1\n        }\n    }\n    open\n}\n\npub fn update(state: State, event: Event) -> State [pure] {\n    match event {\n        Event::SetDraft(v) => State { draft: v, next_id: state.next_id, filter: state.filter, items: state.items },\n        Event::Add => {\n            let trimmed = state.draft.trim()\n            if trimmed.len() == 0 {\n                return state\n            }\n            let mut next_items: List<TodoItem> = []\n            for it in state.items {\n                next_items.push(it)\n            }\n            next_items.push(TodoItem { id: state.next_id, text: trimmed, done: false })\n            State { draft: \"\", next_id: state.next_id + 1, filter: state.filter, items: next_items }\n        },\n        Event::Toggle(target_id) => {\n            let mut next_items: List<TodoItem> = []\n            for it in state.items {\n                if it.id == target_id {\n                    next_items.push(TodoItem { id: it.id, text: it.text, done: !it.done })\n                } else {\n                    next_items.push(it)\n                }\n            }\n            State { draft: state.draft, next_id: state.next_id, filter: state.filter, items: next_items }\n        },\n        Event::Remove(target_id) => {\n            let next_items = state.items.filter(|it: TodoItem| it.id != target_id)\n            State { draft: state.draft, next_id: state.next_id, filter: state.filter, items: next_items }\n        },\n        Event::SetFilter(f) => State { draft: state.draft, next_id: state.next_id, filter: f, items: state.items },\n        Event::ClearDone => {\n            let next_items = state.items.filter(|it: TodoItem| !it.done)\n            State { draft: state.draft, next_id: state.next_id, filter: state.filter, items: next_items }\n        },\n    }\n}\n\npub fn view(state: State) -> Html [pure] {\n    let open = count_open(state.items)\n    let mut rows: List<Html> = []\n    for it in state.items {\n        let show = state.filter == \"all\"\n        || state.filter == \"active\" && !it.done\n        || state.filter == \"done\" && it.done\n        if show {\n            let cls = if it.done {\n                \"ia-todo-item ia-todo-done\"\n            } else {\n                \"ia-todo-item\"\n            }\n            let toggle_label = if it.done {\n                \"Done\"\n            } else {\n                \"Open\"\n            }\n            let sid = i64_to_str(it.id)\n            rows.push(div(cls, [el(\"span\", \"\", [text(it.text)]), div(\"ia-actions\", [btn_attrs(\"class=\\\"ia-pill\\\"\", toggle_label, f\"Toggle:{sid}\"), btn_attrs(\"class=\\\"ia-pill\\\"\", \"Delete\", f\"Remove:{sid}\")])]))\n        }\n    }\n    let c_all = if state.filter == \"all\" {\n        \"class=\\\"ia-pill ia-pill-active\\\"\"\n    } else {\n        \"class=\\\"ia-pill\\\"\"\n    }\n    let c_act = if state.filter == \"active\" {\n        \"class=\\\"ia-pill ia-pill-active\\\"\"\n    } else {\n        \"class=\\\"ia-pill\\\"\"\n    }\n    let c_done = if state.filter == \"done\" {\n        \"class=\\\"ia-pill ia-pill-active\\\"\"\n    } else {\n        \"class=\\\"ia-pill\\\"\"\n    }\n    let input_attrs = attrs_join([\"class=\\\"ia-input\\\"\", \"placeholder=\\\"New task (press Enter or Add)...\\\"\", on_submit(\"Add\")])\n    div(\"ia-todo ia-card\", [el(\"h1\", \"\", [text(\"IA Todo List\")]), div(\"ia-input-row\", [input(input_attrs, state.draft, \"SetDraft\"), btn(\"Add\", \"Add\")]), div(\"ia-filters\", [btn_attrs(c_all, \"All\", \"SetFilter:all\"), btn_attrs(c_act, \"Active\", \"SetFilter:active\"), btn_attrs(c_done, \"Done\", \"SetFilter:done\"), btn_attrs(\"class=\\\"ia-pill\\\"\", \"Clear Done\", \"ClearDone\"), el(\"span\", \"style=\\\"color:var(--muted);font-size:12px;margin-left:auto;\\\"\", [text(f\"{open} remaining\")])]), div(\"ia-todo-list\", rows)])\n}\n\npub fn main() [io] {\n    let mut s = init()\n    s = update(s, Event::SetDraft(\"Deploy Playground\"))\n    s = update(s, Event::Add)\n    println(f\"Todo items: {s.items.len()}, open: {count_open(s.items)}\")\n}\n\ntest \"todo adds toggles filters and removes items\" {\n    let mut s = init()\n    assert count_open(s.items) == 1\n    s = update(s, Event::SetDraft(\"  Write docs  \"))\n    s = update(s, Event::Add)\n    assert s.items.len() == 3\n    assert count_open(s.items) == 2\n    s = update(s, Event::Toggle(3))\n    assert count_open(s.items) == 1\n    s = update(s, Event::ClearDone)\n    assert s.items.len() == 1\n}\n",

  tic_tac_toe_ui: "@hot_reload\npub struct State {\n    board: List<str>,\n    turn: str,\n    winner: str,\n    x_wins: i64,\n    o_wins: i64,\n    draws: i64,\n}\n\npub enum Event {\n    Play(i64),\n    NewRound,\n    ResetAll,\n}\n\npub fn empty_board() -> List<str> [pure]\n    ensures(r => r.len() == 9)\n{\n    [\"\", \"\", \"\", \"\", \"\", \"\", \"\", \"\", \"\"]\n}\n\npub fn init() -> State [pure] {\n    State { board: empty_board(), turn: \"X\", winner: \"\", x_wins: 0, o_wins: 0, draws: 0 }\n}\n\nfn check_line(b: List<str>, a: i64, k: i64, c: i64) -> str [pure] {\n    let va = match b.get(a) {\n        some(v) => v,\n        none => \"\",\n    }\n    let vk = match b.get(k) {\n        some(v) => v,\n        none => \"\",\n    }\n    let vc = match b.get(c) {\n        some(v) => v,\n        none => \"\",\n    }\n    if va != \"\" && va == vk && vk == vc {\n        va\n    } else {\n        \"\"\n    }\n}\n\npub fn detect_winner(b: List<str>) -> str [pure]\n    requires(b.len() == 9)\n{\n    let lines = [(0, 1, 2), (3, 4, 5), (6, 7, 8), (0, 3, 6), (1, 4, 7), (2, 5, 8), (0, 4, 8), (2, 4, 6)]\n    for line in lines {\n        let (a, k, c) = line\n        let w = check_line(b, a, k, c)\n        if w != \"\" {\n            return w\n        }\n    }\n    let mut full = true\n    for cell in b {\n        if cell == \"\" {\n            full = false\n        }\n    }\n    if full {\n        \"Draw\"\n    } else {\n        \"\"\n    }\n}\n\npub fn update(state: State, event: Event) -> State [pure] {\n    match event {\n        Event::NewRound => State { board: empty_board(), turn: \"X\", winner: \"\", x_wins: state.x_wins, o_wins: state.o_wins, draws: state.draws },\n        Event::ResetAll => init(),\n        Event::Play(idx) => {\n            if state.winner != \"\" || idx < 0 || idx >= 9 {\n                return state\n            }\n            let cur = match state.board.get(idx) {\n                some(v) => v,\n                none => \"?\",\n            }\n            if cur != \"\" {\n                return state\n            }\n            let mut next_board: List<str> = []\n            let mut i = 0\n            while i < 9 {\n                if i == idx {\n                    next_board.push(state.turn)\n                } else if let some(v) = state.board.get(i) {\n                    next_board.push(v)\n                }\n                i = i + 1\n            }\n            let w = detect_winner(next_board)\n            let x_w = if w == \"X\" {\n                state.x_wins + 1\n            } else {\n                state.x_wins\n            }\n            let o_w = if w == \"O\" {\n                state.o_wins + 1\n            } else {\n                state.o_wins\n            }\n            let dr = if w == \"Draw\" {\n                state.draws + 1\n            } else {\n                state.draws\n            }\n            let next_turn = if state.turn == \"X\" {\n                \"O\"\n            } else {\n                \"X\"\n            }\n            State { board: next_board, turn: next_turn, winner: w, x_wins: x_w, o_wins: o_w, draws: dr }\n        },\n    }\n}\n\npub fn view(state: State) -> Html [pure] {\n    let status = if state.winner == \"Draw\" {\n        \"Round ended in a Draw!\"\n    } else if state.winner != \"\" {\n        f\"Player {state.winner} wins!\"\n    } else {\n        f\"Next Turn: {state.turn}\"\n    }\n    let mut cells: List<Html> = []\n    let mut i = 0\n    while i < 9 {\n        let mark = match state.board.get(i) {\n            some(v) => v,\n            none => \"\",\n        }\n        let label = if mark == \"\" {\n            \" \"\n        } else {\n            mark\n        }\n        let extra = if mark == \"X\" {\n            \" ia-ttt-x\"\n        } else if mark == \"O\" {\n            \" ia-ttt-o\"\n        } else {\n            \"\"\n        }\n        let cls = f\"class=\\\"ia-ttt-cell{extra}\\\"\"\n        let sid = i64_to_str(i)\n        cells.push(btn_attrs(cls, label, f\"Play:{sid}\"))\n        i = i + 1\n    }\n    div(\"ia-card\", [el(\"h1\", \"\", [text(\"Tic-Tac-Toe\")]), div(\"ia-ttt-scores\", [el(\"span\", \"class=\\\"ia-pill\\\"\", [text(f\"X Wins: {state.x_wins}\")]), el(\"span\", \"class=\\\"ia-pill\\\"\", [text(f\"O Wins: {state.o_wins}\")]), el(\"span\", \"class=\\\"ia-pill\\\"\", [text(f\"Draws: {state.draws}\")])]), div(\"ia-ttt-status\", [text(status)]), div(\"ia-ttt-board\", cells), div(\"ia-actions\", [btn(\"New Round\", \"NewRound\"), btn(\"Reset Scoreboard\", \"ResetAll\")])])\n}\n\npub fn main() [io] {\n    let mut s = init()\n    s = update(s, Event::Play(0))\n    s = update(s, Event::Play(3))\n    s = update(s, Event::Play(1))\n    s = update(s, Event::Play(4))\n    s = update(s, Event::Play(2))\n    println(f\"Winner: {s.winner}\")\n}\n\ntest \"tic tac toe detects wins and ignores occupied squares\" {\n    let mut s = init()\n    s = update(s, Event::Play(0))\n    s = update(s, Event::Play(0))\n    assert s.turn == \"O\"\n    s = update(s, Event::Play(3))\n    s = update(s, Event::Play(1))\n    s = update(s, Event::Play(4))\n    s = update(s, Event::Play(2))\n    assert s.winner == \"X\"\n    assert s.x_wins == 1\n}\n",

  expense_tracker_ui: "@hot_reload\npub struct Transaction {\n    id: i64,\n    label: str,\n    amount: f64,\n}\n\n@hot_reload\npub struct State {\n    label_draft: str,\n    amount_draft: str,\n    next_id: i64,\n    error_msg: str,\n    items: List<Transaction>,\n}\n\npub enum Event {\n    SetLabel(str),\n    SetAmount(str),\n    AddTransaction,\n    QuickAdd(str),\n    Remove(i64),\n    Reset,\n}\n\npub fn init() -> State [pure] {\n    State { label_draft: \"\", amount_draft: \"\", next_id: 3, error_msg: \"\", items: [Transaction { id: 1, label: \"Salary Deposit\", amount: 2400.0 }, Transaction { id: 2, label: \"Cloud Server\", amount: -48.5 }] }\n}\n\npub fn summarize(items: List<Transaction>) -> (f64, f64, f64) [pure] {\n    let mut income = 0.0\n    let mut expense = 0.0\n    for tx in items {\n        if tx.amount >= 0.0 {\n            income = income + tx.amount\n        } else {\n            expense = expense + 0.0 - tx.amount\n        }\n    }\n    (income - expense, income, expense)\n}\n\npub fn update(state: State, event: Event) -> State [pure] {\n    match event {\n        Event::Reset => State { label_draft: \"\", amount_draft: \"\", next_id: 1, error_msg: \"\", items: [] },\n        Event::SetLabel(v) => State { label_draft: v, amount_draft: state.amount_draft, next_id: state.next_id, error_msg: \"\", items: state.items },\n        Event::SetAmount(v) => State { label_draft: state.label_draft, amount_draft: v, next_id: state.next_id, error_msg: \"\", items: state.items },\n        Event::AddTransaction => {\n            let lbl = state.label_draft.trim()\n            if lbl.len() == 0 {\n                return State { label_draft: state.label_draft, amount_draft: state.amount_draft, next_id: state.next_id, error_msg: \"Enter a label\", items: state.items }\n            }\n            match str_parse_f64(state.amount_draft.trim()) {\n                err(msg) => State { label_draft: state.label_draft, amount_draft: state.amount_draft, next_id: state.next_id, error_msg: f\"Invalid amount: {msg}\", items: state.items },\n                ok(val) => {\n                    let mut next_items: List<Transaction> = []\n                    for tx in state.items {\n                        next_items.push(tx)\n                    }\n                    next_items.push(Transaction { id: state.next_id, label: lbl, amount: val })\n                    State { label_draft: \"\", amount_draft: \"\", next_id: state.next_id + 1, error_msg: \"\", items: next_items }\n                },\n            }\n        },\n        Event::QuickAdd(spec) => {\n            let parts = spec.split(\"|\")\n            if parts.len() != 2 {\n                return state\n            }\n            let lbl = match parts.get(0) {\n                some(v) => v,\n                none => \"Item\",\n            }\n            let amt_s = match parts.get(1) {\n                some(v) => v,\n                none => \"0\",\n            }\n            let amt = match str_parse_f64(amt_s) {\n                ok(v) => v,\n                err(_) => 0.0,\n            }\n            let mut next_items: List<Transaction> = []\n            for tx in state.items {\n                next_items.push(tx)\n            }\n            next_items.push(Transaction { id: state.next_id, label: lbl, amount: amt })\n            State { label_draft: state.label_draft, amount_draft: state.amount_draft, next_id: state.next_id + 1, error_msg: \"\", items: next_items }\n        },\n        Event::Remove(id) => State { label_draft: state.label_draft, amount_draft: state.amount_draft, next_id: state.next_id, error_msg: \"\", items: state.items.filter(|tx: Transaction| tx.id != id) },\n    }\n}\n\npub fn view(state: State) -> Html [pure] {\n    let (balance, income, expense) = summarize(state.items)\n    let mut rows: List<Html> = []\n    for tx in state.items {\n        let sid = i64_to_str(tx.id)\n        let amt_cls = if tx.amount >= 0.0 {\n            \"ia-pos\"\n        } else {\n            \"ia-neg\"\n        }\n        let sign = if tx.amount >= 0.0 {\n            \"+\"\n        } else {\n            \"\"\n        }\n        let amt_str = f\"{sign}{f64_to_str(tx.amount)}\"\n        rows.push(div(\"ia-tx-row\", [el(\"span\", \"\", [text(tx.label)]), div(\"ia-actions\", [el(\"strong\", f\"class=\\\"{amt_cls}\\\"\", [text(amt_str)]), btn_attrs(\"class=\\\"ia-pill\\\"\", \"X\", f\"Remove:{sid}\")])]))\n    }\n    let lbl_attrs = attrs_join([\"class=\\\"ia-input\\\"\", \"placeholder=\\\"Label (e.g. Coffee)\\\"\", on_submit(\"AddTransaction\")])\n    let amt_attrs = attrs_join([\"class=\\\"ia-input\\\"\", \"placeholder=\\\"Amount (+100 or -12.5)\\\"\", on_submit(\"AddTransaction\")])\n    let err_banner = if state.error_msg.len() > 0 {\n        div(\"ia-neg\", [text(state.error_msg)])\n    } else {\n        div(\"\", [])\n    }\n    div(\"ia-expense ia-card\", [el(\"h1\", \"\", [text(\"Expense Tracker\")]), div(\"ia-expense-summary\", [div(\"ia-stat-card\", [div(\"ia-stat-label\", [text(\"Balance\")]), div(\"ia-stat-val\", [text(f64_to_str(balance))])]), div(\"ia-stat-card\", [div(\"ia-stat-label\", [text(\"Income\")]), div(\"ia-stat-val ia-pos\", [text(f\"+{f64_to_str(income)}\")])]), div(\"ia-stat-card\", [div(\"ia-stat-label\", [text(\"Expenses\")]), div(\"ia-stat-val ia-neg\", [text(f\"-{f64_to_str(expense)}\")])])]), div(\"ia-input-row\", [input(lbl_attrs, state.label_draft, \"SetLabel\"), input(amt_attrs, state.amount_draft, \"SetAmount\"), btn(\"Add\", \"AddTransaction\")]), err_banner, div(\"ia-actions\", [btn(\"+ Coffee (-4.5)\", \"QuickAdd:Coffee|-4.5\"), btn(\"+ Freelance (+350)\", \"QuickAdd:Freelance|350\"), btn(\"Clear All\", \"Reset\")]), div(\"ia-tx-list\", rows)])\n}\n\npub fn main() [io] {\n    let mut s = init()\n    s = update(s, Event::QuickAdd(\"Dinner|-31.5\"))\n    let (bal, _, _) = summarize(s.items)\n    println(f\"Net balance: {bal}\")\n}\n\ntest \"expense tracker computes balance and parses inputs\" {\n    let mut s = init()\n    s = update(s, Event::SetLabel(\"Bonus\"))\n    s = update(s, Event::SetAmount(\"150.5\"))\n    s = update(s, Event::AddTransaction)\n    assert s.error_msg == \"\"\n    let (bal, inc, exp) = summarize(s.items)\n    assert inc == 2550.5\n    assert exp == 48.5\n    assert bal == 2502.0\n}\n",

  counter_mvu: "// Milestone 3 flagship example: Pure Elm/MVU web app with @hot_reload state preservation.\n// Run live with <20ms WASM Hot Reload:\n//   ia dev examples/counter_mvu.ia\n// Or run inline tests + contract fuzzing on BOTH WASM and Cranelift Native:\n//   ia test --target both --fuzz 64 examples/counter_mvu.ia\n\n@hot_reload\npub struct State {\n    count: i64,\n    step: i64,\n    title: str,\n}\n\npub enum Event {\n    Inc,\n    Dec,\n    Reset,\n    StepUp,\n    StepDown,\n}\n\npub fn init() -> State [pure] {\n    State {\n        count: 0,\n        step: 1,\n        title: \"IA Counter \u2014 Hot Reload <20ms\",\n    }\n}\n\npub fn update(state: State, event: Event) -> State [pure]\n    requires(state.step >= 1)\n    ensures(next => next.step >= 1)\n{\n    match event {\n        Event::Inc => State {\n            count: state.count + state.step,\n            step: state.step,\n            title: state.title,\n        },\n        Event::Dec => State {\n            count: state.count - state.step,\n            step: state.step,\n            title: state.title,\n        },\n        Event::Reset => State {\n            count: 0,\n            step: state.step,\n            title: state.title,\n        },\n        Event::StepUp => State {\n            count: state.count,\n            step: state.step + 1,\n            title: state.title,\n        },\n        Event::StepDown => State {\n            count: state.count,\n            step: max(1, state.step - 1),\n            title: state.title,\n        },\n    }\n}\n\npub fn view(state: State) -> Html [pure]\n    ensures(h => html_to_str(h).len() > 0)\n{\n    let badge_text = \"Step: \" + i64_to_str(state.step)\n    let count_text = i64_to_str(state.count)\n    div(attr(\"class\", \"ia-card\"), [\n        h1(state.title),\n        p(\"Pure Elm/MVU compiled to WebAssembly. Edit view() or update() and save to Hot Reload without losing your counter!\"),\n        div(attr(\"class\", \"ia-counter\"), [\n            span(attr(\"class\", \"ia-count-value\"), [text(count_text)]),\n            span(attr(\"class\", \"ia-step-badge\"), [text(badge_text)]),\n        ]),\n        div(attr(\"class\", \"ia-actions\"), [\n            btn(\"- Dec\", \"Dec\"),\n            btn(\"Reset\", \"Reset\"),\n            btn(\"+ Inc\", \"Inc\"),\n        ]),\n        div(attr(\"class\", \"ia-actions\"), [\n            btn(\"Step -1\", \"StepDown\"),\n            btn(\"Step +1\", \"StepUp\"),\n        ]),\n    ])\n}\n\npub fn main() [io] {\n    let s0 = init()\n    let s1 = update(s0, Event::Inc)\n    let s2 = update(s1, Event::StepUp)\n    let s3 = update(s2, Event::Inc)\n    println(html_to_str(view(s3)))\n}\n\ntest \"MVU init, update, and pure HTML view\" {\n    let s0 = init()\n    assert s0.count == 0\n    assert s0.step == 1\n    let s1 = update(s0, Event::Inc)\n    assert s1.count == 1\n    let s2 = update(s1, Event::StepUp)\n    assert s2.step == 2\n    let s3 = update(s2, Event::Inc)\n    assert s3.count == 3\n    let s4 = update(s3, Event::Dec)\n    assert s4.count == 1\n    let s5 = update(s4, Event::Reset)\n    assert s5.count == 0\n    assert html_to_str(view(s3)).len() > 50\n}\n",

  transfer: "// Flagship example: Banking transfer with strict effects, contracts, Result, and inline tests.\n\npub struct Transfer {\n    from: u64,\n    to: u64,\n    amount: u64,\n}\n\npub fn apply_transfer(balance: u64, tx: Transfer) -> Result<u64, str> [pure]\n    requires(tx.amount > 0)\n    ensures(res => match res {\n        ok(next) => next == balance - tx.amount,\n        err(_) => tx.amount > balance,\n    })\n{\n    if tx.amount > balance {\n        return err(\"insufficient_funds\")\n    }\n    ok(balance - tx.amount)\n}\n\npub fn batch_two(balance: u64, a: Transfer, b: Transfer) -> Result<u64, str> [pure]\n    requires(a.amount > 0 && b.amount > 0)\n{\n    let after_a = apply_transfer(balance, a)?\n    let after_b = apply_transfer(after_a, b)?\n    ok(after_b)\n}\n\npub fn main() [io] {\n    let t1 = Transfer { from: 1, to: 2, amount: 35 }\n    let t2 = Transfer { from: 1, to: 3, amount: 40 }\n    match batch_two(100, t1, t2) {\n        ok(rem) => {\n            print(\"Remaining balance: \")\n            println(rem)\n        },\n        err(reason) => {\n            print(\"Transfer failed: \")\n            println(reason)\n        },\n    }\n}\n\ntest \"apply_transfer succeeds within balance\" {\n    let tx = Transfer { from: 1, to: 2, amount: 40 }\n    assert apply_transfer(100, tx) == ok(60)\n}\n\ntest \"apply_transfer rejects overdraft\" {\n    let tx = Transfer { from: 1, to: 2, amount: 500 }\n    assert apply_transfer(100, tx) == err(\"insufficient_funds\")\n}\n\ntest \"batch_two propagates error via ?\" {\n    let a = Transfer { from: 1, to: 2, amount: 70 }\n    let b = Transfer { from: 1, to: 3, amount: 50 }\n    assert batch_two(100, a, b) == err(\"insufficient_funds\")\n}\n",

  markdown_to_html: "pub fn escape_html(raw: str) -> str [pure]\n    ensures(r => !r.contains(\"<\"))\n{\n    let mut s = raw.replace(\"&\", \"&amp;\")\n    s = s.replace(\"<\", \"&lt;\")\n    s = s.replace(\">\", \"&gt;\")\n    s = s.replace(\"\\\"\", \"&quot;\")\n    s\n}\n\npub fn render_inline_delim(text_in: str, delim: str, open_tag: str, close_tag: str) -> str [pure] {\n    let dlen = delim.len()\n    let mut rest = text_in\n    let mut out = \"\"\n    let mut active = true\n    while active {\n        if let some(start) = rest.index_of(delim) {\n            let after_start = rest.slice(start + dlen, rest.len())\n            if let some(end_rel) = after_start.index_of(delim) {\n                let before = rest.slice(0, start)\n                let inner = after_start.slice(0, end_rel)\n                out = out + before + open_tag + inner + close_tag\n                rest = after_start.slice(end_rel + dlen, after_start.len())\n            } else {\n                out = out + rest\n                active = false\n            }\n        } else {\n            out = out + rest\n            active = false\n        }\n    }\n    out\n}\n\npub fn render_inline(raw: str) -> str [pure] {\n    let escaped = escape_html(raw)\n    let with_code = render_inline_delim(escaped, \"`\", \"<code>\", \"</code>\")\n    render_inline_delim(with_code, \"**\", \"<strong>\", \"</strong>\")\n}\n\npub fn compile_markdown(md: str) -> str [pure] {\n    let lines = md.split(\"\\n\")\n    let mut out = \"\"\n    let mut in_list = false\n    for raw_line in lines {\n        let line = raw_line.trim()\n        if line == \"\" {\n            if in_list {\n                out = out + \"</ul>\\n\"\n                in_list = false\n            }\n        } else if line.starts_with(\"- \") {\n            if !in_list {\n                out = out + \"<ul>\\n\"\n                in_list = true\n            }\n            let body = line.slice(2, line.len())\n            out = out + \"  <li>\" + render_inline(body) + \"</li>\\n\"\n        } else {\n            if in_list {\n                out = out + \"</ul>\\n\"\n                in_list = false\n            }\n            if line.starts_with(\"### \") {\n                let body = line.slice(4, line.len())\n                out = out + \"<h3>\" + render_inline(body) + \"</h3>\\n\"\n            } else if line.starts_with(\"## \") {\n                let body = line.slice(3, line.len())\n                out = out + \"<h2>\" + render_inline(body) + \"</h2>\\n\"\n            } else if line.starts_with(\"# \") {\n                let body = line.slice(2, line.len())\n                out = out + \"<h1>\" + render_inline(body) + \"</h1>\\n\"\n            } else {\n                out = out + \"<p>\" + render_inline(line) + \"</p>\\n\"\n            }\n        }\n    }\n    if in_list {\n        out = out + \"</ul>\\n\"\n    }\n    out\n}\n\npub fn main() [io] {\n    let sample = \"# Hello IA\\n\\nCompile **safe** & `fast` code.\\n- WebAssembly\\n- Cranelift Native\"\n    println(compile_markdown(sample))\n}\n\ntest \"markdown renders headings bold inline code lists and escapes html\" {\n    let doc = \"# Title\\n## Sub\\nText with **bold** & `code` <script>\\n- Item A\\n- Item B\"\n    let html = compile_markdown(doc)\n    assert html.contains(\"<h1>Title</h1>\")\n    assert html.contains(\"<h2>Sub</h2>\")\n    assert html.contains(\"<strong>bold</strong> &amp; <code>code</code> &lt;script&gt;\")\n    assert html.contains(\"<ul>\\n  <li>Item A</li>\\n  <li>Item B</li>\\n</ul>\")\n}\n",

  crypto_auth: "pub fn derive_token_digest(salt: str, secret: str) -> str [pure]\n    requires(salt.len() >= 4 && secret.len() >= 4)\n    ensures(r => r.len() == 64)\n{\n    hash_sha256(f\"{salt}:{secret}\")\n}\n\npub fn verify_token(salt: str, candidate: str, expected_digest: str) -> bool [pure] {\n    if salt.len() < 4 || candidate.len() < 4 {\n        return false\n    }\n    let actual = derive_token_digest(salt, candidate)\n    if actual.len() != expected_digest.len() {\n        return false\n    }\n    let mut diff = 0\n    let mut i = 0\n    while i < actual.len() {\n        if actual.char_at(i) != expected_digest.char_at(i) {\n            diff = diff + 1\n        }\n        i = i + 1\n    }\n    diff == 0\n}\n\npub fn main() [io] {\n    let empty_hash = hash_sha256(\"\")\n    let abc_hash = hash_sha256(\"abc\")\n    let sig = hash_fnv64(\"ia-v0.3-auth\")\n    println(f\"SHA-256(\\\"\\\") = {empty_hash}\")\n    println(f\"SHA-256(\\\"abc\\\") = {abc_hash}\")\n    println(f\"FNV-64 = {sig}\")\n}\n\ntest \"sha256 matches NIST test vectors and token auth verifies safely\" {\n    assert hash_sha256(\"\") == \"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\"\n    assert hash_sha256(\"abc\") == \"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\"\n    let digest = derive_token_digest(\"prod_salt\", \"top_secret_key\")\n    assert verify_token(\"prod_salt\", \"top_secret_key\", digest)\n    assert !verify_token(\"prod_salt\", \"wrong_secret\", digest)\n    assert hash_fnv64(\"abc\") == hash_fnv64(\"abc\")\n}\n",

  concurrency_pipeline: "pub fn run_pipeline(count: i64) -> (i64, i64) [pure]\n    requires(count >= 0 && count <= 500)\n    ensures(r => r.0 == count)\n{\n    let raw_ch: Channel<i64> = chan_new()\n    let sq_ch: Channel<i64> = chan_new()\n    let producer = spawn(|| {\n        let mut i = 1\n        while i <= count {\n            chan_send(raw_ch, i)\n            i = i + 1\n        }\n        chan_close(raw_ch)\n        count\n    })\n    let worker = spawn(|| {\n        let mut processed = 0\n        let mut active = true\n        while active {\n            match chan_recv(raw_ch) {\n                some(v) => {\n                    chan_send(sq_ch, v * v)\n                    processed = processed + 1\n                },\n                none => {\n                    active = false\n                },\n            }\n        }\n        chan_close(sq_ch)\n        processed\n    })\n    let _p = join(producer)\n    let handled = join(worker)\n    let mut total = 0\n    let mut active = true\n    while active {\n        if let some(val) = chan_recv(sq_ch) {\n            total = total + val\n        } else {\n            active = false\n        }\n    }\n    (handled, total)\n}\n\npub fn main() [io] {\n    let (handled, sum_sq) = run_pipeline(10)\n    println(f\"Processed {handled} items across 2 channels -> sum of squares = {sum_sq}\")\n}\n\ntest \"pipeline computes exact sum of squares across concurrent stages\" {\n    let (n1, s1) = run_pipeline(5)\n    assert n1 == 5\n    assert s1 == 55\n    let (n2, s2) = run_pipeline(10)\n    assert n2 == 10\n    assert s2 == 385\n}\n",

  game_of_life: "pub fn cell_idx(w: i64, h: i64, x: i64, y: i64) -> i64 [pure]\n    requires(w > 0 && h > 0)\n    ensures(r => r >= 0 && r < w * h)\n{\n    let wx = (x % w + w) % w\n    let wy = (y % h + h) % h\n    wy * w + wx\n}\n\npub fn get_cell(buf: Buffer, w: i64, h: i64, x: i64, y: i64) -> i64 [pure]\n    requires(w > 0 && h > 0 && buf_len(buf) >= w * h)\n{\n    let idx = cell_idx(w, h, x, y)\n    let one: u64 = 1\n    if buf_get_u8(buf, idx) == one {\n        1\n    } else {\n        0\n    }\n}\n\npub fn set_cell(buf: Buffer, w: i64, h: i64, x: i64, y: i64, alive: bool) [pure]\n    requires(w > 0 && h > 0 && buf_len(buf) >= w * h)\n{\n    let idx = cell_idx(w, h, x, y)\n    let v: u64 = if alive {\n        1\n    } else {\n        0\n    }\n    buf_set_u8(buf, idx, v)\n}\n\npub fn step_generation(src: Buffer, dst: Buffer, w: i64, h: i64) -> i64 [pure]\n    requires(w > 0 && h > 0 && buf_len(src) >= w * h && buf_len(dst) >= w * h)\n    ensures(r => r >= 0 && r <= w * h)\n{\n    let mut alive_count = 0\n    let mut y = 0\n    while y < h {\n        let mut x = 0\n        while x < w {\n            let mut n = get_cell(src, w, h, x - 1, y - 1) + get_cell(src, w, h, x, y - 1)\n            n = n + get_cell(src, w, h, x + 1, y - 1) + get_cell(src, w, h, x - 1, y)\n            n = n + get_cell(src, w, h, x + 1, y) + get_cell(src, w, h, x - 1, y + 1)\n            n = n + get_cell(src, w, h, x, y + 1) + get_cell(src, w, h, x + 1, y + 1)\n            let cur = get_cell(src, w, h, x, y)\n            let next_alive = if cur == 1 {\n                n == 2 || n == 3\n            } else {\n                n == 3\n            }\n            set_cell(dst, w, h, x, y, next_alive)\n            if next_alive {\n                alive_count = alive_count + 1\n            }\n            x = x + 1\n        }\n        y = y + 1\n    }\n    alive_count\n}\n\npub fn main() [io] {\n    let w = 8\n    let h = 8\n    let arena = arena_new(4096)\n    let mut cur = arena_alloc(arena, w * h)\n    let mut nxt = arena_alloc(arena, w * h)\n    set_cell(cur, w, h, 3, 4, true)\n    set_cell(cur, w, h, 4, 4, true)\n    set_cell(cur, w, h, 5, 4, true)\n    let mut gen = 0\n    while gen < 4 {\n        let live = step_generation(cur, nxt, w, h)\n        println(f\"gen {gen + 1}: live={live}\")\n        let tmp = cur\n        cur = nxt\n        nxt = tmp\n        gen = gen + 1\n    }\n    arena_reset(arena)\n}\n\ntest \"blinker oscillates with period 2 in zero-gc arena\" {\n    let w = 6\n    let h = 6\n    let arena = arena_new(2048)\n    let b0 = arena_alloc(arena, w * h)\n    let b1 = arena_alloc(arena, w * h)\n    set_cell(b0, w, h, 1, 2, true)\n    set_cell(b0, w, h, 2, 2, true)\n    set_cell(b0, w, h, 3, 2, true)\n    let live1 = step_generation(b0, b1, w, h)\n    assert live1 == 3\n    assert get_cell(b1, w, h, 2, 1) == 1\n    assert get_cell(b1, w, h, 2, 2) == 1\n    assert get_cell(b1, w, h, 2, 3) == 1\n    let live2 = step_generation(b1, b0, w, h)\n    assert live2 == 3\n    assert get_cell(b0, w, h, 1, 2) == 1\n    assert get_cell(b0, w, h, 2, 2) == 1\n    assert get_cell(b0, w, h, 3, 2) == 1\n    arena_reset(arena)\n}\n",

  hybrid_memory: "// Hybrid Memory: List<T>, Map<K, V>, deterministic Rc<T>, zero-GC Arena & [unsafe]\n\npub fn xor_checksum_unsafe(b: Buffer) -> u64 [unsafe] {\n    let base = buf_ptr(b)\n    let len = buf_len(b)\n    let mut acc: u64 = 0\n    for i in 0..len {\n        acc = acc ^ ptr_read_u8(ptr_offset(base, i))\n    }\n    acc\n}\n\npub fn main() [io, unsafe] {\n    let nums = [10, 20, 30]\n    nums.push(40)\n    println(f\"List length: {nums.len()}\")\n\n    let scores: Map<str, i64> = map_new()\n    scores.set(\"alice\", 95)\n    match scores.get(\"alice\") {\n        some(v) => println(f\"Alice score: {v}\"),\n        none => println(\"not found\"),\n    }\n\n    let r = rc_new(42)\n    let alias = rc_clone(r)\n    println(f\"Rc count: {rc_count(r)}\")\n    let _ = rc_drop(alias)\n\n    let arena = arena_new(256)\n    let a = arena_alloc(arena, 16)\n    let b = arena_alloc(arena, 16)\n    buf_set_u8(a, 0, 0xAA)\n    buf_set_u8(a, 1, 0x55)\n    mem_copy(buf_ptr(b), buf_ptr(a), 2)\n    println(f\"XOR checksum: {xor_checksum_unsafe(b)}\")\n    arena_reset(arena)\n}\n",

  self_healing: "// AI Self-Healing Diagnostics Demo!\n// Open the \"Diagnostics (--json)\" tab and click \"Apply Patch\" on each error.\n\nfn calc(x: i64) -> i64 [pure] {\n    println(x)\n    let total = x + 1\n    total = total * 2\n    total\n}\n\nfn find_none() -> Option<i64> [pure] {\n    null\n}\n\npub fn main() [io] {\n    println(calc(20))\n}\n",

  v5_showcase: "// IA v0.5 Production Showcase in Browser WASM\nfn format_line(name: str, price: f64, code: i64 = 42) -> str [pure] {\n    f\"[{code:04}|0x{code:x}] {name:<6} ${price:.2f}\"\n}\n\npub fn main() [io] {\n    println(format_line(name: \"IA\", price: 9.5))\n    let s: Set<i64> = set_new()\n    let _ = s.insert(3)\n    let _ = s.insert(1)\n    let _ = s.insert(3)\n    let sorted = [9, 2, 9, 4].sort().dedup()\n    let b64 = base64_encode(\"v0.5\")\n    let hyp = math_sqrt(math_pow(3.0, 2.0) + math_pow(4.0, 2.0))\n    println(f\"set={s.len()} sum={sorted.sum()} b64={b64} hyp={hyp:.1f}\")\n}\n",
};

const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8");

let compiler = null;
let lastWasmBytes = null;
let mvuHost = null;

function callCompiler(fnName, source, extraArg = null) {
  const bytes = encoder.encode(source);
  const ptr = compiler.ia_alloc(bytes.length);
  new Uint8Array(compiler.memory.buffer, ptr, bytes.length).set(bytes);
  const ok =
    extraArg === null
      ? compiler[fnName](ptr, bytes.length)
      : compiler[fnName](ptr, bytes.length, extraArg);
  compiler.ia_dealloc(ptr, bytes.length);

  const resPtr = compiler.ia_result_ptr();
  const resLen = compiler.ia_result_len();
  const copy = new Uint8Array(compiler.memory.buffer, resPtr, resLen).slice();
  return { ok: ok !== 0, bytes: copy };
}

function setStatus(text, kind = "") {
  const el = document.getElementById("status-badge");
  el.textContent = text;
  el.className = "badge" + (kind ? ` ${kind}` : "");
}

function applyPatchToEditor(patch) {
  const editor = document.getElementById("editor");
  const lines = editor.value.split("\n");
  const idx = patch.line - 1;
  if (idx >= 0 && idx < lines.length) {
    if (lines[idx] === patch.replace) {
      lines[idx] = patch.with;
    } else if (lines[idx].includes(patch.replace)) {
      lines[idx] = lines[idx].replace(patch.replace, patch.with);
    } else {
      lines[idx] = patch.with;
    }
    editor.value = lines.join("\n");
    runAll(true);
  }
}

function renderDiagnostics(report) {
  const cardsEl = document.getElementById("diag-cards");
  const jsonEl = document.getElementById("diag-json");
  jsonEl.textContent = JSON.stringify(report, null, 2);
  cardsEl.innerHTML = "";

  if (!report.diagnostics || report.diagnostics.length === 0) {
    cardsEl.innerHTML = `<div class="test-row"><span class="test-pass">OK</span> Zero diagnostics — passed type, effect, exhaustiveness, and contract checks.</div>`;
    return;
  }

  for (const d of report.diagnostics) {
    const card = document.createElement("div");
    card.className = "diag-card";
    const head = document.createElement("div");
    head.className = "diag-head";
    head.innerHTML = `<span class="diag-code">${d.code} · ${d.category}</span><span class="badge err">line ${d.span.line}:${d.span.col}</span>`;
    card.appendChild(head);

    const msg = document.createElement("div");
    msg.textContent = d.message;
    card.appendChild(msg);

    if (d.suggested_patches && d.suggested_patches.length > 0) {
      for (const p of d.suggested_patches) {
        const box = document.createElement("div");
        box.className = "patch-box";
        const desc = document.createElement("span");
        desc.textContent = `Line ${p.line}: ${p.description} -> ${p.with}`;
        const btn = document.createElement("button");
        btn.className = "primary";
        btn.textContent = "Apply Patch";
        btn.onclick = () => applyPatchToEditor(p);
        box.appendChild(desc);
        box.appendChild(btn);
        card.appendChild(box);
      }
    }
    cardsEl.appendChild(card);
  }
}

async function runAll(preserveMvuState = true) {
  if (!compiler) return;
  const source = document.getElementById("editor").value;
  const t0 = performance.now();

  // 1. Check & Diagnostics
  const chk = callCompiler("ia_check_json", source);
  const diagReport = JSON.parse(decoder.decode(chk.bytes));
  renderDiagnostics(diagReport);

  // 2. Surface extraction
  const surf = callCompiler("ia_surface", source, 0);
  const surfData = JSON.parse(decoder.decode(surf.bytes));
  document.getElementById("surface-meta").textContent =
    `${surfData.surface_chars} chars (${surfData.reduction_pct}% smaller than ${surfData.source_chars} chars)`;
  document.getElementById("surface-out").textContent = surfData.surface;

  // 3. Compile info & WASM codegen
  const infoRes = callCompiler("ia_compile_info_json", source);
  const info = JSON.parse(decoder.decode(infoRes.bytes));
  const irRes = callCompiler("ia_ir", source);
  document.getElementById("ir-out").textContent = decoder.decode(irRes.bytes);

  const mvuWrap = document.getElementById("mvu-wrap");
  const stdoutEl = document.getElementById("stdout-out");
  const testsEl = document.getElementById("tests-out");
  testsEl.innerHTML = "";

  if (!info.ok) {
    const dt = (performance.now() - t0).toFixed(2);
    setStatus(`${diagReport.diagnostics.length} error(s) · ${dt} ms`, "err");
    stdoutEl.textContent = "Fix diagnostics to execute WebAssembly output.";
    return;
  }

  const wasmRes = callCompiler("ia_compile_wasm", source);
  const compileMs = (performance.now() - t0).toFixed(2);
  if (!wasmRes.ok) {
    setStatus("Codegen error", "err");
    return;
  }

  lastWasmBytes = wasmRes.bytes;
  setStatus(`WASM ${lastWasmBytes.length} B · ${compileMs} ms`, "ok");

  // 4. Live MVU preview with @hot_reload state preservation
  if (info.has_mvu) {
    mvuWrap.style.display = "block";
    if (!mvuHost) {
      mvuHost = new MvuHost(
        document.getElementById("mvu-mount"),
        (stateJson) => {
          document.getElementById("mvu-state-json").textContent = JSON.stringify(
            stateJson,
            null,
            2
          );
        },
        (errMsg) => {
          document.getElementById("mvu-reload-info").textContent = `Runtime trap: ${errMsg}`;
          stdoutEl.textContent = `[runtime trap]: ${errMsg}`;
        }
      );
    }
    try {
      const { preservedFields } = await mvuHost.load(lastWasmBytes, preserveMvuState);
      document.getElementById("mvu-reload-info").textContent =
        preservedFields > 0
          ? `Hot reloaded in ${compileMs} ms (${preservedFields} State field(s) preserved)`
          : `Mounted in ${compileMs} ms`;
    } catch (e) {
      document.getElementById("mvu-reload-info").textContent = `MVU error: ${e.message}`;
    }
  } else {
    mvuWrap.style.display = "none";
  }

  // 5. Run main() if present
  if (info.has_main) {
    const rt = await instantiateIaWasm(lastWasmBytes);
    const out = rt.callEntry("main");
    stdoutEl.textContent = out.trap
      ? `${out.stdout}\n[runtime trap]: ${out.trap}`
      : out.stdout || "(no stdout)";
  } else {
    stdoutEl.textContent = info.has_mvu
      ? "(Interactive Elm/MVU app — no main() required)"
      : "(no main() defined)";
  }

  // 6. Run inline tests
  if (info.tests && info.tests.length > 0) {
    for (const t of info.tests) {
      const rt = await instantiateIaWasm(lastWasmBytes);
      const res = rt.callEntry(t.export_name);
      const row = document.createElement("div");
      row.className = "test-row";
      const badge = document.createElement("span");
      badge.className = res.trap ? "test-fail" : "test-pass";
      badge.textContent = res.trap ? "FAIL" : "PASS";
      row.appendChild(badge);
      row.appendChild(
        document.createTextNode(
          res.trap ? ` ${t.display_name} — ${res.trap}` : ` ${t.display_name}`
        )
      );
      testsEl.appendChild(row);
    }
  } else {
    testsEl.innerHTML = `<div class="test-row" style="color:var(--muted)">No inline test "..." blocks in this file.</div>`;
  }
}

async function init() {
  const editor = document.getElementById("editor");
  const select = document.getElementById("example-select");
  editor.value = EXAMPLES[select.value];

  // Tabs
  document.querySelectorAll(".tab").forEach((tab) => {
    tab.addEventListener("click", () => {
      document.querySelectorAll(".tab").forEach((t) => t.classList.remove("active"));
      document.querySelectorAll(".tab-panel").forEach((p) => p.classList.remove("active"));
      tab.classList.add("active");
      document.getElementById(tab.dataset.tab).classList.add("active");
    });
  });

  select.addEventListener("change", () => {
    editor.value = EXAMPLES[select.value];
    runAll(false);
  });

  document.getElementById("btn-run").addEventListener("click", () => runAll(true));
  document.getElementById("btn-reset-state").addEventListener("click", () => runAll(false));
  document.getElementById("btn-fmt").addEventListener("click", () => {
    if (!compiler) return;
    const res = callCompiler("ia_fmt", editor.value);
    if (res.ok) {
      editor.value = decoder.decode(res.bytes);
      runAll(true);
    }
  });
  document.getElementById("btn-download").addEventListener("click", () => {
    if (!lastWasmBytes) return;
    const blob = new Blob([lastWasmBytes], { type: "application/wasm" });
    const a = document.createElement("a");
    a.href = URL.createObjectURL(blob);
    a.download = "program.wasm";
    a.click();
  });

  editor.addEventListener("keydown", (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
      e.preventDefault();
      runAll(true);
    }
  });

  try {
    setStatus("Loading WASM compiler...");
    const resp = await fetch("./ia_playground_wasm.wasm");
    if (!resp.ok) throw new Error(`HTTP ${resp.status} loading ia_playground_wasm.wasm`);
    const buf = await resp.arrayBuffer();
    const { instance } = await WebAssembly.instantiate(buf, {});
    compiler = instance.exports;
    setStatus("Compiler ready (in-browser WASM)", "ok");
    await runAll(false);
  } catch (err) {
    setStatus("Compiler load failed", "err");
    document.getElementById("stdout-out").textContent =
      `Failed to load ia_playground_wasm.wasm: ${err.message}\n\nBuild it locally with:\n  cargo build --profile playground --target wasm32-unknown-unknown -p ia-playground-wasm\n  cp target/wasm32-unknown-unknown/playground/ia_playground_wasm.wasm web/playground/`;
  }
}

init();
