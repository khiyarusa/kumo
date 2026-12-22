#!/usr/bin/env python3
"""Series-agnostic OCR item filters (credits, SFX, meta, hallucinations, duplicate clustering)."""
import re

SYSTEM_KEYS = (
    'NOTICE', 'LEVEL UP', 'QUEST', 'REWARD', 'SKILL', '[ACTIVE]', '[PASSIVE]', '[ITEM',
    '[EFFECT', '[HARMFUL', '[TITLE', 'YOU HAVE GAINED', 'NUMBER OF FOES', 'ACCEPT', 'DECLINE',
    'STATUS RECOVERY', 'AVAILABLE ABILITY', 'PROCESSING', 'FATIGUE:', 'STRENGTH:', 'AGILITY:',
    'INTELLIGENCE:', 'SENSE:', 'HEALTH:', 'JOB:', 'TITLE:', 'HP :', 'MP :', 'HP:', 'MP:',
    'PHYSICAL DAMAGE', 'MANA REQUIRED', 'CHOOSE A REWARD', 'SELECT A REWARD',
    'CHOOSE YOUR REWARD', 'Lv.', 'SYSTEM', 'WARNING', 'ERROR',
)
SFX_WORDS = {
    'DING', 'RUMBLE', 'SWISH', 'WHOOSH', 'KHOFF', 'FWIP', 'FIZZLE', 'SLIDE', 'CRASH', 'TREMBLE',
    'VROOOOM', 'GAAH', 'ARGH', 'KYAAAAAA!!', 'KYAAAA', 'WAAAH', 'AGH', 'AH', 'URGH', 'UGH', 'HOO',
    'GRIT', 'STEP', 'LICK', 'GLUG', 'BLECH', 'BLAAARGH', 'CLINK', 'BANG', 'BOOM', 'SLASH', 'STAB',
    'THUD', 'CREAK', 'SNAP', 'COUGH', 'SIGH', 'GASP', 'HEH', 'HAHA', 'HAA', 'AAAAH', 'DASH', 'GRIP',
    'SWING', 'RING', 'KYAA', 'CHUCKLE', 'GIGGLE', 'SNICKER', 'SLURP', 'CRUNCH', 'CHOMP', 'RUSTLE',
    'SHING', 'CLANG', 'KABOOM', 'WHAM', 'SMACK', 'THWACK', 'ZAP', 'BZZT', 'HISS', 'GROWL', 'HOWL',
    'ROAR', 'SCREECH', 'SPLASH', 'DRIP', 'KNOCK', 'TAP', 'CLICK', 'BEEP', 'BUZZ', 'BADUM', 'PING',
    'CRUMBLE', 'CLATTER', 'CRACK', 'SHATTER', 'STOMP', 'FSHHH', 'GRRR', 'FWOOSH', 'SPARK', 'KA-BOOM',
    'RUSTLE', 'SHAKE', 'TREMBLE', 'THUMP', 'THROB', 'POUND', 'BEAT', 'SWOOSH', 'FLAP', 'WIND',
    'KREE', 'KREEE', 'KREEEE', 'KREEEEE', 'SKREEE', 'SKREEEE', 'KAAAA', 'KRAAAA', 'GRAAAA',
}
SFX_ROOT_WORDS = {
    'shh', 'shhh', 'shhhh', 'hush', 'whoosh', 'woosh', 'swish', 'swoosh', 'crack', 'creak',
    'thud', 'bang', 'boom', 'kaboom', 'bam', 'wham', 'smack', 'thwack', 'slash', 'stab',
    'ding', 'ping', 'ping', 'ring', 'knock', 'tap', 'click', 'beep', 'buzz', 'zap', 'bzz',
    'growl', 'howl', 'roar', 'screech', 'splash', 'drip', 'rustle', 'crunch', 'chomp',
    'clink', 'clang', 'clatter', 'crash', 'rumble', 'tremble', 'shake', 'thump', 'throb',
    'pound', 'beat', 'sigh', 'gasp', 'cough', 'chuckle', 'giggle', 'snicker', 'slurp',
    'rumble', 'rumble', 'grrr', 'grrrr', 'hisss', 'fwoosh', 'fwoosh', 'swish', 'shing',
    'kaboom', 'crackle', 'sizzle', 'step', 'stomp', 'grind', 'slam', 'snap', 'rip', 'tear',
    'gulp', 'glug', 'lick', 'ahem', 'cough', 'sneeze', 'sniff', 'whistle', 'hum', 'murmur',
    'mumble', 'grumble', 'wail', 'sob', 'cry', 'shriek', 'scream', 'yell', 'hoot', 'pop',
}
SFX_SHORT_SYLLABLES = {
    'hah', 'ha', 'h', 'ah', 'oh', 'ugh', 'tsk', 'hm', 'hmm', 'heh', 'shh', 'sh', 'kk', 'k',
    'eek', 'eok', 'ek', 'kee', 'ee', 'ow', 'ouch', 'hey', 'haa', 'hoo', 'hu', 'hup', 'un',
    'ngh', 'gn', 'gr', 'brr', 'zzz', 'mm', 'mmm', 'pff', 'pft', 'tch', 'ts', 'psh', 'phew',
}


