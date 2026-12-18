"""Discounts: a percentage off a line, and coupons off the whole cart."""

COUPONS = {'TENOFF': 10.00, 'FIVER': 5.00}


def percent_off(line, percent):
    """`percent` per cent of the line's total."""
    return round(line.total() * percent / 100, 2)


def apply_coupon(cart, code):
    """The coupon's amount off, spread over the lines in proportion to their
    totals: one amount per line, in the cart's order."""
    amount = min(COUPONS[code], cart.subtotal())
    subtotal = cart.subtotal()
    return [round(amount * line.total() / subtotal, 2) for line in cart.lines]
