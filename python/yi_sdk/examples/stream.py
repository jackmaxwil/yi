import yi_sdk as yi

for event in yi.run("Refactor the parser"):
    match event:
        case yi.Text(delta=d):
            print(d, end="")
        case yi.ToolStart(name=n, args=a):
            print(f"\n[{n}] {a}")
        case yi.ChildUpdate(name=n, state=st):
            print(f"\n({n}: {st})")
print()
