# Controls and events

Give a control a stable `id` to preserve its identity across view changes.
Use `name` for checks and accessibility. The name can change with the locale.
An `on` handler receives one message. Keep long work in a task.

```otalk
app Notes {
    needs clipboard because "Copy the current note"
    state draft = ""
    action clear() { draft = "" }
    view {
        Column(gap: 8) {
            Field(draft, id: "draft", name: "Note", change: text => draft = text)
            Button("Copy", press: () => copy(draft), disabled: draft.is_empty)
            Button("Clear", press: clear, disabled: draft.is_empty)
        }
    }
}
```

Both `copy(text)` and `clipboard.put(clip)` require permission to write plain
text to the clipboard. The host asks for a separate grant for notifications.
In a check, `clipboard.fill` and `clipboard.now` use the check's own clipboard.

## Controls and handlers

