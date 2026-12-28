//! Pick a starting size before the first frame. The desktop restores
//! saved windows separately. A resize or live edit never runs this policy.

use olo_kit::metrics as m;
use otalk_lang::{
    Program,
    ast::Sort,
    bindings::Control,
    emit::{Code, Op},
};

/// Choose a resizable window for the controls in the compiled view.
/// Read only view instructions. Running a second copy of the app here
/// would also run its startup actions and ask its providers for data.
pub fn opening_size(program: &Program) -> (f32, f32) {
    let about = &program.about;
    let mut size = (about.width as f32, about.height as f32);
    if about.width_given && about.height_given {
        return size;
    }
    let mut plan = Plan::default();
    let mut seen = vec![false; program.funcs.len()];
    let mut pending: Vec<_> = program.view.into_iter().collect();
    while let Some(index) = pending.pop() {
        let index = index as usize;
        if std::mem::replace(&mut seen[index], true) {
            continue;
        }
        for op in &program.funcs[index].ops {
            match *op {
                Op::Call(f) if program.funcs[f as usize].sort == Some(Sort::View) => pending.push(f),
                Op::Element(slot) => {
                    let usage = &program.tables.elements[slot as usize];
                    if let Some(control) = Control::from_index(usage.element) {
                        plan.add(control);
                    }
                }
                _ => {}
            }
        }
    }
    if let Some((width, height)) = plan.preferred() {
        if !about.width_given {
            size.0 = width.max(about.min_width as f32);
        }
        if !about.height_given {
            size.1 = height.max(about.min_height as f32);
        }
    } else if plan.matrix
        && !about.height_given
        && let Some(height) = matrix_height(program, size.0)
    {
        size.1 = size.1.min(height).max(about.min_height as f32);
    }
    size
}

#[derive(Default)]
struct Plan {
    wide: bool,
    matrix: bool,
    lists: usize,
    captions: usize,
    actions: usize,
    sliders: usize,
    other: usize,
}

impl Plan {
    fn add(&mut self, control: Control) {
        use Control::*;
        match control {
            Workspace | Split | Editor | Table | DataTable | Playfield => self.wide = true,
            ToggleMatrix => {
                self.matrix = true;
                self.other += 1;
            }
            ItemList | Rows => self.lists += 1,
            Text => self.captions += 1,
            Button => self.actions += 1,
            Slider => self.sliders += 1,
            Panel | Title | Commands | ActionBar | ListItem | EmptyState | DayTrack | Icon => {}
            _ => self.other += 1,
        }
    }

    // Reserve room for both panes before the renderer picks which one
    // would have to fold. Short lists and single readings can start small.
    fn preferred(&self) -> Option<(f32, f32)> {
        if self.wide {
            Some((840., 560.))
        } else if (1..=3).contains(&self.sliders) {
            Some((480., 348.))
        } else if self.other == 0 && self.lists == 0 && self.captions == 1 && self.actions == 1 {
            Some((320., 240.))
        } else if self.other == 0 && self.lists == 1 && self.actions == 0 {
            Some((400., 280.))
        } else {
            None
        }
    }
}

// A matrix caps each row at the width of one cell. Allocate one column
// for row headings and one line for the toolbar. Leave other layouts,
// repeated views and computed headings at the normal opening size.
fn matrix_height(program: &Program, width: f32) -> Option<f32> {
    use Control::*;
    let mut panel = false;
    let mut toolbar = false;
    let mut matrix = None;
    let mut seen = vec![false; program.funcs.len()];
    let mut pending = vec![(program.view?, None)];
    while let Some((index, parent)) = pending.pop() {
        if std::mem::replace(&mut seen[index as usize], true) {
            return None;
        }
        let code = &program.funcs[index as usize];
        let mut stack = Vec::new();
        for (at, op) in code.ops.iter().enumerate() {
            let owner = stack.last().copied().or(parent);
            match *op {
                Op::Call(f) if program.funcs[f as usize].sort == Some(Sort::View) => pending.push((f, owner)),
                Op::NextInt(..) | Op::NextItem(..) | Op::NextEntry(..) => return None,
                Op::Close => {
                    stack.pop()?;
                }
                Op::Element(slot) => {
                    let usage = &program.tables.elements[slot as usize];
                    let control = Control::from_index(usage.element)?;
                    let args = &control.element().args;
                    if usage.args.iter().any(|&i| {
                        let key = args[i as usize].name.as_ref();
                        key.ends_with("height") || key.ends_with("width") || key.starts_with("pad") || key.starts_with("margin") || matches!(key, "grow" | "shrink" | "away")
                    }) {
                        return None;
                    }
                    match (owner, control) {
                        (None, Panel) if !panel => panel = true,
                        (Some(Panel), Toolbar) if !toolbar => toolbar = true,
                        (Some(Panel), ToggleMatrix) if matrix.is_none() && usage.args.starts_with(&[0, 1]) => matrix = Some(matrix_axes(code, at)?),
                        (Some(Toolbar), Button | Choices | CommandMenu) | (Some(CommandMenu), Button) => {}
                        _ => return None,
                    }
                    stack.push(control);
                }
                _ => {}
            }
        }
    }
    let (rows, columns) = matrix?;
    let available = width - 2. * m::WINDOW_INSET;
    if !toolbar || columns * (m::SMALL_BUTTON_HEIGHT + m::TIGHT) > available * 2. / 3. - m::STACK {
        return None;
    }
    let pitch = (available / (columns + 1.)).min(3. * m::CONTROL_HEIGHT + m::TIGHT);
    Some(m::MENU_BAR_HEIGHT + 2. * m::WINDOW_INSET + m::TOOLBAR_HEIGHT + m::LABEL_ROW + (rows * pitch).ceil())
}

