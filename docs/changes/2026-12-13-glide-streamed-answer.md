---
version: 0.1475.0
issue: Closes #2982
shares: #2973 edits other parts of messages.rs; this touches only the open turn's growth stack
shares: #2968 edits other parts of messages.rs; this touches only the open turn's growth stack
shares: #2966 edits other parts of messages.rs; this touches only the open turn's growth stack
shares: #2943 edits other parts of messages.rs; this touches only the open turn's growth stack
shares: #2867 edits other parts of messages.rs; this touches only the open turn's growth stack
shares: #2862 edits other parts of messages.rs; this touches only the open turn's growth stack
---
A streamed answer in Yi Desktop glides to its height again instead of drawing whole on its first frame. Caching the open turn's messages (#2920) had wrapped them in one plain column inside the turn's growth stack, so the answer was no longer a row of that stack: it did not glide, hold back its last line or fade in at the edge. The rows are the stack's own children again, and the cache now holds the whole turn. The desktop gate's `a_streaming_answer_glides_to_its_height_and_lands_on_it` had failed on main since, on an idle machine as well as under load.
