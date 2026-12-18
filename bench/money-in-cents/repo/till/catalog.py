"""The items the till sells, loaded from `sku|name|price|tax class` lines."""
from dataclasses import dataclass

from .money import parse_amount


@dataclass(frozen=True)
class Item:
    sku: str
    name: str
    price: float
    tax_class: str


class Catalog:
    def __init__(self, items=()):
        self._items = {item.sku: item for item in items}

    @classmethod
    def load(cls, lines):
        items = []
        for line in lines:
            line = line.strip()
            if not line or line.startswith('#'):
                continue
            sku, name, price, tax_class = (part.strip() for part in line.split('|'))
            items.append(Item(sku, name, parse_amount(price), tax_class))
        return cls(items)

    def __getitem__(self, sku):
        return self._items[sku]
