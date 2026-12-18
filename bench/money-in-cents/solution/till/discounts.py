"""Discounts: a percentage off a line, and coupons off the whole cart."""
from fractions import Fraction

from .money import Money

COUPONS = {'TENOFF': Money(1000), 'FIVER': Money(500)}


def percent_off(line, percent):
    """`percent` per cent of the line's total, rounded half to even."""
    return line.total().times(Fraction(str(percent)) / 100)


def apply_coupon(cart, code):
    """The coupon's amount off, spread over the lines in proportion to their
    totals: one amount per line, in the cart's order."""
    subtotal = cart.subtotal()
    if not cart.lines or subtotal.cents <= 0:
        return [Money(0) for _ in cart.lines]
    amount = min(COUPONS[code], subtotal)
    return amount.allocate([line.total().cents for line in cart.lines])
