import yi_sdk as yi

for row in yi.connect().sessions():         # a running `yi serve`; yi-sdk never starts one
    print(row.state, row.attached, row.cwd)
