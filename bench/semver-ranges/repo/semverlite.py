"""Semantic versions (SemVer 2.0.0) and npm-style version ranges."""
import re
from dataclasses import dataclass, field

_NUM = r'(?:0|[1-9][0-9]*)'
_IDENT = r'(?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)'
_VERSION = re.compile(
    rf'^({_NUM})\.({_NUM})\.({_NUM})'
    rf'(?:-({_IDENT}(?:\.{_IDENT})*))?'
    r'(?:\+([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$')


def _ident(text):
    return int(text) if text.isdigit() else text


@dataclass(frozen=True)
class Version:
    major: int
    minor: int
    patch: int
    prerelease: tuple = ()
    build: tuple = field(default=(), compare=False)

    @classmethod
    def parse(cls, text):
        m = _VERSION.match(text) if isinstance(text, str) else None
        if not m:
            raise ValueError(f'invalid version: {text!r}')
        pre = tuple(_ident(p) for p in m.group(4).split('.')) if m.group(4) else ()
        build = tuple(m.group(5).split('.')) if m.group(5) else ()
        return cls(int(m.group(1)), int(m.group(2)), int(m.group(3)), pre, build)

    def __str__(self):
        text = f'{self.major}.{self.minor}.{self.patch}'
        if self.prerelease:
            text += '-' + '.'.join(str(p) for p in self.prerelease)
        if self.build:
            text += '+' + '.'.join(self.build)
        return text


def parse(text):
    return Version.parse(text)


def compare(a, b):
    """-1, 0 or 1 as `a` precedes, equals or follows `b`."""
    a = a if isinstance(a, Version) else Version.parse(a)
    b = b if isinstance(b, Version) else Version.parse(b)
    # A release sorts after its prereleases.
    ka = (a.major, a.minor, a.patch, not a.prerelease, '.'.join(map(str, a.prerelease)))
    kb = (b.major, b.minor, b.patch, not b.prerelease, '.'.join(map(str, b.prerelease)))
    return (ka > kb) - (ka < kb)


def _holds(op, v, bound):
    c = compare(v, bound)
    return {'>=': c >= 0, '<=': c <= 0, '>': c > 0, '<': c < 0, '=': c == 0}[op]


def _comparators(token):
    if token in ('*', ''):
        return [('>=', Version(0, 0, 0))]
    m = re.match(r'^(\^|~|>=|<=|>|<|=)?(.*)$', token)
    op, v = m.group(1) or '=', Version.parse(m.group(2))
    if op == '^':
        return [('>=', v), ('<', Version(v.major + 1, 0, 0))]
    if op == '~':
        return [('>=', v), ('<', Version(v.major, v.minor + 1, 0))]
    return [(op, v)]


def satisfies(version, range_text):
    """Whether `version` is in `range_text`."""
    v = version if isinstance(version, Version) else Version.parse(version)
    for part in range_text.split('||'):
        comparators = [c for token in part.split() for c in _comparators(token)] or _comparators('*')
        if all(_holds(op, v, bound) for op, bound in comparators):
            return True
    return False
