"""Semantic versions (SemVer 2.0.0) and npm-style version ranges."""
import re
from dataclasses import dataclass, field

_NUM = r'(?:0|[1-9][0-9]*)'
_IDENT = r'(?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)'
_VERSION = re.compile(
    rf'^({_NUM})\.({_NUM})\.({_NUM})'
    rf'(?:-({_IDENT}(?:\.{_IDENT})*))?'
    r'(?:\+([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$')
_WILD = r'(?:x|X|\*)'
_PART = rf'(?:{_NUM}|{_WILD})'
_PARTIAL = re.compile(
    rf'^({_PART})(?:\.({_PART})(?:\.({_PART})'
    rf'(?:-({_IDENT}(?:\.{_IDENT})*))?'
    r'(?:\+([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?)?)?$')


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


def _cmp(a, b):
    return (a > b) - (a < b)


def _compare_pre(a, b):
    if not a and not b:
        return 0
    if not a:
        return 1
    if not b:
        return -1
    for x, y in zip(a, b):
        if x == y:
            continue
        if isinstance(x, int) and isinstance(y, int):
            return _cmp(x, y)
        if isinstance(x, int):
            return -1
        if isinstance(y, int):
            return 1
        return _cmp(x, y)
    return _cmp(len(a), len(b))


def compare(a, b):
    """-1, 0 or 1 as `a` precedes, equals or follows `b`; build metadata is ignored."""
    a = a if isinstance(a, Version) else Version.parse(a)
    b = b if isinstance(b, Version) else Version.parse(b)
    return (_cmp((a.major, a.minor, a.patch), (b.major, b.minor, b.patch))
            or _compare_pre(a.prerelease, b.prerelease))


# A comparator is (op, Version), op one of >=, <=, >, <, =.
_NOTHING = ('<', Version(0, 0, 0))   # matches no version


def _holds(op, v, bound):
    c = compare(v, bound)
    return {'>=': c >= 0, '<=': c <= 0, '>': c > 0, '<': c < 0, '=': c == 0}[op]


def _partial(text, whole):
    m = _PARTIAL.match(text)
    if not m:
        raise ValueError(f'invalid range: {whole!r}')
    parts = []
    for g in m.groups()[:3]:
        if g is None or g in ('x', 'X', '*'):
            break
        parts.append(int(g))
    if len(parts) < 3 and m.group(4):
        raise ValueError(f'invalid range: {whole!r}')
    pre = tuple(_ident(p) for p in m.group(4).split('.')) if m.group(4) else ()
    return parts, pre


def _bump(parts):
    """The version just past every version starting with `parts` (1 to 3 numbers)."""
    if len(parts) == 1:
        return Version(parts[0] + 1, 0, 0)
    if len(parts) == 2:
        return Version(parts[0], parts[1] + 1, 0)
    return Version(parts[0], parts[1], parts[2] + 1)


def _floor(parts, pre=()):
    full = parts + [0] * (3 - len(parts))
    return Version(full[0], full[1], full[2], pre if len(parts) == 3 else ())


def _comparator(token, whole):
    m = re.match(r'^(\^|~|>=|<=|>|<|=)?(.*)$', token)
    op, rest = m.group(1) or '', m.group(2)
    parts, pre = _partial(rest, whole)
    if op == '^':
        if not parts:
            return [('>=', Version(0, 0, 0))]
        lower = _floor(parts, pre)
        upto = next((i for i, p in enumerate(parts) if p != 0), len(parts) - 1)
        return [('>=', lower), ('<', _bump(parts[:upto + 1]))]
    if op == '~':
        if not parts:
            return [('>=', Version(0, 0, 0))]
        lower = _floor(parts, pre)
        return [('>=', lower), ('<', _bump(parts[:2]))]
    if len(parts) == 3:
        v = _floor(parts, pre)
        return [(op or '=', v)]
    if not parts:
        if op in ('>', '<'):
            return [_NOTHING]
        return [('>=', Version(0, 0, 0))]
    if op in ('', '='):
        return [('>=', _floor(parts)), ('<', _bump(parts))]
    if op == '>=':
        return [('>=', _floor(parts))]
    if op == '>':
        return [('>=', _bump(parts))]
    if op == '<':
        return [('<', _floor(parts))]
    return [('<', _bump(parts))]   # <=


def _comparator_set(text, whole):
    text = re.sub(r'(\^|~|>=|<=|>|<|=)\s+', r'\1', text.strip())
    tokens = text.split()
    if len(tokens) == 3 and tokens[1] == '-':
        low, low_pre = _partial(tokens[0], whole)
        high, high_pre = _partial(tokens[2], whole)
        out = [('>=', _floor(low, low_pre))]
        if len(high) == 3:
            out.append(('<=', _floor(high, high_pre)))
        elif high:
            out.append(('<', _bump(high)))
        return out
    if '-' in tokens:
        raise ValueError(f'invalid range: {whole!r}')
    if not tokens:
        return [('>=', Version(0, 0, 0))]
    out = []
    for token in tokens:
        out.extend(_comparator(token, whole))
    return out


def _parse_range(text):
    if not isinstance(text, str):
        raise ValueError(f'invalid range: {text!r}')
    return [_comparator_set(part, text) for part in text.split('||')]


def _set_holds(comparators, v):
    if not all(_holds(op, v, bound) for op, bound in comparators):
        return False
    if v.prerelease:
        return any(bound.prerelease and (bound.major, bound.minor, bound.patch) == (v.major, v.minor, v.patch)
                   for _, bound in comparators)
    return True


def satisfies(version, range_text):
    """Whether `version` is in `range_text`."""
    v = version if isinstance(version, Version) else Version.parse(version)
    return any(_set_holds(s, v) for s in _parse_range(range_text))

