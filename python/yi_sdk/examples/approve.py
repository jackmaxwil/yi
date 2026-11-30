import yi_sdk as yi


def cargo_only(call):
    return call.tool != "bash" or call.args["command"].startswith("cargo ")


a = yi.ask("Clean up the build scripts.", approve=cargo_only)
for refused in a.denied:                # with no callback, every ask is refused and listed here
    print("refused", refused.call.tool, refused.call.args)
print(a)
