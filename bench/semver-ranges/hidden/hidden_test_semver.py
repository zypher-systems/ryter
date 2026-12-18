import unittest

from semverlite import Version, compare, parse, satisfies


def yes(version, text):
    return satisfies(version, text)


class Precedence(unittest.TestCase):
    def test_numeric_identifiers_compare_as_numbers(self):
        self.assertEqual(compare('1.0.0-alpha.9', '1.0.0-alpha.10'), -1)
        self.assertEqual(compare('1.0.0-2.a', '1.0.0-10.a'), -1)

    def test_numeric_sorts_before_alphanumeric(self):
        self.assertEqual(compare('1.0.0-99', '1.0.0-a'), -1)
        self.assertEqual(compare('1.0.0-rc.1', '1.0.0-rc.x'), -1)

    def test_a_longer_set_follows_its_prefix(self):
        self.assertEqual(compare('1.0.0-alpha.1', '1.0.0-alpha.1.0'), -1)
        self.assertEqual(compare('1.0.0-alpha', '1.0.0-alpha.0'), -1)

    def test_build_is_ignored(self):
        self.assertEqual(compare('1.0.0+a', '1.0.0+b'), 0)
        self.assertEqual(compare('1.0.0-rc.1+zzz', '1.0.0-rc.1'), 0)

    def test_versions_as_objects(self):
        self.assertEqual(compare(parse('1.2.3'), Version.parse('1.2.4')), -1)
        self.assertTrue(satisfies(parse('1.2.3'), '^1'))


class Ranges(unittest.TestCase):
    def test_an_operator_may_be_followed_by_spaces(self):
        self.assertTrue(yes('1.2.3', '>= 1.2.3'))
        self.assertFalse(yes('1.2.3', '>  1.2.3'))
        self.assertTrue(yes('1.5.0', '>= 1.2.3 <  2'))
        self.assertTrue(yes('1.2.9', '~ 1.2.3'))

    def test_wildcards_with_operators(self):
        self.assertTrue(yes('7.0.0', '>=*'))
        self.assertTrue(yes('0.0.0', '<=x'))
        self.assertFalse(yes('7.0.0', '>*'))
        self.assertFalse(yes('0.0.0', '<*'))

    def test_partials_with_operators(self):
        self.assertTrue(yes('1.3.0', '>1.2'))
        self.assertFalse(yes('1.2.9', '>1.2'))
        self.assertTrue(yes('1.9.9', '<=1'))
        self.assertFalse(yes('2.0.0', '<=1'))
        self.assertTrue(yes('2.0.0', '>1'))
        self.assertFalse(yes('1.9.9', '>1'))
        self.assertFalse(yes('1.2.0', '<1.2'))
        self.assertTrue(yes('1.1.9', '<1.2'))
        self.assertTrue(yes('1.2.0', '=1.2'))
        self.assertFalse(yes('1.3.0', '=1.2'))
        self.assertTrue(yes('1.0.0', '1.x.3'))

    def test_caret_and_tilde_at_zero(self):
        self.assertTrue(yes('0.0.0', '^0.0.0'))
        self.assertFalse(yes('0.0.1', '^0.0.0'))
        self.assertTrue(yes('0.9.9', '~0'))
        self.assertFalse(yes('1.0.0', '~0'))
        self.assertTrue(yes('0.0.9', '^0.0.x'))
        self.assertFalse(yes('0.1.0', '^0.0.x'))
        self.assertTrue(yes('3.0.0', '^*'))

    def test_hyphen_ranges(self):
        self.assertTrue(yes('2.3.9', '1.2 - 2.3'))
        self.assertFalse(yes('2.4.0', '1.2 - 2.3'))
        self.assertTrue(yes('1.2.0', '1.2 - 2.3'))
        self.assertTrue(yes('5.0.0', '1.2.3 - *'))
        self.assertTrue(yes('1.2.4-beta.1', '1.2.3 - 1.2.4-beta.1'))
        self.assertFalse(yes('1.2.4-beta.2', '1.2.3 - 1.2.4-beta.1'))
        self.assertFalse(yes('1.2.4-alpha', '1.2.3 - 1.2.4'))

    def test_build_metadata_in_a_range_is_ignored(self):
        self.assertTrue(yes('1.2.3', '=1.2.3+build.7'))
        self.assertTrue(yes('1.2.3+other', '1.2.3+build.7'))

    def test_the_prerelease_rule_is_per_comparator_set(self):
        self.assertFalse(yes('1.2.4-beta', '>=1.2.3-beta.1 <1.3.0 || >=1.0.0'))
        self.assertTrue(yes('1.2.3-beta.5', '>=1.0.0 || >=1.2.3-beta.1 <1.3.0'))
        self.assertTrue(yes('1.2.3-alpha', '<1.2.3-beta'))
        self.assertFalse(yes('1.2.2-alpha', '<1.2.3-beta'))
        self.assertTrue(yes('1.2.3-alpha', '=1.2.3-alpha'))
        self.assertFalse(yes('1.2.3-alpha', '*'))
        self.assertFalse(yes('1.2.3-alpha', ''))
        self.assertTrue(yes('1.2.3-rc.1', '~1.2.3-beta'))
        self.assertFalse(yes('1.2.4-rc.1', '~1.2.3-beta'))

    def test_empty_sets(self):
        self.assertTrue(yes('9.9.9', '   '))
        self.assertTrue(yes('9.9.9', '1.2.3 ||'))
        self.assertTrue(yes('9.9.9', '|| 1.2.3'))


class Errors(unittest.TestCase):
    def check(self, text):
        with self.assertRaises(ValueError) as caught:
            satisfies('1.2.3', text)
        self.assertEqual(str(caught.exception), f'invalid range: {text!r}')

    def test_bad_ranges_name_the_whole_range(self):
        for text in ['1.2.3 >=x.y', 'abc', '>=1.2.3 - 2.0.0', '1.2.3 - ', '- 1.2.3',
                     '1.2.3 - 2.0.0 - 3.0.0', '>=01.2.3', '^1.2-beta', '>>1.2.3',
                     '1.2.3 || >=wat', '1.2.3-be$ta']:
            with self.subTest(text=text):
                self.check(text)

    def test_a_bad_version_is_a_bad_version(self):
        with self.assertRaises(ValueError) as caught:
            satisfies('1.2', '*')
        self.assertEqual(str(caught.exception), "invalid version: '1.2'")


if __name__ == '__main__':
    unittest.main()
