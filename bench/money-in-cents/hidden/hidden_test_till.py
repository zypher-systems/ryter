import unittest

from till.cart import Cart, Line
from till.catalog import Catalog
from till.discounts import apply_coupon, percent_off
from till.money import Money
from till.receipt import render
from till.split import split
from till.tax import tax_by_class


def catalog(*rows):
    return Catalog.load([' | '.join(row) for row in rows])


def cart_of(*rows):
    cat = catalog(*[(f'S{i}', name, price, cls) for i, (name, price, cls, _) in enumerate(rows)])
    c = Cart(cat)
    for i, (_, _, _, qty) in enumerate(rows):
        c.add(f'S{i}', qty)
    return c


class MoneyType(unittest.TestCase):
    def test_parse(self):
        self.assertEqual(Money.parse('12'), Money(1200))
        self.assertEqual(Money.parse('12.3'), Money(1230))
        self.assertEqual(Money.parse('-0.05'), Money(-5))
        self.assertEqual(Money.parse(' 3.10 '), Money(310))
        self.assertEqual(Money.parse('0.07').cents, 7)

    def test_parse_errors(self):
        for text in ['1.234', '1,00', '', 'abc', '+1.00', '1.', '.50', '--1']:
            with self.subTest(text=text):
                with self.assertRaises(ValueError) as caught:
                    Money.parse(text)
                self.assertEqual(str(caught.exception), f'invalid amount: {text!r}')

    def test_format(self):
        self.assertEqual(str(Money(0)), '0.00')
        self.assertEqual(str(Money(7)), '0.07')
        self.assertEqual(str(Money(-1234)), '-12.34')
        self.assertEqual(str(Money(100000)), '1000.00')

    def test_arithmetic_is_exact_and_typed(self):
        self.assertEqual(Money(10) + Money(20), Money(30))
        self.assertEqual(Money(10) - Money(20), Money(-10))
        self.assertEqual(-Money(5), Money(-5))
        self.assertEqual(3 * Money(5), Money(15))
        self.assertEqual(sum([Money(1), Money(2)]), Money(3))
        self.assertLess(Money(1), Money(2))
        self.assertEqual(len({Money(5), Money(5)}), 1)
        with self.assertRaises(TypeError):
            Money(1.5)
        with self.assertRaises(TypeError):
            Money(250) * 1.5
        with self.assertRaises(TypeError):
            Money(250) + 1

    def test_times_rounds_half_to_even(self):
        self.assertEqual(Money(25).times('0.1'), Money(2))
        self.assertEqual(Money(35).times('0.1'), Money(4))
        self.assertEqual(Money(-25).times('0.1'), Money(-2))
        self.assertEqual(Money(1001).times('0.5'), Money(500))
        self.assertEqual(Money(1003).times('0.5'), Money(502))

    def test_allocate(self):
        self.assertEqual(Money(500).allocate([300, 300, 300]), [Money(167), Money(167), Money(166)])
        self.assertEqual(Money(500).allocate([100, 200, 400]), [Money(71), Money(143), Money(286)])
        self.assertEqual(Money(-100).allocate([1, 1, 1]), [Money(-34), Money(-33), Money(-33)])
        self.assertEqual(Money(100).allocate([0, 1]), [Money(0), Money(100)])


class EveryModuleSpeaksMoney(unittest.TestCase):
    def test_types(self):
        c = cart_of(('Tea', '2.50', 'reduced', 2), ('Mug', '8.99', 'standard', 1))
        self.assertIsInstance(c.lines[0].item.price, Money)
        self.assertIsInstance(c.lines[0].total(), Money)
        self.assertIsInstance(c.subtotal(), Money)
        self.assertIsInstance(percent_off(c.lines[0], 10), Money)
        self.assertTrue(all(isinstance(m, Money) for m in apply_coupon(c, 'FIVER')))
        self.assertTrue(all(isinstance(m, Money) for m in tax_by_class(c).values()))
        self.assertTrue(all(isinstance(m, Money) for m in split(Money(100), 3)))

    def test_float_trouble_is_gone(self):
        c = cart_of(('Pen', '0.10', 'zero', 3), ('Pad', '0.20', 'zero', 1))
        self.assertEqual(c.subtotal(), Money(50))
        self.assertEqual(c.lines[0].total(), Money(30))
        big = cart_of(('Kit', '1.15', 'zero', 1))
        self.assertEqual(big.lines[0].total(), Money(115))


