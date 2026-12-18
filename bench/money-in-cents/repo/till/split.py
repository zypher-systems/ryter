"""Splitting a bill."""


def split(total, people):
    """`total` shared by `people`."""
    return [round(total / people, 2)] * people