// The emitter writes the arguments in source order before Element.
// Limit the scan to this call so a preceding local list cannot supply an axis.
fn matrix_axes(code: &Code, at: usize) -> Option<(f32, f32)> {
    let span = code.spans[at];
    let first = code.spans[..at].iter().rposition(|s| s.start < span.start || s.end > span.end).map_or(0, |i| i + 1);
    let mut ops = code.ops[first..at].iter();
    let mut headings = || {
        let mut count = 0;
        loop {
            match *ops.next()? {
                Op::Const(_) => count += 1,
                Op::List(n) if n > 0 && n == count => return Some(n as f32),
                _ => return None,
            }
        }
    };
    Some((headings()?, headings()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn initial(source: &str) -> (f32, f32) {
        let program = otalk_lang::compile(otalk_lang::Inputs { app: source, ..Default::default() }).unwrap_or_else(|e| panic!("{}", e.show()));
        opening_size(&program)
    }

    #[test]
    fn only_the_main_view_and_reachable_view_helpers_set_the_opening_size() {
        let source = r#"app Harbour {
            view { Panel { summary() } }
        }
        view summary() { Text("3", style: .figure); ActionBar { Button("Load") } }
        view details() { DataTable(["Name"], [["Beacon"]]) }"#;
        assert_eq!(initial(source), (320., 240.));
        assert_eq!(initial(&source.replace("Panel { summary() }", "Panel { details() }")), (840., 560.));
        assert_eq!(initial(&source.replace("Harbour", "Workshop")), initial(source));
        let minimum = source.replace("app Harbour {", "app Harbour {\n    min_width 460\n    min_height 400");
        assert_eq!(initial(&minimum), (460., 400.));
    }

    #[test]
    fn leave_each_explicit_dimension_alone_even_at_the_old_default() {
        let content = r#"app Jobs { view { Workspace { Pane(.list) { ItemList {} } } } }"#;
        let with = |hint: &str| initial(&content.replace("view", &format!("{hint}\nview")));
        assert_eq!(with(""), (840., 560.));
        assert_eq!(with("width 480"), (480., 560.));
        assert_eq!(with("height 480"), (840., 480.));
        assert_eq!(with("width 660\nheight 648"), (660., 648.));
        assert_eq!(initial("app Weather { view { Panel { ItemList {} } } }"), (400., 280.));
        assert_eq!(initial(r#"app Lamp { view { Panel { Slider(0.5, name: "Light") } } }"#), (480., 348.));
        assert_eq!(initial("app NoteBook { view { Panel { Form {} } } }"), (480., 480.));
    }

    #[test]
    fn only_a_single_automatic_matrix_and_toolbar_set_the_height() {
        let source = r#"app Schedule {
            state staff = ["Ian","Ava","Jo"]
            view { Panel { Toolbar { Button("Edit") }; grid() } }
        }
        view grid() {
            let days = ["Mon","Tue","Wed"]
            ToggleMatrix(["Ian","Ava","Jo"],["Monday","Tuesday","Wednesday"],filled(3, with: filled(3, with: false)),name:"Duty",short_columns:days)
        }"#;
        let (width, height) = initial(source);
        assert_eq!(width, 480.);
        assert!(height < 480.);
        assert_eq!(initial(&source.replace("state staff", "height 480\nstate staff")), (480., 480.));
        assert_eq!(initial(&source.replace("state staff", "min_height 440\nstate staff")), (480., 440.));
        for custom in [
            source.replace("ToggleMatrix([\"Ian\",\"Ava\",\"Jo\"]", "ToggleMatrix(staff"),
            source.replace("short_columns:days", "short_columns:days, height:350"),
            source.replace("; grid()", "; grid(); grid()"),
            source.replace("; grid()", "; Button(\"Save\"); grid()"),
            source.replace("; grid()", "; grid(); Text(\"Changes\")"),
        ] {
            assert_eq!(initial(&custom), (480., 480.), "{custom}");
        }
    }
}