def is_sfx_text(s, k='bubble'):
    raw = (s or '').strip()
    if not raw:
        return False
    up = raw.upper()
    core = re.sub(r'[.!\s♡♥؟]+$', '', up)
    core = re.sub(r'\s+', ' ', core)
    if core in SFX_WORDS:
        return True
    letters = re.findall(r'[A-Za-z]+', raw.lower())
    if not letters:
        return False
    low = raw.lower()
    words = re.findall(r'[a-z]+', low)
    joined = ''.join(letters)
    # all words are known onomatopoeia / short interjection syllables.
    # Bubbles: only treat multi-word text as SFX when every word is a real sound root
    # (not common short dialogue like "HEY, HEY!" / "NO, PROB-ABLY NOT.").
    if words and all(w in SFX_ROOT_WORDS or w in SFX_SHORT_SYLLABLES for w in words):
        if k != 'bubble':
            return True
        if len(words) == 1:
            return True
        if all(w in SFX_ROOT_WORDS for w in words):
            return True
    # elongated sounds (grrrr, keeeeek, haaa, shhh, zzz)
    if re.search(r'(.)\1{2,}', joined):
        if k != 'bubble' or low.islower() or core in SFX_WORDS:
            return True
    # hyphenated transliterated sound syllables (Kee-eok, ee-eok, Kee-e-e-e-e-ek).
    # Real hyphenated line-break words (ANY-WAY, PROB-ABLY) are ordinary dialogue.
    has_hyphen_sound = bool(re.search(r'[a-z]-[a-z]', low))
    parts = [p for p in re.split(r'[-\s,،.]+', low) if p]
    if has_hyphen_sound and len(parts) >= 2 and all(re.fullmatch(r'[a-z]+', p) for p in parts):
        if len(joined) <= 24 and all(len(p) <= 6 for p in parts):
            if all(p in SFX_SHORT_SYLLABLES or len(p) <= 2 or re.search(r'(.)\1', p) for p in parts):
                return True
    return False


