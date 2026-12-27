# Build or change a game

Use **New App…** at the bottom of Deskbar’s O menu to start a game.
If you received a New App request, edit the starter in its `source`
directory. Keep its manifest ID, publisher and version. Run the
`preview-app` and `submit-app` commands in the request. The person
reviews the playable preview and decides whether to create the app.

To change a running game, right-click its title tab or its app in
Deskbar. Choose **Change Game → Ask for a Change…**. Olo shows
**Change Game** when the current view has a visible `Playfield`.
If the title screen has none, use **Change App → Ask for a Change…**.
An agent answering that request should read the installed game and
return a checked draft. See “Reply to a player” below.

## Start with one interaction

This game moves a boat one space per press. Collect the ring and sail
back. The ring stays gone until you reset. The game needs no timer or file
access. For a standalone example, set `otalk` to the installed
executable, `work` to a private working directory and `profile` to a
fresh absolute profile path. Create a starter in a new directory.

```sh
"$otalk" create Tidepool local "$work/Tidepool"
```

Replace `app.otalk` with the following source.

```otalk
app Tidepool {
    title "Tidepool"
    state lane = 0
    state collected = false

    action sail(by: Int) for line boat.ring {
        lane = max(0, min(4, lane + by))
        if lane == 3 { collected = true }
    }

    on key(k) for line boat.ring {
        if k.again || k.ctrl || k.alt || k.super { return }
        if k.name == "Left" { sail(-1) }
        if k.name == "Right" { sail(1) }
    }

    view for line boat.ring {
        Panel {
            Toolbar {
                Text("Fetch the ring", id: "goal", style: .heading)
                Text(if collected { "1/1" } else { "0/1" }, name: "Score", id: "score")
            }
            Playfield(world_width: 320, world_height: 180, id: "bay", name: "Bay") {
                if !collected {
                    Sprite(image: "ring", x: 195, y: 104, w: 26, h: 26,
                        id: "prize", name: "Ring")
                }
                Sprite(image: "boat", x: 24 + lane * 56, y: 104, w: 32, h: 24,
                    pixels: ["...0....", "...01...", "...011..", "...0....",
                             "02222220", ".000000."],
                    palette: [#18314f, #ffef99, #fb563b],
                    id: "boat", name: "Boat", value: "{lane}")
            }
            ActionBar {
                Button("Reset", id: "reset", press: () => {
                    lane = 0
                    collected = false
                })
                Space()
                Button("Left", id: "left", press: () => sail(-1))
                Button("Right", id: "right", press: () => sail(1))
            }
        }
    }
}
```

Replace `spec.md` and `checks.otalk` too. The same rule ID connects
the explanation, the action and the check.

```markdown
# Tidepool
Sail five spaces across the bay.

## How it plays
- Move with Left or Right. Collect the ring once per trip. Reset returns the boat and ring to the start. {boat.ring}
```

```otalk
check boat.ring "Collect the ring once, then reset" {
    click("Left")
    expect screen.text("boat") == "0"
    press("Right", times: 3)
    expect screen.text("Score") == "1/1"
    expect !screen.has("prize")
    click("Left")
    click("Right")
    expect !screen.has("prize")
    resize(330, 207)
    click("Reset")
    expect screen.has("prize")
    expect screen.text("Score") == "0/1"
}
```

Replace the old captions in `catalogs/en.json`. Use the same keys in
translations. Keep the labels on moving objects independent of position.

```json
{"goal.content":"Fetch the ring","score.name":"Score","bay.name":"Bay","prize.name":"Ring","boat.name":"Boat","reset.label":"Reset","left.label":"Left","right.label":"Right"}
```

Check the package. In a disposable profile, install it and use the ID in
`manifest.json` for `$app`. For a New App request, stay in its staging
profile and use the request’s commands instead.

```sh
"$otalk" --profile "$profile" check-source "$work/Tidepool"
"$otalk" --profile "$profile" install "$work/Tidepool"
"$otalk" --profile "$profile" open "$app"
```

## Draw sprites in world coordinates

`Playfield` fits the visible part of the world into its available
space, preserving its proportions. The origin is at the top left.
Positive `x` goes right and positive `y` goes down. `camera` is the
world coordinate at the left edge. Leave it at zero for a fixed board.
With `world_width: 640` and `camera: 200`, the field shows x from 200
to 840. Give each sprite its world position. The renderer subtracts
the camera once. Keep collisions in world coordinates too.

Give each world dimension a value from 1 to 65,536. Keep the camera
and sprite coordinates between −1,000,000 and 1,000,000. Each sprite
dimension can range from 1/1024 to 65,536 world units.

