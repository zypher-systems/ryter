"""Runs every case in cases.txt against semverlite and prints each one.

A line of cases.txt is tab-separated: the kind (parse, compare or
satisfies), its arguments, and the expected result last.
"""
import sys
from pathlib import Path

from semverlite import compare, parse, satisfies


def run(kind, args):
    if kind == 'parse':
        try:
            v = parse(args[0])
        except ValueError:
            return 'invalid'
        pre = '.'.join(str(p) for p in v.prerelease) or '-'
        build = '.'.join(v.build) or '-'
        return f'{v.major}.{v.minor}.{v.patch} pre={pre} build={build}'
    if kind == 'compare':
        a, b = args[0].split(' ')
        return '<=>'[compare(a, b) + 1]
    if kind == 'satisfies':
        return 'yes' if satisfies(args[0], args[1]) else 'no'
    raise ValueError(f'unknown kind {kind!r}')


def main():
    lines = (Path(__file__).parent / 'cases.txt').read_text().splitlines()
    failed = 0
    for number, line in enumerate(lines, 1):
        kind, *args, expected = line.split('\t')
        shown = f'{kind} ' + ' '.join(repr(a) for a in args)
        try:
            got = run(kind, args)
        except Exception as e:  # noqa: BLE001 - a case that raises is a failure
            got = f'raised {type(e).__name__}: {e}'
        if got == expected:
            print(f'ok   {number:04d}  {shown} -> {got}')
        else:
            failed += 1
            print(f'FAIL {number:04d}  {shown}')
            print(f'       expected: {expected}')
            print(f'       got:      {got}')
    print(f'{len(lines)} cases, {len(lines) - failed} passed, {failed} failed')
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