# Scanlation credits / watermarks / donation / meta text: never translated or covered.
CREDIT_RE = re.compile(
    r'(WEBTOON|FLAME-?SCANS?|SCANLATION|SUPPORT\s*&\s*JOIN|DISCORD|PATREON|PAYPAL|MANGADEX|'
    r'\bTRANSLATOR\b|\bPROOFREADER\b|\bCLEANER\b|REDRAWER|\bTYPESETTER\b|QUALITY\s*CHECKER|'
    r'\bRAWS\b|^CHAPTER\s*:|^SERIES\s*:|^CH\.\s*\d+|PLEASE\s+SUPPORT|PLEASE\s+CONSIDER|'
    r'\bDONAT|\bOFFICIAL\s+VERSION\b|REAL\s+MERCH|FLAME-?SCANS?\.COM|HTTPS?://|WWW\.|'
    r'\bT\.ME/|INSTAGRAM|TWITTER|D&C\s+WEBTOON|PLEASE\s+READ|READ\s+ON|MERCH\b|'
    r'\bCOPYRIGHT\b|PUBLISHED\s+BY|UNAUTHORIZED\s+REPRODUCTION|ALL\s+RIGHTS\s+RESERVED|ISBN|'
    r'\bTRANSLATORS?\b|\bTYPESETTERS?\b|\bREDRAWERS?\b|\bPROOFREADERS?\b|\bSCANLATORS?\b|'
    r'LOOKING\s+FOR\s+(?:KOREAN|JAPANESE|CHINESE)?\s*(?:TRANSLAT|TYPESET|REDRAW)|'
    r'COMIC\s+ARTIST|\bCOLORIST\b|QUALITY\s+CONTROL|STAY\s+TUNED|'
    r'\bCOLOR(?:ED|ING)?\s+BY\b|\bQC\s*(?:BY|:)|\bEDITORS?\s*:|\bDESIGNERS?\s*:|'
    r'\bLETTERERS?\s*:|\bCLEANERS?\s*:|\bSTAFF\s*:|\bCREDITS?\s*:|\bART\s+BY\s*:|'
    r'\bPRODUCTION\s+(?:MANAGERS?|STAFF|TEAM)\b|\bPROJECT\s+MANAGER\b|\bART\s+DIRECTOR\b|\bLEAD\s+EDITOR\b|'
    r'\bSUPPORT\s+US\s+IN\s+CONTINUING\b|\bTO\s+SUPPORT\s+US\b|\bCONTINUING\s+TO\s+PUBLISH\b|'
    r'UPDATES?\s+\d+\s+TIMES(?:\s+A\s+MONTH)?|\bFUYUKI\d*\b|\bISSATSU\b|'
    r'KISAI\s+ENTERTAINMENT|\bREAD\s+ONLINE\b|STORYBOARD|STORY\s+BOARD|@[A-Za-z0-9_]{3,}\b|THUNDERSCANS|MREADER|BIT\.LY/|NOVEL\s*PRINT|KICKSTART|SEARCH\s+AND\s+READ\s+COMICS|READ\s+THE\s+FASTEST\s+UPDATES|DOES\s+NOT\s+SUPPORT\s+OUR\s+WEBSITE|READ\s+THE\s+CHAPTER\s+ON|YOU\s+CAN\s+READ\s+THE\s+CHAPTER\s+ON|\b[A-Z0-9][A-Z0-9-]{1,}\.(?:IO|COM|NET|ORG|XYZ|ME|TO|CC|TV|APP|INFO|SITE|ONLINE)\b|'
    r'LOCALIZATION\s+PRODUCED|TAPAS\s+ENTERTAINMENT|\bKUA?IKAN\b|CHINA\s+LITERATURE|ADAPTATION\s+OF\s+THE\s+NOVEL|'
    r'CONTENT\s+ADVISORY|THIS\s+EPISODE\s+CONTAINS|STRONG\s+IMPLICATIONS\s+OF\s+THE\s+FOLLOWING|'
    r'^[•\s\-]*(?:SEXUALITY|SEXUAL\s+HARASSMENT|VIOLENCE|GORE|SUICIDE|SELF[- ]HARM|DRUG\s+USE|PROFANITY)(?:\s*[•|\-]\s*.*)?$|'
    r'WORK\s+OF\s+FICTION|\bLOC\s+(?:QUALITY|PROJECT)|\bTRANSLATION\s*:|'
    r'CLEAN\s+READER|FASTEST\s+UPDATES|ALWAYS\s+CURRENT|TO\s+BE\s+CONTINUED|'
    r'VORTEX\s*SCANS?|BROUGHT\s+TO\s+YOU\s+BY|JOIN\s+OUR\s+(?:DISCORD|TEAM)|THIS\s+CHAPTER\s+WAS\s+BROUGHT|'
    r'STILL\s+SUPREME\s+IN\s+MY\s+SECOND\s+LIFE|ORIGINAL\s+NOVEL\s+BY|PRODUCED\s+BY\s+KUA)',
    re.I,
)
FREE_META_RE = re.compile(
    r'(^SOLO$|^SOLO\s+LEVELING$|^(?:SOLO\s+)?LEVELING$|^SECOND\s+LIFE$|^STILL\s+SUPREME$|^CH\.?\s*\d+$|^Art\b|^Story\b|^Original\b|'
    r'^Planning\b|^Background\b|^Adaptation\b|^Published\b|^Produced\b|DUBU|POD(?:O{2,}|OO)|'
    r'REDICE|REDOC|D&C|Original\s+Novel|Chugong|\bStory\b.*h-goon|^NOVEL\s+CH\.)',
    re.I,
)
LATIN_WORD_RE = re.compile(r'[A-Za-z]')


