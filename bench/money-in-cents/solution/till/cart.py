"""What is being bought."""
from dataclasses import dataclass

from .money import Money


@dataclass
class Line:
    item: object
    qty: int

    def total(self):
        return self.item.price * self.qty


class Cart:
    def __init__(self, catalog):
        self.catalog = catalog
        self.lines = []

    def add(self, sku, qty=1):
        """Adds `qty` of an item; the same item again adds to its line."""
        for line in self.lines:
            if line.item.sku == sku:
                line.qty += qty
                return line
        line = Line(self.catalog[sku], qty)
        self.lines.append(line)
        return line

    def subtotal(self):
        return sum((line.total() for line in self.lines), Money(0))
