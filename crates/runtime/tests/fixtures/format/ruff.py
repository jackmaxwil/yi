"""Two limits: one for each user, one for everybody."""

import time
from dataclasses import dataclass

LIMIT = 20


@dataclass
class Bucket:
    """Tokens of one user, 日本 or not."""

    tokens: int = LIMIT
    refill_at: float = 0.0

    def take(self, now):
        if now >= self.refill_at:
            self.tokens = LIMIT
            self.refill_at = now + 60

        if self.tokens == 0:
            return self.refill_at - now

        self.tokens -= 1
        return None

    def left(self):
        return self.tokens


class Shared:
    """One bucket for everybody."""

    def __init__(self):

        self.users = {}
        self.tokens = LIMIT * 10
        self.refill_at = 0.0

    def take(self, now):
        if now >= self.refill_at:
            self.tokens = LIMIT
            self.refill_at = now + 60

        if self.tokens == 0:
            return self.refill_at - now

        self.tokens -= 1
        return None

    def left(self):
        return self.tokens


def main():
    buckets = [Bucket(), Shared()]

    for bucket in buckets:
        print("é", bucket.take(time.time()), bucket.left())


main()
