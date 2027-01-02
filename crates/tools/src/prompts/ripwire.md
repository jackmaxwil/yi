# ripwire

`ripwire` maps this repository's code.

    ripwire . --for="<the task in plain words>" --json   # what to read first
    ripwire . --callers=commit_prose --json             # who calls it
    ripwire . --affected=commit_prose                   # test files that reach it
    ripwire . --from-trace=- < trace.txt                # frames to file:line, innermost first
    ripwire . --at=src/app.rs:197                       # the definition enclosing a line

A symbol is a bare name, `file:name` or `Type::name`, matched by name: a row can be a same-named
function elsewhere, every count is a floor, and zero means none found. It cannot see uses of a
type; grep for those. Edit with the edit tool, never its edit verbs.
