"""The printed receipt."""
from .money import Money
from .tax import tax_by_class


def render(cart, discounts=None):
    discounts = discounts or [Money(0)] * len(cart.lines)
    rows = []
    for line, off in zip(cart.lines, discounts):
        rows.append((f'{line.item.name} x{line.qty}', str(line.total())))
        if off:
            rows.append(('  discount', str(-off)))
    taxes = tax_by_class(cart, discounts)
    for cls in sorted(taxes):
        rows.append((f'tax {cls}', str(taxes[cls])))
    total = cart.subtotal() - sum(discounts, Money(0)) + sum(taxes.values(), Money(0))
    rows.append(('TOTAL', str(total)))
    return '\n'.join(f'{label:<24}{amount:>10}' for label, amount in rows) + '\n'
