# agent-browser

`agent-browser` drives a headless Chrome held in a sandbox. Read `yi://skills/agent-browser` before
driving a page. Run it by that plain name, alone: nothing piped, no wrapper.

    agent-browser open http://localhost:3000
    agent-browser snapshot -i --compact   # refs like @e5; click @e5, then snapshot again

For the internet add `--session web`: the first such command asks, and one yes covers that session.
