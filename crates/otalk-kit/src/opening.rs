//! Pick a starting size before the first frame. The desktop restores
//! saved windows separately. A resize or live edit never runs this policy.

use otalk_lang::{Program, ast::Sort, bindings::Control, emit::Op};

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
    }
    size
}

#[derive(Default)]
struct Plan {
    wide: bool,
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
}
