# Controls and events

Start with `otalk guide layout` for forms, lists and action groups.
The reference below includes each lower-level control and its options.

Give a control a stable `id` to preserve its identity across view changes.
Use `name` for checks and accessibility. The name can change with the locale.
An `on` handler receives one message. Keep long work in a task.

```otalk
app Notes {
    needs clipboard because "Copy the current note"
    state draft = ""
    action clear() { draft = "" }
    view {
        Panel {
            Form {
                Labeled("Note") { Field(draft, id: "draft", change: text => draft = text) }
            }
            ActionBar {
                Button("Clear", press: clear, disabled: draft.is_empty)
                Button("Copy", kind: .main, press: () => copy(draft), disabled: draft.is_empty)
            }
        }
    }
}
```

Both `copy(text)` and `clipboard.put(clip)` require permission to write plain
text to the clipboard. The host asks for a separate grant for notifications.
In a check, `clipboard.fill` and `clipboard.now` use the check's own clipboard.

## Context menus and dragging

Pair `context` with `choose`. The first menu item has index 0.
Use `drag` and `drop` to send a short text value between controls in one
window. The kit keeps the text inside that window and treats it as data.
It never opens a file or writes to the clipboard during a drag.
The separate `on drop(files)` event handles files.

```otalk
app Board {
    state lane = "Inbox"
    view {
        Panel {
            Text("Check the tide", drag: "note-1", context: ["Inbox", "Done"],
                choose: i => lane = if i == 0 { "Inbox" } else { "Done" })
            Text("Done", drop: id => { if id == "note-1" { lane = "Done" } })
            Text("Filed in {lane}")
        }
    }
}
```

## Controls and handlers
