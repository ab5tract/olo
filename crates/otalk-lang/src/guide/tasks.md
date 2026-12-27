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
        Panel {
            Editor(draft, name: "Draft", id: "draft", change: text => draft = text)
            ActionBar {
                Text(status)
                Button("Save", kind: .main, press: () => { start save(draft) })
            }
        }
    }
}
```

## Desktop tasks

Start desktop tasks in response to a user action. The host runs them on
a worker. A check or isolated preview receives `{}` and opens no window.
The desktop examples use native views to keep file operations, process
actions and capture controls in the trusted host. See `otalk guide layout`
for the events these views send to the script.
Decode replies with `from_text` and handle cancellation and errors before
changing the current selection.

| Operation | Reply and lifetime |
| --- | --- |
| `browse_folder("")` | The user picks a folder. The reply contains the folder name, cursor, parent and items. Pass a folder token to browse within the choice. An empty reply means Cancel. |
| `folder_usage("")` | Pick a folder to measure. The reply includes byte counts, file and folder counts and a partial flag. Pass a subfolder token to measure it. |
| `file_action(item, "preview")` | Read up to 16 KiB of a text file in the current browser listing. Check `partial` before describing the text as complete. |
| `file_action(item, "copy")` | Ask for a destination before copying a file of up to 64 MiB. |
| `activity_snapshot()` | The first sample asks for permission in this window. Each reply contains CPU and memory readings and rows for the user's processes. Stop scheduling requests when the user stops sampling. |
| `capture_screen(window, border, pointer, delay)` | Ask for a PNG destination before capturing the screen or active window. The delay is in seconds, from 0 to 30. A successful reply gives the file name, dimensions and a preview token. |

Keep handles in window state. A fresh listing replaces its row tokens.
The root's parent is empty. A new window or revision must ask for its
own access. Never store tokens in records or settings. The screenshot
itself stays outside the interpreter.
