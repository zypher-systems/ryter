import unittest

from till.cart import Cart
from till.catalog import Catalog
from till.discounts import apply_coupon
from till.money import Money
from till.receipt import render
from till.split import split

CATALOG = Catalog.load("""
# sku | name | price | tax class
A | Tea   | 2.50 | reduced
B | Mug   | 8.99 | standard
C | Bread | 1.10 | zero
""".splitlines())


def cart():
    c = Cart(CATALOG)
    c.add('A', 2)
    c.add('B')
    c.add('C', 3)
    return c


class Basics(unittest.TestCase):
    def test_money_in_cents(self):
        self.assertEqual(Money.parse('12.30').cents, 1230)
        self.assertEqual(str(Money(-5)), '-0.05')
        self.assertEqual(Money(250) * 3, Money(750))

    def test_prices_are_money(self):
        self.assertEqual(CATALOG['B'].price, Money(899))
        self.assertEqual(cart().subtotal(), Money(1729))

    def test_receipt(self):
        self.assertEqual(render(cart()), (
            'Tea x2                        5.00\n'
            'Mug x1                        8.99\n'
            'Bread x3                      3.30\n'
            'tax reduced                   0.25\n'
            'tax standard                  1.80\n'
            'tax zero                      0.00\n'
            'TOTAL                        19.34\n'))

    def test_a_coupon_comes_off_in_full(self):
        off = apply_coupon(cart(), 'TENOFF')
        self.assertEqual(len(off), 3)
        self.assertEqual(sum(off, Money(0)), Money(1000))

    def test_split(self):
        self.assertEqual(split(Money(1000), 3), [Money(334), Money(333), Money(333)])


if __name__ == '__main__':
    unittest.main()