def log(msg):
    print(f'[{time.strftime("%H:%M:%S")}] prepare: {msg}', flush=True)


SYSTEM_LABELS = {
    'NOTICE', 'LEVEL UP!', 'LEVEL UP', 'QUEST REWARD', 'SKILLS', 'ACCEPT', 'DECLINE',
    'WARNING', 'ERROR', 'SYSTEM', 'REWARD', 'STATUS RECOVERY', 'SYSTEM NOTICE',
}
SYSTEM_LINE_RE = re.compile(
    r'^(HP|MP|LV\.?|LEVEL|EXP|FATIGUE|STRENGTH|AGILITY|INTELLIGENCE|SENSE|HEALTH|JOB|TITLE)\s*[:.]',
    re.I,
)


def is_system_item(raw, k):
    """True only for real system/UI panels and labels — not dialogue that mentions the word 'system'."""
    r = (raw or '').strip()
    up = r.upper()
    if r.startswith('['):
        return True
    if SYSTEM_LINE_RE.match(r):
        return True
    lines = [ln.strip().upper() for ln in up.splitlines() if ln.strip()]
    if lines and all(ln in ('REWARD', 'STATUS RECOVERY', 'NOTICE', 'LEVEL UP', 'LEVEL UP!') for ln in lines):
        return True
    if k != 'bubble':
        if up in SYSTEM_LABELS:
            return True
        if any(up.startswith(x) for x in (
            'YOU HAVE GAINED', 'NUMBER OF FOES', 'AVAILABLE ABILITY', 'PROCESSING', 'WARNING', 'ERROR',
        )):
            return True
    return False


def box_of(it):
    b = it.get('tb') or it.get('b')
    if not isinstance(b, list) or len(b) != 4:
        return None
    try:
        x0, y0, x1, y1 = [float(v) for v in b]
    except (TypeError, ValueError):
        return None
    if x1 < x0:
        x0, x1 = x1, x0
    if y1 < y0:
        y0, y1 = y1, y0
    return x0, y0, x1, y1