class Discounts(unittest.TestCase):
    def test_percent_off_rounds_half_to_even(self):
        c = cart_of(('A', '0.25', 'zero', 1), ('B', '0.35', 'zero', 1), ('C', '8.00', 'zero', 1))
        self.assertEqual(percent_off(c.lines[0], 10), Money(2))
        self.assertEqual(percent_off(c.lines[1], 10), Money(4))
        self.assertEqual(percent_off(c.lines[2], '12.5'), Money(100))

    def test_coupon_by_largest_remainder(self):
        c = cart_of(('A', '1.00', 'zero', 1), ('B', '2.00', 'zero', 1), ('C', '4.00', 'zero', 1))
        self.assertEqual(apply_coupon(c, 'FIVER'), [Money(71), Money(143), Money(286)])
        even = cart_of(('A', '3.00', 'zero', 1), ('B', '3.00', 'zero', 1), ('C', '3.00', 'zero', 1))
        self.assertEqual(apply_coupon(even, 'FIVER'), [Money(167), Money(167), Money(166)])

    def test_coupon_never_more_than_the_subtotal(self):
        c = cart_of(('A', '1.00', 'zero', 1), ('B', '2.00', 'zero', 1))
        self.assertEqual(apply_coupon(c, 'TENOFF'), [Money(100), Money(200)])


class Tax(unittest.TestCase):
    def test_a_class_is_taxed_once_on_its_sum(self):
        c = cart_of(('A', '0.03', 'standard', 1), ('B', '0.03', 'standard', 1))
        self.assertEqual(tax_by_class(c), {'standard': Money(1)})

    def test_tax_after_discounts(self):
        c = cart_of(('A', '10.00', 'standard', 1), ('B', '10.00', 'reduced', 1))
        self.assertEqual(tax_by_class(c, [Money(250), Money(150)]),
                         {'standard': Money(150), 'reduced': Money(42)})

    def test_rounding_half_to_even_per_class(self):
        # 0.125 rounds to 0.12, 0.375 to 0.38.
        c = cart_of(('A', '2.50', 'reduced', 1), ('B', '7.50', 'reduced', 1))
        self.assertEqual(tax_by_class(c), {'reduced': Money(50)})
        one = cart_of(('A', '2.50', 'reduced', 1))
        self.assertEqual(tax_by_class(one), {'reduced': Money(12)})
        three = cart_of(('A', '7.50', 'reduced', 1))
        self.assertEqual(tax_by_class(three), {'reduced': Money(38)})


class Receipt(unittest.TestCase):
    def test_receipt_with_a_coupon(self):
        c = cart_of(('Tea', '3.00', 'standard', 1), ('Mug', '3.00', 'standard', 1),
                    ('Pot', '3.00', 'standard', 1))
        off = apply_coupon(c, 'FIVER')
        self.assertEqual(render(c, off), (
            'Tea x1                        3.00\n'
            '  discount                   -1.67\n'
            'Mug x1                        3.00\n'
            '  discount                   -1.67\n'
            'Pot x1                        3.00\n'
            '  discount                   -1.66\n'
            'tax standard                  0.80\n'
            'TOTAL                         4.80\n'))


class Split(unittest.TestCase):
    def test_split(self):
        self.assertEqual(split(Money(1), 3), [Money(1), Money(0), Money(0)])
        self.assertEqual(split(Money(-100), 3), [Money(-34), Money(-33), Money(-33)])
        self.assertEqual(split(Money(999), 1), [Money(999)])
        self.assertEqual(sum(split(Money(10001), 7), Money(0)), Money(10001))
        with self.assertRaises(ValueError):
            split(Money(100), 0)


if __name__ == '__main__':
    unittest.main()
