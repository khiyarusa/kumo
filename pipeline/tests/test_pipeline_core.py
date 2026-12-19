#!/usr/bin/env python3
"""Offline unit tests for the multi-series production pipeline core."""
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from common import (archive_label, archive_pdf_rel, chapter_list_ordered, db_number,
                    key_from_chapter, key_is_decimal, key_sort_tuple, normalize_key)
from filters import combine_text, should_skip


class ChapterKeyTests(unittest.TestCase):
    def test_normalize_and_sort_specials(self):
        self.assertEqual(normalize_key('Chapter 1'), '1')
        self.assertEqual(normalize_key('Chapter 175.10'), '175.10')
        self.assertEqual(normalize_key('175.05'), '175.05')
        keys = ['175', '175.5', '175.9', '175.10', '175.11', '175.19', '176', '188.5', '189']
        ordered = sorted(keys, key=key_sort_tuple)
        self.assertEqual(ordered, keys)
        # KURU returns newest-first with specials in reading order; reversing preserves it
        raw = [{'label': k, 'id': k} for k in reversed(keys)]
        got = [c['key'] for c in chapter_list_ordered(raw)]
        self.assertEqual(got, keys)

    def test_archive_helpers(self):
        self.assertEqual(archive_label('1'), '001')
        self.assertEqual(archive_label('12'), '012')
        self.assertEqual(archive_label('175.10'), '175.10')
        self.assertEqual(archive_pdf_rel('The Beginning After The End', '175.10'),
                         'The Beginning After The End/Chapter 175.10 - fa.pdf')
        self.assertTrue(key_is_decimal('188.5'))
        self.assertEqual(db_number('7'), 7)
        self.assertAlmostEqual(db_number('175.10'), 175.1)

    def test_key_from_chapter(self):
        self.assertEqual(key_from_chapter({'label': 'Chapter 175.10', 'num': 175.1}), '175.10')
        self.assertEqual(key_from_chapter({'label': 'Chapter 3', 'num': 3}), '3')


class FilterTests(unittest.TestCase):
    def test_credits_title_and_gibberish(self):
        box = [10, 10, 300, 60]
        self.assertEqual(should_skip('Comic Artist: Fuyuki23', 'free', {}, box), 'credit')
        self.assertEqual(should_skip('Colorist: issatsu', 'free', {}, box), 'credit')
        self.assertEqual(should_skip('Quality Control: Kisai Entertainment', 'free', {}, box), 'credit')
        self.assertEqual(should_skip('THE BEGINNING AFTER THE END UPDATES 3 TIMES A MONTH', 'free', {}, box), 'credit')
        self.assertEqual(should_skip('FU-$-!!#@!', 'free', {}, [40, 10, 100, 30]), 'gibberish')
        self.assertIsNone(should_skip("DON'T WORRY, I'LL SAVE YOU!", 'bubble', {}, [10, 10, 300, 60]))

    def test_combine_text_seams(self):
        self.assertEqual(combine_text('BUT HOW DID', 'BUT HOW DID I DIE?'), 'BUT HOW DID I DIE?')
        self.assertEqual(combine_text('BUT HOW DID', 'I DIE?'), 'BUT HOW DID I DIE?')
        self.assertEqual(combine_text('THOSE RARE OCCURRENCES', 'RARE OCCURRENCES WHERE PEOPLE'),
                         'THOSE RARE OCCURRENCES WHERE PEOPLE')
        self.assertEqual(combine_text('THE LAST THING', 'I REMEMBER'), 'THE LAST THING I REMEMBER')


if __name__ == '__main__':
    unittest.main()
