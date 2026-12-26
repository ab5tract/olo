# Tasks and files

An action starts a task with `start`. Only a task can wait. The host owns
file handles and cancellation. Handle an absent result before changing
the draft. A cancelled save dialog returns `none`. The `save_text` task returns an
error message on failure.

```otalk
app Draft {
    state draft = ""
    state status = ""
    task save(text: Text) {
        if let file = choose_place("draft.txt") {
            if let error = save_text(text, to: file) { status = error }
            else { status = "Saved" }
        } else { status = "Save cancelled" }
    }
    view {
        Field(draft, name: "Draft", change: text => draft = text)
        Button("Save", press: () => { start save(draft) })
        Text(status)
    }
}
```
