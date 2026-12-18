"""Amounts of money, held as a whole number of cents."""
from fractions import Fraction
from functools import total_ordering
import re

_AMOUNT = re.compile(r'^(-)?(\d+)(?:\.(\d{1,2}))?$')


@total_ordering
class Money:
    __slots__ = ('_cents',)

    def __init__(self, cents=0):
        if isinstance(cents, bool) or not isinstance(cents, int):
            raise TypeError(f'cents must be an int, not {type(cents).__name__}')
        object.__setattr__(self, '_cents', cents)

    def __setattr__(self, name, value):
        raise AttributeError('Money is immutable')

    @property
    def cents(self):
        return self._cents

    @classmethod
    def parse(cls, text):
        m = _AMOUNT.match(text.strip()) if isinstance(text, str) else None
        if not m:
            raise ValueError(f'invalid amount: {text!r}')
        cents = int(m.group(2)) * 100 + int((m.group(3) or '').ljust(2, '0'))
        return cls(-cents if m.group(1) else cents)

    def __add__(self, other):
        if isinstance(other, Money):
            return Money(self._cents + other._cents)
        return NotImplemented

    def __radd__(self, other):
        # sum() starts from 0.
        if isinstance(other, int) and not isinstance(other, bool) and other == 0:
            return self
        return NotImplemented

    def __sub__(self, other):
        if isinstance(other, Money):
            return Money(self._cents - other._cents)
        return NotImplemented

    def __neg__(self):
        return Money(-self._cents)

    def __mul__(self, other):
        if isinstance(other, int) and not isinstance(other, bool):
            return Money(self._cents * other)
        return NotImplemented

    __rmul__ = __mul__

    def __eq__(self, other):
        if isinstance(other, Money):
            return self._cents == other._cents
        return NotImplemented

    def __lt__(self, other):
        if isinstance(other, Money):
            return self._cents < other._cents
        return NotImplemented

    def __hash__(self):
        return hash(self._cents)

    def __bool__(self):
        return self._cents != 0

    def __str__(self):
        sign = '-' if self._cents < 0 else ''
        whole, cents = divmod(abs(self._cents), 100)
        return f'{sign}{whole}.{cents:02d}'

    def __repr__(self):
        return f"Money('{self}')"

    def times(self, ratio):
        """This amount times `ratio` (an int, a Fraction, or a decimal as a
        string), rounded to the cent, half to even."""
        if isinstance(ratio, float):
            raise TypeError('a ratio must be exact: an int, a Fraction or a string')
        return Money(round(self._cents * Fraction(ratio)))

    def allocate(self, weights):
        """This amount in parts proportional to `weights`, summing exactly to
        it: each part rounded toward zero, then the cents left over going one
        each to the parts that lost the most, the earlier part first on a tie."""
        weights = list(weights)
        if not weights or any(w < 0 for w in weights) or sum(weights) == 0:
            raise ValueError('weights must be non-negative with a positive sum')
        total = sum(weights)
        sign = -1 if self._cents < 0 else 1
        cents = abs(self._cents)
        parts = [cents * w // total for w in weights]
        remainders = [Fraction(cents * w, total) - p for w, p in zip(weights, parts)]
        left = cents - sum(parts)
        order = sorted(range(len(weights)), key=lambda i: (-remainders[i], i))
        for i in order[:left]:
            parts[i] += 1
        return [Money(sign * p) for p in parts]
