"""Amounts of money."""


def parse_amount(text):
    """`'12.30'` as a number of pounds."""
    return float(text)


def fmt(amount):
    """An amount with two decimals: `12.30`."""
    return f'{amount:.2f}'
