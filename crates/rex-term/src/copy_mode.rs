//! Move and select on a terminal replica. Keyboard input and named copy actions use the same transitions.

pub mod history;

use olo_kit::Modifiers;
use olo_rex_vt::GhosttyTerminal;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisualKind {
    Char,
    Line,
    Block,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CopyMotion {
    Left,
    Right,
    Up,
    Down,
    WordForward,
    WordBackward,
    WordEnd,
    BigWordForward,
    BigWordBackward,
    BigWordEnd,
    LineStart,
    LineFirstNonBlank,
    LineEnd,
    ScreenTop,
    ScreenMiddle,
    ScreenBottom,
    HalfPageUp,
    HalfPageDown,
    PageUp,
    PageDown,
    ScrollUp,
    ScrollDown,
    HistoryTop,
    HistoryBottom,
    ParagraphBackward,
    ParagraphForward,
    MatchingBracket,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyCommand {
    Enter,
    Exit,
    Move { to: CopyMotion, count: Option<u32>, select: bool },
    Select(VisualKind),
    SwapEnds,
    Yank,
    CopyToLineEnd,
    Search { forward: bool },
    SearchAgain { opposite: bool },
    Find(CharFindKind),
    FindAgain { opposite: bool },
    Count(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharFindKind {
    Forward,
    Backward,
    TillForward,
    TillBackward,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyModeAction {
    Continue,
    Exit,
    Yank(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyMode {
    /// Cursor column in viewport (0-based).
    pub col: u16,
    /// Cursor row in viewport (0-based).
    pub row: u32,
    /// Selection anchor in absolute screen coordinates `(col, abs_row)` where
    /// `abs_row = scrollbar.offset + viewport_row`.
    pub anchor: Option<(u16, u64)>,
    pub visual: Option<VisualKind>,
    /// Numeric count prefix accumulator (`3j`, `10w`, etc.).
    pub count_buf: String,
    /// Character find waiting for its literal target.
    pub pending: Option<char>,
    /// Active search prompt (`/` forward or `?` backward).
    pub search_prompt: Option<(bool, String)>,
    pub last_search: Option<(bool, String)>,
    pub last_char_find: Option<(CharFindKind, char)>,
}

impl CopyMode {
    pub fn enter(term: &GhosttyTerminal, cursor_col: u16, cursor_row: u16) -> Self {
        let (cols, rows) = term.size();
        Self {
            col: cursor_col.min(cols.saturating_sub(1)),
            row: (cursor_row as u32).min(rows.saturating_sub(1) as u32),
            anchor: None,
            visual: None,
            count_buf: String::new(),
            pending: None,
            search_prompt: None,
            last_search: None,
            last_char_find: None,
        }
    }

    pub fn status_text(&self) -> String {
        if let Some((fwd, q)) = &self.search_prompt {
            return format!("{}{}", if *fwd { "/" } else { "?" }, q);
        }
        let mode = match self.visual {
            None => "COPY",
            Some(VisualKind::Char) => "COPY VISUAL",
            Some(VisualKind::Line) => "COPY LINE",
            Some(VisualKind::Block) => "COPY BLOCK",
        };
        if self.count_buf.is_empty() { format!("{mode}  Ln {}, Col {}", self.row + 1, self.col + 1) } else { format!("{mode}  {}  Ln {}, Col {}", self.count_buf, self.row + 1, self.col + 1) }
    }

    fn take_count(&mut self) -> usize {
        if self.count_buf.is_empty() {
            1
        } else {
            let n = self.count_buf.parse::<usize>().unwrap_or(1).clamp(1, 10_000);
            self.count_buf.clear();
            n
        }
    }

    fn abs_row(&self, term: &GhosttyTerminal) -> u64 {
        term.scrollbar().offset + self.row as u64
    }

    pub fn handle_key(&mut self, term: &mut GhosttyTerminal, key: &str, text: Option<&str>, ctrl: bool, shift: bool) -> CopyModeAction {
        self.handle_key_with_modifiers(term, key, text, Modifiers { control: ctrl, shift, ..Default::default() })
    }

    pub fn handle_key_with_modifiers(&mut self, term: &mut GhosttyTerminal, key: &str, text: Option<&str>, mods: Modifiers) -> CopyModeAction {
        if let Some((forward, mut query)) = self.search_prompt.take() {
            match key {
                "escape" => return CopyModeAction::Continue,
                "enter" => {
                    if !query.is_empty() {
                        self.jump_search(term, forward, &query);
                        self.last_search = Some((forward, query));
                        self.sync_selection(term);
                    }
                    return CopyModeAction::Continue;
                }
                "backspace" => {
                    query.pop();
                }
                _ if !mods.control && !mods.platform => query.push_str(text.unwrap_or("")),
                _ => {}
            }
            self.search_prompt = Some((forward, query));
            return CopyModeAction::Continue;
        }
        if let Some(op) = self.pending.take() {
            let count = self.take_count();
            if let Some(ch) = text.and_then(|s| s.chars().next()) {
                let kind = match op {
                    'f' => CharFindKind::Forward,
                    'F' => CharFindKind::Backward,
                    't' => CharFindKind::TillForward,
                    _ => CharFindKind::TillBackward,
                };
                self.last_char_find = Some((kind, ch));
                self.find_char_in_line(term, kind, ch, count, false);
                self.sync_selection(term);
            }
            return CopyModeAction::Continue;
        }
        let Some(command) = key_command(key, text.and_then(|s| s.chars().next()), mods) else { return CopyModeAction::Continue };
        self.apply(term, command)
    }

    /// The caller creates the mode on entry and releases it after Exit or Yank.
    pub fn apply(&mut self, term: &mut GhosttyTerminal, command: CopyCommand) -> CopyModeAction {
        let (cols, rows) = term.size();
        if cols == 0 || rows == 0 {
            return CopyModeAction::Exit;
        }
        self.col = self.col.min(cols - 1);
        self.row = self.row.min(u32::from(rows - 1));
        match command {
            CopyCommand::Enter => return CopyModeAction::Continue,
            CopyCommand::Exit => {
                let _ = term.clear_selection();
                return CopyModeAction::Exit;
            }
            CopyCommand::Count(0) if self.count_buf.is_empty() => self.col = 0,
            CopyCommand::Count(digit) => {
                if digit <= 9 && self.count_buf.len() < 4 {
                    self.count_buf.push(char::from(b'0' + digit));
                }
                return CopyModeAction::Continue;
            }
            CopyCommand::Move { to, count, select } => {
                if select && self.visual.is_none() {
                    self.toggle_visual(term, VisualKind::Char);
                }
                let buffered = self.take_count();
                let count = count.map_or(buffered, |n| n.max(1) as usize);
                self.motion(term, to, count, cols, rows);
            }
            CopyCommand::Select(kind) => self.toggle_visual(term, kind),
            CopyCommand::SwapEnds => {
                if let Some((col, row)) = self.anchor {
                    self.anchor = Some((self.col, self.abs_row(term)));
                    self.col = col.min(cols - 1);
                    self.go_to_row(term, row);
                }
            }
            CopyCommand::Yank | CopyCommand::CopyToLineEnd => {
                if command == CopyCommand::CopyToLineEnd {
                    let _ = term.set_viewport_selection((self.col, self.row), (self.line_end(term).max(self.col), self.row), false);
                } else if self.visual.is_none() {
                    let _ = term.select_line_at_viewport(self.col, self.row);
                } else {
                    self.sync_selection(term);
                }
                let text = term.selection_text().ok().flatten().unwrap_or_default();
                let _ = term.clear_selection();
                return CopyModeAction::Yank(text);
            }
            CopyCommand::Search { forward } => {
                self.search_prompt = Some((forward, String::new()));
                return CopyModeAction::Continue;
            }
            CopyCommand::SearchAgain { opposite } => {
                if let Some((forward, query)) = self.last_search.take() {
                    self.jump_search(term, forward != opposite, &query);
                    self.last_search = Some((forward, query));
                }
            }
            CopyCommand::Find(kind) => {
                self.pending = Some(match kind {
                    CharFindKind::Forward => 'f',
                    CharFindKind::Backward => 'F',
                    CharFindKind::TillForward => 't',
                    CharFindKind::TillBackward => 'T',
                });
                return CopyModeAction::Continue;
            }
            CopyCommand::FindAgain { opposite } => {
                let count = self.take_count();
                if let Some((kind, target)) = self.last_char_find {
                    let kind = if opposite { kind.reverse() } else { kind };
                    self.find_char_in_line(term, kind, target, count, true);
                }
            }
        }
        self.sync_selection(term);
        CopyModeAction::Continue
    }

    fn motion(&mut self, term: &mut GhosttyTerminal, to: CopyMotion, count: usize, cols: u16, rows: u16) {
        use CopyMotion::*;
        let n = count as isize;
        let bottom = u32::from(rows - 1);
        match to {
            Left | Right => {
                let cells = term.viewport_row_cells(self.row).0;
                let mut left = count;
                let mut col = self.col;
                while left != 0 {
                    let next = if to == Right { col.checked_add(1).filter(|&n| n < cols) } else { col.checked_sub(1) };
                    let Some(next) = next else { break };
                    col = next;
                    if cells.get(usize::from(col)) != Some(&'\0') {
                        self.col = col;
                        left -= 1;
                    }
                }
            }
            Up | Down => {
                let here = self.abs_row(term);
                let next = if to == Up { here.saturating_sub(count as u64) } else { here.saturating_add(count as u64) };
                self.go_to_row(term, next);
            }
            LineStart => self.col = 0,
            LineFirstNonBlank => self.col = term.viewport_row_cells(self.row).0.iter().position(|&ch| visible(ch)).unwrap_or(0) as u16,
            LineEnd => self.col = self.line_end(term),
            ScreenTop => self.row = 0,
            ScreenMiddle => self.row = u32::from(rows / 2),
            ScreenBottom => self.row = bottom,
            HalfPageUp | HalfPageDown | PageUp | PageDown | ScrollUp | ScrollDown => {
                let amount = match to {
                    HalfPageUp | HalfPageDown => (rows / 2).max(1) as isize,
                    PageUp | PageDown => rows as isize,
                    _ => 1,
                };
                let direction = if matches!(to, HalfPageUp | PageUp | ScrollUp) { -1 } else { 1 };
                let _ = term.scroll_delta(direction * amount * n);
            }
            HistoryTop => {
                let _ = term.scroll_to_top();
                self.row = 0;
                self.col = 0;
            }
            HistoryBottom => {
                let _ = term.scroll_to_bottom();
                self.row = bottom;
            }
            ParagraphBackward | ParagraphForward => self.paragraph_motion(term, to == ParagraphForward, count),
            MatchingBracket => self.match_bracket(term),
            WordForward | WordBackward | WordEnd | BigWordForward | BigWordBackward | BigWordEnd => {
                let big = matches!(to, BigWordForward | BigWordBackward | BigWordEnd);
                let forward = !matches!(to, WordBackward | BigWordBackward);
                let end = matches!(to, WordEnd | BigWordEnd);
                self.word_motion(term, forward, big, end, count);
            }
        }
    }

    fn line_end(&self, term: &GhosttyTerminal) -> u16 {
        term.viewport_row_cells(self.row).0.iter().rposition(|&c| visible(c)).unwrap_or(0) as u16
    }

    fn go_to_row(&mut self, term: &mut GhosttyTerminal, row: u64) {
        let sb = term.scrollbar();
        let row = row.min(sb.total.saturating_sub(1));
        let top = sb.offset.min(row).max((row + 1).saturating_sub(sb.len));
        if top != sb.offset {
            let _ = term.scroll_to_row(top as usize);
        }
        self.row = row.saturating_sub(top) as u32;
    }

    fn toggle_visual(&mut self, term: &GhosttyTerminal, kind: VisualKind) {
        if self.visual == Some(kind) {
            self.visual = None;
            self.anchor = None;
        } else {
            if self.anchor.is_none() {
                self.anchor = Some((self.col, self.abs_row(term)));
            }
            self.visual = Some(kind);
        }
    }

    fn sync_selection(&self, term: &mut GhosttyTerminal) {
        let Some(kind) = self.visual else {
            let _ = term.clear_selection();
            return;
        };
        let Some((ac, ar)) = self.anchor else {
            let _ = term.clear_selection();
            return;
        };
        let cols = term.size().0;
        let sb = term.scrollbar();
        let start = ar.min(sb.total.saturating_sub(1)) as u32;
        let end = (sb.offset + u64::from(self.row)) as u32;
        let selection = if kind == VisualKind::Line {
            term.set_screen_selection((0, start.min(end)), (cols.saturating_sub(1), end.max(start)), false)
        } else {
            term.set_screen_selection((ac.min(cols.saturating_sub(1)), start), (self.col, end), kind == VisualKind::Block)
        };
        if selection.is_err() {
            let _ = term.clear_selection();
        }
    }

    fn word_motion(&mut self, term: &GhosttyTerminal, forward: bool, big: bool, end: bool, count: usize) {
        let class = |ch: char| {
            if ch.is_whitespace() {
                0
            } else if big || ch.is_alphanumeric() || ch == '_' {
                1
            } else {
                2
            }
        };
        let cursor = (self.row, self.col);
        let mut rows = vec![(self.row, term.viewport_row_cells(self.row))];
        if forward {
            let height = u32::from(term.size().1);
            let mut row = self.row;
            while row + 1 < height && rows.last().is_some_and(|(_, (_, wraps))| *wraps) {
                row += 1;
                rows.push((row, term.viewport_row_cells(row)));
            }
        } else {
            for row in (0..self.row).rev() {
                let cells = term.viewport_row_cells(row);
                if !cells.1 {
                    break;
                }
                rows.push((row, cells));
            }
            rows.reverse();
        }

        let mut words = Vec::new();
        let mut previous = 0;
        let mut last = cursor;
        let mut last_text = cursor;
        for (row, (cells, _)) in rows {
            for (i, ch) in cells.into_iter().enumerate().filter(|&(_, ch)| ch != '\0') {
                let current = class(ch);
                let pos = (row, i as u16);
                if previous != current {
                    if end && previous != 0 {
                        words.push(last);
                    } else if !end && current != 0 {
                        words.push(pos);
                    }
                }
                if current != 0 {
                    last_text = pos;
                }
                previous = current;
                last = pos;
            }
        }
        if end && previous != 0 {
            words.push(last);
        }
        (self.row, self.col) = if forward {
            let first = words.partition_point(|&pos| pos <= cursor);
            words.get(first.saturating_add(count - 1)).copied().unwrap_or_else(|| cursor.max(last_text))
        } else {
            let before = words.partition_point(|&pos| pos < cursor);
            words.get(before.saturating_sub(count)).copied().unwrap_or((self.row, 0)).min(cursor)
        };
    }

    fn paragraph_motion(&mut self, term: &GhosttyTerminal, down: bool, mut count: usize) {
        let rows = u32::from(term.size().1);
        let mut blank = term.viewport_row_cells(self.row).0.iter().all(|&ch| !visible(ch));
        while let Some(row) = if down { self.row.checked_add(1).filter(|&row| row < rows) } else { self.row.checked_sub(1) } {
            self.row = row;
            let next_blank = term.viewport_row_cells(row).0.iter().all(|&ch| !visible(ch));
            if next_blank && !blank {
                count -= 1;
                if count == 0 {
                    break;
                }
            }
            blank = next_blank;
        }
        self.col = 0;
    }

    fn find_char_in_line(&mut self, term: &GhosttyTerminal, kind: CharFindKind, target: char, count: usize, repeat: bool) {
        let cells = term.viewport_row_cells(self.row).0;
        let forward = matches!(kind, CharFindKind::Forward | CharFindKind::TillForward);
        let till = matches!(kind, CharFindKind::TillForward | CharFindKind::TillBackward);
        let cur = usize::from(self.col);
        let mut next = cur;
        let mut left = count;
        let mut previous = cur;
        for step in 1..cells.len() {
            let idx = if forward { cur + step } else { cur.wrapping_sub(step) };
            let Some(&ch) = cells.get(idx) else { break };
            if ch == '\0' {
                continue;
            }
            if ch == target && !(till && repeat && previous == cur) {
                next = if till { previous } else { idx };
                left -= 1;
                if left == 0 {
                    break;
                }
            }
            previous = idx;
        }
        self.col = next as u16;
    }

    fn match_bracket(&mut self, term: &GhosttyTerminal) {
        let cells = term.viewport_row_cells(self.row).0;
        let Some((start, &opening)) = cells.iter().enumerate().skip(usize::from(self.col)).find(|&(_, &ch)| "()[]{}".contains(ch)) else { return };
        let (closing, forward) = match opening {
            '(' => (')', true),
            '[' => (']', true),
            '{' => ('}', true),
            ')' => ('(', false),
            ']' => ('[', false),
            _ => ('{', false),
        };
        let mut depth = 0;
        let mut row = self.row;
        let mut line = cells;
        loop {
            for step in 0..line.len() {
                let col = if forward { step } else { line.len() - 1 - step };
                if row == self.row && (if forward { col < start } else { col > start }) {
                    continue;
                }
                if line[col] == opening {
                    depth += 1;
                } else if line[col] == closing {
                    depth -= 1;
                    if depth == 0 {
                        self.col = col as u16;
                        self.row = row;
                        return;
                    }
                }
            }
            let next = if forward { row.checked_add(1).filter(|&r| r < u32::from(term.size().1)) } else { row.checked_sub(1) };
            let Some(next) = next else { return };
            row = next;
            line = term.viewport_row_cells(row).0;
        }
    }

    fn jump_search(&mut self, term: &GhosttyTerminal, forward: bool, query: &str) {
        if query.is_empty() {
            return;
        }
        let needle = query.to_ascii_lowercase();
        let (_, rows) = term.size();
        let mut text = String::new();
        let mut columns = Vec::new();
        for row in 0..u32::from(rows) {
            if !term.append_viewport_row(row, &mut text, &mut columns) {
                text.push('\n');
            }
        }
        text.make_ascii_lowercase();
        let cursor = (self.row, self.col);
        let mut wrapped = None;
        let mut found = None;
        for (offset, _) in text.match_indices(&needle) {
            let index = columns.partition_point(|&(start, _, _)| start <= offset);
            let Some(&(_, row, col)) = columns.get(index.saturating_sub(1)) else { continue };
            let pos = (row, col);
            if forward {
                if pos > cursor {
                    found = Some(pos);
                    break;
                }
                wrapped.get_or_insert(pos);
            } else if pos < cursor {
                found = Some(pos);
            } else {
                wrapped = Some(pos);
            }
        }
        if let Some((row, col)) = found.or(wrapped) {
            self.row = row;
            self.col = col;
        }
    }
}

fn visible(ch: char) -> bool {
    ch != '\0' && !ch.is_whitespace()
}

impl CharFindKind {
    fn reverse(self) -> Self {
        match self {
            Self::Forward => Self::Backward,
            Self::Backward => Self::Forward,
            Self::TillForward => Self::TillBackward,
            Self::TillBackward => Self::TillForward,
        }
    }
}

fn key_command(key: &str, ch: Option<char>, mods: Modifiers) -> Option<CopyCommand> {
    use CopyCommand::*;
    use CopyMotion::*;
    let motion = |to| Move { to, count: None, select: false };
    if key == "escape" || (mods.control && key == "c") || (!mods.control && key == "q") {
        return Some(Exit);
    }
    if mods.control {
        return Some(match key {
            "u" => motion(HalfPageUp),
            "d" => motion(HalfPageDown),
            "b" => motion(PageUp),
            "f" => motion(PageDown),
            "y" => motion(ScrollUp),
            "e" => motion(ScrollDown),
            "v" => Select(VisualKind::Block),
            _ => return None,
        });
    }
    let movement = match key {
        "left" if mods.platform => Some(LineStart),
        "right" if mods.platform => Some(LineEnd),
        "up" if mods.platform => Some(HistoryTop),
        "down" if mods.platform => Some(HistoryBottom),
        "left" if mods.alt => Some(WordBackward),
        "right" if mods.alt => Some(WordForward),
        "left" => Some(Left),
        "right" => Some(Right),
        "up" => Some(Up),
        "down" => Some(Down),
        "home" => Some(LineStart),
        "end" => Some(LineEnd),
        "pageup" => Some(PageUp),
        "pagedown" => Some(PageDown),
        "enter" => return Some(Yank),
        _ => None,
    };
    if let Some(to) = movement {
        return Some(Move { to, count: None, select: mods.shift });
    }
    Some(match ch? {
        digit @ '0'..='9' => Count(digit as u8 - b'0'),
        'h' => motion(Left),
        'l' => motion(Right),
        'k' => motion(Up),
        'j' => motion(Down),
        'w' => motion(WordForward),
        'b' => motion(WordBackward),
        'e' => motion(WordEnd),
        'W' => motion(BigWordForward),
        'B' => motion(BigWordBackward),
        'E' => motion(BigWordEnd),
        '^' => motion(LineFirstNonBlank),
        '$' => motion(LineEnd),
        'H' => motion(ScreenTop),
        'M' => motion(ScreenMiddle),
        'L' => motion(ScreenBottom),
        'g' => motion(HistoryTop),
        'G' => motion(HistoryBottom),
        '{' => motion(ParagraphBackward),
        '}' => motion(ParagraphForward),
        '%' => motion(MatchingBracket),
        'v' => Select(VisualKind::Char),
        'V' => Select(VisualKind::Line),
        'o' => SwapEnds,
        'y' => Yank,
        'D' => CopyToLineEnd,
        '/' => Search { forward: true },
        '?' => Search { forward: false },
        'n' => SearchAgain { opposite: false },
        'N' => SearchAgain { opposite: true },
        'f' => Find(CharFindKind::Forward),
        'F' => Find(CharFindKind::Backward),
        't' => Find(CharFindKind::TillForward),
        'T' => Find(CharFindKind::TillBackward),
        ';' => FindAgain { opposite: false },
        ',' => FindAgain { opposite: true },
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
