# Automatic layout

Start with the task. A single utility needs a `Panel`. When the user
chooses a record, edits a document or opens a tool beside it, use a
`Workspace`. Name the job of each pane. The host lays out the controls
and keeps their identities when they move.

Leave out `width` and `height` to let Olo choose the opening size. A
workspace starts wide enough to put the panes beside each other. A
single reading and its action fit in a small window. A saved window
keeps its size through a live change. If you give only one dimension,
Olo still chooses the other one.

## Choose a record and edit it

```otalk
app Visits {
    state stops = ["North pier", "Shipyard", "Market"]
    state chosen = 0
    state editing = true
    view {
        Workspace {
            Toolbar(scope: .list) { Text("Today's stops", style: .heading) }
            Pane(.list) {
                ItemList {
                    for i, stop in stops {
                        ListItem(id: "stop-{i}", selected: i == chosen,
                            press: () => { chosen = i; editing = true }) {
                            Text(stop)
                        }
                    }
                }
            }
            Pane(.detail, active: editing) {
                Form {
                    Labeled("Destination") {
                        Field(stops[chosen], id: "name-{chosen}",
                            change: text => stops[chosen] = text)
                        if stops[chosen].trim().is_empty {
                            Problem("Enter the name of the stop.")
                        } else {
                            Help("This name appears on the route sheet.")
                        }
                    }
                }
                ActionBar {
                    Button("Back to Stops", kind: .back, press: () => editing = false)
                }
            }
        }
    }
}
```

A list and its detail share the width of a wide window. They stack
when the window narrows. In a short, narrow tile only the active detail
shows. The list toolbar follows the list. The Back button appears when
the list gives up its place. Keep the return action in the app so it
can decide whether to preserve a draft or ask before discarding it.

For a document and Find results, pair `Pane(.document)` with
`Pane(.inspector)`. Use `TabBar(scope: .document)` for the open files.
For a chooser like Billing’s projects, pair a `.navigator` with a
`.detail`. On a narrow screen a `.navigate` button can toggle the
navigator’s `active` state. The navigator stays visible on wide screens.
Declare the panes together as direct children of the workspace. Controls
in a hidden pane keep their IDs and cannot be invoked while hidden.

## Edit a record

A form shares one label column. When the columns no longer fit, labels
move above the controls together. A direct field takes its accessible
name from its label unless you supply a separate name. The buttons
beside a field travel with that field.

```otalk
app Delivery {
    state place = "Ferry building"
    state day = "Friday"
    state hour = "09:00"
    state saved = ""
    view {
        Panel {
            Section("Next delivery") {
                Form {
                    Labeled("Destination") {
                        Field(place, id: "place", change: text => place = text)
                    }
                    FieldRow {
                        Labeled("Day") {
                            Field(day, id: "day", change: text => day = text)
                        }
                        Labeled("Time") {
                            Field(hour, id: "hour", change: text => hour = text)
                        }
                    }
                }
            }
            ActionBar {
                Text(saved, name: "Status", style: .caption)
                Button("Save", kind: .main, disabled: place.trim() == "",
                    press: () => saved = "{day} at {hour}")
            }
        }
    }
}
```

Use `Toolbar` for navigation and commands above the content. `TabBar`
reserves room for actions like Close and shares the rest among buttons
that specify `selected`. `ActionBar` puts actions at the end. Use one
`.main` button for the usual action. Put `Space()` between groups if
you need a separate action on the left. Buttons can wrap to another row.

## Browse a table

```otalk
app Cargo {
    state query = ""
    state rows = [["North pier", "12"], ["Market", "2"], ["Shipyard", "7"]]
    view {
        Panel {
            Field(query, name: "Search", search: true, change: t => query = t)
            DataTable(["Stop", "Crates"], rows, id: "cargo", name: "Shipments",
                query: query, empty: "No matching shipments")
        }
    }
}
```

Click a heading to sort. Click again to reverse the order. Ties keep
source order. An all-numeric column sorts by number. Use `unsortable`
for indexes with no useful order. The query matches text in any column.
A `select` callback receives the original record index. If the source can
be reordered or replaced, supply a list of unique `keys` so selection
follows the record. `screen.text("cargo")` reports the matching count.

