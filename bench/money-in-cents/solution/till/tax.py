"""Tax by tax class."""
from fractions import Fraction

from .money import Money

RATES = {'standard': Fraction('0.20'), 'reduced': Fraction('0.05'), 'zero': Fraction(0)}


def tax_by_class(cart, discounts=None):
    """The tax due for each tax class in the cart, on the lines' totals less
    their discounts (`discounts`, one per line, when given): the class's
    discounted lines summed first, then taxed and rounded once."""
    discounts = discounts or [Money(0)] * len(cart.lines)
    base = {}
    for line, off in zip(cart.lines, discounts):
        cls = line.item.tax_class
        base[cls] = base.get(cls, Money(0)) + line.total() - off
    return {cls: amount.times(RATES[cls]) for cls, amount in base.items()}
