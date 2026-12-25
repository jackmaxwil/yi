import sys


def take(bucket, now):
    left = bucket["tokens"]
    left = left - now
    return left


def main():
    bucket = {"tokens": 3, "é": "日本", "big": list(range(250))}
    for now in range(3):
        print("left", take(bucket, now), sys.argv[1:], flush=True)


main()