Keep the status in words. For a delayed train, `ListItem(state: .warning)`
shows a mark in place of a project swatch. Use `state: .normal` for a
pending item that can become `.complete`. The row keeps room for the
checkmark as the list changes. For a `DataTable` with Time,
To and Status, supply `state_column: 2` and one state per source row.
If the first train is on time and the second delayed, use
`states: [.normal, .warning]`. You can also use `.error` and `.complete`.
Marks follow records through sorting and filtering. Set `primary_column: 0`
to emphasize Time. Column numbers start at zero.

Give the table a stable `id` to keep its sort and selection during a
live change. An explicit `selected` value in the new view takes priority.
The window keeps positions for up to 64 visible tables with IDs of at
most 256 UTF-8 bytes each.

For translated captions, put `cargo.headings.0` and `cargo.headings.1`
in the English catalog and the same keys in each translation. Each
English entry must match the literal heading. Use `cargo.empty` for
the message shown when no rows match. Table cells keep the record text.

Use `DataTable` for records already in memory. For a very large grid
or custom cells use `Table` and its visible cell callbacks. Use
`ItemList` for a small list of native controls. Use `Rows` for many
rows with the same height.

## Choose a control by its job

| What the user needs | What to declare |
| --- | --- |
| One of several alternatives | `Choices` switches from segments to a menu when needed. Use a separate `Switch` or `Check` for each independent setting. |
| Commands that go together | Put the buttons in a `CommandMenu` in the toolbar. Give a long action an optional `short` caption. |
| A tab for each document | Give the buttons in `TabBar` stable IDs and a `selected` state. They fold into a selector when titles no longer fit. |
| A label, a value and a correction | Put the input, a related button and its `Help` or `Problem` inside one `Labeled` group. Use `Property` for a read-only value in the same form. |
| A consequence to review | Show `Confirmation` while the decision is pending. Supply both handlers. Cancel is the default. |
| Work that can take time | Run a task. Bind `Progress` to the number done and the total, with a callback to cancel the task. |
| A few figures at a glance | Put `Metric` readings in a `Dashboard`. The available width determines the number of columns. |

## Browse and edit

This example gives the editor more room when the two panes fit side by
side. They stack when the window narrows. A list keeps each row's first
label aligned and its amounts at the right edge.

```otalk
app Dispatch {
    state notes = ""
    view {
        Panel {
            Split(balance: .trailing) {
                ItemList(density: .compact, name: "Deliveries") {
                    ListItem(lead: true) {
                        Text("Mon")
                        Text("Pier 3")
                        Text("24", digits: true)
                    }
                    ListItem(lead: true) {
                        Text("Wed")
                        Text("Market")
                        Text("5", digits: true)
                    }
                }
                Editor(notes, name: "Driver notes", id: "notes", change: t => notes = t)
            }
        }
    }
}
```

Use `EmptyState(subject: .mail)` with a title and a next step for an
empty inbox. For large data sets use `Rows` or `Table` so the
host requests only visible rows or cells. Keep a heading or actions
outside the scrolling list.

## Icons and project colors

Use an Olo icon name such as `otalk-invoice` in the manifest and
`icon "otalk-invoice"` in the app. Always keep the written labels.
When space allows, Olo shows a drawing from the current icon set.
An `EmptyState` without a subject uses the app icon.

* Use `Toolbar(subject: .time)` or a standalone title such as
  `Text("Today", style: .title, subject: .event)`.
* In a mixed `ItemList`, give each `ListItem` its `subject`. For example,
  `.event` uses `calendar` and `.file` uses `document`. Olo skips repeated
  icons when every row has the same drawing.
* Give `Choices` one subject per option, as in `subjects: [.notes, .mail]`
  for Note and Mail. The drawing follows the selected segment.

Rename Harbor in the Project field. The row and its time span keep
their color because both use a stable project key for `identity`.
The row’s `id` identifies that control alone. Show project names too,
since two projects can share a color.

```otalk
app Tuesday {
    icon "otalk-hours"
    state project = "Harbor"
    view {
        let key = "project-17"
        Panel {
            Toolbar(subject: .time) { Text("Tuesday", style: .heading) }
            DayTrack([DaySpan(540, 541, identity: key),
                      DaySpan(541, 600, free: true)], name: "Tuesday")
            ItemList {
                ListItem(id: "visit", identity: key) {
                    Text(project)
                    Text("09:00 to 09:01")
                }
                ListItem { Text("Free"); Text("09:01 to 10:00") }
            }
            Form {
                Labeled("Project") {
                    Field(project, change: t => project = t)
                }
            }
        }
    }
}
```