Put `Sprite` directly inside `Playfield`, in paint order. Later sprites
cover earlier ones. `x` and `y` locate the top left of the sprite.
`w` and `h` are its positive width and height in world units. A sprite
is drawn as an image. Give it a stable `id`, a spoken `name` and,
when useful, a `value` such as the player’s position. Use `hidden: true`
for scenery that should be drawn but omitted from checks and the
accessibility tree. `away: true` also removes it from the picture.
For a long course, create only the sprites near the visible interval.
Even a sprite outside the camera or marked `away` uses the view’s
sprite budget. The renderer paints a landscape first. For a different
background, draw it as the first sprite. This one stays in place as
`start` moves the camera.

```otalk-fragment
Playfield(world_width: 320, world_height: 180, camera: start, name: "Harbor") {
    Sprite(image: "water", x: start, y: 0, w: 320, h: 180,
        pixels: ["0", "1", "2"], palette: [#93d9ef, #3583a7, #245479],
        hidden: true)
}
```

* The built-in images are `sam`, `toaster`, `ring`, `toast`, `spark`,
  `flag`, `dune` and `shelf`. A ring turns through frames 0 to 3.
  The toaster and flag alternate between 0 and 1. Sam uses 0 at rest,
  1 and 2 while running, 3 in the air, 4 on landing and 5 at the finish.
* To draw your own image, give it a descriptive `image` name, `pixels`
  and `palette`. Each row is a string of equal length. A dot is
  transparent. Each hexadecimal digit selects a palette entry starting
  at 0, so `a` means entry 10 and `f` means entry 15. The boat uses
  eight columns and six rows, enlarged to 32 by 24 world units.
* Give each grid **1 to 64 columns and 1 to 64 rows** and its palette
  **1 to 16 colors**. Every index must exist in that palette.
  A view can draw at most **512 sprites** and **32,768 pixel cells**.
  Count transparent cells too. Eight full
  64 by 64 grids use all 32,768 cells. Changing `w` or `h` does not
  change the grid cost.
* `flipped: true` mirrors the image horizontally. To animate custom
  art, choose a different list of `pixels` for each pose. `frame`
  selects poses in built-in art. For instance, a turning ring can use
  `frame: floor(tick / 9) % 4`.

## Move while a key is held

Use `on key(k)` and `on key_up(k)` to set and clear direction flags.
Use the same action for a button and its keyboard shortcut. A sprite
has no individual click handler in the renderer. Test pickups, impacts
and landings in the movement action, then draw the resulting state.

Sam uses a task that takes one step after `wait(16ms)`. Start one task
when play begins. A generation counter distinguishes the current run
from a task still waiting when the player paused or restarted. These
are Sam’s task and the action that invalidates it.

```otalk-fragment
task run(turn: Int) for line sam.pause {
    while generation == turn && mode == .running {
        wait(16ms)
        if generation != turn || mode != .running { return }
        step(courses[level])
    }
}

action stopMoving() {
    generation += 1
    left = false
    right = false
    jump = 0
}
```

`play()` increments `generation`, sets `mode = .running` and calls
`start run(generation)`. On blur, pause and clear held keys. On
`updated`, pause and check that the current level still exists before
looking it up. If you reorder collectibles, migrate or reset the list
of collected indexes. A restart should clear temporary effects too.

For a platform, remember the previous height. Sam lands when his paws
cross the top on the way down and his x position is over the ledge.
Checking only the final height can let a fast fall skip a platform.
For a moving hazard, use the same position function for drawing and
collision. In Sam, `patrol(bird, tick)` supplies both. The `contact`
action uses the previous height to distinguish a bounce from a side hit.

Use `press("Space")` for a single jump, `hold("Right", 320ms)` for
motion through 20 steps, `wait(160ms)` to let go and coast, and
`leave()` to check the pause on loss of focus. Assert a visible
outcome such as hearts remaining or a missing pickup. After a physics
change, play the route from the start as well as testing individual
collisions.

## Add a course to Sam

Export the examples to a directory that does not exist. Use another
fresh absolute profile path for `$demo`.

```sh
"$otalk" samples "$work/examples"
"$otalk" --profile "$demo" demo sam --no-open
"$otalk" --profile "$demo" check sam
"$otalk" --profile "$demo" preview sam "$work/examples/layers/sam-trails.otalk"
```

Read `apps/sam/app.otalk`, `apps/sam/checks.otalk` and
`layers/sam-trails.otalk` under the exported directory. The layer
adds Kite Hollow. Its kites are painted at the `scenery` anchor. Its
`leap` extension gives a jump extra lift only near those kites.
A picture of a kite alone would leave the jump unchanged.

Sam’s `Stage` has a title, a finish x coordinate and a `land` list.
Use `dune(x, top, width)` for ground, `shelf(x, top, width)` for
platforms, `at(x, y)` for rings or toast and `flyer(x, y, reach)` for
a toaster patrol. Start the first dune under x 62. End on a solid
dune under the flag. Sam’s position is the center of his paws.

