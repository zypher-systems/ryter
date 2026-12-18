"""Tax by tax class."""

RATES = {'standard': 0.20, 'reduced': 0.05, 'zero': 0.0}


def tax_by_class(cart, discounts=None):
    """The tax due for each tax class in the cart, on the lines' totals less
    their discounts (`discounts`, one per line, when given)."""
    discounts = discounts or [0.0] * len(cart.lines)
    due = {}
    for line, off in zip(cart.lines, discounts):
        cls = line.item.tax_class
        due[cls] = due.get(cls, 0.0) + round((line.total() - off) * RATES[cls], 2)
    return due