Give `DayTrack` up to 256 spans in local minutes from midnight, with
`0 <= start < end <= 1440`. Split overnight work at midnight. Use
`free: true` for openings. Bookings cover openings where they overlap.
Even a one-minute booking gets a mark. Keep exact times in the rows
since short intervals can look alike and a narrow row may omit the track.

## Readings and controls that belong together

Use `Progress` for a count of completed work. For a custom status,
put a bar and one line of text in the same toolbar. The label and status
sit above the ends of one track. A long status gets a line of its own.

```otalk
app Copies {
    state completed = 2
    view {
        Panel {
            Toolbar {
                Bar(share: completed / 5.0, name: "Illustrations")
                Text("{completed} of 5 copied", name: "Status")
            }
            Button("Copy next", disabled: completed == 5, press: () => completed += 1)
        }
    }
}
```

Use `Property("Miles", "6.214 mi", result: true)` for the answer beside
a form label. The renderer enlarges the answer when it fits. For an app
that shows one number and one action, put a `Text` with `style: .figure`
above an `ActionBar` with a single button in a `Panel`. Leave the bar’s
position unset to center them together.

For six files, `Bar(share: done / 6.0, steps: 6)` fills one segment per
file. Use 2 to 64 steps. The bar becomes continuous if they won’t fit.
For a sound level use `Bar(share: peak, audio: true)` without `steps`.
Both take a share from 0 to 1.

Each `Trend` in a `Dashboard` shows the latest percentage over its history.
Send samples in time order. A negative number leaves a gap. A
`Breakdown` pairs each label with an amount in bytes. Supply the folder's
`total` when only some of its entries appear. The bars share a scale.

Put a single editable `Field` inside a `Readout` for a calculation.
Supply the previous expression and any error as `previous` and
`problem`. A `Keypad` preserves button order and the requested column
count as the window changes size. For DeskCalc the five columns hold
four rows of basic keys or eight rows of scientific keys. Use a
top-level `Commands` group with buttons and separators to offer choices
in the context menu and Command Palette.

For a settings window put a `Preview` and a `Form` in a `Split`. The
form scrolls independently when space is short. Put a unit, such as
“seconds”, directly after a field inside `Labeled` for a short value.
`Preview` accepts the token returned by `capture_screen`.

## Built-in desktop views

Four installed examples have a matching Rust component. Change these
examples with layers. Copying a component into another app or renaming
a package cannot grant access. Safe, private and preview windows show
an explanation in place of a native view.

| Example | What its layer can describe |
| --- | --- |
| Tracker | One `FolderView` with a mode and Navigator visibility. It reports the view changes. |
| DiskUsage | `VolumePicker` and `UsageMap` share one scan. Show one at a time. Send navigation requests and react to scan states. |
| Activity | `ActivityBrowser` takes a list of sections and the current section. Its callback receives a section name. |
| Screenshot | Keep one `CapturePreview`, `CaptureDestination` and `CaptureActions` together. The preview accepts capture options and reports status. |

Give each view its own place in a noninteractive container. Leave the
file menus and consent dialogs with their native owners. For a standalone
app, see `otalk guide tasks` for supported requests. For a game, use
`otalk guide games` for sprites, camera movement, keyboard input and
the game loop.

## Choose a look

| Choice | What changes |
| --- | --- |
| `density: .compact`, `.regular`, `.relaxed` | Use tighter spacing for a ledger, more space for reading. Nested groups inherit density unless they choose their own. |
| `labels: .auto`, `.above`, `.beside` | Choose how a Form places labels. Long labels and tight spaces can still force a stack. |
| `balance: .even`, `.leading`, `.trailing` | Share space in a Split or favor the first or last pane. |
| `position: .start`, `.end`, `.spread` | Place the actions together or spread them across an ActionBar. |
| `style: .body`, `.heading`, `.caption`, `.title`, `.figure` | Choose the role of Text. Use `digits: true` for numeric columns and `emphasis: true` for emphasis. |

Use `window.narrow`, `window.short`, `window.shallow`, `window.compact`,
`window.roomy` or `window.wide` when behavior changes with space.
For example, Hours shows Back to Log in a compact editor. Ordinary
alignment and spacing need no size checks. Use `away` to hide a control
without losing its local state.

Run `otalk guide views` for all controls and options. The client’s
`complete` operation lists argument types and allowed choices. Use
`Row` and `Column` for custom groups the named controls cannot express.
In app checks, call `resize` with a small and a large size and verify
that a typed draft survives both. A simulated check reads the control
tree. The actual native preview shows how those controls fit.