def should_skip(s, k, item, box_abs, page_h=0):
    raw = (s or '').strip()
    if not raw:
        return 'empty'
    up = raw.upper()
    core = re.sub(r'[.!\s♡♥]+$', '', up)
    system = is_system_item(raw, k)
    if CREDIT_RE.search(raw):
        return 'credit'
    # Staff/credit blocks with several roles (e.g. "STORYBOARD ARTIST / COLORING ASSISTANTS / 3D ...")
    staff_roles = re.findall(r'ASSISTANT|STORYBOARD|COLORING|COLOURING|LINING|ARTIST|DIRECTOR|PRODUCER|EDITOR|DESIGNER|3D', raw, re.I)
    if len(staff_roles) >= 2 and raw.count('/') >= 2:
        return 'credit'
    if k != 'bubble' and is_sfx_text(raw, k):
        return 'sfx'
    if (k == 'bubble' and is_sfx_text(raw, k) and box_abs and len(raw.split()) == 1
            and not re.search(r'[.?!…]', raw)):
        # tall/near-square stylised SFX lettering (diagonal screams etc.) cannot be cleaned
        # reliably without damaging the bubble outline/art; leave the original art SFX alone.
        # Multi-word chuckles / ellipsis reactions ("HEH ...") are dialogue and stay translated.
        bw = box_abs[2] - box_abs[0]
        bh = box_abs[3] - box_abs[1]
        if bh > bw * 0.72:
            return 'sfx-art'
    if k != 'bubble' and FREE_META_RE.search(raw):
        return 'meta'
    if k != 'bubble' and len(raw) >= 4 and sum(c.isalnum() for c in raw) / len(raw) < 0.5:
        return 'gibberish'
    if k != 'bubble' and not system and page_h and page_h <= 1200:
        # scanlator/credit banner pages (full-width tiny strips with staff names)
        return 'banner-meta'
    if not LATIN_WORD_RE.search(raw):
        return 'non-latin'
    if box_abs:
        w = box_abs[2] - box_abs[0]
        h = box_abs[3] - box_abs[1]
        chars = len(re.findall(r'[A-Za-z0-9]', raw))
        # impossible text density = OCR hallucination on busy artwork
        if chars >= 4 and (w * h) / chars < 130 and not system:
            return 'hallucination'
    if not system and k != 'bubble':
        # tiny/huge free-art text (logos, page numbers, decorative marks); keep small dialogue
        if box_abs:
            w = box_abs[2] - box_abs[0]
            h = box_abs[3] - box_abs[1]
            if w < 24 or h < 12 or (w * h) > 450000:
                return 'free-size'
        # short all-caps art labels without lowercase (scanlation tags, UI chrome).
        # Exclamations/questions are dialogue or story text, not chrome.
        if (len(raw.split()) == 1 and len(raw) <= 22 and not re.search(r'[?!]', raw)
                and re.fullmatch(r"[A-Z0-9][A-Z0-9'.\-]*", raw) and not any(c.islower() for c in raw)):
            return 'free-caps'
    return None


def overlap_ratio(a, b):
    ix0, iy0 = max(a[0], b[0]), max(a[1], b[1])
    ix1, iy1 = min(a[2], b[2]), min(a[3], b[3])
    iw, ih = max(0.0, ix1 - ix0), max(0.0, iy1 - iy0)
    inter = iw * ih
    if inter <= 0:
        return 0.0
    aa = max(1.0, (a[2] - a[0]) * (a[3] - a[1]))
    ab = max(1.0, (b[2] - b[0]) * (b[3] - b[1]))
    return inter / min(aa, ab)


def clean_text(s: str) -> str:
    return re.sub(r'\s+', ' ', (s or '').strip())


def word_key(w: str) -> str:
    return re.sub(r'^[^\w]+|[^\w]+$', '', w.lower())


def combine_text(a: str, b: str) -> str:
    a, b = clean_text(a), clean_text(b)
    if not a:
        return b
    if not b:
        return a
    al, bl = a.lower(), b.lower()
    if bl in al:
        return a
    if al in bl:
        return b
    wa, wb = a.split(), b.split()
    # maximal suffix-of-a / prefix-of-b word overlap (handles OCR repeating a word at the seam)
    maxk = min(len(wa), len(wb))
    for k in range(maxk, 0, -1):
        if [word_key(x) for x in wa[-k:]] == [word_key(x) for x in wb[:k]]:
            return ' '.join(wa + wb[k:])
    sa = {word_key(x) for x in wa if word_key(x)}
    sb = {word_key(x) for x in wb if word_key(x)}
    if sa and sb:
        jac = len(sa & sb) / len(sa | sb)
        if jac >= 0.45:
            return a if len(a) >= len(b) else b
    return (a + ' ' + b).strip()
