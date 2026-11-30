import tempfile

import yi_sdk as yi


def test_reviewer(tmp_path):
    with yi.testing.faux(replies=["LGTM"]) as model:
        a = yi.ask("Review.", model=model, home=tmp_path)
    assert a.text == "LGTM" and a.cost == 0


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=".") as home:
        test_reviewer(home)
    print("ok")
