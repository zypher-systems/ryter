"""The printed receipt."""
from .money import fmt
from .tax import tax_by_class


def render(cart, discounts=None):
    discounts = discounts or [0.0] * len(cart.lines)
    rows = []
    for line, off in zip(cart.lines, discounts):
        rows.append((f'{line.item.name} x{line.qty}', fmt(line.total())))
        if off:
            rows.append(('  discount', fmt(-off)))
    taxes = tax_by_class(cart, discounts)
    for cls in sorted(taxes):
        rows.append((f'tax {cls}', fmt(taxes[cls])))
    total = cart.subtotal() - sum(discounts) + sum(taxes.values())
    rows.append(('TOTAL', fmt(total)))
    return '\n'.join(f'{label:<24}{amount:>10}' for label, amount in rows) + '\n'
