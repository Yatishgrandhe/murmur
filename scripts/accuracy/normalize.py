"""Text normalisation and word error rate for the accuracy benchmark.

Both the reference and the engine's text go through `normalize` before they are compared, so
formatting choices that don't change what was said are not counted as errors:
  - case, punctuation (apostrophes inside words stay), hyphens ("twenty-three" = "twenty three")
  - numbers, money, percent, ordinals, clock times and years are spelled out the same way on both
    sides ("$1,249.50" and "one thousand two hundred forty nine dollars fifty cents" are equal)
  - "okay"/"ok", "a.m."/"am", "&"/"and", "mr"/"mister" style abbreviations
  - filler sounds (uh, um, hmm, mm ...) are dropped from both: dictation should not type them
Not normalised: spelling variants (colour/color), homophones, compound words ("whisper cpp" vs "whispercpp").
"""
import re, unicodedata

ONES = "zero one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen".split()
TENS = "_ _ twenty thirty forty fifty sixty seventy eighty ninety".split()
SCALES = [(10**12, "trillion"), (10**9, "billion"), (10**6, "million"), (10**3, "thousand")]
ORD = {"one": "first", "two": "second", "three": "third", "five": "fifth", "eight": "eighth", "nine": "ninth", "twelve": "twelfth"}
FILLERS = {"uh", "um", "uhm", "umm", "hmm", "hm", "mm", "mmm", "mhm", "er", "erm", "ah", "eh", "huh", "uh-huh"}
ABBR = {"mr": "mister", "mrs": "missus", "dr": "doctor", "ok": "okay", "am": "am", "pm": "pm"}


def cardinal(n):
    if n < 20:
        return ONES[n]
    if n < 100:
        return TENS[n // 10] + ("" if n % 10 == 0 else " " + ONES[n % 10])
    if n < 1000:
        return ONES[n // 100] + " hundred" + ("" if n % 100 == 0 else " " + cardinal(n % 100))
    for v, name in SCALES:
        if n >= v:
            return cardinal(n // v) + " " + name + ("" if n % v == 0 else " " + cardinal(n % v))
    return str(n)


def ordinal(n):
    w = cardinal(n).split(" ")
    last = w[-1]
    w[-1] = ORD.get(last, last[:-1] + "ieth" if last.endswith("y") else last + "th")
    return " ".join(w)


def year(n):
    if 2000 <= n <= 2009:
        return cardinal(n)
    hi, lo = divmod(n, 100)
    return cardinal(hi) + (" hundred" if lo == 0 else (" oh " + cardinal(lo) if lo < 10 else " " + cardinal(lo)))


def digits(s):
    s = s.replace(",", "")
    if "." in s:
        a, b = s.split(".", 1)
        return cardinal(int(a or 0)) + " point " + " ".join(ONES[int(c)] for c in b)
    n = int(s)
    return year(n) if 1100 <= n <= 2099 and len(s) == 4 else cardinal(n)


def numbers(t):
    # money: $1,249.50  $75  $2.4 billion
    def money(m):
        whole, cents, scale = m.group(1).replace(",", ""), m.group(2), (m.group(3) or "").lower()
        if scale:
            return f" {digits(whole + ('.' + cents if cents else ''))} {scale} dollars "
        out = cardinal(int(whole)) + (" dollar" if whole == "1" else " dollars")
        if cents and int(cents):
            out += " " + cardinal(int(cents)) + " cents"
        return f" {out} "
    t = re.sub(r"\$(\d[\d,]*)(?:\.(\d+))?(?:\s*(thousand|million|billion|trillion))?", money, t, flags=re.I)
    t = re.sub(r"(\d[\d,]*(?:\.\d+)?)\s*%", lambda m: f" {digits(m.group(1))} percent ", t)
    t = re.sub(r"\b(\d{1,2}):(\d{2})\b", lambda m: f" {cardinal(int(m.group(1)))} " + (("oh " if int(m.group(2)) < 10 and int(m.group(2)) else "") + (cardinal(int(m.group(2))) if int(m.group(2)) else "")) + " ", t)
    t = re.sub(r"\b(\d+)(?:st|nd|rd|th)\b", lambda m: f" {ordinal(int(m.group(1)))} ", t, flags=re.I)
    t = re.sub(r"\d[\d,]*(?:\.\d+)?", lambda m: f" {digits(m.group(0).rstrip(','))} ", t)
    return t


def normalize(text):
    t = unicodedata.normalize("NFKC", text).lower().replace("\u2019", "'").replace("\u2018", "'")
    t = re.sub(r"\b([ap])\.m\.?", r"\1m", t)
    t = t.replace("&", " and ")
    t = numbers(t)
    t = re.sub(r"(?<=[a-z])\.(?=[a-z])", " ", t)  # whisper.cpp -> whisper cpp
    t = re.sub(r"[-\u2010-\u2015/]", " ", t)
    t = re.sub(r"[^a-z0-9' ]+", " ", t)
    t = re.sub(r"(?<![a-z0-9])'|'(?![a-z0-9])", " ", t)
    words = [ABBR.get(w, w) for w in t.split()]
    return [w for w in words if w not in FILLERS]


def errors(ref, hyp):
    """Word-level edit distance (substitutions + deletions + insertions) between two word lists."""
    prev = list(range(len(hyp) + 1))
    for i, r in enumerate(ref, 1):
        cur = [i]
        for j, h in enumerate(hyp, 1):
            cur.append(min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (r != h)))
        prev = cur
    return prev[-1]


if __name__ == "__main__":
    for s in ["The invoice total is $1,249.50, due on March 14th, 2027.", "Call me at 3:30 PM, or 9:05 a.m.", "up 18% from 1999, $2.4 billion", "twenty-three Mr. Smith's Okay"]:
        print(" ".join(normalize(s)))
    assert errors("a b c".split(), "a c d".split()) == 2
