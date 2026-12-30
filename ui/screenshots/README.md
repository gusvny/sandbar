# Pictures of the chat pane

Pictures of the chat pane are taken on the host: they need a graphics device, and where an
agent works there is none (Metal reports none there, and the front-end's renderer exits
before any window opens). An agent round does not take them; the reviewer does, and names
the files.

`261203-3DXC/` is where the pictures of ticket 261203-3DXC land (none is in the tree yet):
the chat pane on the fixture session Fin (a long message mixing Chinese and Latin, a reply
with a failed tool group, a paragraph, code and a six-column table, more paragraphs), at the
host's two window sizes, with the Copy controls drawn as `--copy-shown` shows them:

- `hidden-2433x1723.png`
- `hidden-1440x900.png`

## Taking them

    cd ui && cargo test --locked --features ui-tests --test screenshots the_hidden_screenshots -- --ignored --nocapture

`tests/screenshots.rs` starts the fake control plane the real-event tests run against,
launches the application's own binary hidden against it with Fin on screen at each size,
and captures each window by its number (`screencapture -l`). The binary keeps its config in
a scratch directory under `target/`; the host's own is not touched. Where no window opened
it fails with the reason and writes nothing.

The right rail has no close control (the divider only narrows it to 360 px); the launch
takes the screenshot aids of `src/main.rs` if a picture needs another rail width
(`--rail-width 360`), appearance (`--appearance dark`) or draft (`--draft`): add them to the
args in the test.
