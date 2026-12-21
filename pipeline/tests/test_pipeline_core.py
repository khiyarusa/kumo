#!/usr/bin/env python3
"""Offline unit tests for the multi-series production pipeline core."""
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from common import (Series, archive_label, archive_pdf_rel, chapter_list_ordered, db_number,
                    delegated_key, key_from_chapter, key_is_decimal, key_sort_tuple, normalize_key,
                    patch_toml_section)
from alt_source import looks_placeholder
from filters import combine_text, should_skip
from prepare_comic import filter_and_dedupe
import source_direct
from unittest import mock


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


class AltSourceAndDelegationTests(unittest.TestCase):
    def test_watermark_domains_are_filtered(self):
        for t in ['1STKISSMANGA.IO', '1STKISSMANGA.iO', 'EXAMPLE-SCAN.COM', 'READ AT SITE.XYZ',
                  '@TBATEOFFICIAL',
                  'MAIN ASSISTANTS / ALKALENZ STORYBOARD ARTIST / HIRATONARI COLORING ASSISTANTS / MIKAGE 3D ASSISTANTS',
                  'READER THAT DOES NOT SUPPORT OUR WEBSITE HAS BEEN DETECTED!', '- THUNDERSCANS TEAM',
                  'BIT.LY/TBATENOVELPRINT', 'MREADER.CO', 'SEARCH AND READ COMICS ON',
                  'THE BEGINNING AFTER THE END NOVEL PRINT FOLLOW THE KICKSTART']:
            self.assertEqual(should_skip(t, 'bubble', {'k': 'bubble', 's': t}, (0, 0, 50, 20), 1600), 'credit', t)
        # real dialogue mentioning roles must survive
        self.assertIsNone(should_skip('The artist and the director are here, said the assistant.',
                                      'bubble', {'k': 'bubble'}, (0, 0, 200, 40), 1600))

    def test_placeholder_detection(self):
        self.assertTrue(looks_placeholder([[500, 600], [500, 600]]))
        ocr = [{'items': [{'s': 'READ CHAPTER HER :'}, {'s': 'ULTMANGA.COM'}, {'s': 'READ CHAPTER HERE'}]}]
        self.assertTrue(looks_placeholder([[825, 1200]], ocr_results=ocr))
        real = [{'items': [{'s': 'Good morning!'}, {'s': 'Where are we going?'}, {'s': 'To the guild.'}]}]
        self.assertFalse(looks_placeholder([[825, 1200]], ocr_results=real))
        self.assertFalse(looks_placeholder([[825, 12000]]))

    def test_delegated_key_odd_even(self):
        s = Series(base=Path('/tmp'), data={'id': 'x', 'kind': 'comic', 'title_en': 'X', 'source': 's',
                                            'source_id': 'i', 'delegation': 'odd'}, dir=Path('/tmp'))
        self.assertTrue(delegated_key(s, '1'))
        self.assertFalse(delegated_key(s, '2'))
        self.assertTrue(delegated_key(s, '175.10'))
        s.data['delegation'] = 'mod8:0'
        self.assertTrue(delegated_key(s, '8'))
        self.assertTrue(delegated_key(s, '16'))
        self.assertTrue(delegated_key(s, '176.5'))
        self.assertFalse(delegated_key(s, '175.10'))
        self.assertFalse(delegated_key(s, '7'))
        s.data['delegation'] = 'none'
        self.assertFalse(delegated_key(s, '3'))

    def test_patch_toml_section(self):
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / 'config.toml'
            p.write_text('[general]\ntarget_language = "fa"\n\n[render]\nquality = 92\nmax_width = 540\n')
            patch_toml_section(p, 'render', {'style_preset': 'manga', 'auto_condense': True, 'max_lines_normal': 8})
            txt = p.read_text()
            self.assertIn('style_preset = "manga"', txt)
            self.assertIn('auto_condense = true', txt)
            self.assertIn('max_lines_normal = 8', txt)
            self.assertIn('quality = 92', txt)
            patch_toml_section(p, 'render', {'style_preset': 'literary'})
            self.assertIn('style_preset = "literary"', p.read_text())
            self.assertEqual(p.read_text().count('style_preset'), 1)


class DirectSourceTests(unittest.TestCase):
    class _Resp:
        def __init__(self, text='', content=b''):
            self.text = text
            self.content = content

    def test_mangapill_chapters_parse(self):
        html = (
            '<a href="/chapters/2085-10271500/jujutsu-kaisen-chapter-271.5" title=" Chapter 271.5">Chapter 271.5</a>'
            '<a href="/chapters/2085-10002000/jujutsu-kaisen-chapter-2" title=" Chapter 2">Chapter 2</a>'
            '<a href="/chapters/2085-10001000/jujutsu-kaisen-chapter-1" title=" Chapter 1">Chapter 1</a>'
        )
        with mock.patch.object(source_direct, '_get', return_value=self._Resp(html)):
            chs = source_direct.mangapill_chapters('2085/jujutsu-kaisen')
        self.assertEqual([c['num'] for c in chs], [271.5, 2, 1])
        self.assertEqual(chs[1]['id'], '/chapters/2085-10002000/jujutsu-kaisen-chapter-2')
        self.assertEqual(chs[0]['label'], 'Chapter 271.5')

    def test_mangapill_pages_and_image_download(self):
        html = (
            '<img class="js-page" data-src="https://cdn.example/p/1.jpg" />'
            '<img class="js-page" data-src="https://cdn.example/p/2.jpg" />'
        )
        with mock.patch.object(source_direct, '_get', return_value=self._Resp(html)) as g:
            pages = source_direct.mangapill_pages('/chapters/2085-10002000/jujutsu-kaisen-chapter-2')
        self.assertEqual(pages, ['https://cdn.example/p/1.jpg', 'https://cdn.example/p/2.jpg'])
        self.assertTrue(g.call_args.args[1].startswith('https://mangapill.com/chapters/'))
        with mock.patch.object(source_direct, '_get', return_value=self._Resp(content=b'\xff\xd8\xff' + b'0' * 500)) as g2:
            data = source_direct.direct_image('mangapill', 'https://cdn.example/p/1.jpg')
        self.assertEqual(len(data), 503)
        self.assertEqual(g2.call_args.kwargs.get('referer'), 'https://mangapill.com/')

    def test_direct_source_only_mangapill(self):
        from common import _direct_enabled
        self.assertTrue(_direct_enabled('mangapill'))
        self.assertFalse(_direct_enabled('thunderscans'))


