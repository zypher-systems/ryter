"""Splitting a bill."""


def split(total, people):
    """`total` shared by `people`, the parts summing to it exactly; the cents
    that do not divide go one each to the first people."""
    if people < 1:
        raise ValueError('people must be at least 1')
    return total.allocate([1] * people)