Here is a separate layer for an unmodified Sam version 1. Save it as
`$work/sandbar.otalk`. It appends a short course and changes the jump
only there. Smaller vertical velocities lift Sam higher because the
y axis points down.

```otalk-layer
// @layer {"id":"sandbar","name":"Sandbar","app":"sam","origin":"local","version":1,"host":[1,1],"base":[1,1]}
// @extend levels
fn levels() -> List<Stage> for lines sam.levels, sam.sandbar {
    base().with(Stage(title: "Sandbar", finish: 500,
        land: [dune(-20, 298, 680)], rings: [at(380, 273)]))
}
// @extend leap
fn leap(course: Stage, pup: Dog) -> Num for lines sam.jump, sam.sandbar {
    let initial = base(course, pup)
    if course.title == "Sandbar" { initial - 2.5 } else { initial }
}
// @spec
- Jump higher on Sandbar, fetch its ring and finish at the flag. {sam.sandbar}
// @checks
check sam.sandbar "Cross Sandbar" {
    press("4")
    expect screen.has("Sandbar")
    click("Start")
    press("Space")
    hold("Right", 256ms)
    expect screen.text("Sam") == "118, 142"
    hold("Right", 2s)
    expect screen.text("Rings") == "1"
    expect screen.has("You won!")
}
```

`base()` preserves the earlier courses. `base(course, pup)` calls the
previous jump rule. Use the declaration IDs in `// @id` markers.
For other changes, `stride` controls acceleration, `gravity` changes
falling speed, `reach` tests pickup distance and `player` draws Sam.
An extension can use its explicit parameters. Keep private window
state in the owning game. Use `// @after scenery` with the `course`
parameter when adding decorations. If another layer adds a last level,
review both finish checks together.

```sh
"$otalk" --profile "$demo" preview sam "$work/sandbar.otalk"
```

Inspect `report` for every check and `preview.view` for the initial
screen. Preview leaves the active revision alone. To play the new
level in this disposable profile, install the layer there and open Sam.

```sh
"$otalk" --profile "$demo" layer sam add "$work/sandbar.otalk"
"$otalk" --profile "$demo" open sam
```

Choose **Sandbar** from the level menu or press **4**, then
choose **Start**. Jump with **Space** and hold **Right**. The level
menu starts a fresh run with three hearts and no collected rings.
Use **Next Level** after a finish to carry your score forward.

## Reply to a player

Use the profile and app ID in the request. Run
`"$otalk" --profile "$profile" client` on that computer. Send one
JSON object per line. Here the installed game is `sam`.

```jsonl
{"version":1,"id":"game","op":"discover","app":"sam"}
{"version":1,"id":"question","op":"requests","app":"sam"}
{"version":1,"id":"courses","op":"definition","app":"sam","definition":"levels"}
{"version":1,"id":"jump","op":"definition","app":"sam","definition":"leap"}
```

Match the request by ID and confirm its `base` is the active
`revision`. Read the effective source and any active layers before
changing it. For a request to add Sandbar to unmodified Sam, substitute
that revision for `$base` and the full layer text, JSON-escaped, for
`$layer`. Use fresh write IDs. The first assertion must fail on the
old game and pass on the draft.

```jsonl
{"version":1,"id":"sandbar-edit","op":"batch","app":"sam","base":"$base","edits":[{"edit":"write","path":"layers/sandbar.otalk","text":"$layer"}],"expect":[{"rule":"sam.sandbar","name":"Cross Sandbar","assertion":"screen.has(\"Sandbar\")"}]}
```

Check `ok` and `result.valid`. If validation fails, keep the draft,
read the diagnostics and use `repair`. Use the latest valid
`result.draft` for `$draft`. Preview the same inputs on both versions.
The step `press` sends a press and release. Use `hold` in a check for
continuous motion.

```jsonl
{"version":1,"id":"sandbar-look","op":"preview","app":"sam","base":"$base","draft":"$draft","steps":[{"op":"press","key":"4"},{"op":"click","key":"play"},{"op":"press","key":"Space"},{"op":"advance","millis":160}]}
```

Compare `result.before.view` and `result.after.view`. Find the
`level` and `sam` nodes by key. On Sam version 1, the original game
stays on Biscuit Bay and reports `62, 211` for Sam’s position after
160 ms. The draft starts Sandbar and reports `62, 186`. His paws
are 25 world units higher. Compare the proposed effects too.

Send the checked draft back with the original request’s ID in
`$request`. Leave **Accept** or **Defer** to the player. The reply
does not apply the layer.

```jsonl
{"version":1,"id":"sandbar-answer","op":"reply","app":"sam","base":"$base","draft":"$draft","request":"$request"}
```
