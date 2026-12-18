"""What is being bought."""
from dataclasses import dataclass


@dataclass
class Line:
    item: object
    qty: int

    def total(self):
        return round(self.item.price * self.qty, 2)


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
        return round(sum(line.total() for line in self.lines), 2)
