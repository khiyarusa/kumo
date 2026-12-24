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
from vlm_ocr import _parse_items
from filters import combine_text, should_skip
from prepare_comic import (_inset_box, _pad_box, _resolve_overlaps, filter_and_dedupe)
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

    def test_tapas_advisory_lines_filtered(self):
        for t in ['THIS EPISODE CONTAINS DEPICTIONS AND/OR STRONG IMPLICATIONS OF THE FOLLOWING:',
                  '\u2022 SEXUALITY \u2022 SEXUAL HARASSMENT',
                  '\u2022 VIOLENCE \u2022 GORE']:
            self.assertEqual(should_skip(t, 'free', {'k': 'free', 's': t}, (40, 40, 760, 120), 9000),
                             'credit', t)


class BoxGeometryTests(unittest.TestCase):
    def test_pad_and_inset_box(self):
        self.assertEqual(_pad_box([10, 20, 30, 40], 100, 100, 0.5, 0.5, 1, 1),
                         [0.0, 9.0, 41.0, 51.0])
        self.assertEqual(_inset_box([0, 0, 100, 50], 0.1, 0.2), [10.0, 10.0, 90.0, 40.0])

    def test_overlap_resolution_preserves_small_bubble(self):
        # small bubble above/overlapping a large one: trim only the larger box
        small = {'box': [100, 100, 200, 130], 'core': [100, 100, 200, 130]}
        big = {'box': [80, 120, 400, 300], 'core': [80, 125, 400, 300]}
        _resolve_overlaps([small, big], gap=3.0)
        self.assertEqual(small['box'], [100, 100, 200, 130])
        self.assertEqual(big['box'][1], 133.0)
        self.assertGreaterEqual(big['box'][1], small['box'][3] + 3.0)

    def test_overlap_resolution_symmetric_vertical_and_horizontal(self):
        a = {'box': [0, 0, 100, 100], 'core': [0, 0, 100, 100]}
        b = {'box': [40, 40, 140, 140], 'core': [40, 40, 140, 140]}
        _resolve_overlaps([a, b], gap=2.0)
        # 40x40 overlap -> horizontal split (smaller overlap? both 40 -> vertical split wins tie)
        self.assertLessEqual(a['box'][3], b['box'][1])
        c = {'box': [0, 0, 200, 80], 'core': [0, 0, 200, 80]}
        d = {'box': [170, 10, 250, 90], 'core': [170, 10, 250, 90]}
        _resolve_overlaps([c, d], gap=2.0)
        self.assertLessEqual(c['box'][2], d['box'][0])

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

    def test_mangaread_chapters_parse(self):
        html = (
            '<li class="wp-manga-chapter "><a href="https://www.mangaread.org/manga/solo-leveling-manhwa/chapter-200/"> Chapter 200 </a><span class="chapter-release-date">31.05.2023</span></li>'
            '<li class="wp-manga-chapter "><a href="https://www.mangaread.org/manga/solo-leveling-manhwa/chapter-93_1/"> Chapter 93 </a></li>'
            '<li class="wp-manga-chapter "><a href="https://www.mangaread.org/manga/solo-leveling-manhwa/chapter-93_2/"> Chapter 93 </a></li>'
            '<li class="wp-manga-chapter "><a href="https://www.mangaread.org/manga/solo-leveling-manhwa/chapter-1/"> Chapter 1 </a></li>'
        )
        with mock.patch.object(source_direct, '_get', return_value=self._Resp(html)) as g:
            chs = source_direct.mangaread_chapters('solo-leveling-manhwa')
        self.assertEqual([c['num'] for c in chs], [200, 93, 1])
        self.assertEqual(chs[1]['id'], 'https://www.mangaread.org/manga/solo-leveling-manhwa/chapter-93_1/')
        self.assertEqual(chs[1]['label'], 'Chapter 93')
        self.assertEqual(g.call_args.args[1], 'https://www.mangaread.org/manga/solo-leveling-manhwa')

    def test_mangaread_pages_and_image_download(self):
        html = (
            '<div class="page-break no-gaps"><img id="image-0" src="\n\t https://www.mangaread.org/wp-content/uploads/p/1.jpg " class="wp-manga-chapter-img"></div>'
            '<div class="page-break no-gaps"><img id="image-1" class="wp-manga-chapter-img" data-src="//cdn.example/p/2.jpg"></div>'
            '<img src="https://www.mangaread.org/wp-content/uploads/logo.png">'
        )
        with mock.patch.object(source_direct, '_get', return_value=self._Resp(html)) as g:
            pages = source_direct.mangaread_pages('https://www.mangaread.org/manga/solo-leveling-manhwa/chapter-1/')
        self.assertEqual(pages, ['https://www.mangaread.org/wp-content/uploads/p/1.jpg', 'https://cdn.example/p/2.jpg'])
        self.assertEqual(g.call_args.kwargs.get('referer'), 'https://www.mangaread.org/')
        with mock.patch.object(source_direct, '_get', return_value=self._Resp(content=b'\xff\xd8\xff' + b'0' * 500)) as g2:
            data = source_direct.direct_image('mangaread', 'https://cdn.example/p/1.jpg')
        self.assertEqual(len(data), 503)
        self.assertEqual(g2.call_args.kwargs.get('referer'), 'https://www.mangaread.org/')

    def test_topmanhua_chapters_parse(self):
        html = (
            '<div class="chapter-list main version-chap no-volumn">'
            '<div class="wp-manga-chapter" chapter-id="596"><span><a href="https://www.topmanhua.fan/manhua/the-ancient-sovereign-of-eternity/chapter-594" data-id="596">Chapter 594</a></span><span>129</span></div>'
            '<div class="wp-manga-chapter" chapter-id="594"><span><a href="https://www.topmanhua.fan/manhua/the-ancient-sovereign-of-eternity/chapter-592" data-id="594">Chapter 592</a></span></div>'
            '<div class="wp-manga-chapter" chapter-id="339"><span><a href="https://www.topmanhua.fan/manhua/the-ancient-sovereign-of-eternity/chapter-1" data-id="339">Chapter 1</a></span></div>'
            '<div class="wp-manga-chapter" chapter-id="338"><span><a href="https://www.topmanhua.fan/manhua/the-ancient-sovereign-of-eternity/chapter-0" data-id="338">Chapter 0</a></span></div>'
            '</div>'
        )
        with mock.patch.object(source_direct, '_get', return_value=self._Resp(html)) as g:
            chs = source_direct.topmanhua_chapters('the-ancient-sovereign-of-eternity')
        self.assertEqual([c['num'] for c in chs], [594, 592, 1, 0])
        self.assertEqual(chs[0]['label'], 'Chapter 594')
        self.assertTrue(chs[0]['id'].endswith('/chapter-594'))
        self.assertEqual(g.call_args.args[1], 'https://www.topmanhua.fan/manhua/the-ancient-sovereign-of-eternity')

    def test_topmanhua_pages_parse_single_quotes(self):
        html = (
            "<div class='page-break no-gaps'><img id='manga-image-0' class='wp-manga-chapter-img img-responsive' src='https://cdn.example//zin/ch1/0.jpg' data-src='https://cdn.example//zin/ch1/0.jpg'/></div>"
            "<div class='page-break no-gaps'><img data-src='https://img.example/ch1/1.webp' class='wp-manga-chapter-img'/></div>"
            "<img src='https://www.topmanhua.fan/logo.png'>"
        )
        with mock.patch.object(source_direct, '_get', return_value=self._Resp(html)) as g:
            pages = source_direct.topmanhua_pages('https://www.topmanhua.fan/manhua/the-ancient-sovereign-of-eternity/chapter-1')
        self.assertEqual(pages, ['https://cdn.example//zin/ch1/0.jpg', 'https://img.example/ch1/1.webp'])
        self.assertEqual(g.call_args.kwargs.get('referer'), 'https://www.topmanhua.fan/')
        with mock.patch.object(source_direct, '_get', return_value=self._Resp(content=b'\xff\xd8\xff' + b'0' * 500)) as g2:
            data = source_direct.direct_image('topmanhua', 'https://img.example/ch1/1.webp')
        self.assertEqual(len(data), 503)
        self.assertEqual(g2.call_args.kwargs.get('referer'), 'https://www.topmanhua.fan/')

    def test_vortex_chapters_and_pages_parse(self):
        html = (
            '$R[85]={id:48636,slug:"chapter-588",number:588,title:"",isLocked:!1},'
            '$R[86]={id:48635,slug:"chapter-587",number:587,title:"",isLocked:!0},'
            '$R[87]={id:30841,slug:"chapter-300",number:300,title:"",isLocked:!1}'
        )
        with mock.patch.object(source_direct, '_get', return_value=self._Resp(html)) as g:
            chs = source_direct.vortex_chapters('the-ancient-sovereign-of-eternity')
        self.assertEqual([c['num'] for c in chs], [588, 587, 300])
        self.assertEqual(chs[0]['id'], 'https://vortexscans.org/series/the-ancient-sovereign-of-eternity/chapter-588')
        self.assertTrue(g.call_args.args[1].endswith('/series/the-ancient-sovereign-of-eternity'))
        page_html = (
            '<img src="https://storage.vortexscans.org/upload/series/featured/x/cover.png">'
            '<div class="comic-images-wrapper reader-mode-strip">'
            '<figure><img src="https://storage.vortexscans.org/upload/series/s/a/page-0001.webp"></figure>'
            '<figure><img src="https://storage.vortexscans.org/upload/series/s/a/page-0002.webp"></figure>'
            '</div>'
        )
        with mock.patch.object(source_direct, '_get', return_value=self._Resp(page_html)) as g2:
            pages = source_direct.vortex_pages(chs[0]['id'])
        self.assertEqual(pages, ['https://storage.vortexscans.org/upload/series/s/a/page-0001.webp',
                                 'https://storage.vortexscans.org/upload/series/s/a/page-0002.webp'])
        self.assertEqual(g2.call_args.kwargs.get('referer'), 'https://vortexscans.org/')
        with mock.patch.object(source_direct, '_get', return_value=self._Resp(content=b'\xff\xd8\xff' + b'0' * 500)) as g3:
            data = source_direct.direct_image('vortex', pages[0])
        self.assertEqual(len(data), 503)
        self.assertEqual(g3.call_args.kwargs.get('referer'), 'https://vortexscans.org/')

    def test_mangadex_pages_at_home(self):
        class _JsonResp:
            text = ''
            content = b''
            def __init__(self, payload):
                self._payload = payload
            def json(self):
                return self._payload
        payload = {
            'baseUrl': 'https://node.mangadex.network',
            'chapter': {'hash': 'abc123', 'data': ['1.png', '2.png'], 'dataSaver': ['1.jpg']},
        }
        with mock.patch.object(source_direct, '_get', return_value=_JsonResp(payload)) as g:
            pages = source_direct.mangadex_pages('https://mangadex.org/chapter/99e3d03b-e994-4fc6-a75c-52d817e7a623')
        self.assertEqual(pages, ['https://node.mangadex.network/data/abc123/1.png',
                                 'https://node.mangadex.network/data/abc123/2.png'])
        self.assertIn('/at-home/server/99e3d03b-e994-4fc6-a75c-52d817e7a623', g.call_args.args[1])
        self.assertEqual(g.call_args.args[0].headers.get('user-agent'), source_direct.MANGADEX_UA)
        with mock.patch.object(source_direct, '_get', return_value=self._Resp(content=b'\xff\xd8\xff' + b'0' * 500)) as g2:
            data = source_direct.direct_image('mangadex', pages[0])
        self.assertEqual(len(data), 503)
        self.assertEqual(g2.call_args.args[0].headers.get('user-agent'), source_direct.MANGADEX_UA)

    def test_direct_source_support(self):
        from common import _direct_enabled
        self.assertTrue(_direct_enabled('mangapill'))
        self.assertTrue(_direct_enabled('mangaread'))
        self.assertTrue(_direct_enabled('topmanhua'))
        self.assertTrue(_direct_enabled('vortex'))
        self.assertFalse(_direct_enabled('thunderscans'))

    def test_series_chapter_list_fallback_and_overrides(self):
        import common
        s = Series(base=Path('/tmp'), data={
            'id': 'x', 'kind': 'comic', 'title_en': 'X', 'source': 'vortex', 'source_id': 'slug',
            'source_fallback': {'source': 'topmanhua', 'source_id': 'slug', 'chapters': ['3'],
                                'overrides': {'2': 'https://mangadex.org/chapter/abc'}},
            'skip_chapters': ['0'],
        }, dir=Path('/tmp'))

        def fake_chapters(self, source, source_id):
            if source == 'vortex':
                return [{'id': 'https://vortexscans.org/series/slug/chapter-3', 'num': 3, 'label': 'Chapter 3'},
                        {'id': 'https://vortexscans.org/series/slug/chapter-2', 'num': 2, 'label': 'Chapter 2'},
                        {'id': 'https://vortexscans.org/series/slug/chapter-1', 'num': 1, 'label': 'Chapter 1'}]
            return [{'id': 'https://www.topmanhua.fan/manhua/slug/chapter-4', 'num': 4, 'label': 'Chapter 4'},
                    {'id': 'https://www.topmanhua.fan/manhua/slug/chapter-3', 'num': 3, 'label': 'Chapter 3'},
                    {'id': 'https://www.topmanhua.fan/manhua/slug/chapter-0', 'num': 0, 'label': 'Chapter 0'}]

        with mock.patch.object(common.Kuru, 'chapters', fake_chapters):
            out = common.series_chapter_list(s, env={})
        self.assertEqual([c['key'] for c in out], ['1', '2', '3', '4'])
        # chapter 3 overridden by fallback; chapter 4 filled from fallback; chapter 2 via override; 0 skipped
        self.assertIn('topmanhua.fan', out[2]['id'])
        self.assertIn('topmanhua.fan', out[3]['id'])
        self.assertEqual(out[1]['id'], 'https://mangadex.org/chapter/abc')

    def test_series_chapter_list_skips_configured_chapters(self):
        import common
        s = Series(base=Path('/tmp'), data={'id': 'x', 'kind': 'comic', 'title_en': 'X', 'source': 'topmanhua',
                                            'source_id': 'the-ancient-sovereign-of-eternity', 'skip_chapters': ['0']},
                   dir=Path('/tmp'))
        raw = [{'id': 'c2', 'num': 2, 'label': 'Chapter 2'}, {'id': 'c1', 'num': 1, 'label': 'Chapter 1'},
               {'id': 'c0', 'num': 0, 'label': 'Chapter 0'}]
        with mock.patch.object(common.Kuru, 'chapters', return_value=raw):
            out = common.series_chapter_list(s, env={})
        self.assertEqual([c['key'] for c in out], ['1', '2'])

    def test_dominant_width_ignores_wide_credit_outlier(self):
        from extract_comic import dominant_width
        self.assertEqual(dominant_width([(720, 4685)] * 13 + [(600, 700), (1400, 1050)]), 720)
        self.assertEqual(dominant_width([(800, 5000)] * 4 + [(1200, 675)]), 800)
        self.assertEqual(dominant_width([(720, 1000), (1400, 1000)]), 1400)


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

    def test_tapas_vortex_credit_and_cover_meta_filtered(self):
        for t in [
            'This comic is an adaptation of the novel of the same name by Taiyi Shengshui published on China Literature.',
            'Localization Produced In Accordance with Tapas Entertainment',
            'ART & STORY BY JACKNORWAY / A4 COMIC PRODUCED BY KUAIKAN COMICS',
            'CONTENT ADVISORY',
            'To be continued',
            'Kuaikan Comics',
            'Clean reader Fastest updates Always current',
            'THIS CHAPTER WAS BROUGHT TO YOU BY THE VORTEX SCANS TEAM! JOIN OUR DISCORD',
        ]:
            self.assertIsNotNone(should_skip(t, 'free', {'k': 'free', 's': t}, (50, 50, 700, 150), 9000), t)
        self.assertEqual(should_skip('SECOND LIFE', 'free', {'k': 'free', 's': 'SECOND LIFE'}, (100, 100, 600, 200), 9000), 'meta')
        for t in ['THE CLASS IS NOW A SELF-STUDY!', 'WAIT A MINUTE, WHAT IS THIS...', 'VAN DIVINE INCANTATION']:
            self.assertIsNone(should_skip(t, 'bubble' if t.endswith('!') else 'free', {'k': 'bubble' if t.endswith('!') else 'free', 's': t}, (100, 100, 600, 200), 9000), t)

    def test_freespeech_mode_preserved(self):
        items = [{'k': 'freespeech', 's': 'HELP PEOPLE.', 'box': [100, 100, 400, 160]}]
        kept, st = filter_and_dedupe(items, page_h=1600)
        self.assertEqual(len(kept), 1)
        self.assertEqual(kept[0]['type'], 'free')
        self.assertEqual(st, {})

    def test_vlm_parse_salvages_truncated_json(self):
        good = '[{"b":[100,200,500,380],"k":"bubble","s":"Hello there."},{"b":[50,600,900,700],"k":"free","s":"Second line."}]'
        items = _parse_items(good, 800, 2400)
        self.assertEqual(len(items), 2)
        # output cut off mid-object by max_tokens: keep the complete objects already emitted
        trunc = '[{"b":[100,200,500,380],"k":"bubble","s":"Hello there."},{"b":[50,600,900,"k":"free","s":"Second line.'
        items = _parse_items(trunc, 800, 2400)
        self.assertEqual(len(items), 1)
        self.assertEqual(items[0]['s'], 'Hello there.')
        self.assertIsNone(_parse_items('not json at all', 800, 2400))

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