class DedupeAndCreditTests(unittest.TestCase):
    def test_shifted_duplicate_bubbles_merge(self):
        # VLM bands can report the same small narration line slightly shifted vertically
        items = [
            {'k': 'free', 's': 'Did she say he came out of the captain tent?', 'box': [62, 6964, 217, 7123]},
            {'k': 'free', 's': 'Did she say he came out of the captain tent?', 'box': [60, 7273, 217, 7482]},
            {'k': 'bubble', 's': 'I SEE BASIC RESPECT DOESN\'T RUN IN THE LEYWIN FAMILY.', 'box': [230, 7640, 705, 8042]},
            {'k': 'bubble', 's': 'I SEE BASIC RESPECT DOESN\'T RUN IN THE LEYWIN FAMILY.', 'box': [329, 9710, 874, 10186]},
        ]
        kept, _ = filter_and_dedupe(items, page_h=11844, series_title='The Beginning After The End')
        texts = [x['s'] for x in kept]
        self.assertEqual(texts.count('Did she say he came out of the captain tent?'), 1)
        # far-apart repeated line (genuine comedic repetition) must survive twice
        self.assertEqual(texts.count("I SEE BASIC RESPECT DOESN'T RUN IN THE LEYWIN FAMILY."), 2)

    def test_extra_scanlation_credits_filtered(self):
        for t in ['Color by: Pepper, ToT QC by: D-Lan', 'Editors: Someone', 'Designers: Team',
                  'Production Managers Bri Nivins', 'TO SUPPORT US IN CONTINUING TO PUBLISH MORE AMAZING SERIES']:
            self.assertEqual(should_skip(t, 'bubble', {'k': 'bubble', 's': t}, (100, 100, 700, 150), 9000), 'credit', t)
        self.assertIsNone(should_skip('The editor is waiting for you outside.', 'bubble', {'k': 'bubble'}, (100, 100, 500, 180), 9000))
        # dialogue mentioning RAW and multi-word SFX-like lines must survive
        self.assertIsNone(should_skip('WHAT RAW STRENGTH!', 'bubble', {'k': 'bubble'}, (100, 100, 500, 180), 9000))
        self.assertIsNone(should_skip('OOPS, I MADE A HOLE IN THE WALL...', 'bubble', {'k': 'bubble'}, (100, 100, 500, 300), 9000))
        self.assertIsNone(should_skip('ANY-WAY...', 'bubble', {'k': 'bubble'}, (100, 100, 220, 260), 9000))
        self.assertIsNone(should_skip("WHERE'S FUSHI-GURO?!", 'free', {'k': 'free', 's': "WHERE'S FUSHI-GURO?!"}, (90, 975, 225, 1105), 1600))
        self.assertIsNone(should_skip('HEY, HEY!', 'bubble', {'k': 'bubble'}, (100, 100, 240, 260), 9000))
        # white-on-black caption / multi-word free text is story content, not scanlation chrome
        self.assertIsNone(should_skip('HELP PEOPLE.', 'free', {'k': 'free', 's': 'HELP PEOPLE.'}, (507, 1155, 667, 1251), 1600))

    def test_freespeech_mode_preserved(self):
        items = [{'k': 'freespeech', 's': 'HELP PEOPLE.', 'box': [100, 100, 400, 160]}]
        kept, st = filter_and_dedupe(items, page_h=1600)
        self.assertEqual(len(kept), 1)
        self.assertEqual(kept[0]['type'], 'free')
        self.assertEqual(st, {})

    def test_promote_free_light_bubble(self):
        try:
            from PIL import Image
        except Exception:
            self.skipTest('Pillow not installed in offline test env')
        from prepare_comic import promote_free_to_bubble
        im = Image.new('RGB', (100, 100), (20, 20, 20))
        for y in range(25, 75):
            for x in range(20, 80):
                im.putpixel((x, y), (250, 250, 250))
        items = [
            {'k': 'free', 's': "WHERE'S FUSHI-GURO?!", 'box': [22, 28, 78, 72]},
            {'k': 'free', 's': 'CHAPTER 2', 'box': [0, 0, 100, 12]},
        ]
        self.assertEqual(promote_free_to_bubble(items, im), 1)
        self.assertEqual(items[0]['k'], 'freespeech')
        self.assertEqual(items[1]['k'], 'free')

